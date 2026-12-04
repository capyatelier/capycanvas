use ctk_scene::{Radii, Rect, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::SegmentedCatalog;

#[derive(Clone, Copy, Debug)]
pub struct SegmentedItem<'a> {
    pub label: Option<&'a str>,
    pub icon: Option<&'static str>,
    pub selected: bool,
    pub state: Interaction,
}

pub struct SegmentedControl<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub items: &'a [SegmentedItem<'a>],
}

impl<C: Copy> SegmentedControl<'_, C> {
    pub fn paint<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        if self.items.is_empty() {
            return;
        }
        let container = theme.segmented_style(self.class, ctx.tone, Interaction::NONE);
        if container.container_fill.0[3] > 0.0 || container.container_border.width > 0.0 {
            ctx.declare(self.rect)
                .radii(Radii::uniform(container.container_radius))
                .fill(container.container_fill)
                .border(container.container_border)
                .finish();
        }
        let count = self.items.len();
        let inner_w = (self.rect.width - container.pad * 2.0 - container.gap * count.saturating_sub(1) as f32).max(0.0);
        let item_w = inner_w / count as f32;
        let item_h = (self.rect.height - container.pad * 2.0).max(0.0);
        for (idx, item) in self.items.iter().enumerate() {
            let r = Rect::new(
                self.rect.x + container.pad + idx as f32 * (item_w + container.gap),
                self.rect.y + container.pad,
                item_w,
                item_h,
            );
            let state = item.state.with(Interaction::SELECTED, item.selected);
            let style = theme.segmented_style(self.class, ctx.tone, state);
            ctx.declare(r)
                .radii(Radii::uniform(style.item_radius))
                .fill(style.item_fill)
                .border(style.item_border)
                .focus_ring(style.focus_ring)
                .finish();
            if let Some(icon) = item.icon {
                ctx.declare(r).icon(icon, style.icon_color, Some(style.icon_size)).finish();
            } else if let Some(label) = item.label {
                let text_r = Rect::new(
                    r.x,
                    r.y + (r.height - style.text.line_height) * 0.5,
                    r.width,
                    style.text.line_height,
                );
                ctx.declare(text_r)
                    .text(label, style.text, style.text_color, TextAlign::Center)
                    .max_lines(Some(1))
                    .finish();
            }
            on_item(idx, r, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn segmented_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.segmented_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.item_fill, rest.item_fill);
        assert_ne!(pressed.item_fill, rest.item_fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.item_fill, rest.item_fill);
        assert_ne!(disabled.text_color, rest.text_color);

        let items = [
            SegmentedItem { label: Some("RGB"), icon: None, selected: true, state: Interaction::NONE },
            SegmentedItem { label: Some("HSL"), icon: None, selected: false, state: Interaction::NONE },
        ];
        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let mut seen = 0;
        SegmentedControl { class: DefaultClass, rect: Rect::new(0.0, 0.0, 160.0, 28.0), items: &items }
            .paint(&mut ctx, &theme, |_, _, _| { seen += 1; });
        assert_eq!(seen, 2);
        assert_eq!(builder.list.commands.len(), 4);
    }
}
