use ctk_scene::{Radii, Rect, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::SegmentedCatalog;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SegmentedOptions {
    pub linked: bool,
    pub vertical: bool,
}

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

pub fn segment_radii(idx: usize, count: usize, radius: f32, options: SegmentedOptions) -> Radii {
    if !options.linked || count <= 1 {
        return Radii::uniform(radius);
    }
    if options.vertical {
        if idx == 0 {
            Radii::new(radius, radius, 0.0, 0.0)
        } else if idx + 1 == count {
            Radii::new(0.0, 0.0, radius, radius)
        } else {
            Radii::ZERO
        }
    } else if idx == 0 {
        Radii::new(radius, 0.0, 0.0, radius)
    } else if idx + 1 == count {
        Radii::new(0.0, radius, radius, 0.0)
    } else {
        Radii::ZERO
    }
}

impl<C: Copy> SegmentedControl<'_, C> {
    pub fn paint<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        self.paint_with_options(ctx, theme, SegmentedOptions::default(), on_item);
    }

    pub fn paint_linked<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        vertical: bool,
        on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        self.paint_with_options(ctx, theme, SegmentedOptions { linked: true, vertical }, on_item);
    }

    pub fn paint_linked_widths<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        widths: &[f32],
        on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        self.paint_inner(ctx, theme, SegmentedOptions { linked: true, vertical: false }, Some(widths), on_item);
    }

    pub fn paint_with_options<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        options: SegmentedOptions,
        on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        self.paint_inner(ctx, theme, options, None, on_item);
    }

    fn paint_inner<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        options: SegmentedOptions,
        widths: Option<&[f32]>,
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
        let gap = if options.linked { 0.0 } else { container.gap };
        let inner_w = (self.rect.width - container.pad * 2.0).max(0.0);
        let inner_h = (self.rect.height - container.pad * 2.0).max(0.0);
        let (extent, cross) = if options.vertical { (inner_h, inner_w) } else { (inner_w, inner_h) };
        let grid = crate::Grid::new(count, cross).gap(gap, 0.);
        let mut cursor = 0.0_f32;
        for (idx, item) in self.items.iter().enumerate() {
            let cell = match widths.and_then(|w| w.get(idx).copied()) {
                Some(w) => {
                    let c = Rect::new(cursor, 0.0, w, cross);
                    cursor += w;
                    c
                }
                None => grid.homogeneous_cell(extent, idx),
            };
            let local = if options.vertical { Rect::new(0., cell.x, cross, cell.width) } else { cell };
            let r = local.translate(self.rect.x + container.pad, self.rect.y + container.pad);
            let state = item.state.with(Interaction::SELECTED, item.selected);
            let style = theme.segmented_style(self.class, ctx.tone, state);
            let radii = segment_radii(idx, count, style.item_radius, options);
            ctx.declare(r)
                .radii(radii)
                .fill(style.item_fill)
                .border(style.item_border)
                .focus_ring(style.focus_ring)
                .finish();
            match (item.icon, item.label) {
                (Some(icon), Some(label)) => {
                    let isz = style.icon_size.min(r.height - 4.0).max(8.0);
                    let icon_r = Rect::new(r.x + 6.0, r.y + (r.height - isz) * 0.5, isz, isz);
                    ctx.declare(icon_r).icon(icon, style.icon_color, Some(isz)).finish();
                    let tx = icon_r.max_x() + 4.0;
                    let text_r = Rect::new(
                        tx,
                        r.y + (r.height - style.text.line_height) * 0.5,
                        (r.max_x() - tx - 4.0).max(4.0),
                        style.text.line_height,
                    );
                    ctx.declare(text_r)
                        .text(label, style.text, style.text_color, TextAlign::Start)
                        .max_lines(Some(1))
                        .finish();
                }
                (Some(icon), None) => {
                    ctx.declare(r).icon(icon, style.icon_color, Some(style.icon_size)).finish();
                }
                (None, Some(label)) => {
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
                (None, None) => {}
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
        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let mut seen = 0;
        SegmentedControl { class: DefaultClass, rect: Rect::new(0.0, 0.0, 160.0, 28.0), items: &items }
            .paint(&mut ctx, &theme, |_, _, _| { seen += 1; });
        assert_eq!(seen, 2);
        assert_eq!(builder.list.commands.len(), 4);
    }

    #[test]
    fn linked_segmented_zeros_shared_corners_and_supports_vertical_stack() {
        let theme = DefaultTheme::dark();
        let items = [
            SegmentedItem { label: Some("A"), icon: None, selected: true, state: Interaction::NONE },
            SegmentedItem { label: Some("B"), icon: None, selected: false, state: Interaction::NONE },
            SegmentedItem { label: Some("C"), icon: None, selected: false, state: Interaction::NONE },
        ];
        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([200.0, 120.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let mut rects = Vec::new();
        SegmentedControl { class: DefaultClass, rect: Rect::new(0.0, 0.0, 150.0, 26.0), items: &items }
            .paint_linked(&mut ctx, &theme, false, |_, r, _| rects.push(r));
        assert_eq!(rects.len(), 3);
        assert!((rects[0].max_x() - rects[1].x).abs() < 1e-4);
        assert!((rects[1].max_x() - rects[2].x).abs() < 1e-4);
        assert_eq!(segment_radii(0, 3, 8.0, SegmentedOptions { linked: true, vertical: false }), Radii::new(8.0, 0.0, 0.0, 8.0));
        assert_eq!(segment_radii(1, 3, 8.0, SegmentedOptions { linked: true, vertical: false }), Radii::ZERO);
        assert_eq!(segment_radii(2, 3, 8.0, SegmentedOptions { linked: true, vertical: false }), Radii::new(0.0, 8.0, 8.0, 0.0));
        assert_eq!(segment_radii(0, 3, 8.0, SegmentedOptions { linked: true, vertical: true }), Radii::new(8.0, 8.0, 0.0, 0.0));
        assert_eq!(segment_radii(2, 3, 8.0, SegmentedOptions { linked: true, vertical: true }), Radii::new(0.0, 0.0, 8.0, 8.0));
    }
}
