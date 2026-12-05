use std::{collections::HashMap, sync::{Arc, OnceLock}, time::Duration};

use ctk::{AnimProp, Curve, Lerp, PaintCtx, StyleTweens, Transition};
use ctk::widget::tab_bar::{DockTabAllocation, TabSlideTracker};
use layer_ui::{Bounds, Edge, Panel, ResolvedLayout, TabHit};
use crate::{CapyTheme, DRAWER_ANIM_DURATION_NS, bounds_to_rect, rect_to_bounds};
use super::surface::{DockTabFrame, DockTabNodes, paint_dock_tabs};

pub(super) const DOCK_TRANSITION: Transition = Transition::new(AnimProp::Scale, Curve::EASE_OUT_CUBIC, Duration::from_nanos(DRAWER_ANIM_DURATION_NS));

pub fn competing_edge_touch(layout: &layer_ui::ResolvedLayout, point: [f32; 2], contact: layer_ui::EdgeContact,
    revision: u64, yields_to_hold: bool) -> Option<ctk::pointer::CompetingTouch> {
    use ctk::pointer::{CompetingTouch, TouchClaim, TouchGrant};
    let mut grab = layout.edge_grab_at(point, layer_ui::PointerKind::Touch, contact)?;
    Some(CompetingTouch { yields_to_hold, update: Box::new(move |position| match grab.track(position) {
        layer_ui::EdgeGrabProgress::Pending => TouchClaim::Pending,
        layer_ui::EdgeGrabProgress::Abandoned => TouchClaim::Reject,
        layer_ui::EdgeGrabProgress::Claimed(target) => TouchClaim::Accept(TouchGrant::new(layer_ui::CapturedEdge {
            target, contact, revision, anchor: grab.anchor(position), claim_point: position,
        })),
    }) })
}

#[derive(Debug, Default)]
pub struct DockTabSnapshot {
    groups: HashMap<u32, Arc<DockTabAllocation>>,
    hits: OnceLock<Arc<[TabHit]>>,
}

impl Clone for DockTabSnapshot {
    fn clone(&self) -> Self { Self { groups: self.groups.clone(), hits: OnceLock::new() } }
}

impl DockTabSnapshot {
    pub fn hits(&self) -> Arc<[TabHit]> {
        self.hits.get_or_init(|| self.groups.iter().flat_map(|(&group, strip)| strip.tabs.iter().enumerate().map(move |(index, rect)|
            TabHit { group, index, bounds: rect_to_bounds(*rect) }
        )).collect()).clone()
    }
    pub fn strip(&self, group: u32) -> Option<&DockTabAllocation> { self.groups.get(&group).map(Arc::as_ref) }

