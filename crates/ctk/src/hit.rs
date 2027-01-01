use crate::motion::DirectScrollTarget;
use ctk_scene::{
    CornerCurve, CursorIcon, HitMask, HitPointerFilter, HitPointerKind, HitPriority, HitRegionBuilder, HitTestRegions,
    HitWinner, NodeId, Radii, Rect, ScrollId, ScrollOffset, ShapeKind, SteerTarget, SurfaceId, TransformClipBand,
    TransformId, TransformTree, apply_transform_bands, unapply_transform_bands,
};

use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HitShape {
    #[default]
    Rect,
    Circle,
}

impl HitShape {
    pub const fn to_shape_kind(self) -> ShapeKind {
        match self {
            Self::Rect => ShapeKind::Squircle,
            Self::Circle => ShapeKind::Circle,
        }
    }
}

pub const MIN_SCROLLABLE_EXTENT: f32 = 0.5;
const SCROLL_HIT_OVERSCAN_PX: f32 = 64.0;

pub fn in_scroll_hit_range(shown: Rect, viewport: Rect) -> bool {
    let reach = SCROLL_HIT_OVERSCAN_PX;
    shown.max_y() >= viewport.y - reach && shown.y <= viewport.max_y() + reach
        && shown.max_x() >= viewport.x - reach && shown.x <= viewport.max_x() + reach
}

