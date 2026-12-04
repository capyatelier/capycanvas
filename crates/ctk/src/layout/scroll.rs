use std::ops::Range;

use ctk_scene::Rect;

use super::Size;

const VIRTUAL_OVERSCAN_ROWS: usize = 3;
pub const MAX_POOLED_VISIBLE_ROWS: usize = 41;

/// Clamped scroll state of a viewport over its content on both axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollExtent {
    pub viewport: Size,
    pub content: Size,
    pub max_offset: [f32; 2],
    pub offset: [f32; 2],
}

impl ScrollExtent {
    /// `content` shorter than the viewport is extended to it; `offset` is clamped to the scrollable range.
    pub fn new(viewport: Size, content: Size, offset: [f32; 2]) -> Self {
        let max_offset = [
            (content.width - viewport.width).max(0.0),
            (content.height - viewport.height).max(0.0),
        ];
        Self {
            viewport,
            content: Size::new(content.width.max(viewport.width), content.height.max(viewport.height)),
            max_offset,
            offset: [offset[0].clamp(0.0, max_offset[0]), offset[1].clamp(0.0, max_offset[1])],
        }
    }
}

/// Rows of a virtual list overlapping a viewport of `viewport_height` scrolled to `scroll_y`,
/// widened by three rows of overscan and capped at [`MAX_POOLED_VISIBLE_ROWS`].
pub fn visible_rows(total: usize, scroll_y: f32, viewport_height: f32, stride: f32) -> Range<usize> {
    if total == 0 || stride <= 0.0 || viewport_height <= 0.0 {
        return 0..0;
    }
    let first = (scroll_y.max(0.0) / stride).floor() as usize;
    let start = first.saturating_sub(VIRTUAL_OVERSCAN_ROWS).min(total);
    let visible = (viewport_height / stride).ceil() as usize + 1;
    let count = (visible + VIRTUAL_OVERSCAN_ROWS * 2).min(MAX_POOLED_VISIBLE_ROWS);
    start..(start + count).min(total)
}

/// Fixed-stride list of `total` rows of which only the visible ones are laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VirtualList {
    total: usize,
    stride: f32,
    row_height: f32,
}

impl VirtualList {
    pub fn new(total: usize, stride: f32, row_height: f32) -> Self {
        Self { total, stride, row_height }
    }

    /// Visible rows when the list top sits `top` below a viewport of `viewport_height`.
    pub fn rows(&self, top: f32, viewport_height: f32) -> Range<usize> {
        visible_rows(self.total, -top, (viewport_height + top).max(viewport_height), self.stride)
    }

    pub fn row(&self, width: f32, index: usize) -> Rect {
        Rect::new(0.0, index as f32 * self.stride, width, self.row_height)
    }

    pub fn height(&self) -> f32 { self.total as f32 * self.stride }
}
