use std::{collections::HashMap, sync::{Arc, OnceLock}};

use ctk::{AnimProp, DragSettle, Lerp, PaintCtx, SettleSpec, SnapPoints, SpringParams, StyleTweens, Transition};
use ctk::settle::{RUBBER_BAND, Zone};
use ctk::widget::tab_bar::{DockTabAllocation, TabSlideTracker};
use layer_ui::{Bounds, Edge, GroupPlacement, Panel, ResolvedLayout, TabHit, WORKSPACE_SPACING};
use crate::{CAPY_METRICS, CapyTheme, bounds_to_rect, rect_to_bounds};
use super::surface::{DockTabFrame, DockTabNodes, paint_dock_tabs};

pub(super) const DOCK_TRANSITION: Transition = Transition::new(AnimProp::Scale, CAPY_METRICS.motion.ease_out, CAPY_METRICS.motion.emphasized);
pub const COLUMN_GIVE: f32 = 16.0;
const COLUMN_SPRING: SpringParams = SpringParams::new(1.0, 1.0, 1000.0);

fn column_give_spec() -> SettleSpec {
    SettleSpec { free: [0.0, f32::MAX], below: Zone::Resist { max_travel: COLUMN_GIVE, stiffness: RUBBER_BAND }, above: Zone::Free,
        detents: Vec::new(), snaps: SnapPoints::Range, spring: COLUMN_SPRING, fling_velocity: 0.0, deceleration: 0.0 }
}

