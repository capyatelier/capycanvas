use ctk_scene::{HitRegion, HitTestRegions, NodeId, Rect, ScrollId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HitShape {
    #[default]
    Rect,
    Circle,
}

pub const MIN_SCROLLABLE_EXTENT: f32 = 0.5;
pub const SCROLL_HIT_OVERSCAN_PX: f32 = 64.0;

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

#[derive(Clone, Debug, PartialEq)]
pub struct HitEntry<T> {
    pub rect: Rect,
    pub shape: HitShape,
    pub blocks_canvas: bool,
    pub scroll_id: Option<ScrollId>,
    pub target: T,
}

pub fn circle_contains(rect: Rect, point: [f32; 2]) -> bool {
    [
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        point[0],
        point[1],
    ]
    .into_iter()
    .all(f32::is_finite)
        && rect.width > 0.0
        && rect.height > 0.0
        && (point[0] - rect.x - rect.width * 0.5).hypot(point[1] - rect.y - rect.height * 0.5)
            <= rect.width.min(rect.height) * 0.5
}

#[derive(Clone, Debug)]
pub struct HitRegistry<T> {
    regions: Vec<HitRegion>,
    shapes: Vec<HitShape>,
    targets: Vec<T>,
}

impl<T> Default for HitRegistry<T> {
    fn default() -> Self {
        Self {
            regions: Vec::new(),
            shapes: Vec::new(),
            targets: Vec::new(),
        }
    }
}

impl<T> HitRegistry<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.regions.clear();
        self.shapes.clear();
        self.targets.clear();
    }

    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn push(
        &mut self,
        rect: Rect,
        blocks_canvas: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_shaped(rect, HitShape::Rect, blocks_canvas, scroll_id, target)
    }

    pub fn push_circle(
        &mut self,
        rect: Rect,
        blocks_canvas: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        self.push_shaped(rect, HitShape::Circle, blocks_canvas, scroll_id, target)
    }

    pub fn push_shaped(
        &mut self,
        rect: Rect,
        shape: HitShape,
        blocks_canvas: bool,
        scroll_id: Option<ScrollId>,
        target: T,
    ) -> NodeId {
        let id = NodeId((self.targets.len() + 1) as u32);
        self.regions.push(HitRegion {
            id,
            rect,
            blocks_canvas,
            scroll_id,
        });
        self.shapes.push(shape);
        self.targets.push(target);
        id
    }

    pub fn extend_entries(&mut self, entries: impl IntoIterator<Item = HitEntry<T>>) {
        for entry in entries {
            self.push_shaped(
                entry.rect,
                entry.shape,
                entry.blocks_canvas,
                entry.scroll_id,
                entry.target,
            );
        }
    }

    pub fn drain_entries(&mut self) -> Vec<HitEntry<T>> {
        let regions = std::mem::take(&mut self.regions);
        let shapes = std::mem::take(&mut self.shapes);
        let targets = std::mem::take(&mut self.targets);
        regions
            .into_iter()
            .zip(shapes)
            .zip(targets)
            .map(|((r, shape), target)| HitEntry {
                rect: r.rect,
                shape,
                blocks_canvas: r.blocks_canvas,
                scroll_id: r.scroll_id,
                target,
            })
            .collect()
    }

    pub fn lookup(&self, id: NodeId) -> Option<&T> {
        let idx = id.0.checked_sub(1)? as usize;
        self.targets.get(idx)
    }

    pub fn hit_test(&self, point: [f32; 2]) -> Option<(NodeId, &T, Rect)> {
        self.regions
            .iter()
            .zip(self.shapes.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|((r, shape), t)| {
                if !r.rect.contains(point) {
                    return None;
                }
                if *shape == HitShape::Circle && !circle_contains(r.rect, point) {
                    return None;
                }
                Some((r.id, t, r.rect))
            })
    }

    pub fn hit_test_matching<'a, R>(
        &'a self,
        point: [f32; 2],
        mut f: impl FnMut(&'a Rect, &'a T) -> Option<R>,
    ) -> Option<R> {
        self.regions
            .iter()
            .zip(self.shapes.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|((r, shape), t)| {
                if !r.rect.contains(point) {
                    return None;
                }
                if *shape == HitShape::Circle && !circle_contains(r.rect, point) {
                    return None;
                }
                f(&r.rect, t)
            })
    }

    pub fn hit_test_scrolled_with<'a, R>(
        &'a self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
        is_scroll_area: impl Fn(&T) -> bool,
        mut map: impl FnMut(NodeId, &'a T, Rect, f32) -> Option<R>,
    ) -> Option<R> {
        self.regions
            .iter()
            .zip(self.shapes.iter())
            .zip(self.targets.iter())
            .rev()
            .find_map(|((r, shape), t)| {
                let (rect, delta_y) = if is_scroll_area(t) {
                    (r.rect, 0.0)
                } else if let Some(sid) = r.scroll_id {
                    if let Some(off) = scrolls.iter().find(|s| s.scroll_id == sid) {
                        if !off.viewport_rect.contains(point) {
                            return None;
                        }
                        (r.rect.translate(0.0, off.delta_y), off.delta_y)
                    } else {
                        (r.rect, 0.0)
                    }
                } else {
                    (r.rect, 0.0)
                };
                if !rect.contains(point) {
                    return None;
                }
                if *shape == HitShape::Circle && !circle_contains(rect, point) {
                    return None;
                }
                map(r.id, t, rect, delta_y)
            })
    }

    pub fn find_rect(&self, pred: impl Fn(&T) -> bool) -> Option<Rect> {
        self.regions
            .iter()
            .zip(self.targets.iter())
            .find_map(|(r, t)| pred(t).then_some(r.rect))
    }

    pub fn find_map<R>(&self, f: impl Fn(&T) -> Option<R>) -> Option<R> {
        self.targets.iter().find_map(f)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rect, &T)> {
        self.regions
            .iter()
            .zip(self.targets.iter())
            .map(|(r, t)| (&r.rect, t))
    }

    pub fn to_hit_test_regions(&self) -> HitTestRegions {
        HitTestRegions::from_vec(self.regions.clone())
    }

    pub fn to_hit_test_regions_clipped(
        &self,
        scroll_viewport: impl Fn(&T) -> Option<ScrollId>,
    ) -> HitTestRegions {
        let viewports: Vec<(ScrollId, Rect)> = self
            .regions
            .iter()
            .zip(self.targets.iter())
            .filter_map(|(r, t)| scroll_viewport(t).map(|scroll_id| (scroll_id, r.rect)))
            .collect();
        let clipped = self
            .regions
            .iter()
            .zip(self.targets.iter())
            .filter_map(|(r, t)| {
                let mut region = *r;
                if scroll_viewport(t).is_none() {
                    if let Some(sid) = region.scroll_id {
                        if let Some((_, vp)) = viewports.iter().rev().find(|(id, _)| *id == sid) {
                            let isect = region.rect.intersect(*vp);
                            if isect.is_empty() {
                                return None;
                            }
                            region.rect = isect;
                        }
                    }
                }
                Some(region)
            })
            .collect();
        HitTestRegions::from_vec(clipped)
    }
}
