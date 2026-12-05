use ctk_scene::{Radii, Rect, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{TextInputCatalog, TextInputStyle};
use crate::text_edit::InlineEditorGeometry;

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
        let style = theme.text_input_style(self.class, ctx.tone, self.state);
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
        let text_r = Rect::new(
            self.rect.x + style.pad_x,
            self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
            (self.rect.width - style.pad_x * 2.0).max(8.0),
            style.text.line_height,
        );
        ctx.declare(text_r)
            .text(display, style.text, color, TextAlign::Start)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TextInputView<'a, C> {
    pub class: C,
    pub geometry: &'a InlineEditorGeometry,
    pub rect: Rect,
    pub state: Interaction,
}

pub fn editor_line_rect(rect: Rect, style: TextInputStyle) -> Rect {
    Rect::new(rect.x + style.pad_x, rect.y + (rect.height - 15.0) * 0.5,
        (rect.width - style.pad_x * 2.0).max(8.0), style.text.line_height)
}

impl<C: Copy> TextInputView<'_, C> {
    pub fn paint<T, O, Th: TextInputCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        self.paint_with_placeholder(ctx, theme, None);
    }

    pub fn paint_with_placeholder<T, O, Th: TextInputCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, placeholder: Option<&str>,
    ) {
        let style = theme.text_input_style(self.class, ctx.tone, self.state);
        let (geom, r) = (self.geometry, self.rect);
        ctx.declare(r)
            .radii(Radii::uniform(style.radius))
            .fill(style.fill)
            .border(style.border)
            .focus_ring(style.focus_ring)
            .finish();
        let text_rect = editor_line_rect(r, style);
        for sel in &geom.selection_rects {
            let sel_rect = Rect::new(text_rect.x + sel.x, text_rect.y + sel.y, sel.width, sel.height.min(r.height - 4.0));
            ctx.declare(sel_rect).radii(Radii::uniform(2.0)).fill(style.selection_fill).finish();
        }
        let (text, ink) = placeholder.filter(|_| geom.display_text.is_empty()).map_or(
            (geom.display_text.as_str(), style.text_color), |hint| (hint, style.placeholder_color));
        ctx.declare(text_rect).text(text, style.text, ink, TextAlign::Start).max_lines(Some(1)).finish();
        if let Some(ul) = geom.preedit_underline {
            ctx.declare(Rect::new(text_rect.x + ul.x, r.y + ul.y, ul.width, ul.height)).radii(Radii::uniform(0.5)).fill(style.preedit_color).finish();
        }
        if let Some(caret) = geom.caret_rect {
            let caret_rect = Rect::new(text_rect.x + caret.x, text_rect.y + caret.y.min(2.0), caret.width, caret.height.min(r.height - 6.0));
            ctx.declare(caret_rect).radii(Radii::uniform(0.5)).fill(style.caret_color).finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn text_input_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.text_input_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.fill, rest.fill);
        assert_ne!(pressed.border, rest.border);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.border, rest.border);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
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
