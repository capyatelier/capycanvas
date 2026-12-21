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
        let stride = self.stride;
        ListRows::animate(ctx, list, keys.into_iter().enumerate().map(|(index, key)| (key, index as f32 * stride)), visible, motion)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RowMotion { offset: f32, reveal: f32, opacity: f32, max_height: Option<f32> }

#[derive(Clone, Debug, PartialEq)]
pub struct ListRows { start: usize, rows: Vec<RowMotion> }

impl ListRows {
    pub fn animate<T, O, K: Hash>(
        ctx: &mut PaintCtx<'_, T, O>, list: impl Hash, items: impl IntoIterator<Item = (K, f32)>, visible: Range<usize>, motion: ListMotion,
    ) -> Self {
        let list = hash_key(("list-rows", list));
        let entries: Vec<(u64, f32)> = items.into_iter().map(|(key, y)| (hash_key(key), y)).collect();
        let previous: Option<HashMap<u64, f32>> = ctx.sync_list(list, &entries)
            .map(|previous| previous.into_iter().collect());
        let mut positions = Vec::with_capacity(visible.len());
        let mut rows: Vec<RowMotion> = visible.clone()
            .filter_map(|index| entries.get(index).copied())
            .map(|(row, y)| {
                positions.push(y);
                let key = (list, row);
                let moved = previous.as_ref().map(|previous| previous.get(&row).map(|&old| old - y));
                let mut settle = |part: &str, rest: f32, restart: Option<(f32, Option<Transition>)>| {
                    let current = ctx.transition_value((key, part), rest, None);
                    restart.map_or(current, |(from, transition)| ctx.restart_value((key, part), from, rest, transition))
                };
                let entering = matches!(moved, Some(None));
                let reveal = settle("reveal", 1.0, entering.then_some((0.0, Some(Transition { prop: AnimProp::Scale, ..motion.shift }))));
                let opacity = settle("opacity", 1.0, entering.then_some((0.0, Some(motion.fade))));
                let resting = ctx.transition_value((key, "offset"), 0.0, None);
                let offset = moved.flatten().filter(|by| by.abs() >= 0.5)
                    .map_or(resting, |by| ctx.restart_value((key, "offset"), resting + by, 0.0, Some(motion.shift)));
                RowMotion { offset, reveal, opacity, max_height: None }
            })
            .collect();
        let mut moving_top: Option<f32> = None;
        for (row, &y) in rows.iter_mut().zip(&positions).rev() {
            if (row.reveal < 1.0 || row.opacity < 1.0)
                && let Some(ceiling) = moving_top
            {
                row.max_height = Some((ceiling - (y + row.offset)).max(0.0));
            }
            if row.offset < 0.0 {
                let painted_top = y + row.offset;
                moving_top = Some(moving_top.map_or(painted_top, |top| top.min(painted_top)));
            }
        }
        ListRows { start: visible.start, rows }
    }

    pub fn row(&self, index: usize, rect: Rect) -> ListRow {
        let motion = self.motion(index).unwrap_or(RowMotion { offset: 0.0, reveal: 1.0, opacity: 1.0, max_height: None });
        ListRow { rect, motion }
    }

    pub fn offset(&self, index: usize) -> f32 { self.motion(index).map_or(0.0, |motion| motion.offset) }