fn trimmed(bounds: Bounds, edge: Edge, by: f32) -> Bounds {
    let width = (bounds.width - by).max(0.);
    Bounds { x: if edge == Edge::Left { bounds.x + bounds.width - width } else { bounds.x }, width, ..bounds }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnGive { pub groups: Vec<u32>, pub moving_edge: Edge, pub under: f32 }

#[derive(Clone, Debug, Default)]
struct GiveMotion { settle: DragSettle, groups: Vec<u32>, edge: Option<Edge> }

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
    pub fn paint<O: Copy + Eq + std::hash::Hash>(
        &mut self, ctx: &mut PaintCtx<'_, ctk::LocalHit, O>, theme: &CapyTheme, frame: DockTabFrame<'_>, input: DockTabInput<'_>,
        nodes: Option<DockTabNodes<impl Fn(Panel) -> accesskit::NodeId, O>>, hits: (impl FnMut(usize) -> ctk::LocalHit, ctk::LocalHit, ctk::LocalHit),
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
pub enum DockMotionId { Group(u32), CollapsedColumn(u32), Divider(u32), WorkArea, Status }

#[derive(Clone, Copy, Debug, PartialEq)]
struct DockBounds(Bounds);
impl Lerp for DockBounds {
    fn lerp(self, other: Self, t: f32) -> Self { Self(other.0.interpolate_from(self.0, t)) }
}

fn beside_rail(bounds: Bounds, rail: Bounds) -> Bounds {
    let x = if bounds.x < rail.x { bounds.x + bounds.width } else { bounds.x };
    Bounds { x, width: 0., ..bounds }
}

#[derive(Clone, Debug, Default)]
pub struct DockLayoutMotion { tweens: StyleTweens<DockMotionId, DockBounds>, retiring: Vec<GroupPlacement>, give: GiveMotion, contents: HashMap<u32, Bounds> }
impl DockLayoutMotion {
    pub fn is_active(&self) -> bool { !self.tweens.is_empty() || self.give.settle.is_moving() }
    pub fn contains(&self, id: DockMotionId) -> bool {
        self.tweens.contains_key(&id) || matches!(id, DockMotionId::Group(group) if self.give.settle.is_moving() && self.give.groups.contains(&group))
    }
    pub fn active(&self) -> impl Iterator<Item=DockMotionId> + '_ {
        let given = self.give.groups.iter().filter(|_| self.give.settle.is_moving()).map(|group| DockMotionId::Group(*group));
        self.tweens.keys().copied().chain(given.filter(|id| !self.tweens.contains_key(id)))
    }
    pub fn clear(&mut self) { self.tweens.clear(); self.retiring.clear(); self.give = GiveMotion::default(); self.contents.clear(); }
    pub fn content(&self, group: u32) -> Option<Bounds> { self.contents.get(&group).copied() }

    pub fn follow_give(&mut self, give: Option<ColumnGive>, now_ns: u64, reduced: bool) {
        let spec = column_give_spec();
        match give {
            Some(ColumnGive { groups, moving_edge, under }) => {
                if !self.give.settle.is_held() { self.give.settle.press_at(now_ns, now_ns); }
                self.give.settle.drag_at(&spec, -under, now_ns, now_ns, reduced);
                (self.give.groups, self.give.edge) = (groups, Some(moving_edge));
            }
            None if self.give.settle.is_held() => { self.give.settle.release_at(&spec, None, now_ns, now_ns, reduced); }
            None => { self.give.settle.finish(now_ns); }
        }
    }

    fn given(&self, now_ns: u64) -> Option<(f32, Edge)> {
        let given = -self.give.settle.sample(now_ns);
        self.give.edge.filter(|_| given > 0.).map(|edge| (given, edge))
    }

    fn give_way(&mut self, resolved: &mut ResolvedLayout, groups: &[u32], by: f32, edge: Edge) {
        let given: Vec<_> = resolved.groups.iter().filter(|g| groups.contains(&g.id) && !self.contents.contains_key(&g.id)).map(|g| g.bounds).collect();
        let Some(moving) = given.iter().map(|b| if edge == Edge::Left { b.x } else { -(b.x + b.width) }).reduce(f32::min) else { return };
        let (moving, shift) = if edge == Edge::Left { (moving, by) } else { (-moving, -by) };
        let beside = if edge == Edge::Left { moving - WORKSPACE_SPACING } else { moving + WORKSPACE_SPACING };
        let follow = |b: &mut Bounds| if edge == Edge::Left && (b.x + b.width - beside).abs() < 0.5 { b.width += by }
            else if edge == Edge::Right && (b.x - beside).abs() < 0.5 { b.x -= by; b.width += by };
        for group in &mut resolved.groups {
            if groups.contains(&group.id) {
                if self.contents.insert(group.id, group.bounds).is_none() { group.interpolate_from(trimmed(group.bounds, edge, by), 0.0); }
            } else {
                let mut bounds = group.bounds;
                follow(&mut bounds);
                if bounds != group.bounds { group.interpolate_from(bounds, 0.0); }
            }
        }
        follow(&mut resolved.work_area);
        follow(&mut resolved.status);
        for divider in resolved.dividers.iter_mut().filter(|d| d.bounds.x >= beside.min(moving) - 0.5 && d.bounds.x + d.bounds.width <= beside.max(moving) + 0.5) {
            divider.bounds.x += shift;
        }
    }

    pub fn interpolate(&mut self, previous: &ResolvedLayout, resolved: &mut ResolvedLayout,
        edge_for_group: impl Fn(u32) -> Option<Edge>, now_ns: u64, resize: Option<(u32, Bounds)>,
    ) {
        use DockMotionId as M;
        let given = self.given(now_ns);
        let give_groups = std::mem::take(&mut self.give.groups);
        let rail = |layout: &ResolvedLayout, group: u32| layout.collapsed.iter().find(|c| c.groups.iter().any(|g| g.group == group)).map(|c| c.bounds);
        let shown = |layout: &ResolvedLayout, group: u32| layout.groups.iter().any(|g| g.id == group);
        let group_starts: Vec<_> = resolved.groups.iter().map(|group| {
            let opened = rail(previous, group.id).filter(|_| !shown(previous, group.id) || rail(resolved, group.id).is_none());
            opened.map(|from| match rail(resolved, group.id) {
                Some(beside) => beside_rail(group.bounds, beside),
                None => Bounds { x: from.x, width: from.width, ..group.bounds },
            }).or_else(|| resize.filter(|(id, _)| *id == group.id).map(|(_, from)| from))
        }).collect();
        let laid_out = std::mem::take(&mut self.contents);
        let transition = if previous.groups.iter().any(|g| give_groups.contains(&g.id) && !shown(resolved, g.id)) {
            Transition::spring(AnimProp::Scale, COLUMN_SPRING.curve())
        } else { DOCK_TRANSITION };
        let rail_starts: Vec<_> = resolved.collapsed.iter().map(|column| {
            let mut absorbed = previous.groups.iter().filter(|g| column.groups.iter().any(|c| c.group == g.id)
                && !shown(resolved, g.id) && rail(previous, g.id).is_none()).map(|g| bounds_to_rect(g.bounds)).peekable();
            absorbed.peek().is_some().then(|| previous.collapsed.iter().find(|c| c.id == column.id)
                .map(|c| bounds_to_rect(c.bounds)).into_iter().chain(absorbed).reduce(ctk_scene::Rect::union).map(rect_to_bounds)).flatten()
        }).collect();
        let closing: Vec<_> = previous.groups.iter().filter(|g| !shown(resolved, g.id) && rail(previous, g.id).is_some()
            && !self.retiring.iter().any(|r| r.id == g.id)).filter_map(|g| Some((g.clone(), beside_rail(g.bounds, rail(resolved, g.id)?)))).collect();
        let started = !closing.is_empty() || group_starts.iter().zip(&resolved.groups).any(|(from, g)| from.is_some_and(|from| from != g.bounds))
            || rail_starts.iter().zip(&resolved.collapsed).any(|(from, c)| from.is_some_and(|from| from != c.bounds));
        let tweens = &mut self.tweens;
        let mut advance = |id, target: Bounds, start: Option<Bounds>, before: Option<Bounds>| {
            let target = DockBounds(target);
            match start.or(before.filter(|_| started)).map(DockBounds).filter(|from| *from != target) {
                Some(from) => tweens.start(id, from, target, transition, now_ns, false),
                None if tweens.contains_key(&id) => tweens.set_target(id, target, DOCK_TRANSITION, now_ns, false),
                None => {}
            }
            tweens.contains_key(&id).then(|| tweens.sample(&id, target, now_ns).0)
        };
        for (group, start) in resolved.groups.iter_mut().zip(group_starts) {
            let before = previous.groups.iter().find(|g| g.id == group.id).map(|g| g.bounds);
            if let Some(bounds) = advance(M::Group(group.id), group.bounds, start, before) { group.interpolate_from(bounds, 0.0); }
        }
        for (column, start) in resolved.collapsed.iter_mut().zip(rail_starts) {
            let before = previous.collapsed.iter().find(|c| c.id == column.id).map(|c| c.bounds);
            if let Some(bounds) = advance(M::CollapsedColumn(column.id), column.bounds, start, before) {
                let edge = column.groups.first().and_then(|g| edge_for_group(g.group)).unwrap_or(Edge::Left);
                column.interpolate_from(bounds, 0.0, edge);
            }
        }
        for divider in &mut resolved.dividers {
            let before = previous.dividers.iter().find(|d| d.id == divider.id).map(|d| d.bounds);
            if let Some(bounds) = advance(M::Divider(divider.id), divider.bounds, None, before) { divider.bounds = bounds; }
        }
        for (id, area, before) in [(M::WorkArea, &mut resolved.work_area, previous.work_area), (M::Status, &mut resolved.status, previous.status)] {
            if let Some(bounds) = advance(id, *area, None, Some(before)) { *area = bounds; }
        }
        for (mut group, closed) in closing {
            advance(M::Group(group.id), closed, Some(group.bounds), None);
            if let Some(content) = laid_out.get(&group.id) { group.bounds = *content; }
            self.retiring.push(group);
        }
        self.tweens.step_retaining(now_ns, |id| match *id {
            M::Group(id) => resolved.groups.iter().chain(&self.retiring).any(|g| g.id == id),
            M::CollapsedColumn(id) => resolved.collapsed.iter().any(|c| c.id == id),
            M::Divider(id) => resolved.dividers.iter().any(|d| d.id == id),
            M::WorkArea | M::Status => true,
        });
        self.retiring.retain(|group| !shown(resolved, group.id) && self.tweens.contains_key(&M::Group(group.id)));
        self.contents.clear();
        for group in &self.retiring {
            let mut placement = group.clone();
            placement.interpolate_from(self.tweens.sample(&M::Group(group.id), DockBounds(group.bounds), now_ns).0, 0.0);
            self.contents.insert(group.id, group.bounds);
            resolved.groups.push(placement);
        }
        if let Some((by, edge)) = given { self.give_way(resolved, &give_groups, by, edge); }
        if self.give.settle.is_held() || self.give.settle.is_moving() { self.give.groups = give_groups; }
    }
}
