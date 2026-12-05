use std::collections::HashMap;
use crate::motion::DirectScrollTarget;
use ctk_scene::{
    CursorIcon, HitMask, HitRegionBuilder, HitTestRegions, NodeId, Radii, Rect, ScrollId, ScrollOffset,
    ShapeKind,
};

use crate::dispatch::PointerPhase;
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

pub fn in_scroll_hit_range(screen_y: f32, height: f32, viewport: Rect) -> bool {
    screen_y + height >= viewport.y - SCROLL_HIT_OVERSCAN_PX
        && screen_y <= viewport.max_y() + SCROLL_HIT_OVERSCAN_PX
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

#[derive(Clone, Copy, Debug)]
pub struct ScrollHitOffset {
    pub scroll_id: ScrollId,
    pub viewport_rect: Rect,
    pub delta_y: f32,
}

pub fn fill_scroll_hit_offsets<'a>(
    scrolls: impl IntoIterator<Item = (&'a ScrollAreaKey, &'a ScrollBinding)>,
    mut built_offset: impl FnMut(ScrollAreaKey) -> f32,
    mut current_offset: impl FnMut(ScrollAreaKey) -> f32,
    out: &mut Vec<ScrollHitOffset>,
) {
    out.clear();
    out.extend(scrolls.into_iter().map(|(&key, binding)| {
        let built = built_offset(key);
        let current = current_offset(key).clamp(0.0, binding.max_scroll_y);
        ScrollHitOffset {
            scroll_id: binding.scroll_id,
            viewport_rect: binding.viewport_rect,
            delta_y: built - current,
        }
    }));
}

