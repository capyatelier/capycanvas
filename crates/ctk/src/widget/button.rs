use std::hash::Hash;

use accesskit::{Node, NodeId};
use ctk_scene::{Color, CursorIcon, Radii, Rect, ShapeKind, TextAlign, TextTruncate};

use crate::interaction::Interaction;
use crate::layout::fit_strip;
use crate::paint::PaintCtx;
use crate::style::{BuildMeasureCtx, ButtonCatalog, TypeStyle};

pub struct ButtonA11y {
    pub parent: Option<NodeId>,
    pub id: NodeId,
    pub build: Box<dyn FnOnce() -> Node>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintedButton {
    pub rect: Rect,
    pub shape: ShapeKind,
    pub radii: Radii,
    pub label_rect: Option<Rect>,
}

impl PaintedButton {
    pub fn hit_shape(self) -> crate::paint::MountedHitShape {
        crate::paint::MountedHitShape::Shaped(self.shape, self.radii)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Button<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub label: Option<&'a str>,
    pub icon: Option<&'static str>,
    pub icon_size_override: Option<f32>,
    pub icon_turn: f32,
    pub state: Interaction,
    pub radius_override: Option<f32>,
    pub shape_override: Option<ShapeKind>,
    pub text_align: TextAlign,
}

impl<'a, C: Copy> Button<'a, C> {
    pub fn new(class: C, rect: Rect) -> Self {
        Self {
            class,
            rect,
            label: None,
            icon: None,
            icon_size_override: None,
            icon_turn: 0.0,
            state: Interaction::NONE,
            radius_override: None,
            shape_override: None,
            text_align: TextAlign::Center,
        }
    }

