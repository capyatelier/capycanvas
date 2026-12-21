use std::sync::Arc;

use accesskit::{Node, NodeId, Role};
use ctk::a11y::labeled_node;
use ctk::{PaintCtx, SurfaceTone};
use ctk_scene::{Radii, Rect, TextAlign};
use layer_ui::{DocumentRequest, Localizer};

use crate::theme::CapyTheme;

const PULSE_SPAN: f32 = 0.3;
const PULSE_PERIOD_NS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProgressAmount {
    Fraction(f32),
    Pulse(f32),
}

impl ProgressAmount {
    pub fn pulse_at(now_ns: u64) -> Self { Self::Pulse((now_ns % PULSE_PERIOD_NS) as f32 / PULSE_PERIOD_NS as f32) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub title: Arc<str>,
    pub amount: ProgressAmount,
}

impl Progress {
    pub fn for_request(request: &DocumentRequest, localization: &Localizer, amount: ProgressAmount) -> Self {
        Self { title: request.progress_title(localization), amount }
    }

    pub fn height(theme: &CapyTheme, tone: SurfaceTone) -> f32 {
        let m = &theme.metrics;
        m.typography.body.line_height + m.spacing.sm + theme.progress_style(tone).track_height
    }

    fn filled_span(&self) -> (f32, f32) {
        match self.amount {
            ProgressAmount::Fraction(fraction) => (0.0, fraction.clamp(0.0, 1.0)),
            ProgressAmount::Pulse(phase) => {
                let start = phase.rem_euclid(1.0) * (1.0 + PULSE_SPAN) - PULSE_SPAN;
                (start.max(0.0), (start + PULSE_SPAN).min(1.0))
            }
        }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, [parent, node]: [NodeId; 2]) {
        let (m, c) = (&theme.metrics, &theme.palette);
        let style = theme.progress_style(ctx.tone);
        let line = m.typography.body.line_height;
        ctx.declare(Rect::new(rect.x, rect.y, rect.width, line))
            .text(self.title.clone(), m.typography.body, c.text, TextAlign::Start)
            .max_lines(Some(1))
            .finish();
        let track = Rect::new(rect.x, rect.y + line + m.spacing.sm, rect.width, style.track_height);
        let radii = Radii::uniform(track.height * 0.5);
        ctx.declare(track).radii(radii).fill(style.track_fill).finish();
        let (start, end) = self.filled_span();
        if end > start {
            ctx.declare(Rect::new(track.x + start * track.width, track.y, (end - start) * track.width, track.height))
                .radii(radii).fill(style.fill).finish();
        }
        if ctx.declares_a11y() { ctx.a11y(Some(parent), node, || self.accessibility(rect)); }
    }

    pub fn accessibility(&self, bounds: Rect) -> Node {
        let mut progress = labeled_node(Role::ProgressIndicator, "", self.title.as_ref(), Some(bounds));
        if let ProgressAmount::Fraction(fraction) = self.amount {
            progress.set_min_numeric_value(0.0);
            progress.set_max_numeric_value(100.0);
            progress.set_numeric_value(f64::from(fraction.clamp(0.0, 1.0)) * 100.0);
        }
        progress
    }
}

#[cfg(test)]
mod tests {
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};
    use layer_ui::UiLanguage;

    use super::*;

    struct Probe(Option<Progress>, Rect);
    impl Component for Probe {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            if let Some(progress) = self.0.take() { progress.paint(out, inputs.current_frame(), self.1, [NodeId(1), NodeId(9)]); }
        }
    }

    #[test]
    fn mounted_progress_shows_the_request_title_and_determinate_or_pulsing_fill() {
        let theme = CapyTheme::dark_default();
        let localization = Localizer::shared(UiLanguage::English);
        let rect = Rect::new(10.0, 20.0, 200.0, Progress::height(&theme, SurfaceTone::Opaque));
        let mounted = |amount| {
            let progress = Progress::for_request(&DocumentRequest::Open, &localization, amount);
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(Some(progress.clone()), rect));
            let mut assembly = SceneAssembly::new(TransformTree::new(), [240.0, 80.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&theme, [240.0, 80.0], 1.0, &mut assembly.splice_target());
            let title = assembly.list.commands.iter().find_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run.text.to_string()), _ => None });
            assert_eq!(title.as_deref(), Some(localization.text(layer_ui::MessageId::COMMON_OPENING_FILES).as_ref()));
            let widths: Vec<f32> = assembly.list.commands.iter().filter_map(|cmd| match cmd { DrawCmd::QuadSdf { rect, .. } => Some(rect.width), _ => None }).collect();
            (progress, widths)
        };
        let (half, widths) = mounted(ProgressAmount::Fraction(0.5));
        assert_eq!(widths, [200.0, 100.0]);
        let node = half.accessibility(rect);
        assert_eq!((node.role(), node.numeric_value()), (Role::ProgressIndicator, Some(50.0)));
        assert_eq!(mounted(ProgressAmount::Fraction(2.0)).1, [200.0, 200.0]);
        let (pulse, widths) = mounted(ProgressAmount::Pulse(0.5));
        assert!(widths[1] > 0.0 && widths[1] <= 200.0 * PULSE_SPAN + 0.01);
        assert_eq!(pulse.accessibility(rect).numeric_value(), None);
    }
}
