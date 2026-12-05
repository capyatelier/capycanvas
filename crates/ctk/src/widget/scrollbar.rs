use ctk_scene::{Radii, Rect, ScrollId, TransformId};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::ScrollbarCatalog;

pub(crate) fn reveal_delta(start: f32, size: f32, viewport_start: f32, viewport_size: f32) -> f32 {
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

impl<C: Copy> Scrollbar<C> {
    pub fn thumb_rect(&self, thickness: f32, inset: f32, min_len: f32) -> Option<Rect> {
        if self.content_height <= self.viewport.height + 1.0 || self.viewport.height <= inset * 2.0 {
            return None;
        }
        let track_h = (self.viewport.height - inset * 2.0).max(1.0);
        let ratio = (self.viewport.height / self.content_height).clamp(0.0, 1.0);
        let thumb_h = (track_h * ratio).clamp(min_len.min(track_h), track_h);
        let max_scroll = (self.content_height - self.viewport.height).max(1.0);
        let frac = (self.offset_y / max_scroll).clamp(0.0, 1.0);
        let thumb_y = self.viewport.y + inset + (track_h - thumb_h) * frac;
        Some(Rect::new(self.viewport.max_x() - thickness - inset, thumb_y, thickness, thumb_h))
    }

    pub fn track_click_offset(&self, click_y: f32, inset: f32, min_len: f32) -> Option<f32> {
        let thumb = self.thumb_rect(6.0, inset, min_len)?;
        let max_scroll = (self.content_height - self.viewport.height).max(0.0);
        let page = (self.viewport.height * 0.85).max(16.0);
        let next = if click_y < thumb.y {
            self.offset_y - page
        } else if click_y > thumb.max_y() {
            self.offset_y + page
        } else {
            return None;
        };
        Some(next.clamp(0.0, max_scroll))
    }

    pub fn drag_offset(&self, start_offset: f32, delta_y: f32, inset: f32, min_len: f32) -> f32 {
        let max_scroll = (self.content_height - self.viewport.height).max(0.0);
        if max_scroll <= 0.0 {
            return 0.0;
        }
        let track_h = (self.viewport.height - inset * 2.0).max(1.0);
        let ratio = (self.viewport.height / self.content_height).clamp(0.0, 1.0);
        let thumb_h = (track_h * ratio).clamp(min_len.min(track_h), track_h);
        let travel = (track_h - thumb_h).max(1.0);
        (start_offset + delta_y * (max_scroll / travel)).clamp(0.0, max_scroll)
    }

    pub fn paint<T, O, Th: ScrollbarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        presentation: ScrollbarPresentation,
    ) -> Option<Rect> {
        let style = theme.scrollbar_style(self.class, ctx.tone, self.state);
        let thumb = self.thumb_rect(style.thickness, 2.0, 20.0)?;
        if presentation == ScrollbarPresentation::Overlay && !self.state.intersects(Interaction::HOVER | Interaction::PRESSED | Interaction::FOCUS_VISIBLE) {
            return Some(thumb);
        }
        let r = Radii::uniform(style.thickness * 0.5);
        if style.track_fill.0[3] > 0.0 {
            let track = Rect::new(
                thumb.x,
                self.viewport.y + 2.0,
                style.thickness,
                (self.viewport.height - 4.0).max(0.0),
            );
            ctx.declare(track).radii(r).fill(style.track_fill).finish();
        }
        ctx.declare(thumb).radii(r).fill(style.thumb_fill).finish();
        Some(thumb)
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
