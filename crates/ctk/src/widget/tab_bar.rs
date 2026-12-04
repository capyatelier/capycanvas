use std::hash::Hash;

use ctk_scene::{CursorIcon, Radii, Rect, TextAlign, TextTruncate};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{BuildMeasureCtx, TabBarCatalog, TypeStyle};
use crate::widget::button::GripDots;

pub fn connected_radii(radius: f32, square_corners: [bool; 4]) -> Radii {
    Radii([0, 1, 2, 3].map(|i| if square_corners[i] { 0.0 } else { radius }))
}

pub struct TabBar<'a, C, S> {
    pub class: C,
    pub rect: Rect,
    pub top_radii: Radii,
    pub labels: &'a [S],
    pub active_idx: Option<usize>,
}

impl<C: Copy, S: AsRef<str>> TabBar<'_, C, S> {
    pub fn measured_widths(
        labels: &[S],
        text: TypeStyle,
        pad_x: f32,
        min_w: f32,
        measure: &mut BuildMeasureCtx<'_>,
    ) -> Vec<f32> {
        labels
            .iter()
            .map(|l| (measure.measure(l.as_ref(), text.size, text.weight, None).width + pad_x * 2.0).max(min_w))
            .collect()
    }

    pub fn paint<T, O, Th: TabBarCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        EqualTabStrip {
            class: self.class,
            rect: self.rect,
            top_radii: self.top_radii,
            min_tab_w: None,
            pad_x: None,
            count: self.labels.len(),
            active_idx: self.active_idx,
        }
        .paint(ctx, theme, |idx| self.labels[idx].as_ref());
    }
}

pub struct EqualTabStrip<C> {
    pub class: C,
    pub rect: Rect,
    pub top_radii: Radii,
    pub min_tab_w: Option<f32>,
    pub pad_x: Option<f32>,
    pub count: usize,
    pub active_idx: Option<usize>,
}

impl<C: Copy> EqualTabStrip<C> {
    pub fn paint<T, O, S: AsRef<str>, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut label: impl FnMut(usize) -> S,
    ) {
        let base = theme.tab_bar_style(self.class, ctx.tone, Interaction::NONE);
        ctx.declare(self.rect).radii(self.top_radii).fill(base.strip_fill).finish();
        let min_tab_w = self.min_tab_w.unwrap_or(base.min_tab_width);
        let pad_x = self.pad_x.unwrap_or(base.pad_x);
        let tab_w = (self.rect.width / self.count.max(1) as f32).max(min_tab_w);
        for idx in 0..self.count {
            let tr = Rect::new(self.rect.x + idx as f32 * tab_w, self.rect.y, tab_w, self.rect.height);
            let state = Interaction::NONE.with(Interaction::SELECTED, self.active_idx == Some(idx));
            let style = theme.tab_bar_style(self.class, ctx.tone, state);
            if style.tab_fill.0[3] > 0.0 || style.tab_border.width > 0.0 || style.focus_ring.is_some() {
                ctx.declare(tr)
                    .radii(self.top_radii)
                    .fill(style.tab_fill)
                    .border(style.tab_border)
                    .focus_ring(style.focus_ring)
                    .finish();
            }
            let lh = style.text.line_height;
            let text_r = Rect::new(
                tr.x + pad_x,
                tr.y + (self.rect.height - lh) * 0.5,
                (tr.width - pad_x * 2.0).max(8.0),
                lh,
            );
            ctx.declare(text_r)
                .text(label(idx).as_ref(), style.text, style.text_color, TextAlign::Start)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        }
    }
}

pub struct DocumentTabBar<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub title: &'a str,
    pub tab_count: usize,
    pub pad_x: f32,
    pub emit_hits: bool,
}

