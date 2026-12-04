use ctk_scene::{Radii, Rect, ShapeKind};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::ToggleCatalog;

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
        let track_fill = ctx.transition_fill(style.track_fill, style.transition);
        let rect = self.rect;
        ctx.declare(rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(rect.height * 0.5))
            .fill(track_fill)
            .border(style.track_border)
            .focus_ring(style.focus_ring)
            .finish();
        let knob = style.knob_diameter.min(rect.height - 4.0).max(6.0);
        let inset = (rect.height - knob) * 0.5;
        let knob_x = if self.on { rect.max_x() - knob - inset } else { rect.x + inset };
        ctx.declare(Rect::new(knob_x, rect.y + inset, knob, knob))
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(knob * 0.5))
            .fill(style.knob_fill)
            .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([100.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        ToggleSwitch { class: DefaultClass, rect: Rect::new(4.0, 4.0, 40.0, 20.0), on: true, state: Interaction::NONE }
            .paint(&mut ctx, &theme);
        assert_eq!(builder.list.commands.len(), 2);
    }
}
