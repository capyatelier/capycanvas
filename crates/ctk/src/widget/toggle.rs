use ctk_scene::{Radii, Rect};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{Lerp, ToggleCatalog};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleSwitch<C> {
    pub class: C,
    pub rect: Rect,
    pub on: bool,
    pub state: Interaction,
}

impl<C: Copy> ToggleSwitch<C> {
    pub fn paint<T, O, Th: ToggleCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        let state = self.state.with(Interaction::SELECTED, self.on);
        let style = theme.toggle_style(self.class, ctx.tone, state);
        let settled = f32::from(u8::from(self.on));
        let progress = ctx.transition_control_value("knob", settled, style.slide);
        let settled_fill = ctx.transition_fill(style.track_fill, style.transition);
        let track_fill = if progress == settled {
            settled_fill
        } else {
            let fill = |on| theme.toggle_style(self.class, ctx.tone, state.with(Interaction::SELECTED, on)).track_fill;
            fill(false).lerp(fill(true), progress)
        };
        let rect = self.rect;
        ctx.declare(rect)
            .shape(style.shape)
            .radii(Radii::capsule(rect))
            .fill(track_fill)
            .border(style.track_border)
            .focus_ring(style.focus_ring)
            .finish();
        let knob = style.knob_diameter.min(rect.height - 4.0).max(6.0);
        let inset = (rect.height - knob) * 0.5;
        let knob_x = rect.x + inset + (rect.width - knob - inset * 2.0) * progress;
        let knob_rect = Rect::new(knob_x, rect.y + inset, knob, knob);
        let knob_radii = Radii::capsule(knob_rect);
        ctx.box_shadows_shaped(knob_rect, knob_radii, style.shape, &[style.knob_shadow]);
        ctx.declare(knob_rect)
            .shape(style.shape)
            .radii(knob_radii)
            .fill(style.knob_fill)
            .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::DrawCmd;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn toggle_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.toggle_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.track_fill, rest.track_fill);
        assert_ne!(pressed.track_fill, rest.track_fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.track_fill, rest.track_fill);
        assert_ne!(disabled.knob_fill, rest.knob_fill);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([100.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        ToggleSwitch { class: DefaultClass, rect: Rect::new(4.0, 4.0, 40.0, 20.0), on: true, state: Interaction::NONE }
            .paint(&mut ctx, &theme);
        assert_eq!(builder.list.commands.len(), 2);
    }

    #[test]
    fn toggle_knob_and_track_slide_on_the_fast_token_and_snap_under_reduced_motion() {
        let theme = DefaultTheme::dark();
        let fast = theme.tokens.motion.fast.as_nanos() as u64;
        let paint = |transitions: &std::cell::RefCell<crate::ControlTransitions<u32>>, on: bool, now_ns: u64| {
            let mut builder: SubtreeBuilder<(), u32> = SubtreeBuilder::new([100.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(transitions, now_ns);
            ctx.set_transition_key(7, Interaction::NONE);
            ToggleSwitch { class: DefaultClass, rect: Rect::new(4.0, 4.0, 40.0, 20.0), on, state: Interaction::NONE }.paint(&mut ctx, &theme);
            match &builder.list.commands[..] {
                [DrawCmd::QuadSdf { fill, .. }, DrawCmd::QuadSdf { rect, .. }] => (*fill, rect.x),
                other => panic!("{other:?}"),
            }
        };
        for reduced in [false, true] {
            let transitions = std::cell::RefCell::new(crate::ControlTransitions::new());
            transitions.borrow_mut().set_current_owner(Some(1));
            transitions.borrow_mut().set_reduced_motion(reduced);
            let off = paint(&transitions, false, 0);
            let [start, mid, end] = [10, 10 + fast / 2, 10 + fast].map(|now| paint(&transitions, true, now));
            assert!(end.1 > off.1 && end.0 != off.0);
            assert!(!transitions.borrow_mut().step(10 + fast, |_| {}), "the slide settles within the fast token");
            if reduced {
                assert_eq!(start, end, "reduced motion snaps the knob and track");
            } else {
                assert_eq!(start, off, "the knob slides from where it was");
                assert!(mid.1 > off.1 && mid.1 < end.1 && mid.0 != off.0 && mid.0 != end.0, "{mid:?}");
            }
        }
    }
}