impl<C: Copy> DocumentTabBar<'_, C> {
    pub fn paint<T, O, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut make_hit: impl FnMut(usize) -> T,
    ) {
        let style = theme.tab_bar_style(self.class, ctx.tone, Interaction::SELECTED);
        let tr = Rect::new(
            self.rect.x + self.pad_x,
            self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
            (self.rect.width - self.pad_x * 2.0).max(8.0),
            style.text.line_height,
        );
        ctx.declare(tr)
            .text(self.title, style.text, style.text_color, TextAlign::Center)
            .max_lines(Some(1))
            .finish();
        if self.emit_hits && self.tab_count > 0 {
            let tab_w = (self.rect.width / self.tab_count as f32).max(1.0);
            for idx in 0..self.tab_count {
                let tx = self.rect.x + idx as f32 * tab_w;
                let w = if idx + 1 == self.tab_count {
                    (self.rect.max_x() - tx).max(1.0)
                } else {
                    tab_w
                };
                ctx.hit_unconditional(Rect::new(tx, self.rect.y, w, self.rect.height), make_hit(idx));
            }
        }
    }
}

pub struct DockTabItem<S> {
    pub natural_w: f32,
    pub label: S,
    pub icon: &'static str,
    pub active: bool,
    pub show_icon: bool,
    pub show_name: bool,
    pub preview_dx: f32,
    pub dragged_x_w: Option<(f32, f32)>,
}

pub struct DockTabBar<'a, C, S> {
    pub class: C,
    pub rect: Rect,
    pub radii: Radii,
    pub items: &'a [DockTabItem<S>],
}

impl<C: Copy, S: AsRef<str>> DockTabBar<'_, C, S> {
    pub fn paint<T: PartialEq + Hash, O, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut make_tab_hit: impl FnMut(usize) -> T,
        mut make_grip_hit: impl FnMut() -> T,
    ) -> (Rect, Vec<Rect>) {
        let base = theme.tab_bar_style(self.class, ctx.tone, Interaction::NONE);
        ctx.declare(self.rect)
            .radii(Radii::new(self.radii.0[0], self.radii.0[1], 0.0, 0.0))
            .fill(base.strip_fill)
            .finish();
        let avail_tabs_w = (self.rect.width - base.grip_min_width).max(32.0);
        let total_w: f32 = self.items.iter().map(|i| i.natural_w).sum();
        let scale_w = if total_w > avail_tabs_w && total_w > 0.0 { avail_tabs_w / total_w } else { 1.0 };
        let mut tab_rects = Vec::with_capacity(self.items.len());
        let mut x = self.rect.x;
        for (idx, item) in self.items.iter().enumerate() {
            let w = (item.natural_w * scale_w).max(base.min_tab_width);
            let base_r = Rect::new(x, self.rect.y, w, self.rect.height);
            tab_rects.push(base_r);
            let draw_r = item.dragged_x_w.map_or_else(
                || base_r.translate(item.preview_dx, 0.0),
                |(dx, dw)| Rect::new(dx, self.rect.y, dw, self.rect.height),
            );
            let hit = make_tab_hit(idx);
            let state = ctx
                .interaction_for(&hit, None)
                .with(Interaction::SELECTED, item.active);
            let style = theme.tab_bar_style(self.class, ctx.tone, state);
            let tab_fill = ctx.transition_fill(style.tab_fill, style.transition);
            let show_name = item.show_name && draw_r.width >= style.min_text_width;
            if tab_fill.0[3] > 0.0 || style.tab_border.width > 0.0 || style.focus_ring.is_some() {
                let tl = if idx == 0 { self.radii.0[0] } else { style.tab_radius };
                ctx.declare(draw_r)
                    .radii(Radii::new(tl, style.tab_radius, 0.0, 0.0))
                    .fill(tab_fill)
                    .border(style.tab_border)
                    .focus_ring(style.focus_ring)
                    .finish();
            }
            let mut cx = draw_r.x + style.pad_x;
            if item.show_icon {
                let sz = style.icon_size;
                let ix = if show_name { cx } else { draw_r.x + (draw_r.width - sz) * 0.5 };
                let ir = Rect::new(ix, draw_r.y + (draw_r.height - sz) * 0.5, sz, sz);
                ctx.declare(ir).icon(item.icon, style.icon_color, None).finish();
                cx += sz + style.icon_gap;
            }
            if show_name {
                let lh = style.text.line_height;
                let tr = Rect::new(
                    cx,
                    draw_r.y + (draw_r.height - lh) * 0.5,
                    (draw_r.max_x() - cx - 6.0).max(8.0),
                    lh,
                );
                ctx.declare(tr)
                    .text(item.label.as_ref(), style.text, style.text_color, TextAlign::Start)
                    .text_truncate(TextTruncate::Ellipsis)
                    .max_lines(Some(1))
                    .finish();
            }
            ctx.hit_cursor(base_r, CursorIcon::Pointer, hit);
            x += w;
        }
        let grip_x = x.min(self.rect.max_x() - base.grip_min_width);
        let grip_r = Rect::new(
            grip_x,
            self.rect.y,
            (self.rect.max_x() - grip_x).max(base.grip_min_width),
            self.rect.height,
        );
        let dots_r = Rect::new(grip_r.max_x() - 22.0, grip_r.y, 18.0, grip_r.height);
        GripDots::new(dots_r, false, base.grip_dot_color, base.grip_dot_radius, base.grip_dot_spacing)
            .paint(ctx);
        ctx.hit_cursor(grip_r, CursorIcon::Grab, make_grip_hit());
        (grip_r, tab_rects)
    }
}

