use ctk_scene::{Radii, Rect, TextAlign, TextTruncate};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{MenuButtonCatalog, MenuButtonStyle};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButtonLayout {
    pub icon_rect: Option<Rect>,
    pub text_rect: Rect,
    pub chevron_rect: Rect,
    pub chevron_icon: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButton<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub state: Interaction,
}

impl<C: Copy> MenuButton<'_, C> {
    pub fn layout(rect: Rect, has_icon: bool, style: &MenuButtonStyle) -> MenuButtonLayout {
        let icon_rect = has_icon.then(|| {
            Rect::new(
                rect.x + style.icon_pad_x,
                rect.y + (rect.height - style.icon_size) * 0.5,
                style.icon_size,
                style.icon_size,
            )
        });
        let text_x = icon_rect.map_or(rect.x + style.pad_x, |ir| ir.max_x() + 5.0);
        let chevron_rect = Rect::new(
            rect.max_x() - style.pad_x - style.chevron_size,
            rect.y + (rect.height - style.chevron_size) * 0.5,
            style.chevron_size,
            style.chevron_size,
        );
        let text_rect = Rect::new(
            text_x,
            rect.y + (rect.height - style.text.line_height) * 0.5,
            (chevron_rect.x - text_x - style.text_gap).max(8.0),
            style.text.line_height,
        );
        MenuButtonLayout { icon_rect, text_rect, chevron_rect, chevron_icon: style.dropdown_icon }
    }

    pub fn paint<T, O, Th: MenuButtonCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> MenuButtonLayout {
        let style = theme.menu_button_style(self.class, ctx.tone, self.state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        let layout = Self::layout(self.rect, self.icon.is_some(), &style);
        ctx.declare(self.rect)
            .radii(Radii::uniform(style.radius))
            .fill(fill)
            .border(style.border)
            .focus_ring(style.focus_ring)
            .finish();
        if let (Some(name), Some(icon_rect)) = (self.icon, layout.icon_rect) {
            ctx.declare(icon_rect).icon(name, style.icon_color, None).finish();
        }
        ctx.declare(layout.text_rect)
            .text(self.label, style.text, style.text_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        ctx.declare(layout.chevron_rect)
            .icon(style.dropdown_icon, style.chevron_color, None)
            .finish();
        layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn menu_button_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.fill, rest.fill);
        assert_ne!(pressed.fill, rest.fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.fill, rest.fill);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let layout = MenuButton {
            class: DefaultClass,
            rect: Rect::new(4.0, 4.0, 140.0, 28.0),
            icon: Some("blend"),
            label: "Normal",
            state: Interaction::NONE,
        }
        .paint(&mut ctx, &theme);
        assert!(layout.icon_rect.is_some());
        assert_eq!(builder.list.commands.len(), 4);
    }
}