    pub fn publish(tabs: &mut Arc<Self>, group: u32, allocation: &Arc<DockTabAllocation>) {
        if tabs.groups.get(&group).is_some_and(|old| Arc::ptr_eq(old, allocation)) { return; }
        let tabs = Arc::make_mut(tabs);
        tabs.groups.insert(group, allocation.clone());
        tabs.hits.take();
    }
    pub fn retain_live(tabs: &mut Arc<Self>, live: &[u32]) {
        if tabs.groups.keys().any(|id| !live.contains(id)) {
            let tabs = Arc::make_mut(tabs);
            tabs.groups.retain(|id, _| live.contains(id));
            tabs.hits.take();
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DockTabScroll(HashMap<u32, f32>);

impl DockTabScroll {
    fn tab_offset(&self, previous: Option<&DockTabSnapshot>, group: u32) -> f32 {
        self.0.get(&group).copied().or_else(|| previous?.strip(group).map(|s| s.scroll_offset)).unwrap_or(0.0)
    }
    pub fn finish_frame(&mut self) { self.0.clear(); }
    fn change_tab_offset(&mut self, tabs: &DockTabSnapshot, group: u32,
        offset: impl FnOnce(&DockTabAllocation, f32) -> Option<f32>,
    ) -> Option<bool> {
        let strip = tabs.strip(group)?;
        let old = self.0.get(&group).copied().unwrap_or(strip.scroll_offset);
        let next = offset(strip, old)?;
        if next != old { self.0.insert(group, next); }
        Some(next != old)
    }
    pub fn scroll_tabs(&mut self, tabs: &DockTabSnapshot, group: u32, pos: [f32; 2], delta: [f32; 2]) -> Option<bool> {
        self.change_tab_offset(tabs, group, |strip, old| strip.scroll_by(pos, old, delta))
    }
    pub fn reveal_tab(&mut self, tabs: &DockTabSnapshot, group: u32, index: usize) -> Option<bool> {
        self.change_tab_offset(tabs, group, |strip, old| strip.reveal_offset(index, old))
    }
}

pub struct DockTabInput<'a> {
    pub group: u32,
    pub previous: Option<&'a DockTabSnapshot>,
    pub scroll: &'a DockTabScroll,
}

#[derive(Default)]
pub struct MountedDockTabStrip {
    slides: TabSlideTracker<Panel>,
    active: bool,
    allocation: Option<(u32, Arc<DockTabAllocation>)>,
}
impl MountedDockTabStrip {
    pub fn begin_build(&mut self) { self.active = false; self.allocation = None; }
    pub fn clear(&mut self) { self.slides.clear(); self.begin_build(); }
    pub fn is_active(&self) -> bool { self.active }
    pub fn allocation(&self) -> Option<(u32, &Arc<DockTabAllocation>)> {
        self.allocation.as_ref().map(|(group, allocation)| (*group, allocation))
    }
    pub fn paint<T: PartialEq + std::hash::Hash, O>(
        &mut self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: DockTabFrame<'_>, input: DockTabInput<'_>,
        nodes: Option<DockTabNodes<impl Fn(Panel) -> accesskit::NodeId>>, hits: (impl FnMut(usize) -> T, T, T),
    ) {
        let DockTabInput { group, previous, scroll } = input;
        let strip = paint_dock_tabs(&mut self.slides, ctx, theme, frame, scroll.tab_offset(previous, group), nodes, hits);
        self.active = self.slides.is_active(frame.now_ns);
        self.allocation = ctx.interactive.then(|| {
            let next = strip.translated(frame.translation);
            let shared = previous.and_then(|tabs| tabs.groups.get(&group))
                .filter(|old| old.as_ref() == &next).cloned().unwrap_or_else(|| Arc::new(next));
            (group, shared)
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockMotionId { Group(u32), CollapsedColumn(u32), Divider(u32) }

#[derive(Clone, Copy, Debug, PartialEq)]
struct DockBounds(Bounds);
impl Lerp for DockBounds {
    fn lerp(self, other: Self, t: f32) -> Self { Self(other.0.interpolate_from(self.0, t)) }
}

#[derive(Clone, Debug, Default)]
pub struct DockLayoutMotion(StyleTweens<DockMotionId, DockBounds>);
impl DockLayoutMotion {
    pub fn is_active(&self) -> bool { !self.0.is_empty() }
    pub fn contains(&self, id: DockMotionId) -> bool { self.0.contains_key(&id) }
    pub fn active(&self) -> impl Iterator<Item=DockMotionId> + '_ { self.0.keys().copied() }
    pub fn clear(&mut self) { self.0.clear(); }
    pub fn interpolate(&mut self, previous: &ResolvedLayout, resolved: &mut ResolvedLayout,
        edge_for_group: impl Fn(u32) -> Option<Edge>, now_ns: u64, resize: Option<(u32, Bounds)>,
    ) {
        use DockMotionId as M;
        let mut advance = |id, target: Bounds, start: Option<Bounds>, previous: &dyn Fn() -> Option<Bounds>| {
            let target = DockBounds(target);
            if let Some(from) = start.map(DockBounds).filter(|from| *from != target) {
                self.0.start(id, from, target, DOCK_TRANSITION, now_ns, false);
            } else if self.0.target(&id).is_some_and(|old| old != target) {
                let from = previous().map(DockBounds).unwrap_or_else(|| self.0.sample(&id, target, now_ns));
                self.0.start(id, from, target, DOCK_TRANSITION, now_ns, false);
            }
            self.0.contains_key(&id).then(|| self.0.sample(&id, target, now_ns).0)
        };
        let mut started = false;
        for group in &mut resolved.groups {
            let start = previous.collapsed.iter().find(|c| c.groups.iter().any(|g| g.group == group.id))
                .filter(|_| !resolved.collapsed.iter().any(|c| c.groups.iter().any(|g| g.group == group.id)))
                .map(|c| Bounds { x: c.bounds.x, width: c.bounds.width, ..group.bounds })
                .or_else(|| resize.filter(|(id, _)| *id == group.id).map(|(_, from)| from));
            started |= start.is_some_and(|from| from != group.bounds);
            if let Some(bounds) = advance(M::Group(group.id), group.bounds, start,
                &|| previous.groups.iter().find(|g| g.id == group.id).map(|g| g.bounds))
            { group.interpolate_from(bounds, 0.0); }
        }
        for column in &mut resolved.collapsed {
            let start = (!previous.collapsed.iter().any(|c| c.id == column.id)).then(||
                previous.groups.iter().filter(|g| column.groups.iter().any(|c| c.group == g.id))
                    .map(|g| bounds_to_rect(g.bounds)).reduce(ctk_scene::Rect::union).map(rect_to_bounds)).flatten();
            started |= start.is_some_and(|from| from != column.bounds);
            if let Some(bounds) = advance(M::CollapsedColumn(column.id), column.bounds, start,
                &|| previous.collapsed.iter().find(|c| c.id == column.id).map(|c| c.bounds))
            {
                let edge = column.groups.first().and_then(|g| edge_for_group(g.group)).unwrap_or(Edge::Left);
                column.interpolate_from(bounds, 0.0, edge);
            }
        }
        for divider in &mut resolved.dividers {
            let previous_bounds = || previous.dividers.iter().find(|d| d.id == divider.id).map(|d| d.bounds);
            let start = if started { previous_bounds() } else { None };
            if let Some(bounds) = advance(M::Divider(divider.id), divider.bounds, start, &previous_bounds) { divider.bounds = bounds; }
        }
        self.0.step_retaining(now_ns, |id| match *id {
            M::Group(id) => resolved.groups.iter().any(|g| g.id == id),
            M::CollapsedColumn(id) => resolved.collapsed.iter().any(|c| c.id == id),
            M::Divider(id) => resolved.dividers.iter().any(|d| d.id == id),
        });
    }
}