    fn motion(&self, index: usize) -> Option<RowMotion> { index.checked_sub(self.start).and_then(|slot| self.rows.get(slot)).copied() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListRow { rect: Rect, motion: RowMotion }

impl ListRow {
    pub fn is_hidden(&self) -> bool { self.motion.max_height.is_some_and(|height| height <= 0.0) }

    pub fn begin<T, O, K: Eq + Hash>(&self, ctx: &mut PaintCtx<'_, T, O>, pool: &StableTransformPool<K>, key: K) -> ListRowScope {
        self.begin_with(ctx, |ctx, offset| ctx.alloc_transform(pool, key, [0.0, offset], [1.0, 1.0]))
    }

    pub fn begin_with<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, transform: impl FnOnce(&mut PaintCtx<'_, T, O>, f32) -> TransformId) -> ListRowScope {
        let prev = ctx.transform;
        if self.motion.offset != 0.0 {
            ctx.transform = transform(ctx, self.motion.offset);
        }
        ListRowScope { transform: prev, ..self.reveal(ctx) }
    }

    pub fn reveal<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) -> ListRowScope {
        let (transform, clip, motion) = (ctx.transform, ctx.clip, self.motion);
        let clip_height = match motion.max_height {
            Some(available) => (available < self.rect.height).then_some(available.max(0.0)),
            None => (motion.reveal < 1.0).then_some(self.rect.height * motion.reveal),
        };
        if let Some(height) = clip_height {
            ctx.clip = Some(ctx.push_clip(clip, Rect { height, ..self.rect }, Radii::ZERO, ctx.transform));
        }
        ListRowScope { transform, clip, start: ctx.command_count(), opacity: motion.opacity }
    }
}

#[must_use]
pub struct ListRowScope { transform: TransformId, clip: Option<ClipId>, start: usize, opacity: f32 }

impl ListRowScope {
    pub fn end<T, O>(self, ctx: &mut PaintCtx<'_, T, O>) {
        (ctx.transform, ctx.clip) = (self.transform, self.clip);
        ctx.multiply_alpha_since(self.start, self.opacity);
    }
}

#[cfg(test)]
mod tests {
    use ctk_scene::{Color, DrawCmd, Rect, SceneTransaction, TransformTree};

    use super::*;
    use crate::component::{BuildInputs, Component, Components};
    use crate::motion::CompositorMotionState;
    use crate::paint::PaintCtx;
    use crate::style::MotionTokens;
    use crate::{PodDamageTracker, SceneAssembly};

    struct ListHost {
        pool: StableTransformPool<u64>,
        last: Option<ListRows>,
    }

    impl Component for ListHost {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = &'a [(u64, f32, f32)];
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            let items = *inputs.current_frame();
            let motion = MotionTokens::DEFAULT.list();
            let rows = ListRows::animate(
                out,
                "test-list",
                items.iter().map(|&(id, y, _)| (id, y)),
                0..items.len(),
                motion,
            );
            for (index, &(id, y, height)) in items.iter().enumerate() {
                let rect = Rect::new(0.0, y, 200.0, height);
                let scope = rows.row(index, rect).begin(out, &self.pool, id);
                out.declare(rect).fill(Color([id as f32 / 10.0, 0.2, 0.3, 1.0])).finish();
                scope.end(out);
            }
            self.last = Some(rows);
        }
    }

    fn visible_bounds(scene: &SceneTransaction, id: u64) -> Option<Rect> {
        let target_r = id as f32 / 10.0;
        for cmd in &scene.display_list.commands {
            if let DrawCmd::QuadSdf { fill, clip, effect, .. } = cmd
                && (fill[0] - target_r).abs() < 1e-3
                && fill[3] * scene.effects.effective_opacity(*effect) > 0.0
            {
                let mut bounds = cmd.world_bounds(&scene.transforms);
                if let Some(cid) = *clip
                    && let Some((clip_rect, _)) = scene.clips.resolved(cid, &scene.transforms)
                {
                    bounds = bounds.intersect(clip_rect);
                }
                if !bounds.is_empty() {
                    return Some(bounds);
                }
            }
        }
        None
    }

