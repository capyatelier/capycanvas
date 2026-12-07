use ctk_scene::{Radii, Rect, ScrollId, TransformId};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{ScrollbarCatalog, ScrollbarStyle};

pub fn reveal_delta(start: f32, size: f32, viewport_start: f32, viewport_size: f32) -> f32 {
    if start < viewport_start || size > viewport_size { start - viewport_start }
    else { (start + size - viewport_start - viewport_size).max(0.) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollAreaKey(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBinding {
    pub built_offset_y: f32,
    pub scroll_id: ScrollId,
    pub transform_id: TransformId,
    pub viewport_rect: Rect,
    pub max_scroll_y: f32,
    pub axis: contact_gestures::Axis,
}

impl ScrollBinding {
    pub fn length(&self) -> f32 { self.axis.along([self.viewport_rect.width, self.viewport_rect.height]) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarPresentation { Overlay, Always }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar<C> {
    pub class: C,
    pub viewport: Rect,
    pub content_height: f32,
    pub offset_y: f32,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarTrack {
    pub viewport: Rect,
    pub trough: Rect,
    pub thumb_height: f32,
    pub max_offset: f32,
    pub band_floor: f32,
}

impl ScrollbarTrack {
    pub fn thumb(&self, offset: f32) -> Rect {
        let travel = self.trough.height - self.thumb_height;
        let y = self.trough.y + (travel * (offset / self.max_offset).clamp(0., 1.)).round();
        Rect::new(self.trough.x, y, self.trough.width, self.thumb_height)
    }

    pub fn band(&self) -> Rect {
        let inset = self.viewport.max_x() - self.trough.max_x();
        let x = (self.trough.x - inset).max(self.band_floor);
        Rect::new(x, self.viewport.y, self.viewport.max_x() - x, self.viewport.height)
    }

    pub fn drag_offset(&self, start: f32, delta: f32) -> f32 {
        let travel = self.trough.height - self.thumb_height;
        if travel <= 0. { return start; }
        (start + delta * self.max_offset / travel).clamp(0., self.max_offset)
    }
}

impl<C: Copy> Scrollbar<C> {
    pub fn paint<T, O, Th: ScrollbarCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, presentation: ScrollbarPresentation,
    ) -> Option<ScrollbarTrack> {
        self.paint_styled(ctx, theme.scrollbar_style(self.class, ctx.tone, self.state), presentation, 0.)
    }

    pub(crate) fn paint_styled<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, style: ScrollbarStyle,
        presentation: ScrollbarPresentation, gutter: f32) -> Option<ScrollbarTrack> {
        let max_offset = self.content_height - self.viewport.height;
        if max_offset <= 1. || self.viewport.height <= 0. { return None; }
        let inset = style.end_inset.min((self.viewport.height - 1.).max(0.) * 0.5);
        let edge_inset = if gutter > 0. { style.edge_inset.min((gutter - style.thickness).max(0.)) } else { style.edge_inset };
        let trough = Rect::new(self.viewport.max_x() - edge_inset - style.thickness, self.viewport.y + inset,
            style.thickness, self.viewport.height - 2. * inset);
        let thumb_height = (trough.height * self.viewport.height / self.content_height).round()
            .clamp(style.min_length.min(trough.height), trough.height);
        let band_floor = if gutter > 0. { self.viewport.max_x() - gutter } else { self.viewport.x };
        let track = ScrollbarTrack { viewport: self.viewport, trough, thumb_height, max_offset, band_floor };
        if presentation == ScrollbarPresentation::Always || self.state.intersects(Interaction::HOVER | Interaction::PRESSED | Interaction::FOCUS_VISIBLE) {
            let radius = Radii::uniform(style.thickness * 0.5);
            if style.track_fill.0[3] > 0. {
                ctx.declare(trough).radii(radius).fill(style.track_fill).finish();
            }
            ctx.declare(track.thumb(self.offset_y)).radii(radius).fill(style.thumb_fill).finish();
        }
        Some(track)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn scrollbar_resolves_all_five_interaction_states_and_places_thumb() {
        let theme = DefaultTheme::dark();
        let rest = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.thumb_fill, rest.thumb_fill);
        assert_ne!(pressed.thumb_fill, hover.thumb_fill);
        assert_eq!(focused.thickness, rest.thickness);
        assert_ne!(selected.thumb_fill, rest.thumb_fill);
        assert_ne!(disabled.thumb_fill, rest.thumb_fill);

        let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let thumb = Scrollbar {
            class: DefaultClass,
            viewport: Rect::new(0.0, 0.0, 200.0, 100.0),
            content_height: 400.0,
            offset_y: 150.0,
            state: Interaction::HOVER,
        }
        .paint(&mut ctx, &theme, ScrollbarPresentation::Overlay);
        assert!(thumb.is_some());
        assert_eq!(builder.list.commands.len(), 1);
    }
}