pub fn live_scroll_hit_offsets<'a>(
    scrolls: impl IntoIterator<Item = (&'a ScrollAreaKey, &'a ScrollBinding)>,
    built_offset: impl FnMut(ScrollAreaKey) -> f32,
    current_offset: impl FnMut(ScrollAreaKey) -> f32,
) -> Vec<ScrollHitOffset> {
    let mut out = Vec::new();
    fill_scroll_hit_offsets(scrolls, built_offset, current_offset, &mut out);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HitEntry<T> {
    pub(crate) rect: Rect,
    pub(crate) shape: ShapeKind,
    pub(crate) radii: Radii,
    pub(crate) mask: Option<HitMask>,
    pub(crate) cursor: CursorIcon,
    pub(crate) opaque: bool,
    pub(crate) scroll_id: Option<ScrollId>,
    pub(crate) scroll_viewport: bool,
    pub(crate) target: T,
}

#[derive(Clone, Debug)]
pub struct HitRegistry<T> {
    regions: HitRegionBuilder,
    cursors: Vec<CursorIcon>,
    scroll_viewports: Vec<bool>,
    targets: Vec<T>,
}

impl<T> Default for HitRegistry<T> {
    fn default() -> Self {
        Self {
            regions: HitRegionBuilder::new(),
            cursors: Vec::new(),
            scroll_viewports: Vec::new(),
            targets: Vec::new(),
        }
    }
}

impl<T> HitRegistry<T> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.regions.clear();
        self.cursors.clear();
        self.scroll_viewports.clear();
        self.targets.clear();
    }

    pub(crate) fn len(&self) -> usize {
        self.targets.len()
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
        self.push_entry(
            rect,
            ShapeKind::Squircle,
            Radii::ZERO,
            CursorIcon::Default,
            opaque,
            scroll_id,
            false,
            target,
        )
    }

    pub fn push_cursor(
        &mut self,
        rect: Rect,
        cursor: CursorIcon,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_entry(
            rect,
            ShapeKind::Squircle,
            Radii::ZERO,
            cursor,
            opaque,
            scroll_id,
            false,
            target,
        )
    }

    pub fn push_circle(
        &mut self,
        rect: Rect,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_entry(
            rect,
            ShapeKind::Circle,
            Radii::ZERO,
            CursorIcon::Default,
            opaque,
            scroll_id,
            false,
            target,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_shaped(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: CursorIcon,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_entry(rect, shape, radii, cursor, opaque, scroll_id, false, target)
    }

    pub fn push_masked(&mut self, rect: Rect, mask: HitMask, cursor: CursorIcon, scroll_id: Option<ScrollId>, target: T) -> NodeId {
        let id = self.push_shaped(rect, ShapeKind::Circle, Radii::ZERO, cursor, true, scroll_id, target);
        self.regions.set_mask(id, mask);
        id
    }

    pub fn push_scroll_viewport(&mut self, rect: Rect, scroll_id: ScrollId, target: T) -> NodeId {
        self.push_entry(
            rect,
            ShapeKind::Squircle,
            Radii::ZERO,
            CursorIcon::Default,
            true,
            Some(scroll_id),
            true,
            target,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn push_entry(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: CursorIcon,
        opaque: bool,
        scroll_id: Option<ScrollId>,
        scroll_viewport: bool,
        target: T,
    ) -> NodeId {
        let id = self.regions.push_shaped(rect, shape, radii, opaque, scroll_id);
        self.cursors.push(cursor);
        self.scroll_viewports.push(scroll_viewport);
        self.targets.push(target);
        id
    }

    pub(crate) fn drain_entries(&mut self) -> Vec<HitEntry<T>> {
        let regions = self.regions.drain();
        let cursors = std::mem::take(&mut self.cursors);
        let scroll_viewports = std::mem::take(&mut self.scroll_viewports);
        let targets = std::mem::take(&mut self.targets);
        regions
            .into_iter()
            .zip(cursors)
            .zip(scroll_viewports)
            .zip(targets)
            .map(|(((r, cursor), scroll_viewport), target)| HitEntry {
                rect: r.rect,
                shape: r.shape,
                radii: r.radii,
                mask: r.mask,
                cursor,
                opaque: r.opaque,
                scroll_id: r.scroll_id,
                scroll_viewport,
                target,
            })
            .collect()
    }

    fn hit_test(&self, point: [f32; 2]) -> Option<(NodeId, &T, Rect, CursorIcon)> {
        self.hit_test_with(point, |id, rect, cursor, t| Some((id, t, *rect, cursor)))
    }

    fn hit_test_with<'a, R>(
        &'a self,
        point: [f32; 2],
        mut f: impl FnMut(NodeId, &'a Rect, CursorIcon, &'a T) -> Option<R>,
    ) -> Option<R> {
        self.regions
            .iter()
            .zip(self.cursors.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|((r, &cursor), t)| r.contains(point).then(|| f(r.id, &r.rect, cursor, t))?)
    }

    fn hit_test_scrolled_with<'a, R>(
        &'a self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        mut map: impl FnMut(NodeId, &'a T, Rect, CursorIcon, f32) -> Option<R>,
    ) -> Option<R> {
        self.regions
            .iter()
            .zip(self.cursors.iter())
            .zip(self.scroll_viewports.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|(((r, &cursor), &is_vp), t)| {
                let (rect, delta_y) = if !is_vp
                    && let Some(sid) = r.scroll_id
                    && let Some(off) = scrolls.iter().find(|s| s.scroll_id == sid)
                {
                    if !off.viewport_rect.contains(point) {
                        return None;
                    }
                    (r.rect.translate(0.0, off.delta_y), off.delta_y)
                } else {
                    (r.rect, 0.0)
                };
                r.contains_at(rect, point)
                    .then(|| map(r.id, t, rect, cursor, delta_y))?
            })
    }

    fn hit_test_scroll_viewport<'a, R>(
        &'a self,
        point: [f32; 2],
        mut match_vp: impl FnMut(&'a T, ScrollId, Rect) -> Option<(f32, R)>,
    ) -> Option<R> {
        self.regions
            .iter()
            .zip(self.scroll_viewports.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|((r, &is_vp), t)| {
                if !is_vp || !r.rect.contains(point) {
                    return None;
                }
                let (max_scroll_y, value) = match_vp(t, r.scroll_id?, r.rect)?;
                (max_scroll_y > MIN_SCROLLABLE_EXTENT).then_some(value)
            })
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rect, &T)> {
        self.regions.iter().zip(self.targets.iter()).map(|(r, t)| (&r.rect, t))
    }

    pub fn iter_entries(&self) -> impl Iterator<Item = (&Rect, Option<ScrollId>, &T)> {
        self.regions.iter().zip(self.targets.iter()).map(|(r, t)| (&r.rect, r.scroll_id, t))
    }

    fn to_hit_test_regions(&self) -> HitTestRegions {
        let viewports: Vec<(ScrollId, Rect)> = self
            .regions
            .iter()
            .zip(self.scroll_viewports.iter())
            .filter_map(|(r, &is_vp)| is_vp.then_some(r.scroll_id).flatten().map(|s| (s, r.rect)))
            .collect();
        let clipped = self
            .regions
            .iter()
            .zip(self.scroll_viewports.iter())
            .filter_map(|(r, &is_vp)| {
                let mut region = *r;
                if !is_vp
                    && let Some(sid) = region.scroll_id
                    && let Some((_, vp)) = viewports.iter().rev().find(|(id, _)| *id == sid)
                {
                    let isect = region.rect.intersect(*vp);
                    if isect.is_empty() {
                        return None;
                    }
                    region.rect = isect;
                }
                Some(region)
            })
            .collect();
        HitTestRegions::from_vec(clipped)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutedHit<T, O> {
    pub owner: O,
    pub target: T,
}

#[derive(Clone, Debug)]
pub struct OwnedHits<T, O> {
    inner: HitRegistry<RoutedHit<T, O>>,
}

impl<T, O> Default for OwnedHits<T, O> {
    fn default() -> Self {
        Self { inner: HitRegistry::new() }
    }
}

impl<T, O> OwnedHits<T, O> {
    pub fn direct_scroll_targets(
        &self,
        scrolls: &HashMap<ScrollAreaKey, ScrollBinding>,
        mut extract: impl FnMut(&T) -> Option<(ScrollAreaKey, f32)>,
        mut offset_of: impl FnMut(ScrollAreaKey) -> f32,
    ) -> Vec<DirectScrollTarget> {
        self.iter()
            .filter_map(|(rect, target)| {
                let (key, max_scroll_y) = extract(target)?;
                if max_scroll_y <= MIN_SCROLLABLE_EXTENT {
                    return None;
                }
                let binding = scrolls.get(&key)?;
                Some(DirectScrollTarget {
                    key,
                    scroll_id: binding.scroll_id,
                    viewport_rect: *rect,
                    offset_y: offset_of(key).clamp(0.0, max_scroll_y),
                    max_scroll_y,
                })
            })
            .collect()
    }

    pub fn new() -> Self {
        Self::default()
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
            false,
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
            false,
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

    pub(crate) fn splice_entries(
        &mut self,
        entries: &[HitEntry<T>],
        owners: &[O],
        offset: [f32; 2],
        scroll_offset: ScrollOffset,
        mut fallback_owner: impl FnMut(&T) -> O,
    ) where
        T: Clone,
        O: Clone,
    {
        let [dx, dy] = offset;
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
            if let Some(mask) = entry.mask { self.inner.regions.set_mask(id, mask); }
        }
    }

    pub fn hit_test_owned(&self, point: [f32; 2]) -> Option<(NodeId, O, &T, Rect)>
    where
        O: Clone,
    {
        self.inner
            .hit_test(point)
            .map(|(node, r, rect, _)| (node, r.owner.clone(), &r.target, rect))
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
        self.inner
            .hit_test_scrolled_with(point, scrolls, |_, _, _, cursor, _| Some(cursor))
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
        self.inner.hit_test_with(point, |_, rect, _, r| f(rect, &r.owner, &r.target))
    }

    pub fn hit_test_scrolled_with<'a, R>(
        &'a self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        mut map: impl FnMut(NodeId, &'a O, &'a T, Rect, f32) -> Option<R>,
    ) -> Option<R> {
        self.inner.hit_test_scrolled_with(point, scrolls, |node, r, rect, _, dy| {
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

    pub fn pointer_hit_scrolled(
        &self,
        phase: PointerPhase,
        point: [f32; 2],
        has_capture: bool,
        scrolls: &[ScrollHitOffset],
        hit_for_down: Option<(RoutedHit<T, O>, Rect)>,
    ) -> Option<(RoutedHit<T, O>, Rect)>
    where
        T: Clone,
        O: Clone,
    {
        match phase {
            PointerPhase::Down => hit_for_down,
            PointerPhase::Move | PointerPhase::Up if has_capture => {
                self.routed_hit_scrolled(point, scrolls)
            }
            _ => None,
        }
    }

    pub fn hit_test_scroll_viewport<'a, R>(
        &'a self,
        point: [f32; 2],
        mut match_vp: impl FnMut(&'a O, &'a T, ScrollId, Rect) -> Option<(f32, R)>,
    ) -> Option<R> {
        self.inner
            .hit_test_scroll_viewport(point, |r, sid, rect| match_vp(&r.owner, &r.target, sid, rect))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rect, &T)> {
        self.inner.iter().map(|(r, h)| (r, &h.target))
    }

    pub fn iter_owned(&self) -> impl Iterator<Item = (&Rect, &O, &T)> {
        self.inner.iter().map(|(r, h)| (r, &h.owner, &h.target))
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

    pub fn visible_rect(&self, scrolls: &[ScrollHitOffset], pred: impl Fn(&T) -> bool) -> Option<Rect> {
        self.iter_entries().find_map(|(rect, scroll, _, target)| {
            if !pred(target) { return None; }
            let rect = match scroll.and_then(|id| scrolls.iter().find(|s| s.scroll_id == id)) {
                Some(offset) => rect.translate(0.0, offset.delta_y).intersect(offset.viewport_rect),
                None => *rect,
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
        self.inner.to_hit_test_regions()
    }
}
