use super::*;

#[derive(Default)]
pub(super) struct CanvasTransition {
    drawing_showing: bool,
    navigator: FadeEdge,
}
#[derive(Default)]
struct FadeEdge {
    showing: bool,
    started: Option<u64>,
}
impl FadeEdge {
    fn advance(&mut self, showing: bool, now_ns: u64, reduced_motion: bool) -> bool {
        if !showing {
            let changed = self.showing;
            if changed { *self = Default::default(); }
            return changed;
        }
        if !self.showing {
            self.showing = true;
            self.started = (!reduced_motion).then_some(now_ns);
            return true;
        }
        if reduced_motion {
            return self.started.take().is_some();
        }
        let Some(started) = self.started else { return false; };
        if now_ns.saturating_sub(started) >= layer_render::CANVAS_FADE_NS { self.started = None; }
        true
    }
    fn alpha(&self, now_ns: u64) -> Option<f32> {
        if !self.showing { return Some(1.); }
        self.started.and_then(|started| layer_render::canvas_fade_alpha(started, now_ns))
    }
}
impl CanvasTransition {
    pub(super) fn running(&self) -> bool { self.navigator.started.is_some() }
    pub(super) fn finish_navigator(&mut self) -> bool { self.navigator.started.take().is_some() }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn begin_canvas_transition(&mut self) -> UiChange {
        self.canvas_transition = Default::default();
        self.engine.set_reduced_motion(self.state.reduced_motion);
        self.engine.set_canvas_transition(layer_render::CanvasFade::WAITING_NAVIGATOR);
        self.engine.flush_canvas_transition();
        UiChange { revision: self.state.revision, presentation_wake: true, ..Default::default() }
    }

    pub(super) fn canvas_transition_edges_changed(&self) -> bool {
        self.canvas_transition.drawing_showing != self.engine.showing_drawing()
            || self.canvas_transition.navigator.showing != self.engine.showing_navigator()
    }

    pub(super) fn advance_canvas_transition(&mut self, now_ns: u64) -> bool {
        let showing_drawing = self.engine.showing_drawing();
        if !self.canvas_transition.drawing_showing && showing_drawing {
            self.engine.document().memory().presented();
        }
        self.canvas_transition.drawing_showing = showing_drawing;
        let navigator = self.canvas_transition.navigator.advance(
            self.engine.showing_navigator(),
            now_ns,
            self.state.reduced_motion,
        );
        if navigator {
            self.engine.set_canvas_transition(layer_render::CanvasFade {
                drawing: None,
                navigator: self.canvas_transition.navigator.alpha(now_ns),
            });
        }
        navigator
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::*;

    #[test]
    fn navigator_transition_starts_its_own_150_ms_clock_without_drawing_owner_frames() {
        let mut s = session(Platform::Gtk);
        s.renderer_mut().showing_drawing = true;
        s.frame(1_000_000_000, 1_000_000_000).unwrap();
        assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade::WAITING_NAVIGATOR);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);

        s.renderer_mut().showing_navigator = true;
        assert_ne!(s.frame_demand(), layer_render::FrameDemand::Wait);
        s.frame(1_050_000_000, 1_050_000_000).unwrap();
        assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade { drawing: None, navigator: Some(1.) });
        s.frame(1_100_000_000, 1_100_000_000).unwrap();
        let fade = s.renderer_mut().canvas_transition;
        assert_eq!(fade.drawing, None);
        assert!((fade.navigator.unwrap() - 8. / 27.).abs() < 0.000_001);
        s.frame(1_150_000_000, 1_150_000_000).unwrap();
        let fade = s.renderer_mut().canvas_transition;
        assert_eq!(fade.drawing, None);
        assert!((fade.navigator.unwrap() - 1. / 27.).abs() < 0.000_001);
        assert_ne!(s.frame_demand(), layer_render::FrameDemand::Wait);
        s.frame(1_200_000_000, 1_200_000_000).unwrap();
        assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade::default());
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
    }

    #[test]
    fn drawing_showing_rising_edge_acknowledges_once_and_requests_no_150_ms_owner_frames() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.frame(0, 0).unwrap();
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
            assert!(s.begin_canvas_transition().presentation_wake);
            let waiting_updates = s.renderer_mut().canvas_transition_updates;
            let waiting = s.frame(1_000_000_000, 1_000_000_000).unwrap();
            assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade::WAITING_NAVIGATOR);
            assert_eq!(s.renderer_mut().canvas_transition_updates, waiting_updates);
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
            assert!(!waiting.needs_present());

            s.renderer_mut().showing_drawing = true;
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
            let shown = s.frame(2_000_000_000, 2_000_000_000).unwrap();
            assert!(!shown.presentation_wake);
            assert_eq!(s.renderer_mut().canvas_transition.drawing, None);
            assert_eq!(s.renderer_mut().canvas_transition_updates, waiting_updates);
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
            assert!(!s.frame(2_075_000_000, 2_075_000_000).unwrap().needs_present());

            s.renderer_mut().showing_drawing = false;
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
            s.frame(2_100_000_000, 2_100_000_000).unwrap();
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
            s.renderer_mut().showing_drawing = true;
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
            s.frame(2_120_000_000, 2_120_000_000).unwrap();
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
        }
    }

    #[test]
    fn navigator_transition_updates_before_frame_submission_and_honors_reduced_motion() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.renderer_mut().showing_drawing = true;
            s.frame(0, 0).unwrap();

            s.renderer_mut().showing_navigator = true;
            s.frame(200_000_000, 200_000_000).unwrap();
            assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade { drawing: None, navigator: Some(1.) });
            s.renderer_mut().submitted_canvas_transition = None;
            pen_at(&mut s, 1, PenPhase::Down, [180., 180.]);
            s.frame(275_000_000, 275_000_000).unwrap();
            assert_eq!(
                s.renderer_mut().submitted_canvas_transition,
                Some(layer_render::CanvasFade {
                    drawing: None,
                    navigator: Some(0.125),
                })
            );
            pen_at(&mut s, 2, PenPhase::Up, [180., 180.]);
            s.frame(280_000_000, 280_000_000).unwrap();
            s.frame(290_000_000, 290_000_000).unwrap();
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Animate);
            s.dispatch(UiAction::SystemMotionChanged { reduced: true }).unwrap();
            assert_eq!(s.renderer_mut().canvas_transition, layer_render::CanvasFade::default());
            assert!(!s.canvas_transition.running());
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
        }
    }
}
