use ctk_scene::{Radii, Rect, ScrollId, TransformId};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{ScrollbarCatalog, ScrollbarStyle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealAlign { Nearest, Center }

pub fn reveal_delta(start: f32, size: f32, viewport_start: f32, viewport_size: f32, align: RevealAlign) -> f32 {
    match align {
        _ if size > viewport_size => start - viewport_start,
        RevealAlign::Center => start + 0.5 * size - viewport_start - 0.5 * viewport_size,
        RevealAlign::Nearest if start < viewport_start => start - viewport_start,
        RevealAlign::Nearest => (start + size - viewport_start - viewport_size).max(0.),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollAreaKey(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBinding {
    pub built_offset_y: f32,
    pub scroll_id: ScrollId,
    pub transform_id: TransformId,
    pub viewport_rect: Rect,
    pub max_scroll_y: f32,
    pub axis: contact_gestures::Axis,
}

impl ScrollBinding {
    pub fn length(&self) -> f32 { self.axis.along([self.viewport_rect.width, self.viewport_rect.height]) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarPresentation { Overlay, Always }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar<C> {
    pub class: C,
    pub viewport: Rect,
    pub content_height: f32,
    pub offset_y: f32,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarTrack {
    pub viewport: Rect,
    pub trough: Rect,
    pub thumb_height: f32,
    pub max_offset: f32,
    pub band_floor: f32,
}

impl ScrollbarTrack {
    pub fn thumb(&self, offset: f32) -> Rect {
        let travel = self.trough.height - self.thumb_height;
        let y = self.trough.y + (travel * (offset / self.max_offset).clamp(0., 1.)).round();
        Rect::new(self.trough.x, y, self.trough.width, self.thumb_height)
    }

    pub fn band(&self) -> Rect {
        let inset = self.viewport.max_x() - self.trough.max_x();
        let x = (self.trough.x - inset).max(self.band_floor);
        Rect::new(x, self.viewport.y, self.viewport.max_x() - x, self.viewport.height)
    }

    pub fn drag_offset(&self, start: f32, delta: f32) -> f32 {
        let travel = self.trough.height - self.thumb_height;
        if travel <= 0. { return start; }
        (start + delta * self.max_offset / travel).clamp(0., self.max_offset)
    }
}

impl<C: Copy> Scrollbar<C> {
    pub fn paint<T, O, Th: ScrollbarCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, presentation: ScrollbarPresentation,
    ) -> Option<ScrollbarTrack> {
        self.paint_styled(ctx, theme.scrollbar_style(self.class, ctx.tone, self.state), presentation, 0.)
    }

    pub(crate) fn paint_styled<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, style: ScrollbarStyle,
        presentation: ScrollbarPresentation, gutter: f32) -> Option<ScrollbarTrack> {
        let max_offset = self.content_height - self.viewport.height;
        if max_offset <= 1. || self.viewport.height <= 0. { return None; }
        let inset = style.end_inset.min((self.viewport.height - 1.).max(0.) * 0.5);
        let shown = presentation == ScrollbarPresentation::Always || self.state.intersects(Interaction::HOVER | Interaction::PRESSED | Interaction::FOCUS_VISIBLE);
        let thickness = ctx.transition_control_value("thickness", style.thickness, style.transition);
        let reveal = ctx.transition_control_value("reveal", if shown { 1. } else { 0. }, style.fade.filter(|_| !shown));
        let centred = style.edge_inset + (style.thickness - thickness) * 0.5;
        let edge_inset = if gutter > 0. { centred.min((gutter - thickness).max(0.)) } else { centred };
        let trough = Rect::new(self.viewport.max_x() - edge_inset - thickness, self.viewport.y + inset,
            thickness, self.viewport.height - 2. * inset);
        let thumb_height = (trough.height * self.viewport.height / self.content_height).round()
            .clamp(style.min_length.min(trough.height), trough.height);
        let band_floor = if gutter > 0. { self.viewport.max_x() - gutter } else { self.viewport.x };
        let track = ScrollbarTrack { viewport: self.viewport, trough, thumb_height, max_offset, band_floor };
        if reveal > 0. {
            let radius = Radii::uniform(thickness * 0.5);
            ctx.with_opacity(reveal, |ctx| {
                if style.track_fill.0[3] > 0. {
                    ctx.declare(trough).radii(radius).fill(style.track_fill).finish();
                }
                ctx.declare(track.thumb(self.offset_y)).radii(radius).fill(style.thumb_fill).finish();
            });
        }
        Some(track)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn scrollbar_resolves_all_five_interaction_states_and_places_thumb() {
        let theme = DefaultTheme::dark();
        let rest = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.thumb_fill, rest.thumb_fill);
        assert_ne!(pressed.thumb_fill, hover.thumb_fill);
        assert_eq!(focused.thickness, rest.thickness);
        assert_ne!(selected.thumb_fill, rest.thumb_fill);
        assert_ne!(disabled.thumb_fill, rest.thumb_fill);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let thumb = Scrollbar {
            class: DefaultClass,
            viewport: Rect::new(0.0, 0.0, 200.0, 100.0),
            content_height: 400.0,
            offset_y: 150.0,
            state: Interaction::HOVER,
        }
        .paint(&mut ctx, &theme, ScrollbarPresentation::Overlay);
        assert!(thumb.is_some());
        assert_eq!(builder.list.commands.len(), 1);
    }

    struct Panel(DefaultTheme);
    const MARGIN: f32 = 8.;
    const SLIDE_NS: u64 = 200_000_000;
    const FADE_NS: u64 = 1_000_000_000;
    impl ScrollbarCatalog for Panel {
        type Class = DefaultClass;
        fn scrollbar_style(&self, class: DefaultClass, tone: SurfaceTone, state: Interaction) -> crate::style::ScrollbarStyle {
            let thickness = if state.is_hovered() { MARGIN - 2. } else { 3. };
            let linear = crate::Curve::CubicBezier { x1: 0., y1: 0., x2: 1., y2: 1. };
            crate::style::ScrollbarStyle { thickness, edge_inset: (MARGIN - thickness) * 0.5, thumb_fill: self.0.tokens.color.text,
                transition: Some(crate::Transition::new(crate::AnimProp::Scale, linear, std::time::Duration::from_nanos(SLIDE_NS))),
                fade: Some(crate::Transition::new(crate::AnimProp::Opacity, crate::Curve::EASE_OUT_CUBIC, std::time::Duration::from_nanos(FADE_NS))),
                ..self.0.scrollbar_style(class, tone, state) }
        }
    }

    fn painted(theme: &Panel, transitions: &std::cell::RefCell<crate::ControlTransitions<u32>>, state: Interaction, shown: bool, now_ns: u64) -> Option<(Rect, f32)> {
        let mut builder: SubtreeBuilder<(), u32> = SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(transitions, now_ns);
        ctx.set_transition_key(9, state);
        let style = theme.scrollbar_style(DefaultClass, ctx.tone, state);
        let presentation = if shown { ScrollbarPresentation::Always } else { ScrollbarPresentation::Overlay };
        Scrollbar { class: DefaultClass, viewport: Rect::new(0., 0., 200. + MARGIN, 100.), content_height: 400., offset_y: 0., state }
            .paint_styled(&mut ctx, style, presentation, MARGIN);
        let opacity = builder.effects.last().map_or(1., |(_, opacity)| *opacity);
        builder.list.commands.iter().rev().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } => Some((*rect, fill[3] * opacity)),
            _ => None,
        })
    }

    #[test]
    fn hovering_grows_the_panel_scrollbar_over_200_ms_linear_centred_in_its_margin_and_leaving_shrinks_it_back() {
        for theme in [Panel(DefaultTheme::light()), Panel(DefaultTheme::dark())] {
            for reduced in [false, true] {
                let transitions = std::cell::RefCell::new(crate::ControlTransitions::new());
                transitions.borrow_mut().set_current_owner(Some(1));
                transitions.borrow_mut().set_reduced_motion(reduced);
                let at = |state, now| painted(&theme, &transitions, state, true, now).expect("a shown scrollbar paints").0;
                let rest = at(Interaction::NONE, 0);
                let steps = |state: Interaction, start: u64| (0..=10).map(|i| at(state, start + i * SLIDE_NS / 10)).collect::<Vec<_>>();
                let grow = steps(Interaction::HOVER, 1_000);
                let shrink = steps(Interaction::NONE, 1_000 + 2 * SLIDE_NS);
                for rect in grow.iter().chain(&shrink).chain([&rest]) {
                    let (outer, inner) = (200. + MARGIN - rect.max_x(), rect.x - 200.);
                    assert!((outer - inner).abs() < 1e-3 && outer > 0., "the thumb stays centred in the margin: {rect:?}");
                    assert!((outer - (MARGIN - rect.width) * 0.5).abs() < 1e-3);
                }
                let widths = |rects: &[Rect]| rects.iter().map(|r| r.width).collect::<Vec<_>>();
                let (grown, shrunk) = (widths(&grow), widths(&shrink));
                assert_eq!((rest.width, *grown.last().unwrap(), *shrunk.last().unwrap()), (3., MARGIN - 2., 3.), "it settles at the thin and expanded widths");
                if reduced {
                    assert!(grown.iter().all(|w| *w == MARGIN - 2.) && shrunk.iter().all(|w| *w == 3.), "reduced motion snaps: {grown:?} {shrunk:?}");
                } else {
                    assert!(grown.windows(2).all(|w| w[1] >= w[0]) && shrunk.windows(2).all(|w| w[1] <= w[0]), "monotonic: {grown:?} {shrunk:?}");
                    let half = (3. + MARGIN - 2.) * 0.5;
                    assert!(grown[0] - 3. < 1e-2 && (grown[5] - half).abs() < 0.05 && (shrunk[5] - half).abs() < 0.05, "linear from the current width: {grown:?} {shrunk:?}");
                    let jumps = grown.windows(2).chain(shrunk.windows(2)).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
                    assert!(jumps <= (MARGIN - 5.) / 10. + 1e-3, "continuous and linear over 200 ms: {grown:?} {shrunk:?}");
                }
            }
        }
    }

    #[test]
    fn a_hidden_panel_scrollbar_fades_out_over_a_second_ease_out_instead_of_vanishing() {
        let theme = Panel(DefaultTheme::dark());
        let transitions = std::cell::RefCell::new(crate::ControlTransitions::new());
        transitions.borrow_mut().set_current_owner(Some(1));
        let alpha = |shown, now| painted(&theme, &transitions, Interaction::NONE, shown, now).map_or(0., |(_, alpha)| alpha);
        let full = alpha(true, 0);
        let fading: Vec<f32> = (0..=10).map(|i| alpha(false, 1_000 + i * FADE_NS / 10)).collect();
        assert!(fading.windows(2).all(|w| w[1] <= w[0]) && fading[0] == full && fading[10] == 0., "{fading:?}");
        let eased = 1. - (1. - 0.5f32).powi(3);
        assert!((fading[5] - full * (1. - eased)).abs() < 0.03, "ease-out cubic halfway: {fading:?}");
    }
}
