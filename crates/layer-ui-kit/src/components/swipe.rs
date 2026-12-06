use std::time::Duration;

use ctk::{AnimProp, Curve, Interaction, PaintCtx, SwipeMotion, Transition};
use ctk_scene::{Color, Radii, Rect, TextAlign, TextTruncate};
use layer_ui::PANEL_CONTROL_METRICS;

use super::layer_row::mix_opaque;
use crate::theme::CapyTheme;

pub fn swipe_motion(theme: &CapyTheme) -> SwipeMotion {
    SwipeMotion {
        reveal: Transition::new(AnimProp::Translation, Curve::FAST_OUT_SLOW_IN, Duration::from_millis(PANEL_CONTROL_METRICS.layer_swipe_settle_ms as u64)),
        pull: Transition::spring(AnimProp::Translation, theme.metrics.motion.spring_soft),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeTone { Neutral, Strong, Destructive }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeTray {
    clip: Rect,
    actions: Rect,
    count: usize,
}

impl SwipeTray {
    pub fn new(row: Rect, reveal_width: f32, offset: f32, count: usize) -> Self {
        let trailing = |width: f32| {
            let width = width.clamp(0.0, row.width.max(0.0));
            Rect::new(row.max_x() - width, row.y, width, row.height)
        };
        Self { clip: trailing(offset), actions: trailing(reveal_width), count }
    }

    pub fn is_shown(&self) -> bool { !self.clip.is_empty() && self.count > 0 }

    pub fn slot(&self, index: usize) -> Rect {
        let width = self.actions.width / self.count.max(1) as f32;
        Rect::new(self.actions.x + index as f32 * width, self.actions.y, width, self.actions.height)
    }

    pub fn visible_slot(&self, index: usize) -> Rect { self.slot(index).intersect(self.clip) }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, index: usize, label: &str, tone: SwipeTone, state: Interaction) {
        let rect = self.slot(index);
        ctx.with_clip(self.clip, Radii::ZERO, |ctx| {
            let c = &theme.palette;
            let (base, ink) = match tone {
                SwipeTone::Neutral => (mix_opaque(c.panel_opaque, c.text, 0.16), c.text),
                SwipeTone::Strong => (mix_opaque(c.panel_opaque, c.text, 0.24), c.text),
                SwipeTone::Destructive => (c.swipe_destructive_fill, Color::WHITE),
            };
            let (fill, ink) = if state.contains(Interaction::DISABLED) {
                (base.with_alpha(0.45), ink.with_alpha(0.45))
            } else if state.contains(Interaction::PRESSED) {
                (mix_opaque(base, ink, 0.16), ink)
            } else if state.contains(Interaction::HOVER) {
                (mix_opaque(base, ink, 0.08), ink)
            } else {
                (base, ink)
            };
            ctx.declare(rect).fill(fill).radii(Radii::ZERO).finish();
            let style = theme.metrics.typography.body;
            let text = Rect::new(rect.x + 4.0, rect.y + (rect.height - style.line_height) * 0.5, (rect.width - 8.0).max(0.0), style.line_height);
            if !text.is_empty() {
                ctx.declare(text).text(label, style, ink, TextAlign::Center).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            }
        });
    }
}

