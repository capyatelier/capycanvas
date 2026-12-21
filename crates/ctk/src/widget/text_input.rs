use ctk_scene::{Radii, Rect, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{TextInputCatalog, TextInputStyle};
use crate::widget::TextFieldKind;

#[derive(Clone, Copy, Debug)]
pub struct TextInput<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub text: &'a str,
    pub placeholder: Option<&'a str>,
    pub state: Interaction,
}

impl<C: Copy> TextInput<'_, C> {
    pub fn paint<T, O, Th: TextInputCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        let style = theme.text_input_style(self.class, TextFieldKind::Text, ctx.tone, self.state);
        ctx.declare(self.rect)
            .radii(Radii::uniform(style.radius))
            .fill(style.fill)
            .border(style.border)
            .focus_ring(style.focus_ring)
            .finish();
        let (display, color) = if self.text.is_empty() && let Some(ph) = self.placeholder {
            (ph, style.placeholder_color)
        } else {
            (self.text, style.text_color)
        };
        let text_r = editor_line_rect(self.rect, style);
        ctx.declare(text_r)
            .text(display, style.text, color, TextAlign::Start)
            .max_lines(Some(1))
            .finish();
    }
}

pub fn editor_line_rect(rect: Rect, style: TextInputStyle) -> Rect {
    let lead = style.icon.map_or(0.0, |(_, size)| size + style.pad_x);
    Rect::new(rect.x + style.pad_x + lead, rect.y + (rect.height - style.text.line_height) * 0.5,
        (rect.width - style.pad_x * 2.0 - lead).max(8.0), style.text.line_height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn text_input_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.text_input_style(DefaultClass, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.fill, rest.fill);
        assert_ne!(pressed.border, rest.border);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.border, rest.border);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        TextInput {
            class: DefaultClass,
            rect: Rect::new(4.0, 4.0, 140.0, 26.0),
            text: "Layer 1",
            placeholder: None,
            state: Interaction::FOCUSED,
        }
        .paint(&mut ctx, &theme);
        assert_eq!(builder.list.commands.len(), 2);
    }
}
