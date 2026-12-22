use ctk_scene::{Radii, Rect, TextAlign};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{SegmentedCatalog, SegmentedStyle};

const ITEM_PAD: f32 = 6.0;
const ICON_GAP: f32 = 4.0;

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

    pub fn paint_widths<T, O, Th: SegmentedCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        options: SegmentedOptions,
        widths: &[f32],
        on_item: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        self.paint_inner(ctx, theme, options, Some(widths), on_item);
    }

    pub fn fitted_widths<T, O, Th: SegmentedCatalog<Class = C>>(&self, ctx: &PaintCtx<'_, T, O>, theme: &Th, linked: bool) -> Vec<f32> {
        let container = theme.segmented_style(self.class, ctx.tone, Interaction::NONE);
        let count = self.items.len().max(1) as f32;
        let gap = if linked { 0.0 } else { container.gap };
        let extent = (self.rect.width - container.pad * 2.0 - gap * (count - 1.0)).max(0.0);
        let cross = (self.rect.height - container.pad * 2.0).max(0.0);
        let natural: Vec<f32> = self.items.iter().map(|item| {
            [Interaction::NONE, Interaction::SELECTED].map(|state| content_width(ctx, &theme.segmented_style(self.class, ctx.tone, state), item, cross))
                .into_iter().fold(0.0, f32::max) + ITEM_PAD * 2.0
        }).collect();
        let even = extent / count;
        let total: f32 = natural.iter().sum();
        if natural.iter().all(|&width| width <= even) {
            vec![even; natural.len()]
        } else if total <= extent {
            natural.iter().map(|width| width + (extent - total) / count).collect()
        } else {
            natural.iter().map(|width| width * extent / total).collect()
        }
    }

    pub fn item_rects<T, O, Th: SegmentedCatalog<Class = C>>(&self, ctx: &PaintCtx<'_, T, O>, theme: &Th, options: SegmentedOptions, widths: Option<&[f32]>) -> Vec<Rect> {
        let container = theme.segmented_style(self.class, ctx.tone, Interaction::NONE);
        let count = self.items.len();
        let gap = if options.linked { 0.0 } else { container.gap };
        let inner_w = (self.rect.width - container.pad * 2.0).max(0.0);
        let inner_h = (self.rect.height - container.pad * 2.0).max(0.0);
        let (extent, cross) = if options.vertical { (inner_h, inner_w) } else { (inner_w, inner_h) };
        let grid = crate::Grid::new(count, cross).gap(gap, 0.);
        let fitted = (widths.is_none() && !options.vertical).then(|| self.fitted_widths(ctx, theme, options.linked));
        let widths = widths.or(fitted.as_deref());
        let mut cursor = 0.0_f32;
        (0..count).map(|idx| {
            let cell = match widths.and_then(|w| w.get(idx).copied()) {
                Some(w) => {
                    let c = Rect::new(cursor, 0.0, w, cross);
                    cursor += w + gap;
                    c
                }
                None => grid.homogeneous_cell(extent, idx),
            };
            let local = if options.vertical { Rect::new(0., cell.x, cross, cell.width) } else { cell };
            local.translate(self.rect.x + container.pad, self.rect.y + container.pad)
        }).collect()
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
        let rects = self.item_rects(ctx, theme, options, widths);
        for ((idx, item), r) in self.items.iter().enumerate().zip(rects) {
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
                    let isz = labeled_icon_size(&style, r.height);
                    let pad = ITEM_PAD.min(r.width * 0.5);
                    let room = r.width - pad * 2.0;
                    let with_icon = isz + ICON_GAP < room;
                    let text_w = ctx.measure_text(label, style.text, None).width.ceil();
                    let natural = if with_icon { isz + ICON_GAP + text_w } else { text_w };
                    let x = (r.x + (r.width - natural.min(room)) * 0.5).round();
                    let content = |ctx: &mut PaintCtx<'_, T, O>| {
                        let tx = if with_icon {
                            let icon_r = Rect::new(x, r.y + (r.height - isz) * 0.5, isz, isz);
                            ctx.declare(icon_r).icon(icon, style.icon_color, Some(isz)).finish();
                            icon_r.max_x() + ICON_GAP
                        } else {
                            x
                        };
                        let width = r.max_x() - pad - tx;
                        if width >= 1.0 {
                            ctx.declare(Rect::new(tx, r.y + (r.height - style.text.line_height) * 0.5, width, style.text.line_height))
                                .text(label, style.text, style.text_color, TextAlign::Start)
                                .text_truncate(ctk_scene::TextTruncate::Ellipsis)
                                .max_lines(Some(1))
                                .finish();
                        }
                    };
                    if natural > room { ctx.with_clip(r, radii, content) } else { content(ctx) }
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

fn labeled_icon_size(style: &SegmentedStyle, height: f32) -> f32 { style.icon_size.min(height - 4.0).max(8.0) }

fn content_width<T, O>(ctx: &PaintCtx<'_, T, O>, style: &SegmentedStyle, item: &SegmentedItem<'_>, height: f32) -> f32 {
    let text = |label| ctx.measure_text(label, style.text, None).width.ceil();
    match (item.icon, item.label) {
        (Some(_), Some(label)) => labeled_icon_size(style, height) + ICON_GAP + text(label),
        (Some(_), None) => style.icon_size,
        (None, Some(label)) => text(label),
        (None, None) => 0.0,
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

    #[test]
    fn segmented_widens_labels_that_do_not_fit_an_even_share_and_centers_icon_labels() {
        let theme = DefaultTheme::dark();
        let items = ["OKLCH", "HSB", "HLS"].map(|label| SegmentedItem { label: Some(label), icon: Some("circle-symbolic"), selected: label == "OKLCH", state: Interaction::NONE });
        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([400.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let style = theme.segmented_style(DefaultClass, ctx.tone, Interaction::NONE);
        let height = 30.0;
        let cross = height - 2.0 * style.pad;
        let needs = items.map(|item| content_width(&ctx, &style, &item, cross));
        let text = items.map(|item| ctx.measure_text(item.label.unwrap(), style.text, None).width.ceil());
        let inner = needs.iter().map(|need| need + 2.0 * ITEM_PAD).sum::<f32>() + 6.0;
        let width = inner + 2.0 * style.pad + 2.0 * style.gap;
        assert!(needs[0] + 2.0 * ITEM_PAD > inner / 3.0, "OKLCH must not fit an even share of {inner}");
        let mut rects = Vec::new();
        SegmentedControl { class: DefaultClass, rect: Rect::new(0.0, 0.0, width, height), items: &items }.paint(&mut ctx, &theme, |_, r, _| rects.push(r));
        let icons: Vec<Rect> = builder.list.commands.iter().filter_map(|cmd| match cmd { ctk_scene::DrawCmd::Icon { rect, .. } => Some(*rect), _ => None }).collect();
        assert_eq!(icons.len(), 3);
        for (((segment, icon), need), text) in rects.iter().zip(&icons).zip(needs).zip(text) {
            assert!(segment.width + 1e-3 >= need + 2.0 * ITEM_PAD, "{segment:?} holds its {need} px icon and label");
            let end = icon.max_x() + ICON_GAP + text;
            assert!(end <= segment.max_x() - ITEM_PAD + 1e-3, "the label ends inside its segment: {end} in {segment:?}");
            assert!(((icon.x - segment.x) - (segment.max_x() - end)).abs() <= 1.0, "icon and label are centred in {segment:?}: {icon:?} to {end}");
        }
    }

    #[test]
    fn segmented_keeps_icon_labels_inside_segments_too_narrow_for_them() {
        let theme = DefaultTheme::dark();
        let items = ["OKLCH", "HSB", "HLS"].map(|label| SegmentedItem { label: Some(label), icon: Some("circle-symbolic"), selected: false, state: Interaction::NONE });
        for width in [24.0, 60.0, 110.0] {
            let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([400.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder);
            let mut rects = Vec::new();
            SegmentedControl { class: DefaultClass, rect: Rect::new(0.0, 0.0, width, 30.0), items: &items }.paint(&mut ctx, &theme, |_, r, _| rects.push(r));
            let painted: Vec<(Rect, bool)> = builder.list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Icon { rect, clip, .. } => Some((*rect, clip.is_some())),
                ctk_scene::DrawCmd::TextRun(run) => Some((run.rect, run.clip.is_some())),
                _ => None,
            }).collect();
            assert!(width < 30.0 || !painted.is_empty(), "segments with room show their content at {width}");
            for (content, clipped) in painted {
                assert!(content.width >= 1.0 && clipped, "{content:?} is a clipped, bounded run at {width}");
                assert!(rects.iter().any(|r| content.x >= r.x - 1e-3 && content.max_x() <= r.max_x() + 1e-3), "{content:?} stays in one of {rects:?} at {width}");
            }
        }
    }
}