    #[test]
    fn list_rows_clear_removed_rows_at_once_and_clip_entering_rows_to_vacated_space() {
        const MS: u64 = 1_000_000;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(ListHost { pool: StableTransformPool::default(), last: None });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();
        let mut paint = |items: &[(u64, f32, f32)], now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [240.0, 300.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&items, ([240.0, 300.0], 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let scene = assembly.finalize([240.0, 300.0], 1, false, now_ns, &mut damage, &mut motion).0;
            let rows = comps.get(&1).unwrap().last.clone().unwrap();
            (scene, rows)
        };

        let initial = [(1, 0.0, 30.0), (2, 30.0, 50.0)];
        let _ = paint(&initial, 0);

        let expanded = [(1, 0.0, 30.0), (3, 30.0, 40.0), (4, 70.0, 40.0), (2, 110.0, 50.0)];
        let (scene_0, rows_0) = paint(&expanded, 1000 * MS);
        assert!(rows_0.row(1, Rect::new(0.0, 30.0, 200.0, 40.0)).is_hidden());
        assert!(rows_0.row(2, Rect::new(0.0, 70.0, 200.0, 40.0)).is_hidden());
        assert!((rows_0.offset(3) + 80.0).abs() < 0.5);
        assert!(visible_bounds(&scene_0, 3).is_none());
        assert!(visible_bounds(&scene_0, 4).is_none());
        assert!((visible_bounds(&scene_0, 2).unwrap().y - 30.0).abs() < 0.5);

        let (scene_mid, _) = paint(&expanded, 1050 * MS);
        let row2_mid = visible_bounds(&scene_mid, 2).unwrap();
        assert!(row2_mid.y > 30.0 && row2_mid.y < 110.0);
        for entering in [3u64, 4u64] {
            if let Some(r) = visible_bounds(&scene_mid, entering) {
                assert!(r.max_y() <= row2_mid.y + 0.5);
            }
        }
        assert!(visible_bounds(&scene_mid, 3).is_some());

        let (scene_done, _) = paint(&expanded, 1250 * MS);
        assert!((visible_bounds(&scene_done, 3).unwrap().height - 40.0).abs() < 0.5);
        assert!((visible_bounds(&scene_done, 4).unwrap().height - 40.0).abs() < 0.5);
        assert!((visible_bounds(&scene_done, 2).unwrap().y - 110.0).abs() < 0.5);

        let (scene_collapse, rows_collapse) = paint(&initial, 2000 * MS);
        assert!(visible_bounds(&scene_collapse, 3).is_none());
        assert!(visible_bounds(&scene_collapse, 4).is_none());
        assert!((rows_collapse.offset(1) - 80.0).abs() < 0.5);
        assert!((visible_bounds(&scene_collapse, 2).unwrap().y - 110.0).abs() < 0.5);

        let _ = paint(&initial, 2250 * MS);
        let grown = [(1, 0.0, 60.0), (2, 60.0, 50.0)];
        let (scene_grown, rows_grown) = paint(&grown, 3000 * MS);
        assert_eq!(rows_grown.offset(1), 0.0);
        assert!((visible_bounds(&scene_grown, 2).unwrap().y - 60.0).abs() < 0.5);
    }

    #[test]
    fn list_rows_reduced_motion_snaps_without_hiding_entering_rows() {
        const MS: u64 = 1_000_000;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_reduced_motion(true);
        comps.push(ListHost { pool: StableTransformPool::default(), last: None });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();
        let mut paint = |items: &[(u64, f32, f32)], now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [240.0, 300.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&items, ([240.0, 300.0], 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let scene = assembly.finalize([240.0, 300.0], 1, false, now_ns, &mut damage, &mut motion).0;
            let rows = comps.get(&1).unwrap().last.clone().unwrap();
            (scene, rows)
        };

        let initial = [(1, 0.0, 30.0), (2, 30.0, 50.0)];
        let _ = paint(&initial, 0);

        let expanded = [(1, 0.0, 30.0), (3, 30.0, 40.0), (2, 70.0, 50.0)];
        let (scene_0, rows_0) = paint(&expanded, 1000 * MS);
        assert!(!rows_0.row(1, Rect::new(0.0, 30.0, 200.0, 40.0)).is_hidden());
        assert_eq!(rows_0.offset(2), 0.0);
        assert!((visible_bounds(&scene_0, 3).unwrap().height - 40.0).abs() < 0.5);
        assert!((visible_bounds(&scene_0, 2).unwrap().y - 70.0).abs() < 0.5);
    }
}