pub fn select_scrollable_index<T>(
    items: &[T],
    point: [f32; 2],
    rect: impl Fn(&T) -> Rect,
    max_scroll_y: impl Fn(&T) -> f32,
) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .rev()
        .find(|(_, item)| max_scroll_y(item) > MIN_SCROLLABLE_EXTENT && rect(item).contains(point))
        .map(|(idx, _)| idx)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresentedScroll {
    pub key: ScrollAreaKey,
    pub offset_y: f32,
    pub coasting: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ScrollHitOffset {
    pub scroll_id: ScrollId,
    pub viewport_rect: Rect,
    pub delta_y: f32,
    pub offset_y: Option<f32>,
    pub axis: contact_gestures::Axis,
    pub coasting: bool,
}

impl ScrollHitOffset {
    pub fn shift(&self, rect: Rect) -> Rect {
        let [dx, dy] = self.axis.vector(self.delta_y);
        rect.translate(dx, dy)
    }
}

#[derive(Clone, Debug)]
struct ScrollViewport<T> {
    key: ScrollAreaKey,
    binding: ScrollBinding,
    target: T,
}

#[derive(Clone, Debug)]
pub struct ScrollBindings<T>(Vec<ScrollViewport<T>>);

impl<T> Default for ScrollBindings<T> {
    fn default() -> Self { Self(Vec::new()) }
}

impl<T> ScrollBindings<T> {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&ScrollAreaKey, &ScrollBinding)> {
        self.iter_routed().map(|(key, binding, _)| (key, binding))
    }
    pub fn iter_routed(&self) -> impl DoubleEndedIterator<Item = (&ScrollAreaKey, &ScrollBinding, &T)> {
        self.0.iter().map(|v| (&v.key, &v.binding, &v.target))
    }
    pub fn get(&self, key: &ScrollAreaKey) -> Option<&ScrollBinding> {
        self.iter().rev().find_map(|(k, b)| (k == key).then_some(b))
    }
    pub fn hit_test(&self, pos: [f32; 2]) -> Option<(T, ScrollAreaKey, ScrollBinding)> where T: Clone {
        let index = select_scrollable_index(&self.0, pos, |v| v.binding.viewport_rect, |v| v.binding.max_scroll_y)?;
        let viewport = &self.0[index];
        Some((viewport.target.clone(), viewport.key, viewport.binding))
    }
    pub fn direct_targets(&self, mut offset: impl FnMut(ScrollAreaKey) -> f32) -> Vec<DirectScrollTarget> {
        self.iter().filter(|(_, b)| b.max_scroll_y > MIN_SCROLLABLE_EXTENT).map(|(&key, b)| DirectScrollTarget {
            key, scroll_id: b.scroll_id, viewport_rect: b.viewport_rect, max_scroll_y: b.max_scroll_y, axis: b.axis,
            offset_y: offset(key).clamp(0., b.max_scroll_y),
        }).collect()
    }
    pub fn fill_hit_offsets(&self, mut current: impl FnMut(ScrollAreaKey) -> (Option<f32>, bool), out: &mut Vec<ScrollHitOffset>) {
        out.clear();
        out.extend(self.iter().map(|(&key, b)| {
            let (offset, coasting) = current(key);
            ScrollHitOffset {
                scroll_id: b.scroll_id, viewport_rect: b.viewport_rect, axis: b.axis,
                delta_y: b.built_offset_y - offset.unwrap_or(b.built_offset_y),
                offset_y: offset,
                coasting,
            }
        }));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScrollViewportMark {
    #[default]
    None,
    Fitting,
    Overflowing,
}

impl ScrollViewportMark {
    pub(crate) const fn is_viewport(self) -> bool { !matches!(self, Self::None) }
    pub(crate) const fn is_overflowing(self) -> bool { matches!(self, Self::Overflowing) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceSlot(pub u32);

impl SurfaceSlot {
    const POPUP_BIT: u32 = 0x8000_0000;
    pub(crate) const fn popup(index: usize) -> Self { Self(Self::POPUP_BIT | (index as u32)) }
    pub(crate) const fn popup_index(self) -> Option<usize> {
        if self.0 & Self::POPUP_BIT != 0 { Some((self.0 & !Self::POPUP_BIT) as usize) } else { None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceShape { Rect(Rect), Shaped { rect: Rect, shape: ShapeKind, radii: Radii }, Masked { rect: Rect, mask: HitMask } }

impl SurfaceShape {
    pub fn rect(&self) -> Rect { match self { Self::Rect(r) | Self::Shaped { rect: r, .. } | Self::Masked { rect: r, .. } => *r } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressHitKind { Control, Blocker, Canvas }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HitSteer { Steer(SteerTarget), Trigger(crate::PopupTrigger) }

impl HitSteer {
    pub(crate) fn steer(self) -> Option<SteerTarget> { match self { Self::Steer(st) => Some(st), Self::Trigger(_) => None } }
    pub(crate) fn trigger(self) -> Option<crate::PopupTrigger> { match self { Self::Trigger(t) => Some(t), Self::Steer(_) => None } }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HitEntry<T> {
    pub(crate) parent: Option<usize>,
    pub(crate) rect: Rect,
    pub(crate) shape: ShapeKind,
    pub(crate) radii: Radii,
    pub(crate) mask: Option<HitMask>,
    pub(crate) window_part: Option<ctk_scene::WindowPart>,
    pub(crate) pointer_filter: HitPointerFilter,
    pub(crate) exclusive_touch: bool,
    pub(crate) cursor: crate::HoverCursors,
    pub(crate) opaque: bool,
    pub(crate) scroll_id: Option<ScrollId>,
    pub(crate) scroll_viewport: ScrollViewportMark,
    pub(crate) targeting: HitTargeting,
    pub(crate) surface: Option<SurfaceSlot>,
    pub(crate) steer: Option<HitSteer>,
    pub(crate) target: T,
}

#[derive(Clone, Debug)]
pub struct HitRegistry<T, S = SurfaceSlot> {
    regions: HitRegionBuilder,
    cursors: Vec<crate::HoverCursors>,
    scroll_viewports: Vec<ScrollViewportMark>,
    targeting: Vec<HitTargeting>,
    surfaces: Vec<Option<S>>,
    steers: Vec<Option<HitSteer>>,
    targets: Vec<T>,
    parents: Vec<Option<usize>>,
    transform_bands: Vec<TransformClipBand>,
    band_base_rects: Vec<(usize, Rect)>,
    transform_offsets: Vec<(TransformId, [f32; 2])>,
    pub(crate) active_parent: Option<usize>,
    pub(crate) active_bounds: Option<(usize, Rect)>,
    pub(crate) active_surface: Option<S>,
    pub(crate) active_steer: Option<HitSteer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HitTargeting { Any, Mouse, Never, BlockContent, SurfaceBody, Connector }

impl HitTargeting {
    fn targets(self, mouse: bool) -> bool {
        match self {
            Self::Any | Self::SurfaceBody | Self::Connector => true,
            Self::Mouse => mouse,
            Self::Never | Self::BlockContent => false,
        }
    }

    const fn priority(self) -> HitPriority {
        match self {
            Self::Any | Self::Mouse => HitPriority::Control,
            Self::SurfaceBody => HitPriority::SurfaceBody,
            Self::Connector => HitPriority::Connector,
            Self::BlockContent | Self::Never => HitPriority::Blocker,
        }
    }
}

impl<T, S: Copy> HitRegistry<T, S> {
    pub(crate) fn new(curve: CornerCurve) -> Self {
        Self {
            regions: HitRegionBuilder::new(curve),
            cursors: Vec::new(),
            scroll_viewports: Vec::new(),
            targeting: Vec::new(),
            surfaces: Vec::new(),
            steers: Vec::new(),
            targets: Vec::new(),
            parents: Vec::new(),
            transform_bands: Vec::new(),
            band_base_rects: Vec::new(),
            transform_offsets: Vec::new(),
            active_parent: None,
            active_bounds: None,
            active_surface: None,
            active_steer: None,
        }
    }

    pub(crate) fn corner_curve(&self) -> CornerCurve {
        self.regions.corner_curve()
    }

    pub fn clear(&mut self) {
        self.regions.clear();
        self.cursors.clear();
        self.scroll_viewports.clear();
        self.targeting.clear();
        self.surfaces.clear();
        self.steers.clear();
        self.targets.clear();
        self.parents.clear();
        self.transform_bands.clear();
        self.band_base_rects.clear();
        self.transform_offsets.clear();
        self.active_parent = None;
        self.active_bounds = None;
        self.active_surface = None;
        self.active_steer = None;
    }

    pub(crate) fn index_of(&self, node: NodeId) -> Option<usize> { self.regions.index_of(node) }

    pub(crate) fn last_index_for(&self, target: &T) -> Option<usize> where T: PartialEq {
        self.targets.last().filter(|t| *t == target).map(|_| self.targets.len() - 1)
    }

    pub(crate) fn len(&self) -> usize {
        self.targets.len()
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.regions.truncate(len);
        self.cursors.truncate(len);
        self.scroll_viewports.truncate(len);
        self.targeting.truncate(len);
        self.surfaces.truncate(len);
        self.steers.truncate(len);
        self.targets.truncate(len);
        self.parents.truncate(len);
    }

    pub(crate) fn transform_range(&mut self, range: std::ops::Range<usize>, translation: [f32; 2], scale: f32) {
        self.regions.transform_range(range, translation, scale);
    }

    fn base_rect_at(&self, index: usize) -> Option<Rect> {
        self.band_base_rects
            .binary_search_by_key(&index, |&(i, _)| i)
            .ok()
            .map(|pos| self.band_base_rects[pos].1)
    }

    fn band_offset(&self, id: TransformId) -> [f32; 2] {
        self.transform_offset(id).unwrap_or([0.0, 0.0])
    }

    fn index_has_band(&self, index: usize) -> bool {
        self.transform_bands.iter().any(|band| band.contains(index))
    }

    fn index_has_layout_band(&self, index: usize) -> bool {
        self.transform_bands.iter().any(|band| !band.point_only && band.contains(index))
    }

    fn unapply_bands(&self, index: usize, point: [f32; 2]) -> Option<[f32; 2]> {
        unapply_transform_bands(point, index, &self.transform_bands, self.corner_curve(), |&b| b, |b| self.band_offset(b.transform))
    }

    fn project_banded_rects(&mut self) {
        for &(index, base) in &self.band_base_rects {
            let rect = apply_transform_bands(base, index, &self.transform_bands, |tx| self.band_offset(tx));
            self.regions.set_rect_at(index, rect);
        }
    }

    pub(crate) fn set_transform_bands(&mut self, bands: Vec<TransformClipBand>, transforms: &TransformTree) {
        for &(index, base) in &self.band_base_rects {
            self.regions.set_rect_at(index, base);
        }
        self.band_base_rects.clear();
        self.transform_offsets.clear();
        self.transform_bands = bands;
        if self.transform_bands.is_empty() {
            return;
        }
        let len = self.targets.len();
        let mut covered = vec![false; len];
        for band in &mut self.transform_bands {
            if !band.point_only {
                let lo = band.start.min(len);
                let hi = band.end.min(len);
                for slot in &mut covered[lo..hi] {
                    *slot = true;
                }
            }
            if band.transform != TransformId::ROOT {
                if let Some(node) = transforms.get(band.transform) {
                    band.scale = node.scale;
                }
                if !self.transform_offsets.iter().any(|&(tx, _)| tx == band.transform) {
                    let off = transforms.get(band.transform).map_or([0.0, 0.0], |node| node.translation);
                    self.transform_offsets.push((band.transform, off));
                }
            }
        }
        for (index, is_covered) in covered.into_iter().enumerate() {
            if is_covered && let Some(rect) = self.regions.rect_at(index) {
                self.band_base_rects.push((index, rect));
            }
        }
        self.project_banded_rects();
    }

    pub(crate) fn set_transform_offsets(&mut self, offsets: &[(TransformId, [f32; 2])]) -> bool {
        if self.transform_bands.is_empty() {
            return false;
        }
        let mut changed = false;
        for &(tx, off) in offsets {
            if let Some((_, cur)) = self.transform_offsets.iter_mut().find(|(id, _)| *id == tx) {
                if *cur != off {
                    *cur = off;
                    changed = true;
                }
            } else if self.transform_bands.iter().any(|band| band.transform == tx) {
                self.transform_offsets.push((tx, off));
                changed = true;
            }
        }
        if changed {
            self.project_banded_rects();
        }
        changed
    }

    pub(crate) fn transform_offset(&self, id: TransformId) -> Option<[f32; 2]> {
        self.transform_offsets.iter().rev().find_map(|&(tx, off)| (tx == id).then_some(off))
    }

    pub(crate) fn transform_offsets(&self) -> &[(TransformId, [f32; 2])] {
        &self.transform_offsets
    }

    pub(crate) fn mark_last(&mut self, targeting: HitTargeting) {
        if let Some(last) = self.targeting.last_mut() { *last = targeting; }
    }

    pub(crate) fn rect_at(&self, index: usize) -> Option<Rect> { self.regions.rect_at(index) }

    pub(crate) fn close_container(&mut self, index: usize) {
        let union = (index + 1..self.targets.len()).filter(|child| self.parents[*child] == Some(index))
            .filter_map(|child| self.regions.rect_at(child)).fold(self.regions.rect_at(index), |rect, child| Some(rect.map_or(child, |rect| rect.union(child))));
        if let Some(rect) = union { self.regions.set_rect_at(index, rect); }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn push(
        &mut self,
        rect: Rect,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_cursor(rect, CursorIcon::Default, opaque, scroll_id, target)
    }

    pub fn push_cursor(
        &mut self,
        rect: Rect,
        cursor: CursorIcon,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_shaped(rect, ShapeKind::Squircle, Radii::ZERO, cursor, opaque, scroll_id, target)
    }

    pub fn push_circle(
        &mut self,
        rect: Rect,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_shaped(rect, ShapeKind::Circle, Radii::ZERO, CursorIcon::Default, opaque, scroll_id, target)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_shaped(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: impl Into<crate::HoverCursors>,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_entry(rect, shape, radii, cursor, opaque, scroll_id, ScrollViewportMark::None, target)
    }

    pub fn push_masked(&mut self, rect: Rect, mask: HitMask, cursor: impl Into<crate::HoverCursors>, scroll_id: Option<ScrollId>, target: T) -> NodeId {
        let id = self.push_shaped(rect, ShapeKind::Circle, Radii::ZERO, cursor, true, scroll_id, target);
        self.regions.set_mask(id, mask);
        id
    }

    pub fn push_window_drag(&mut self, rect: Rect, target: T) -> NodeId {
        let id = self.push(rect, true, None, target);
        self.mark_last(HitTargeting::SurfaceBody);
        self.regions.set_window_part(id, ctk_scene::WindowPart::Caption);
        id
    }

    pub fn mark_last_window_part(&mut self, rect: Rect, part: ctk_scene::WindowPart) {
        self.regions.mark_last_window_part(rect, part);
    }

    pub fn set_pointer_filter(&mut self, id: NodeId, filter: HitPointerFilter) {
        self.regions.set_pointer_filter(id, filter);
    }

    pub fn set_exclusive_touch(&mut self, id: NodeId) {
        self.regions.set_exclusive_touch(id);
    }

    pub(crate) fn mark_exclusive_touch_from(&mut self, start: usize) {
        self.regions.mark_exclusive_touch_from(start);
    }

    pub fn push_scroll_viewport(&mut self, rect: Rect, scroll_id: ScrollId, target: T) -> NodeId {
        self.push_scroll_viewport_marked(rect, scroll_id, false, target)
    }

    pub(crate) fn push_scroll_viewport_marked(&mut self, rect: Rect, scroll_id: ScrollId, overflowing: bool, target: T) -> NodeId {
        self.push_entry(
            rect,
            ShapeKind::Squircle,
            Radii::ZERO,
            CursorIcon::Default,
            true,
            Some(scroll_id),
            if overflowing { ScrollViewportMark::Overflowing } else { ScrollViewportMark::Fitting },
            target,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn push_entry(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: impl Into<crate::HoverCursors>,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        scroll_viewport: ScrollViewportMark,
        target: T,
    ) -> NodeId {
        let id = self.regions.push_shaped(rect, shape, radii, opaque, scroll_id);
        self.cursors.push(cursor.into());
        self.scroll_viewports.push(scroll_viewport);
        debug_assert!(rect.is_empty() || self.active_bounds.filter(|(index, _)| self.active_parent == Some(*index)).is_none_or(|(_, parent)| rect.x >= parent.x - 0.5
            && rect.y >= parent.y - 0.5 && rect.x + rect.width <= parent.x + parent.width + 0.5 && rect.y + rect.height <= parent.y + parent.height + 0.5),
            "a child hit {rect:?} lies outside its parent {:?}", self.active_bounds);
        self.targeting.push(HitTargeting::Any);
        self.surfaces.push(self.active_surface);
        self.steers.push(self.active_steer);
        self.parents.push(self.active_parent);
        self.targets.push(target);
        id
    }
}

impl<T> HitRegistry<T, SurfaceSlot> {
    pub(crate) fn drain_entries(&mut self) -> Vec<HitEntry<T>> {
        let regions = self.regions.drain();
        let cursors = std::mem::take(&mut self.cursors);
        let scroll_viewports = std::mem::take(&mut self.scroll_viewports);
        let targeting = std::mem::take(&mut self.targeting);
        let surfaces = std::mem::take(&mut self.surfaces);
        let steers = std::mem::take(&mut self.steers);
        let targets = std::mem::take(&mut self.targets);
        let parents = std::mem::take(&mut self.parents);
        regions
            .into_iter()
            .zip(cursors)
            .zip(scroll_viewports.into_iter().zip(targeting))
            .zip(surfaces.into_iter().zip(steers))
            .zip(targets.into_iter().zip(parents))
            .map(|((((r, cursor), (scroll_viewport, targeting)), (surface, steer)), (target, parent))| HitEntry {
                parent,
                rect: r.rect,
                shape: r.shape,
                radii: r.radii,
                mask: r.mask,
                window_part: r.window_part,
                pointer_filter: r.pointer_filter,
                exclusive_touch: r.exclusive_touch,
                cursor,
                opaque: r.opaque,
                scroll_id: r.scroll_id,
                scroll_viewport,
                targeting,
                surface,
                steer,
                target,
            })
            .collect()
    }
}

impl<T, S: Copy> HitRegistry<T, S> {
    fn pointer_kind(source: Option<crate::PointerSource>) -> HitPointerKind {
        source.map_or(HitPointerKind::Mouse, crate::PointerSource::pointer_kind)
    }

    fn hit_test(&self, point: [f32; 2]) -> Option<(NodeId, &T, Rect, crate::HoverCursors)> {
        let (index, rect, cursor, _) = self.resolve_entry(point, &[], None)?;
        let id = self.regions.iter().as_slice()[index].id;
        Some((id, &self.targets[index], rect, cursor))
    }

    fn walk_hits<R>(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        source: Option<crate::PointerSource>,
        mut visit: impl FnMut(usize, Rect, crate::HoverCursors, f32) -> Option<R>,
    ) -> (bool, Option<R>) {
        let pointer_kind = Self::pointer_kind(source);
        let mouse = pointer_kind == HitPointerKind::Mouse;
        let curve = self.corner_curve();
        let has_bands = !self.transform_bands.is_empty();
        let mut winner = HitWinner::default();
        for (index, ((r, &cursor), (&vp, &targeting))) in self
            .regions
            .iter()
            .zip(&self.cursors)
            .zip(self.scroll_viewports.iter().zip(&self.targeting))
            .enumerate()
            .rev()
        {
            if targeting == HitTargeting::Never
                || (targeting == HitTargeting::Mouse && !mouse)
                || !r.pointer_filter.matches_kind(pointer_kind)
            {
                continue;
            }
            let has_any_band = has_bands && self.index_has_band(index);
            let Some(local) = (if has_any_band {
                self.unapply_bands(index, point)
            } else {
                Some(point)
            }) else {
                continue;
            };
            let banded = has_any_band && self.index_has_layout_band(index);
            let base_rect = if banded { self.base_rect_at(index).unwrap_or(r.rect) } else { r.rect };
            let offset = r.scroll_id.filter(|_| !vp.is_viewport()).map(|sid| {
                scrolls
                    .iter()
                    .find(|s| s.scroll_id == sid)
                    .map(|off| (off.viewport_rect, Some(off)))
                    .or_else(|| {
                        self.scroll_viewports()
                            .find(|(id, ..)| *id == sid)
                            .map(|(_, viewport, _)| (viewport, None))
                    })
            });
            let (local_rect, viewport_clip, delta_y) = match offset.flatten() {
                Some((viewport, _)) if !viewport.contains(local) => continue,
                Some((viewport, Some(off))) => (off.shift(base_rect), Some(viewport), off.delta_y),
                Some((viewport, None)) => (base_rect, Some(viewport), 0.0),
                None => (base_rect, None, 0.0),
            };
            if !r.contains_at(local_rect, local, curve) {
                continue;
            }
            let rect = if banded && targeting != HitTargeting::BlockContent {
                let clipped = viewport_clip.map_or(local_rect, |vp_rect| local_rect.intersect(vp_rect));
                apply_transform_bands(clipped, index, &self.transform_bands, |tx| self.band_offset(tx))
            } else {
                local_rect
            };
            if let Some(res) = winner.visit(
                targeting.priority(),
                (index, rect, cursor, delta_y),
                |(i, r, c, dy)| visit(i, r, c, dy),
            ) {
                return (winner.has_blocker(), Some(res));
            }
        }
        let (blocked, hit) = winner.finish(|(i, r, c, dy)| visit(i, r, c, dy));
        (blocked.is_some(), hit)
    }

    fn resolve_entry(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        source: Option<crate::PointerSource>,
    ) -> Option<(usize, Rect, crate::HoverCursors, f32)> {
        self.walk_hits(point, scrolls, source, |i, r, c, dy| Some((i, r, c, dy))).1
    }

    fn hit_test_scrolled_with<'a, R>(
        &'a self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        source: Option<crate::PointerSource>,
        mut map: impl FnMut(NodeId, &'a T, Rect, crate::HoverCursors, f32) -> Option<R>,
    ) -> Option<R> {
        self.walk_hits(point, scrolls, source, |index, rect, cursor, delta_y| {
            let id = self.regions.iter().as_slice()[index].id;
            map(id, &self.targets[index], rect, cursor, delta_y)
        }).1
    }

    fn scroll_viewports_with_bands<'a>(&'a self, bands: &'a [TransformClipBand]) -> impl Iterator<Item = (ScrollId, Rect, &'a T)> + 'a {
        self.regions.iter().zip(&self.scroll_viewports).zip(&self.targets).enumerate().filter_map(move |(index, ((rect, &viewport), target))| {
            let scroll_id = viewport.is_viewport().then_some(rect.scroll_id?)?;
            let mut vp = self.base_rect_at(index).unwrap_or(rect.rect);
            for band in bands {
                if !band.point_only && band.transform == TransformId::ROOT && band.contains(index)
                    && let Some(clip) = band.clip
                {
                    vp = vp.intersect(clip.rect);
                }
            }
            Some((scroll_id, vp, target))
        })
    }

    fn scroll_viewports(&self) -> impl Iterator<Item = (ScrollId, Rect, &T)> {
        self.scroll_viewports_with_bands(&self.transform_bands)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rect, &T)> {
        self.iter_entries().map(|(rect, _, target)| (rect, target))
    }

    pub fn iter_entries(&self) -> impl Iterator<Item = (&Rect, Option<ScrollId>, &T)> {
        self.regions.iter().zip(self.targets.iter().zip(&self.targeting))
            .filter(|(_, (_, targeting))| targeting.targets(true)).map(|(r, (t, _))| (&r.rect, r.scroll_id, t))
    }

    fn to_hit_test_regions(&self, surface_of: impl Fn(S) -> SurfaceId) -> HitTestRegions {
        let viewports: Vec<_> = self.scroll_viewports().map(|(id, rect, _)| (id, rect, [0.0; 2])).collect();
        let mut index_map = Vec::with_capacity(self.targets.len() + 1);
        let mut regions = Vec::with_capacity(self.targets.len());
        for (idx, (r, (&vp, &targeting))) in self
            .regions
            .iter()
            .zip(self.scroll_viewports.iter().zip(&self.targeting))
            .enumerate()
        {
            index_map.push(regions.len());
            if targeting == HitTargeting::Never { continue; }
            let mut region = r.clone();
            if let Some(base) = self.base_rect_at(idx) {
                region.rect = base;
            }
            if targeting == HitTargeting::Mouse { region.pointer_filter = HitPointerFilter::MouseOnly; }
            region.priority = targeting.priority();
            if vp.is_viewport() { region.scroll_id = None; }
            region.surface = self.surfaces[idx].map(&surface_of);
            match self.steers[idx] {
                Some(HitSteer::Steer(st)) => region.steer = Some(st.key),
                Some(HitSteer::Trigger(_)) => region.menu_trigger = true,
                None => {}
            }
            regions.push(region);
        }
        index_map.push(regions.len());
        let bands: Vec<_> = self.transform_bands.iter().filter_map(|band| {
            let start = index_map[band.start.min(self.targets.len())];
            let end = index_map[band.end.min(self.targets.len())];
            (start < end).then(|| (
                TransformClipBand { start, end, ..*band },
                self.band_offset(band.transform),
            ))
        }).collect();
        HitTestRegions::from_vec(regions)
            .with_corner_curve(self.corner_curve())
            .with_scroll_viewports(viewports)
            .with_transform_bands(bands)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutedHit<T, O> {
    pub owner: O,
    pub target: T,
}

#[derive(Clone, Debug)]
pub struct OwnedHits<T, O> {
    inner: HitRegistry<RoutedHit<T, O>, SurfaceId>,
}

impl<T, O> OwnedHits<T, O> {
    pub fn scroll_bindings(
        &self, scrolls: &ctk_scene::ScrollTree, key: impl FnMut(&T) -> Option<ScrollAreaKey>,
    ) -> ScrollBindings<RoutedHit<T, O>> where T: Clone, O: Clone {
        self.scroll_bindings_with_bands(scrolls, &self.inner.transform_bands, key)
    }

    pub(crate) fn scroll_bindings_with_bands(
        &self, scrolls: &ctk_scene::ScrollTree, bands: &[TransformClipBand], mut key: impl FnMut(&T) -> Option<ScrollAreaKey>,
    ) -> ScrollBindings<RoutedHit<T, O>> where T: Clone, O: Clone {
        ScrollBindings(self.inner.scroll_viewports_with_bands(bands).filter_map(|(scroll_id, viewport_rect, hit)| {
            let key = key(&hit.target)?;
            let node = scrolls.get(scroll_id)?;
            let axis = crate::motion::scroll_axis(node);
            let binding = ScrollBinding { scroll_id, transform_id: node.transform, viewport_rect, axis,
                max_scroll_y: axis.along(node.max_scroll()), built_offset_y: axis.along(node.offset.current()) };
            Some(ScrollViewport { key, binding, target: hit.clone() })
        }).collect())
    }

    pub fn new(curve: CornerCurve) -> Self {
        Self { inner: HitRegistry::new(curve) }
    }

    pub fn corner_curve(&self) -> CornerCurve {
        self.inner.corner_curve()
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub(crate) fn set_transform_bands(&mut self, bands: Vec<TransformClipBand>, transforms: &TransformTree) {
        self.inner.set_transform_bands(bands, transforms);
    }

    pub fn set_transform_offsets(&mut self, offsets: &[(TransformId, [f32; 2])]) -> bool {
        self.inner.set_transform_offsets(offsets)
    }

    pub fn transform_offset(&self, id: TransformId) -> Option<[f32; 2]> {
        self.inner.transform_offset(id)
    }

    pub fn transform_offsets(&self) -> &[(TransformId, [f32; 2])] {
        self.inner.transform_offsets()
    }

    pub fn push(
        &mut self,
        rect: Rect,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        owner: O,
        target: T,
    ) -> NodeId {
        self.inner.push(rect, opaque, scroll_id, RoutedHit { owner, target })
    }

    pub fn push_shaped(
        &mut self,
        rect: Rect,
        shape: HitShape,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        owner: O,
        target: T,
    ) -> NodeId {
        self.inner.push_entry(
            rect,
            shape.to_shape_kind(),
            Radii::ZERO,
            CursorIcon::Default,
            opaque,
            scroll_id,
            ScrollViewportMark::None,
            RoutedHit { owner, target },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_shaped_cursor(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: CursorIcon,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        owner: O,
        target: T,
    ) -> NodeId {
        self.inner.push_entry(
            rect,
            shape,
            radii,
            cursor,
            opaque,
            scroll_id,
            ScrollViewportMark::None,
            RoutedHit { owner, target },
        )
    }

    pub fn push_scroll_viewport(
        &mut self,
        rect: Rect,
        scroll_id: ScrollId,
        owner: O,
        target: T,
    ) -> NodeId {
        self.inner.push_scroll_viewport(rect, scroll_id, RoutedHit { owner, target })
    }

    pub fn set_pointer_filter(&mut self, id: NodeId, filter: HitPointerFilter) {
        self.inner.set_pointer_filter(id, filter);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn splice_entries(
        &mut self,
        entries: &[HitEntry<T>],
        owners: &[O],
        parent_index: impl Fn(usize) -> usize,
        offset: [f32; 2],
        scroll_offset: ScrollOffset,
        mut fallback_owner: impl FnMut(&T) -> O,
        bind_surface: impl Fn(SurfaceSlot) -> Option<SurfaceId>,
    ) where
        T: Clone,
        O: Clone,
    {
        let [dx, dy] = offset;
        let mut slot_cache: [Option<(SurfaceSlot, Option<SurfaceId>)>; 4] = [None; 4];
        let mut slot_count = 0usize;
        let mut resolve_slot = |slot: SurfaceSlot| -> Option<SurfaceId> {
            if let Some(&(_, id)) = slot_cache[..slot_count].iter().flatten().find(|&&(c, _)| c == slot) { return id; }
            let id = bind_surface(slot);
            if slot_count < slot_cache.len() { slot_cache[slot_count] = Some((slot, id)); slot_count += 1; }
            id
        };
        for (idx, entry) in entries.iter().enumerate() {
            let rect = entry.rect.translate(dx, dy);
            let scroll_id = entry.scroll_id.map(|s| scroll_offset.rebase(s));
            let target = entry.target.clone();
            let owner = owners.get(idx).cloned().unwrap_or_else(|| fallback_owner(&target));
            let routed = RoutedHit { owner, target };
            let id = self.inner.push_entry(
                rect,
                entry.shape,
                entry.radii,
                entry.cursor,
                entry.opaque,
                scroll_id,
                entry.scroll_viewport,
                routed,
            );
            let index = self.inner.len() - 1;
            self.inner.parents[index] = entry.parent.map(&parent_index);
            self.inner.targeting[index] = entry.targeting;
            self.inner.surfaces[index] = entry.surface.and_then(&mut resolve_slot);
            self.inner.steers[index] = entry.steer;
            if let Some(mask) = entry.mask.clone() { self.inner.regions.set_mask(id, mask); }
            if let Some(part) = entry.window_part { self.inner.regions.set_window_part(id, part); }
            if entry.pointer_filter != HitPointerFilter::All {
                self.inner.regions.set_pointer_filter(id, entry.pointer_filter);
            }
            if entry.exclusive_touch {
                self.inner.regions.set_exclusive_touch(id);
            }
        }
    }

    pub(crate) fn block_content(&mut self, rect: Rect, owner: O, target: T) {
        self.inner.push(rect, true, None, RoutedHit { owner, target });
        self.inner.mark_last(HitTargeting::BlockContent);
    }

    pub fn resolve_press<'a>(&'a self, point: [f32; 2], scrolls: &'a [ScrollHitOffset], source: Option<crate::PointerSource>) -> ResolvedPress<'a, T, O> {
        self.resolve_press_excluding(point, scrolls, source, |_| false)
    }

    pub fn resolve_press_excluding<'a>(
        &'a self, point: [f32; 2], scrolls: &'a [ScrollHitOffset], source: Option<crate::PointerSource>, mut exclude: impl FnMut(&RoutedHit<T, O>) -> bool,
    ) -> ResolvedPress<'a, T, O> {
        let (blocked, entry) = self.inner.walk_hits(point, scrolls, source, |i, r, c, dy| (!exclude(&self.inner.targets[i])).then_some((i, r, c, dy)));
        let (kind, index, rect, cursor, surface, steer) = match entry {
            Some((i, rect, cursor, _)) => (PressHitKind::Control, Some(i), rect, Some(cursor.for_source(source)), self.inner.surfaces[i], self.inner.steers[i]),
            None => (if blocked { PressHitKind::Blocker } else { PressHitKind::Canvas }, None, Rect::ZERO, None, None, None),
        };
        ResolvedPress { hits: self, scrolls, surfaces: &[], allow_surface_dismiss: true, popup_state: ctk_scene::PopupPressState::NONE, live_adjustment: false, kind, index, rect, cursor, surface, steer }
    }

    pub fn surface_of(&self, target: &T) -> Option<SurfaceId> where T: PartialEq {
        self.inner.targets.iter().zip(&self.inner.surfaces).rev().find_map(|(hit, &s)| (&hit.target == target).then_some(s).flatten())
    }

    pub fn steer_of(&self, target: &T) -> Option<ctk_scene::SteerKey> where T: PartialEq {
        self.inner.targets.iter().zip(&self.inner.steers).rev().find_map(|(hit, &steer)| if &hit.target == target { steer?.steer() } else { None }).map(|steer| steer.key)
    }

    pub fn hit_path<'a>(&'a self, point: [f32; 2], scrolls: &'a [ScrollHitOffset]) -> impl Iterator<Item = (&'a RoutedHit<T, O>, Rect)> + 'a {
        self.hit_path_for(point, scrolls, None)
    }

    pub fn hit_path_for<'a>(&'a self, point: [f32; 2], scrolls: &'a [ScrollHitOffset], source: Option<crate::PointerSource>)
        -> impl Iterator<Item = (&'a RoutedHit<T, O>, Rect)> + 'a {
        self.hit_path_entries_for(point, scrolls, source).map(|(_, hit, rect, _, _)| (hit, rect))
    }

    fn path_entries_from<'a>(
        &'a self,
        start: Option<(usize, Rect)>,
        scrolls: &'a [ScrollHitOffset],
    ) -> impl Iterator<Item = (usize, &'a RoutedHit<T, O>, Rect, Option<ScrollId>, ScrollViewportMark)> + 'a {
        let mut next = start;
        std::iter::from_fn(move || {
            let (index, rect) = next.take()?;
            let region = &self.inner.regions.iter().as_slice()[index];
            let vp = self.inner.scroll_viewports[index];
            if let Some(parent_index) = self.inner.parents[index] {
                let parent_region = &self.inner.regions.iter().as_slice()[parent_index];
                let bounds = parent_region.scroll_id
                    .filter(|_| !self.inner.scroll_viewports[parent_index].is_viewport())
                    .and_then(|id| scrolls.iter().find(|offset| offset.scroll_id == id))
                    .map_or(parent_region.rect, |offset| offset.shift(parent_region.rect));
                next = Some((parent_index, bounds));
            }
            Some((index, &self.inner.targets[index], rect, region.scroll_id, vp))
        })
    }

    pub(crate) fn hit_path_entries_for<'a>(&'a self, point: [f32; 2], scrolls: &'a [ScrollHitOffset], source: Option<crate::PointerSource>)
        -> impl Iterator<Item = (usize, &'a RoutedHit<T, O>, Rect, Option<ScrollId>, ScrollViewportMark)> + 'a {
        let entry = self.inner.resolve_entry(point, scrolls, source);
        self.path_entries_from(entry.map(|(index, rect, _, _)| (index, rect)), scrolls)
    }

    pub(crate) fn has_overflowing_viewport_for(&self, scroll_id: ScrollId) -> bool {
        self.inner.regions.iter().zip(&self.inner.scroll_viewports)
            .any(|(region, &vp)| vp.is_overflowing() && region.scroll_id == Some(scroll_id))
    }

    pub fn caption_at(&self, point: [f32; 2], scrolls: &[ScrollHitOffset], source: Option<crate::PointerSource>) -> bool {
        self.inner.hit_test_scrolled_with(point, scrolls, source, |id, _, _, _, _| self.inner.regions.index_of(id))
            .is_some_and(|index| self.inner.regions.iter().as_slice()[index].window_part == Some(ctk_scene::WindowPart::Caption))
    }

    pub fn exclusive_touch_at(&self, point: [f32; 2], scrolls: &[ScrollHitOffset], source: Option<crate::PointerSource>) -> bool {
        self.inner.hit_test_scrolled_with(point, scrolls, source, |id, _, _, _, _| self.inner.regions.index_of(id))
            .is_some_and(|index| self.inner.regions.iter().as_slice()[index].exclusive_touch)
    }

    pub fn caption_beneath(&self, point: [f32; 2]) -> bool {
        self.inner.regions.iter().any(|r| r.window_part == Some(ctk_scene::WindowPart::Caption) && r.contains(point, self.inner.corner_curve()))
    }

    pub fn hit_test_owned(&self, point: [f32; 2]) -> Option<(NodeId, O, &T, Rect)>
    where
        O: Clone,
    {
        self.inner
            .hit_test(point)
            .map(|(node, r, rect, _)| (node, r.owner.clone(), &r.target, rect))
    }

    pub fn hit_test_owned_for(&self, point: [f32; 2], source: crate::PointerSource) -> Option<(NodeId, O, &T, Rect)>
    where
        O: Clone,
    {
        self.inner
            .hit_test_scrolled_with(point, &[], Some(source), |node, r, rect, _, _| {
                Some((node, r.owner.clone(), &r.target, rect))
            })
    }

    pub fn hit_test_owned_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(NodeId, O, &T, Rect)>
    where
        O: Clone,
    {
        self.hit_test_scrolled_with(point, scrolls, |node, owner, target, rect, _| {
            Some((node, owner.clone(), target, rect))
        })
    }

    pub fn cursor_at(&self, point: [f32; 2], scrolls: &[ScrollHitOffset]) -> Option<CursorIcon> {
        self.hit_and_cursor(point, scrolls, None).map(|(_, _, cursor)| cursor)
    }

    pub fn hit_test(&self, point: [f32; 2]) -> Option<(NodeId, &T, Rect)> {
        self.inner.hit_test(point).map(|(node, r, rect, _)| (node, &r.target, rect))
    }

    pub fn hit_test_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(NodeId, &T, Rect)> {
        self.hit_test_scrolled_with(point, scrolls, |node, _, target, rect, _| {
            Some((node, target, rect))
        })
    }

    pub fn hit_test_matching<'a, R>(
        &'a self,
        point: [f32; 2],
        mut f: impl FnMut(&'a Rect, &'a O, &'a T) -> Option<R>,
    ) -> Option<R> {
        let regions = self.inner.regions.iter().as_slice();
        self.inner
            .walk_hits(point, &[], None, |index, _, _, _| {
                let hit = &self.inner.targets[index];
                f(&regions[index].rect, &hit.owner, &hit.target)
            })
            .1
    }

    pub fn hit_test_scrolled_with<'a, R>(
        &'a self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        mut map: impl FnMut(NodeId, &'a O, &'a T, Rect, f32) -> Option<R>,
    ) -> Option<R> {
        self.inner.hit_test_scrolled_with(point, scrolls, None, |node, r, rect, _, dy| {
            map(node, &r.owner, &r.target, rect, dy)
        })
    }

    pub fn routed_hit_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(RoutedHit<T, O>, Rect)>
    where
        T: Clone,
        O: Clone,
    {
        self.hit_test_owned_scrolled(point, scrolls)
            .map(|(_, owner, target, rect)| (RoutedHit { owner, target: target.clone() }, rect))
    }

    pub(crate) fn hit_and_cursor(&self, point: [f32; 2], scrolls: &[ScrollHitOffset], source: Option<crate::PointerSource>) -> Option<(&RoutedHit<T, O>, Rect, CursorIcon)> {
        self.inner.hit_test_scrolled_with(point, scrolls, source, |_, hit, rect, cursor, _| Some((hit, rect, cursor.for_source(source))))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rect, &T)> {
        self.inner.iter().map(|(r, h)| (r, &h.target))
    }

    pub fn iter_owned(&self) -> impl Iterator<Item = (&Rect, &O, &T)> {
        self.inner.iter().map(|(r, h)| (r, &h.owner, &h.target))
    }

    pub(crate) fn declared_cursor(&self, owner: &O, target: &T, source: crate::PointerSource) -> Option<CursorIcon>
    where
        O: PartialEq,
        T: PartialEq,
    {
        self.inner.targets.iter().zip(&self.inner.cursors).rev()
            .find_map(|(hit, cursor)| (&hit.owner == owner && &hit.target == target).then(|| cursor.for_source(Some(source))))
    }

    pub fn contains_owned_target(&self, owner: &O, target: &T) -> bool
    where
        O: PartialEq,
        T: PartialEq,
    {
        self.inner.targets.iter().any(|h| &h.owner == owner && &h.target == target)
    }

    pub fn iter_entries(&self) -> impl Iterator<Item = (&Rect, Option<ScrollId>, &O, &T)> {
        self.inner.iter_entries().map(|(r, sid, h)| (r, sid, &h.owner, &h.target))
    }

    pub fn rect_of(&self, scrolls: &[ScrollHitOffset], target: &T) -> Option<Rect> where T: PartialEq {
        self.visible_rect(scrolls, |hit| hit == target)
    }

    pub(crate) fn target_bounds(
        &self, scrolls: &[ScrollHitOffset], owner: &O, target: &T, prev: Rect,
    ) -> Option<(Rect, Option<HitMask>)>
    where
        O: PartialEq,
        T: PartialEq,
    {
        let mut best: Option<(f32, Rect, Option<HitMask>)> = None;
        for (index, (region, (hit, targeting))) in self.inner.regions.iter().zip(self.inner.targets.iter().zip(&self.inner.targeting)).enumerate() {
            if !targeting.targets(true) || &hit.owner != owner || &hit.target != target { continue; }
            let banded = !self.inner.transform_bands.is_empty() && self.inner.index_has_layout_band(index);
            let base = if banded { self.inner.base_rect_at(index).unwrap_or(region.rect) } else { region.rect };
            let scrolled = match region.scroll_id.and_then(|id| scrolls.iter().find(|s| s.scroll_id == id)) {
                Some(offset) => offset.shift(base).intersect(offset.viewport_rect),
                None => base,
            };
            let rect = if banded {
                apply_transform_bands(scrolled, index, &self.inner.transform_bands, |tx| self.inner.band_offset(tx))
            } else {
                scrolled
            };
            if rect.is_empty() { continue; }
            if rect == prev { return Some((rect, region.mask.clone())); }
            let dist = (rect.x - prev.x).hypot(rect.y - prev.y);
            if best.as_ref().is_none_or(|(d, _, _)| dist < *d) { best = Some((dist, rect, region.mask.clone())); }
        }
        best.map(|(_, rect, mask)| (rect, mask))
    }

    pub fn visible_rect(&self, scrolls: &[ScrollHitOffset], pred: impl Fn(&T) -> bool) -> Option<Rect> {
        self.find_placed(scrolls, pred, |rect, viewport| rect.intersect(viewport))
    }

    pub fn whole_rect_of(&self, scrolls: &[ScrollHitOffset], target: &T) -> Option<Rect> where T: PartialEq {
        self.find_placed(scrolls, |hit| hit == target, |rect, _| rect)
    }

    fn find_placed(&self, scrolls: &[ScrollHitOffset], pred: impl Fn(&T) -> bool, within: impl Fn(Rect, Rect) -> Rect) -> Option<Rect> {
        self.inner.regions.iter().zip(self.inner.targets.iter().zip(&self.inner.targeting)).enumerate().find_map(|(index, (region, (hit, targeting)))| {
            if !targeting.targets(true) || !pred(&hit.target) { return None; }
            let banded = !self.inner.transform_bands.is_empty() && self.inner.index_has_layout_band(index);
            let base = if banded { self.inner.base_rect_at(index).unwrap_or(region.rect) } else { region.rect };
            let scrolled = match region.scroll_id.and_then(|id| scrolls.iter().find(|s| s.scroll_id == id)) {
                Some(offset) => within(offset.shift(base), offset.viewport_rect),
                None => base,
            };
            let rect = if banded {
                self.inner.transform_bands.iter().filter(|band| !band.point_only && band.contains(index)).fold(scrolled, |rect, band| {
                    let [x, y] = self.inner.band_offset(band.transform);
                    let [sx, sy] = band.scale;
                    let moved = Rect::new(rect.x * sx + x, rect.y * sy + y, rect.width * sx, rect.height * sy);
                    match band.clip {
                        Some(clip) => within(moved, clip.rect),
                        None => moved,
                    }
                })
            } else {
                scrolled
            };
            (!rect.is_empty()).then_some(rect)
        })
    }

    pub fn find_rect(&self, pred: impl Fn(&T) -> bool) -> Option<Rect> {
        self.inner.iter().find_map(|(r, h)| pred(&h.target).then_some(*r))
    }

    pub fn find_map<R>(&self, f: impl Fn(&T) -> Option<R>) -> Option<R> {
        self.inner.targets.iter().find_map(|h| f(&h.target))
    }

    pub fn to_hit_test_regions(&self) -> HitTestRegions {
        self.inner.to_hit_test_regions(|id| id)
    }

    pub fn stamp_finger_allowed(
        &self,
        regions: &mut HitTestRegions,
        scrolls: &ScrollBindings<RoutedHit<T, O>>,
        preferences_open: bool,
        allow: impl Fn(&T) -> bool,
        adjusts: impl Fn(&T) -> bool,
    ) {
        regions.7 = preferences_open;
        for (id, _, built) in std::sync::Arc::make_mut(&mut regions.6) {
            if let Some((_, b)) = scrolls.iter().find(|(_, b)| b.scroll_id == *id) {
                *built = b.axis.vector(b.built_offset_y);
            }
        }
        let slice = std::sync::Arc::make_mut(&mut regions.0);
        for (region, (&targeting, hit)) in slice.iter_mut().zip(
            self.inner.targeting.iter().zip(&self.inner.targets).filter(|(t, _)| **t != HitTargeting::Never)
        ) {
            region.allow_finger = targeting.targets(false) && allow(&hit.target);
            region.live_adjustment = adjusts(&hit.target);
        }
    }
}

pub struct ResolvedPress<'a, T, O> {
    hits: &'a OwnedHits<T, O>, scrolls: &'a [ScrollHitOffset], surfaces: &'a [ctk_scene::SurfaceEntry],
    allow_surface_dismiss: bool, popup_state: ctk_scene::PopupPressState, live_adjustment: bool, kind: PressHitKind,
    index: Option<usize>, rect: Rect, cursor: Option<CursorIcon>, surface: Option<SurfaceId>, steer: Option<HitSteer>,
}

impl<T, O> Clone for ResolvedPress<'_, T, O> {
    fn clone(&self) -> Self {
        Self { popup_state: self.popup_state.clone(), ..*self }
    }
}

impl<'a, T, O> ResolvedPress<'a, T, O> {
    pub fn with_surfaces(mut self, surfaces: &'a [ctk_scene::SurfaceEntry], allow_dismiss: bool) -> Self { self.surfaces = surfaces; self.allow_surface_dismiss = allow_dismiss; self }
    pub fn with_popup_state(mut self, state: ctk_scene::PopupPressState) -> Self { self.popup_state = state; self }
    pub fn with_live_adjustment(mut self, live: bool) -> Self { self.live_adjustment = live; self }
    pub(crate) fn hits(&self) -> &'a OwnedHits<T, O> { self.hits }
    pub(crate) fn scrolls(&self) -> &'a [ScrollHitOffset] { self.scrolls }
    pub fn surfaces(&self) -> &'a [ctk_scene::SurfaceEntry] { self.surfaces }
    pub fn allows_surface_dismiss(&self) -> bool { self.allow_surface_dismiss }
    pub fn popup_state(&self) -> &ctk_scene::PopupPressState { &self.popup_state }
    pub fn is_live_adjustment(&self) -> bool { self.live_adjustment }
    pub fn kind(&self) -> PressHitKind { self.kind }
    pub fn surface(&self) -> Option<SurfaceId> { self.surface }
    pub fn steer(&self) -> Option<SteerTarget> { self.steer.and_then(HitSteer::steer) }
    pub fn popup_trigger(&self) -> Option<crate::PopupTrigger> { self.steer.and_then(HitSteer::trigger) }
    pub fn hit(&self) -> Option<(&'a RoutedHit<T, O>, Rect)> { self.index.map(|i| (&self.hits.inner.targets[i], self.rect)) }
    pub fn hit_and_cursor(&self) -> Option<(&'a RoutedHit<T, O>, Rect, CursorIcon)> { self.index.zip(self.cursor).map(|(i, c)| (&self.hits.inner.targets[i], self.rect, c)) }
    pub fn is_caption(&self) -> bool { self.index.is_some_and(|i| self.hits.inner.regions.iter().as_slice()[i].window_part == Some(ctk_scene::WindowPart::Caption)) }
    pub fn path(&self) -> impl Iterator<Item = (&'a RoutedHit<T, O>, Rect)> + 'a {
        self.hits.path_entries_from(self.index.map(|i| (i, self.rect)), self.scrolls).map(|(_, hit, rect, _, _)| (hit, rect))
    }
}
