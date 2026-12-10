use ctk::{LocalHit, PaintCtx};
use ctk_scene::{Rect, TextAlign, TextTruncate};

use crate::GalleryTokens;
use crate::metrics::gallery as gm;

pub(crate) fn paint_empty_note<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    tokens: &GalleryTokens,
    viewport: Rect,
    note: &str,
) {
    let line_h = tokens.title_style.line_height;
    let label_rect = Rect::new(
        viewport.x + gm::BANNER_PAD_X,
        viewport.y + (viewport.height - line_h) * 0.5,
        (viewport.width - gm::BANNER_PAD_X * 2.0).max(0.0),
        line_h,
    );
    ctx.declare(label_rect)
        .text(note, tokens.title_style, tokens.detail_color, TextAlign::Center)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}
