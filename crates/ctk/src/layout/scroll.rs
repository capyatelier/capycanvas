use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use ctk_scene::{ClipId, Radii, Rect, TransformId};

use super::Size;
use crate::anim::{AnimProp, Transition};
use crate::paint::PaintCtx;
use crate::style::ListMotion;
use crate::tree::{StableTransformPool, hash_key};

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

    pub fn animate<T, O, K: Hash>(
        &self, ctx: &mut PaintCtx<'_, T, O>, list: impl Hash, keys: impl IntoIterator<Item = K>, visible: Range<usize>, motion: ListMotion,
    ) -> ListRows {
        ListRows::animate(ctx, list, keys, visible, motion, self.stride)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RowMotion { row: u64, offset: f32, reveal: f32, opacity: f32 }

#[derive(Clone, Debug, PartialEq)]
pub struct ListRows { list: u64, start: usize, rows: Vec<RowMotion> }

impl ListRows {
    pub fn animate<T, O, K: Hash>(
        ctx: &mut PaintCtx<'_, T, O>, list: impl Hash, keys: impl IntoIterator<Item = K>, visible: Range<usize>, motion: ListMotion, stride: f32,
    ) -> Self {
        let list = hash_key(("list-rows", list));
        let keys: Vec<u64> = keys.into_iter().map(hash_key).collect();
        let previous: Option<HashMap<u64, usize>> = ctx.sync_list(list, &keys, motion.fade)
            .map(|previous| previous.into_iter().enumerate().map(|(index, key)| (key, index)).collect());
        ctx.paint_list_exits(list);
        let rows = visible.clone().filter_map(|index| keys.get(index).map(|&key| (index, key))).map(|(index, row)| {
            let key = (list, row);
            let moved = previous.as_ref().map(|previous| previous.get(&row).map(|&old| (old as f32 - index as f32) * stride));
            let mut settle = |part: &str, rest: f32, restart: Option<(f32, Option<Transition>)>| {
                let current = ctx.transition_value((key, part), rest, None);
                restart.map_or(current, |(from, transition)| ctx.restart_value((key, part), from, rest, transition))
            };
            let entering = matches!(moved, Some(None));
            let reveal = settle("reveal", 1.0, entering.then_some((0.0, Some(Transition { prop: AnimProp::Scale, ..motion.shift }))));
            let opacity = settle("opacity", 1.0, entering.then_some((0.0, Some(motion.fade))));
            let resting = ctx.transition_value((key, "offset"), 0.0, None);
            let offset = moved.flatten().filter(|by| *by != 0.0)
                .map_or(resting, |by| ctx.restart_value((key, "offset"), resting + by, 0.0, Some(motion.shift)));
            RowMotion { row, offset, reveal, opacity }
        }).collect();
        ListRows { list, start: visible.start, rows }
    }

    pub fn row(&self, index: usize, rect: Rect) -> ListRow {
        let motion = self.motion(index);
        ListRow { list: self.list, rect, motion: motion.unwrap_or(RowMotion { row: 0, offset: 0.0, reveal: 1.0, opacity: 1.0 }), recorded: motion.is_some() }
    }

    pub fn offset(&self, index: usize) -> f32 { self.motion(index).map_or(0.0, |motion| motion.offset) }

    fn motion(&self, index: usize) -> Option<RowMotion> { index.checked_sub(self.start).and_then(|slot| self.rows.get(slot)).copied() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListRow { list: u64, rect: Rect, motion: RowMotion, recorded: bool }

impl ListRow {
    pub fn begin<T, O, K: Eq + Hash>(&self, ctx: &mut PaintCtx<'_, T, O>, pool: &StableTransformPool<K>, key: K) -> ListRowScope {
        let transform = ctx.transform;
        if self.motion.offset != 0.0 {
            ctx.transform = ctx.alloc_transform(pool, key, [0.0, self.motion.offset], [1.0, 1.0]);
        }
        ListRowScope { transform, ..self.reveal(ctx) }
    }

    pub fn reveal<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) -> ListRowScope {
        let (transform, clip, motion) = (ctx.transform, ctx.clip, self.motion);
        if motion.reveal < 1.0 {
            ctx.clip = Some(ctx.push_clip(clip, Rect { height: self.rect.height * motion.reveal, ..self.rect }, Radii::ZERO, ctx.transform));
        }
        ListRowScope { row: self.recorded.then_some((self.list, motion.row)), transform, clip, start: ctx.command_count(), opacity: motion.opacity }
    }
}

#[must_use]
pub struct ListRowScope { row: Option<(u64, u64)>, transform: TransformId, clip: Option<ClipId>, start: usize, opacity: f32 }

impl ListRowScope {
    pub fn end<T, O>(self, ctx: &mut PaintCtx<'_, T, O>) {
        (ctx.transform, ctx.clip) = (self.transform, self.clip);
        ctx.multiply_alpha_since(self.start, self.opacity);
        if let Some((list, row)) = self.row { ctx.record_list_row(list, row, self.start); }
    }
}
