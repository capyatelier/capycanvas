use ctk_scene::{Radii, Rect, TextAlign, TextMeasureRequest, TextStyle};

use crate::paint::PaintCtx;
use crate::style::{ToastCatalog, ToastStyle, with_shared_measurer};

const TOAST_PAD_X: f32 = 14.0;
const TOAST_PAD_Y: f32 = 8.0;

pub fn toast_banner_rect(viewport: [f32; 2], _style: &ToastStyle) -> Rect {
    let w = (viewport[0] - 48.0).clamp(220.0, 520.0);
    let h = 36.0;
    Rect::new(((viewport[0] - w) * 0.5).round(), (viewport[1] - h - 18.0).max(8.0).round(), w, h)
}

pub fn measure_toast_banner(message: &str, style: &ToastStyle, max_width: f32) -> [f32; 2] {
    let avail = (max_width - TOAST_PAD_X * 2.0).max(32.0);
    let measured = with_shared_measurer(|cached| {
        let ts = TextStyle::new(style.text.size)
            .with_weight(style.text.weight)
            .with_line_height(Some(style.text.line_height / style.text.size.max(1.0)));
        cached.measure(
            TextMeasureRequest::new(message, ts)
                .with_max_width(Some(avail))
                .with_max_lines(Some(4)),
        )
    });
    let w = (measured.width + TOAST_PAD_X * 2.0).clamp(64.0, max_width.max(64.0)).ceil();
    let h = (measured.height + TOAST_PAD_Y * 2.0).max(36.0).ceil();
    [w, h]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimedOutcome<K> {
    Wait(u64),
    Close(K),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimedSurface<K> {
    shown: Option<K>,
    frame: Rect,
    due_ns: Option<u64>,
    hold_ns: u64,
}

impl<K> Default for TimedSurface<K> {
    fn default() -> Self { Self { shown: None, frame: Rect::ZERO, due_ns: None, hold_ns: 0 } }
}

impl<K: Copy + PartialEq> TimedSurface<K> {
    pub fn show(&mut self, key: Option<K>, duration_ns: u64, hold_ns: u64, now_ns: u64) -> Option<u64> {
        if self.shown != key {
            self.shown = key;
            self.frame = Rect::ZERO;
            self.hold_ns = hold_ns;
            self.due_ns = key.map(|_| now_ns.saturating_add(duration_ns));
        }
        self.due_ns
    }

    pub fn clear(&mut self, key: K) -> Option<u64> {
        if self.shown == Some(key) { self.due_ns = None; }
        self.due_ns
    }

    pub fn shown(&self) -> Option<K> { self.shown }

    pub fn set_frame(&mut self, frame: Rect) { self.frame = frame; }

    pub fn due(&mut self, pointer: Option<[f32; 2]>, now_ns: u64) -> Option<TimedOutcome<K>> {
        let key = self.shown.filter(|_| self.due_ns.is_some())?;
        if pointer.is_some_and(|at| self.frame.contains(at)) {
            let until = now_ns.saturating_add(self.hold_ns);
            self.due_ns = Some(until);
            Some(TimedOutcome::Wait(until))
        } else {
            self.due_ns = None;
            Some(TimedOutcome::Close(key))
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ToastBanner<'a, C> { pub class: C, pub rect: Rect, pub message: &'a str }

impl<C: Copy> ToastBanner<'_, C> {
    pub fn paint<T, O, Th: ToastCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.toast_style(self.class, ctx.tone);
        ctx.record_damage(self.rect);
        ctx.declare(self.rect).radii(Radii::uniform(style.radius)).fill(style.fill).border(style.border).finish();
        let text_w = (self.rect.width - TOAST_PAD_X * 2.0).max(8.0);
        let measured = ctx.measure_text(self.message, style.text, Some(text_w));
        let lines = ((self.rect.height - TOAST_PAD_Y * 2.0).max(style.text.line_height)
            / style.text.line_height.max(1.0))
            .floor()
            .clamp(1.0, 6.0) as u32;
        let text_h = measured.height.clamp(style.text.line_height, (self.rect.height - TOAST_PAD_Y).max(style.text.line_height));
        let align = if lines > 1 && measured.height > style.text.line_height * 1.3 {
            TextAlign::Start
        } else {
            TextAlign::Center
        };
        ctx.declare(Rect::new(
            self.rect.x + TOAST_PAD_X,
            self.rect.y + (self.rect.height - text_h) * 0.5,
            text_w,
            text_h,
        ))
        .text(self.message, style.text, style.text_color, align)
        .max_lines(Some(lines))
        .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionSnapshot;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultTheme, DefaultToastClass, SurfaceTone};
    use ctk_scene::DrawCmd;

    #[test]
    fn toast_measures_and_wraps_multiline_messages() {
        let theme = DefaultTheme::dark();
        let style = theme.toast_style(DefaultToastClass::Info, SurfaceTone::Opaque);
        let short = measure_toast_banner("Saved copy", &style, 260.0);
        let long = measure_toast_banner(
            "Unable to paint on this locked layer. Unlock the layer or create a new paint layer above it.",
            &style,
            240.0,
        );
        assert!(long[0] <= 240.0);
        assert!(long[1] > short[1]);
        let rect = Rect::new(40.0, 200.0, long[0], long[1]);
        let mut out: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([800.0, 600.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        ToastBanner {
            class: DefaultToastClass::Info,
            rect,
            message: "Unable to paint on this locked layer. Unlock the layer or create a new paint layer above it.",
        }
        .paint(&mut PaintCtx::from_builder(&mut out), &theme);
        assert!(out.list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.max_lines.is_some_and(|n| n > 1))));
    }

    #[test]
    fn timed_surface_holds_while_pointer_is_inside_and_closes_outside() {
        let mut timed = TimedSurface::default();
        assert_eq!(timed.show(Some(1u64), 10_000, 4_000, 100), Some(10_100));
        let frame = Rect::new(10.0, 20.0, 120.0, 36.0);
        timed.set_frame(frame);
        assert_eq!(timed.show(Some(1), 10_000, 4_000, 500), Some(10_100));
        assert_eq!(timed.due(Some([50.0, 30.0]), 10_100), Some(TimedOutcome::Wait(14_100)));
        assert_eq!(timed.show(Some(1), 10_000, 4_000, 12_000), Some(14_100));
        assert_eq!(timed.due(Some([200.0, 30.0]), 14_100), Some(TimedOutcome::Close(1)));
        assert_eq!(timed.due(None, 15_000), None);

        assert_eq!(timed.show(Some(2), 4_000, 4_000, 20_000), Some(24_000));
        assert_eq!(timed.due(Some([50.0, 30.0]), 24_000), Some(TimedOutcome::Close(2)));

        assert_eq!(timed.show(Some(3), 10_000, 4_000, 30_000), Some(40_000));
        assert_eq!(timed.clear(3), None);
        assert_eq!(timed.show(Some(3), 10_000, 4_000, 31_000), None);
        assert_eq!(timed.due(None, 40_000), None);
        assert_eq!(timed.show(None, 0, 0, 41_000), None);
        assert_eq!(timed.shown(), None);
    }
}