    pub fn label(mut self, label: &'a str) -> Self { self.label = Some(label); self }
    pub fn icon(mut self, icon: &'static str) -> Self { self.icon = Some(icon); self }
    pub fn icon_size(mut self, size: f32) -> Self { self.icon_size_override = Some(size); self }
    pub fn icon_turn(mut self, degrees: f32) -> Self { self.icon_turn = degrees; self }
    pub fn state(mut self, state: Interaction) -> Self { self.state = state; self }
    pub fn radius(mut self, radius: f32) -> Self { self.radius_override = Some(radius); self }
    pub fn shape(mut self, shape: ShapeKind) -> Self { self.shape_override = Some(shape); self }
    pub fn circle(mut self) -> Self {
        self.shape_override = Some(ShapeKind::Circle);
        self.radius_override = Some(self.rect.width.min(self.rect.height) * 0.5);
        self
    }
    pub fn align(mut self, align: TextAlign) -> Self { self.text_align = align; self }

    pub fn paint_declared<T, O, Th: ButtonCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> PaintedButton {
        let style = theme.button_style(self.class, ctx.tone, self.state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        let shape = self.shape_override.unwrap_or(style.shape);
        let half = self.rect.width.min(self.rect.height) * 0.5;
        let radius = match self.radius_override {
            Some(radius) => radius,
            None if style.pill && self.label.is_some() => half,
            None => style.radius,
        }
        .min(half);
        let radii = Radii::uniform(radius);
        ctx.declare(self.rect)
            .shape(shape)
            .radii(radii)
            .fill(fill)
            .border(style.border)
            .focus_ring(style.focus_ring)
            .finish();
        let icon_size = self.icon_size_override.unwrap_or(style.icon_size);
        let label_rect = match (self.icon, self.label) {
            (Some(icon), None) => {
                let sz = icon_size.min(self.rect.width).min(self.rect.height);
                ctx.declare(self.rect).icon(icon, style.icon_color, Some(sz)).atlas_rotation(self.icon_turn).finish();
                None
            }
            (None, Some(label)) => {
                let tr = Rect::new(
                    self.rect.x + style.pad_x,
                    self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
                    (self.rect.width - style.pad_x * 2.0).max(0.0),
                    style.text.line_height,
                );
                ctx.declare(tr)
                    .text(label, style.text, style.text_color, self.text_align)
                    .text_truncate(TextTruncate::Ellipsis)
                    .max_lines(Some(1))
                    .finish();
                Some(tr)
            }
            (Some(icon), Some(label)) => {
                let sz = icon_size;
                let ir = Rect::new(
                    self.rect.x + style.pad_x,
                    self.rect.y + (self.rect.height - sz) * 0.5,
                    sz,
                    sz,
                );
                ctx.declare(ir).icon(icon, style.icon_color, None).atlas_rotation(self.icon_turn).finish();
                let tx = ir.max_x() + style.gap;
                let tr = Rect::new(
                    tx,
                    self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
                    (self.rect.max_x() - style.pad_x - tx).max(0.0),
                    style.text.line_height,
                );
                ctx.declare(tr)
                    .text(label, style.text, style.text_color, TextAlign::Start)
                    .text_truncate(TextTruncate::Ellipsis)
                    .max_lines(Some(1))
                    .finish();
                Some(tr)
            }
            (None, None) => None,
        };
        PaintedButton { rect: self.rect, shape, radii, label_rect }
    }

    pub fn paint<T, O, Th: ButtonCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> Option<Rect> {
        self.paint_declared(ctx, theme).label_rect
    }

    pub fn paint_interactive<T: PartialEq + Hash, O, Th: ButtonCatalog<Class = C>>(
        mut self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        target: T,
        a11y: Option<ButtonA11y>,
    ) -> Option<Rect> {
        self.state |= ctx.interaction_for(&target, a11y.as_ref().map(|a| a.id));
        let painted = self.paint_declared(ctx, theme);
        if let Some(a) = a11y {
            ctx.a11y(a.parent, a.id, a.build);
        }
        ctx.shaped_hit(painted.rect, painted.shape, painted.radii, CursorIcon::Default, target)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IconButton<C> {
    pub class: C,
    pub rect: Rect,
    pub icon: &'static str,
    pub preferred_size: f32,
    pub inset: f32,
    pub min_size: f32,
    pub state: Interaction,
}

impl<C: Copy> IconButton<C> {
    pub fn paint<T, O, Th: ButtonCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> Rect {
        let style = theme.button_style(self.class, ctx.tone, self.state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        if fill.0[3] > 0.0 || style.border.width > 0.0 || style.focus_ring.is_some() {
            let max_r = self.rect.width.min(self.rect.height) * 0.5;
            let radius = if style.shape == ShapeKind::Circle {
                max_r
            } else {
                style.radius.min(max_r)
            };
            ctx.declare(self.rect)
                .shape(style.shape)
                .radius(radius)
                .fill(fill)
                .border(style.border)
                .focus_ring(style.focus_ring)
                .finish();
        }
        let sz = self
            .preferred_size
            .min(self.rect.width - self.inset)
            .min(self.rect.height - self.inset)
            .max(self.min_size);
        let ir = Rect::new(
            self.rect.x + (self.rect.width - sz) * 0.5,
            self.rect.y + (self.rect.height - sz) * 0.5,
            sz,
            sz,
        );
        ctx.declare(ir).icon(self.icon, style.icon_color, None).finish();
        ir
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GripDots {
    pub rect: Rect,
    pub horizontal: bool,
    pub color: Color,
    pub radius: f32,
    pub spacing: f32,
}

impl GripDots {
    pub const fn new(
        rect: Rect,
        horizontal: bool,
        color: Color,
        radius: f32,
        spacing: f32,
    ) -> Self {
        Self { rect, horizontal, color, radius, spacing }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        let cx = self.rect.x + self.rect.width * 0.5;
        let cy = self.rect.y + self.rect.height * 0.5;
        let r = self.radius;
        for idx in -1..=1 {
            let off = idx as f32 * self.spacing;
            let (dx, dy) = if self.horizontal { (off, 0.0) } else { (0.0, off) };
            let dot = Rect::new(cx + dx - r, cy + dy - r, r * 2.0, r * 2.0);
            ctx.declare(dot)
                .circle()
                .fill(self.color)
                .finish();
        }
    }
}

pub struct MenuBar<'a, C, S> {
    pub class: C,
    pub rect: Rect,
    pub compact: bool,
    pub compact_icon: &'static str,
    pub compact_icon_size: f32,
    pub compact_inset: f32,
    pub compact_min_size: f32,
    pub pad: f32,
    pub gap: f32,
    pub min_item_width: f32,
    pub labels: &'a [S],
    pub raw_widths: &'a [f32],
    pub emit_hits: bool,
}

impl<'a, C: Copy, S: AsRef<str>> MenuBar<'a, C, S> {
    pub fn measured_widths(
        labels: &[S],
        text: TypeStyle,
        item_pad: f32,
        min_w: f32,
        measure: &mut BuildMeasureCtx<'_>,
    ) -> Vec<f32> {
        labels
            .iter()
            .map(|l| (measure.measure(l.as_ref(), text.size, text.weight, None).width + item_pad).max(min_w))
            .collect()
    }

    pub fn paint<T: PartialEq + Hash, O, Th: ButtonCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut make_compact_hit: impl FnMut() -> T,
        mut make_item_hit: impl FnMut(usize) -> T,
    ) {
        let _style = theme.button_style(self.class, ctx.tone, Interaction::NONE);
        if self.compact {
            let hit = make_compact_hit();
            let state = ctx.interaction_for(&hit, None);
            IconButton {
                class: self.class,
                rect: self.rect,
                icon: self.compact_icon,
                preferred_size: self.compact_icon_size,
                inset: self.compact_inset,
                min_size: self.compact_min_size,
                state,
            }
            .paint(ctx, theme);
            if self.emit_hits {
                ctx.hit_unconditional(self.rect, hit);
            }
            return;
        }
        fit_strip(
            self.rect,
            self.pad,
            self.gap,
            self.min_item_width,
            self.raw_widths.iter().copied(),
            |idx, item_r| {
                let hit = make_item_hit(idx);
                let item_state = ctx.interaction_for(&hit, None);
                let item_style = theme.button_style(self.class, ctx.tone, item_state);
                let fill = ctx.transition_fill(item_style.fill, item_style.transition);
                if fill.0[3] > 0.0
                    || item_style.border.width > 0.0
                    || item_style.focus_ring.is_some()
                {
                    ctx.declare(item_r)
                        .radius(item_style.radius.min(item_r.height * 0.5))
                        .fill(fill)
                        .border(item_style.border)
                        .focus_ring(item_style.focus_ring)
                        .finish();
                }
                let tr = Rect::new(
                    item_r.x,
                    item_r.y + (item_r.height - item_style.text.line_height) * 0.5,
                    item_r.width,
                    item_style.text.line_height,
                );
                ctx.declare(tr)
                    .text(
                        self.labels[idx].as_ref(),
                        item_style.text,
                        item_style.text_color,
                        TextAlign::Center,
                    )
                    .text_truncate(TextTruncate::Ellipsis)
                    .max_lines(Some(1))
                    .finish();
                if self.emit_hits {
                    ctx.hit_unconditional(item_r, hit);
                }
            },
        );
    }
}

pub struct PillStrip<C> {
    pub class: C,
    pub rect: Rect,
    pub pad: f32,
    pub gap: f32,
    pub vertical_inset: f32,
    pub min_pill_height: f32,
    pub min_item_width: f32,
    pub min_avail_width: f32,
    pub text_pad_x: f32,
    pub min_text_width: f32,
    pub count: usize,
    pub active_idx: Option<usize>,
    pub emit_hits: bool,
}

impl<C: Copy> PillStrip<C> {
    pub fn paint<T: PartialEq + Hash, O, S: AsRef<str>, Th: ButtonCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut item_width: impl FnMut(usize) -> f32,
        mut item_label: impl FnMut(usize) -> S,
        mut make_hit: impl FnMut(usize) -> T,
    ) {
        let pill_h = (self.rect.height - self.vertical_inset).max(self.min_pill_height);
        let pill_y = self.rect.y + (self.rect.height - pill_h) * 0.5;
        let sum: f32 = (0..self.count).map(&mut item_width).sum();
        let avail = (self.rect.width
            - self.pad * 2.0
            - self.gap * self.count.saturating_sub(1) as f32)
            .max(self.min_avail_width);
        let scale = (avail / sum.max(1.0)).min(1.0);
        let mut x = self.rect.x + self.pad;
        for idx in 0..self.count {
            let w = (item_width(idx) * scale).max(self.min_item_width);
            let item_r = Rect::new(x, pill_y, w, pill_h);
            let hit = make_hit(idx);
            let state = ctx
                .interaction_for(&hit, None)
                .with(Interaction::SELECTED, self.active_idx == Some(idx));
            let style = theme.button_style(self.class, ctx.tone, state);
            let fill = ctx.transition_fill(style.fill, style.transition);
            if fill.0[3] > 0.0 || style.border.width > 0.0 || style.focus_ring.is_some() {
                ctx.declare(item_r)
                    .radii(Radii::uniform(pill_h * 0.5))
                    .fill(fill)
                    .border(style.border)
                    .focus_ring(style.focus_ring)
                    .finish();
            }
            let text_r = Rect::new(
                x + self.text_pad_x,
                self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
                (w - self.text_pad_x * 2.0).max(self.min_text_width),
                style.text.line_height,
            );
            ctx.declare(text_r)
                .text(item_label(idx).as_ref(), style.text, style.text_color, TextAlign::Center)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
            if self.emit_hits {
                ctx.hit_unconditional(item_r, hit);
            }
            x += w + self.gap;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultButtonClass, DefaultTheme, SurfaceTone, TextMeasureCache};
    use ctk_scene::{Size, TextMeasurer};

    #[test]
    fn button_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.button_style(DefaultButtonClass::Standard, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.fill, rest.fill);
        assert_ne!(pressed.fill, hover.fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.fill, rest.fill);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([200.0, 100.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        Button::new(DefaultButtonClass::Standard, Rect::new(10.0, 10.0, 80.0, 28.0))
            .label("Apply")
            .state(Interaction::FOCUS_VISIBLE)
            .paint(&mut ctx, &theme);
        assert!(builder.list.commands.len() >= 3);
    }

    #[test]
    fn menu_bar_supports_measured_text_widths() {
        struct FixedMeasurer;
        impl TextMeasurer for FixedMeasurer {
            fn measure(&mut self, text: &str, font_size: f32, _: f32, _: Option<f32>) -> Size {
                Size::new(text.len() as f32 * 9.0, font_size)
            }
        }
        let theme = DefaultTheme::dark();
        let style = theme.button_style(DefaultButtonClass::Ghost, SurfaceTone::Opaque, Interaction::NONE);
        let mut m = FixedMeasurer;
        let mut cache = TextMeasureCache::new();
        let mut bctx = BuildMeasureCtx::new(&mut m, &mut cache);
        let widths = MenuBar::<DefaultButtonClass, _>::measured_widths(
            &["File", "Canvas"],
            style.text,
            12.0,
            32.0,
            &mut bctx,
        );
        assert_eq!(widths, vec![48.0, 66.0]);
    }
}