pub struct SheetColumn<C> {
    pub class: C,
    pub bounds: Rect,
    pub pad: f32,
    pub title_gap: f32,
    pub bottom_gap: f32,
    pub count: usize,
}

impl<C: Copy> SheetColumn<C> {
    pub fn paint<T, O, S: AsRef<str>, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut title: impl FnMut(usize) -> S,
        mut on_body: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        let style = theme.tab_bar_style(self.class, ctx.tone, Interaction::SELECTED);
        let per_h = (self.bounds.height / self.count.max(1) as f32).max(24.0);
        for idx in 0..self.count {
            let py = self.bounds.y + idx as f32 * per_h;
            let title_r = Rect::new(
                self.bounds.x + self.pad,
                py,
                (self.bounds.width - self.pad * 2.0).max(8.0),
                style.text.line_height,
            );
            ctx.declare(title_r)
                .text(title(idx).as_ref(), style.text, style.text_color, TextAlign::Start)
                .max_lines(Some(1))
                .finish();
            let body = Rect::new(
                self.bounds.x,
                py + self.title_gap,
                self.bounds.width,
                (per_h - self.title_gap - self.bottom_gap).max(0.0),
            );
            if body.width >= 4.0 && body.height >= 4.0 {
                on_body(idx, body, ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultTabBarClass, DefaultTheme, SurfaceTone, TextMeasureCache};
    use ctk_scene::{Size, TextMeasurer};

    #[test]
    fn tab_bar_resolves_all_five_interaction_states_and_measures_text() {
        let theme = DefaultTheme::dark();
        let rest = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.tab_fill, rest.tab_fill);
        assert_ne!(pressed.tab_fill, hover.tab_fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.tab_fill, rest.tab_fill);
        assert_ne!(disabled.text_color, rest.text_color);

        struct StubMeasurer;
        impl TextMeasurer for StubMeasurer {
            fn measure(&mut self, text: &str, font_size: f32, _: f32, _: Option<f32>) -> Size {
                Size::new(text.len() as f32 * 8.0, font_size)
            }
        }
        let mut measurer = StubMeasurer;
        let mut cache = TextMeasureCache::new();
        let mut bctx = BuildMeasureCtx::new(&mut measurer, &mut cache);
        let widths = TabBar::<DefaultTabBarClass, _>::measured_widths(
            &["Layers", "Brushes"],
            rest.text,
            8.0,
            40.0,
            &mut bctx,
        );
        assert_eq!(widths, vec![64.0, 72.0]);

        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([240.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
        TabBar {
            class: DefaultTabBarClass::Equal,
            rect: Rect::new(0.0, 0.0, 240.0, 28.0),
            top_radii: Radii::new(8.0, 8.0, 0.0, 0.0),
            labels: &["Layers", "Brushes"],
            active_idx: Some(0),
        }
        .paint(&mut PaintCtx::from_builder(&mut builder), &theme);
        assert!(!builder.list.commands.is_empty());
    }
}
