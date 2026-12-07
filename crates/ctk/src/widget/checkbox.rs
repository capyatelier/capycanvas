use ctk_scene::{Radii, Rect, ShapeKind, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::CheckboxCatalog;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Checkbox<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub checked: bool,
    pub label: Option<&'a str>,
    pub state: Interaction,
}

impl<C: Copy> Checkbox<'_, C> {
    pub fn paint<T, O, Th: CheckboxCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> Rect {
        let state = self.state.with(Interaction::SELECTED, self.checked);
        let style = theme.checkbox_style(self.class, ctx.tone, state);
        let box_fill = ctx.transition_fill(style.box_fill, style.transition);
        let box_sz = style.box_size.min(self.rect.height).min(self.rect.width);
        let box_r = Rect::new(self.rect.x, self.rect.y + (self.rect.height - box_sz) * 0.5, box_sz, box_sz);
        ctx.declare(box_r)
            .radii(Radii::uniform(style.box_radius))
            .fill(box_fill)
            .border(style.box_border)
            .focus_ring(style.focus_ring)
            .finish();
        match (self.checked, style.radio_dot) {
            (true, Some(d)) => {
                let dot = Rect::new(box_r.x + (box_sz - d) * 0.5, box_r.y + (box_sz - d) * 0.5, d, d);
                ctx.declare(dot).shape(ShapeKind::Circle).radius(d * 0.5).fill(style.check_color).finish();
            }
            (true, None) => {
                let sz = style.check_size.min(box_sz);
                ctx.declare(box_r).icon(style.check_icon, style.check_color, Some(sz)).finish();
            }
            (false, _) => {}
        }
        if let Some(label) = self.label {
            let tx = box_r.max_x() + style.gap;
            let text_r = Rect::new(
                tx,
                self.rect.y + (self.rect.height - style.label_text.line_height) * 0.5,
                (self.rect.max_x() - tx).max(0.0),
                style.label_text.line_height,
            );
            ctx.declare(text_r)
                .text(label, style.label_text, style.label_color, TextAlign::Start)
                .max_lines(Some(1))
                .finish();
        }
        box_r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn checkbox_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.checkbox_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.box_fill, rest.box_fill);
        assert_ne!(pressed.box_fill, rest.box_fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.box_fill, rest.box_fill);
        assert_ne!(disabled.label_color, rest.label_color);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([140.0, 32.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        Checkbox {
            class: DefaultClass,
            rect: Rect::new(4.0, 4.0, 120.0, 24.0),
            checked: true,
            label: Some("Snap"),
            state: Interaction::NONE,
        }
        .paint(&mut ctx, &theme);
        assert_eq!(builder.list.commands.len(), 3);
    }
}
