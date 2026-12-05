use std::{cell::RefCell, collections::HashMap, sync::{Arc, OnceLock}};

use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, focusable_node, labeled_button, labeled_node};
pub use ctk::concentric_window_radii;
use ctk::widget::tab_bar::{DockTabAllocation, TabSlideTracker};
use ctk::{
    DoubleClickTracker, Effect,
    LocalHit, MountId, OptimisticDrag, PartTable, PointerEvent, PointerPhase,
    Update, hash_key,
};
use ctk_scene::{CursorIcon, EffectId, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, TransformId};
use layer_ui::{
    Axis, Bounds, CollapsedColumnPlacement, CommandId, ContactPhase, CustomizationAction, DockItem,
    DockLayout, DrawerAnchor, DrawerDismissal, Edge, GroupPlacement, MessageId, Panel, PanelBridge,
    ResizeEdge, ResolvedLayout, TabHit, UiAction, UiSnapshot, WorkspaceDragPresentation,
};
use layer_ui_kit::components::surface::{
    GlassState, collapsed_column_divider, collapsed_column_icon, dock_tab_bar, dock_tab_items, drop_hint_overlay,
    glass_surface_with_cutout, panel_bridge_surface, panel_grip, status_bubble_pill,
    tabbed_glass_shell,
};
use layer_ui_kit::{
    CapySurface, bounds_to_rect, metrics::panel,
    rect_to_bounds,
};
use crate::{
    a11y,
    drawers::{all_drawers, drawer_slide_progress, resolve_drawer_placement},
    glass::GlassSurfaceId,
    hit::{ComponentKey, PanelSlot},
    host::{CapyCtx, DirectGestureBinding, HostState},
    inventory::PanelInventory,
    panel_ctx::{PanelRenderOutput, paint_mounted_panel},
    panels::AppIntent,
    property_nodes::{PropertyTarget, ScenePropertyNodes},
    retained::{
        CHROME_DEP_GLASS, CHROME_DEP_LAYOUT, CHROME_DEP_LOCALIZATION,
        CHROME_DEP_WORKSPACE_UPDATE, CapyPaintCtx, panel_deps_mask, rect_bits,
    },
};

const POLICY_DIVIDER_EDGE_TOLERANCE: f32 = 20.0;
const POLICY_DIVIDER_OVERLAP_TOLERANCE: f32 = 16.0;
const POLICY_DIRECT_GESTURE_MAX_DELTA: f32 = 120.0;
const POLICY_SCROLL_EPSILON: f32 = 0.01;
const POLICY_TAB_DRAG_THRESHOLD: f32 = 4.0;
const POLICY_MOVE_SETTLE_EPSILON: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspacePart {
    GroupBody { group: u32, panel: Panel, transform_id: TransformId },
    GroupGrip { group: u32, panel: Panel, transform_id: TransformId },
    PanelTab { group: u32, panel: Panel, index: usize, transform_id: TransformId },
    CollapsedColumnBody { column: u32, transform_id: TransformId },
    CollapsedColumnGrip { column: u32, transform_id: TransformId },
    CollapsedColumnIcon { column: u32, group: u32, panel: Panel },
    Divider { id: u32, band: bool, axis: Axis },
    FloatingResize { group: u32, edge: ResizeEdge },
    DrawerBackdrop,
    CanvasViewInfo,
}
impl WorkspacePart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::GroupBody { group, .. } => hash_key((1u8, *group)),
            Self::GroupGrip { group, .. } => hash_key((2u8, *group)),
            Self::PanelTab { group, panel, .. } => hash_key((3u8, *group, *panel)),
            Self::CollapsedColumnBody { column, .. } => hash_key((4u8, *column)),
            Self::CollapsedColumnGrip { column, .. } => hash_key((5u8, *column)),
            Self::CollapsedColumnIcon { column, group, panel } => hash_key((6u8, *column, *group, *panel)),
            Self::Divider { id, .. } => hash_key((7u8, *id)),
            Self::FloatingResize { group, edge } => hash_key((8u8, *group, std::mem::discriminant(edge))),
            Self::DrawerBackdrop => hash_key(9u8),
            Self::CanvasViewInfo => hash_key(10u8),
        }
    }
}
fn reg(table: &mut PartTable<WorkspacePart>, mount: MountId, part: WorkspacePart) -> LocalHit {
    table.register_hit(mount, part.part_key(), part)
}
fn resize_edge_cursor(edge: ResizeEdge) -> CursorIcon {
    use {CursorIcon as C, ResizeEdge as E};
    match edge {
        E::Left | E::Right => C::EwResize,
        E::Top | E::Bottom => C::NsResize,
        E::TopLeft | E::BottomRight => C::NwseResize,
        E::TopRight | E::BottomLeft => C::NeswResize,
    }
}

#[derive(Clone, Debug)]
enum WorkspaceDragKind {
    Divider { id: u32, optimistic_layout: Box<DockLayout>, direct: Option<(ctk::DirectTransforms, [f32; 2])> },
    WorkspaceItem {
        item: DockItem, group_id: Option<u32>, move_group: bool,
        pending_tab: Option<(Arc<[TabHit]>, Bounds)>,
    },
    FloatingResize { group: u32, edge: ResizeEdge, start_bounds: Bounds, optimistic_layout: Box<DockLayout> },
}
impl WorkspaceDragKind {
    fn action(&self, phase: ContactPhase, ev: &PointerEvent, strips: &RefCell<MountedTabStrips>) -> AppIntent {
        use UiAction as U;
        let (position, viewport) = (ev.pos, ev.viewport);
        AppIntent::Ui(match *self {
            Self::Divider { id, .. } => U::DragDivider { id, phase, position, viewport },
            Self::WorkspaceItem { item, .. } => U::DragWorkspace { item, phase, position, viewport, tabs: strips.borrow().geometry.hits() },
            Self::FloatingResize { group, edge, .. } => U::ResizeFloating { group, edge, phase, position, viewport },
        })
    }
    fn update_layout(&mut self, pos: [f32; 2], delta: [f32; 2], viewport: [f32; 2]) {
        match self {
            Self::Divider { id, optimistic_layout, .. } => { let _ = optimistic_layout.resize_workspace(*id, pos, viewport); }
            Self::FloatingResize { group, edge, start_bounds, optimistic_layout } => {
                let _ = optimistic_layout.resize_floating(*group, *edge, *start_bounds, delta, viewport);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceClickTarget { Divider(u32), Group(u32), CollapsedColumn(u32) }

#[derive(Clone, Debug, Default)]
struct MountedTabStrips {
    geometry: Arc<WorkspaceTabs>,
    pending_scroll: HashMap<u32, f32>,
}

#[derive(Debug, Default)]
pub(crate) struct WorkspaceTabs {
    groups: HashMap<u32, Arc<DockTabAllocation>>,
    hits: OnceLock<Arc<[TabHit]>>,
}

impl Clone for WorkspaceTabs {
    fn clone(&self) -> Self { Self { groups: self.groups.clone(), hits: OnceLock::new() } }
}

impl WorkspaceTabs {
    fn hits(&self) -> Arc<[TabHit]> {
        self.hits.get_or_init(|| self.groups.iter().flat_map(|(&group, strip)| strip.tabs.iter().enumerate().map(move |(index, rect)|
            TabHit { group, index, bounds: rect_to_bounds(*rect) }
        )).collect()).clone()
    }
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    drag: Option<OptimisticDrag<WorkspaceDragKind>>,
    last_click: DoubleClickTracker<WorkspaceClickTarget>,
    canvas_view_info_pressed: bool,
    tab_strips: RefCell<MountedTabStrips>,
    size_transitions: HashMap<GlassSurfaceId, (Bounds, u64)>,
    resize_start: Option<(u32, Bounds, u64)>,
}
impl WorkspaceController {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn measured_tabs(&self) -> Arc<WorkspaceTabs> { self.tab_strips.borrow().geometry.clone() }
    pub(crate) fn replace_input_tabs(&mut self, tabs: Arc<WorkspaceTabs>) -> Arc<WorkspaceTabs> {
        std::mem::replace(&mut self.tab_strips.get_mut().geometry, tabs)
    }
    pub(crate) fn tab_grip(&self, group: u32) -> Option<Rect> {
        self.tab_strips.borrow().geometry.groups.get(&group).map(|strip| strip.grip)
    }
    pub(crate) fn tab_offset(&self, group: u32) -> f32 {
        let strips = self.tab_strips.borrow();
        strips.pending_scroll.get(&group).copied().or_else(|| strips.geometry.groups.get(&group).map(|s| s.scroll_offset)).unwrap_or(0.0)
    }
    pub(crate) fn remember_tabs(&self, group: u32, allocation: Option<DockTabAllocation>, offset: [f32; 2]) {
        let mut strips = self.tab_strips.borrow_mut();
        strips.pending_scroll.remove(&group);
        let Some(mut new) = allocation else {
            if strips.geometry.groups.contains_key(&group) {
                let geometry = Arc::make_mut(&mut strips.geometry);
                geometry.groups.remove(&group);
                geometry.hits.take();
            }
            return;
        };
        if offset != [0.0, 0.0] {
            let translate = |rect: Rect| rect.translate(offset[0], offset[1]);
            new.clip = translate(new.clip);
            new.grip = translate(new.grip);
            for rect in &mut new.tabs { *rect = translate(*rect); }
        }
        if strips.geometry.groups.get(&group).is_some_and(|old| **old == new) { return; }
        let geometry = Arc::make_mut(&mut strips.geometry);
        geometry.groups.insert(group, Arc::new(new));
        geometry.hits.take();
    }
    pub(crate) fn retain_tabs(&mut self, live: impl Fn(u32) -> bool) {
        let strips = self.tab_strips.get_mut();
        strips.pending_scroll.retain(|id, _| live(*id));
        if strips.geometry.groups.keys().any(|id| !live(*id)) {
            let geometry = Arc::make_mut(&mut strips.geometry);
            geometry.groups.retain(|id, _| live(*id));
            geometry.hits.take();
        }
    }
    pub(crate) fn scroll_tabs(&mut self, group: u32, pos: [f32; 2], delta: [f32; 2]) -> Option<bool> {
        let strips = self.tab_strips.get_mut();
        let strip = strips.geometry.groups.get(&group).filter(|s| s.clip.contains(pos) && s.scroll_max > 0.0)?;
        let old = strips.pending_scroll.get(&group).copied().unwrap_or(strip.scroll_offset);
        let d = if delta[0].abs() > POLICY_SCROLL_EPSILON { delta[0] } else { delta[1] };
        let offset = (old + d).clamp(0.0, strip.scroll_max);
        let changed = (offset - old).abs() > POLICY_SCROLL_EPSILON;
        if changed { strips.pending_scroll.insert(group, offset); }
        Some(changed)
    }
    pub(crate) fn reveal_tab(&mut self, group: u32, index: usize) -> Option<bool> {
        let (point, delta) = {
            let strips = self.tab_strips.borrow();
            let strip = strips.geometry.groups.get(&group)?;
            if strip.clip.is_empty() { return None; }
            let offset = strips.pending_scroll.get(&group).copied().unwrap_or(strip.scroll_offset);
            let tab = strip.tabs.get(index)?.translate(strip.scroll_offset - offset, 0.0);
            let delta = if tab.x < strip.clip.x || tab.width > strip.clip.width { tab.x - strip.clip.x }
                else { (tab.max_x() - strip.clip.max_x()).max(0.0) };
            ([strip.clip.x + strip.clip.width * 0.5, strip.clip.y + strip.clip.height * 0.5], delta)
        };
        Some(self.scroll_tabs(group, point, [delta, 0.0]).unwrap_or(false))
    }
    pub(crate) fn has_size_transition(&self) -> bool { !self.size_transitions.is_empty() }
    pub(crate) fn surface_animating(&self, surface: GlassSurfaceId) -> bool {
        self.size_transitions.contains_key(&surface)
    }
    pub(crate) fn animating_surfaces(&self) -> impl Iterator<Item = GlassSurfaceId> + '_ {
        self.size_transitions.keys().copied()
    }
    pub(crate) fn interpolate_layout(
        &mut self, previous: Option<&ResolvedLayout>, resolved: &mut ResolvedLayout, now_ns: u64, reduced: bool,
        acked_action_seq: u64,
    ) {
        let resize = self.resize_start.filter(|&(_, _, seq)| acked_action_seq > seq);
        if resize.is_some() { self.resize_start = None; }
        if !reduced && self.drag.as_ref().is_none_or(|d| d.is_released()) && let Some(previous) = previous {
            for group in &resolved.groups {
                if let Some(column) = previous.collapsed.iter().find(|c| c.groups.iter().any(|g| g.group == group.id))
                    && !resolved.collapsed.iter().any(|c| c.groups.iter().any(|g| g.group == group.id))
                {
                    let from = Bounds { x: column.bounds.x, width: column.bounds.width, ..group.bounds };
                    self.size_transitions.insert(GlassSurfaceId::Group(group.id), (from, now_ns));
                } else if let Some((id, from, _)) = resize
                    && id == group.id && group.bounds != from
                {
                    self.size_transitions.insert(GlassSurfaceId::Group(id), (from, now_ns));
                }
            }
            for column in &resolved.collapsed {
                if previous.collapsed.iter().any(|c| c.id == column.id) { continue }
                if let Some(from) = previous.groups.iter().filter(|g| column.groups.iter().any(|c| c.group == g.id))
                    .map(|g| bounds_to_rect(g.bounds)).reduce(Rect::union)
                {
                    self.size_transitions.insert(GlassSurfaceId::CollapsedColumn(column.id), (rect_to_bounds(from), now_ns));
                }
            }
        }
        self.size_transitions.retain(|_, (_, start)| drawer_slide_progress(now_ns.saturating_sub(*start), reduced) < 1.0);
        for group in &mut resolved.groups {
            if let Some((from, start)) = self.size_transitions.get(&GlassSurfaceId::Group(group.id)) {
                group.interpolate_from(*from, drawer_slide_progress(now_ns.saturating_sub(*start), reduced));
            }
        }
        for column in &mut resolved.collapsed {
            if let Some((from, start)) = self.size_transitions.get(&GlassSurfaceId::CollapsedColumn(column.id)) {
                column.bounds = column.bounds.interpolate_from(*from, drawer_slide_progress(now_ns.saturating_sub(*start), reduced));
            }
        }
    }
    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some() || self.canvas_view_info_pressed
    }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> (bool, Option<TransformId>) {
        OptimisticDrag::reconcile(&mut self.drag, acked_action_seq)
    }
    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        match self.drag.as_ref().map(|d| &d.kind) {
            Some(WorkspaceDragKind::Divider { optimistic_layout, .. } | WorkspaceDragKind::FloatingResize { optimistic_layout, .. }) => Some(optimistic_layout),
            _ => None,
        }
    }
    pub(crate) fn optimistic_layout_key(&self) -> Option<(u32, [u32; 2])> {
        let d = self.drag.as_ref()?;
        match d.kind {
            WorkspaceDragKind::Divider { id, .. } | WorkspaceDragKind::FloatingResize { group: id, .. } => Some((id, d.current.map(f32::to_bits))),
            _ => None,
        }
    }
    pub(crate) fn is_dragging_tab_in(&self, group: u32) -> bool {
        self.drag.as_ref().is_some_and(|d| {
            !d.is_released() && d.distance() >= POLICY_TAB_DRAG_THRESHOLD
                && matches!(
                    d.kind,
                    WorkspaceDragKind::WorkspaceItem {
                        item: DockItem::Panel { .. },
                        group_id: Some(gid),
                        ..
                    } if gid == group
                )
        })
    }
    pub(crate) fn sync_drag_transform(&mut self, resolved: Option<&ResolvedLayout>, property_nodes: &ScenePropertyNodes) {
        if let Some(d) = self.drag.as_mut() && let WorkspaceDragKind::Divider { id, direct, .. } = &mut d.kind {
            sync_divider_transforms(*id, resolved, property_nodes, direct);
        }
        if let Some(d) = self.drag.as_mut()
            && let WorkspaceDragKind::WorkspaceItem { group_id: Some(gid), move_group: true, .. } = d.kind
        {
            d.transform_id = property_nodes.transform(&PropertyTarget::Group(gid));
        }
    }
    pub(crate) fn ordered_group_ids<'a>(
        &'a self, resolved: &'a ResolvedLayout, drag_pres: Option<&'a WorkspaceDragPresentation>,
    ) -> impl Iterator<Item = u32> + 'a {
        let dragged = move |g: &GroupPlacement| is_group_dragged(g.id, drag_pres, self.drag.as_ref());
        let groups = &resolved.groups;
        groups.iter().filter(move |g| !g.floating && !dragged(g))
            .chain(groups.iter().filter(move |g| g.floating && !dragged(g)))
            .chain(groups.iter().filter(move |g| dragged(g)))
            .map(|g| g.id)
    }

    pub fn active_direct_gesture(
        &self, property_nodes: &ScenePropertyNodes,
    ) -> Option<DirectGestureBinding> {
        use ResizeEdge as E;
        let drag = self.drag.as_ref().filter(|d| !d.is_released())?;
        let bind = |txs, mask| DirectGestureBinding::translate(
            txs, drag.current, [0.0, 0.0], mask, POLICY_DIRECT_GESTURE_MAX_DELTA,
        );
        match &drag.kind {
            WorkspaceDragKind::WorkspaceItem { .. } => drag.direct_gesture([0.0, 0.0]),
            WorkspaceDragKind::Divider { direct, .. } => {
                let (targets, mask) = direct.as_ref()?;
                Some(bind(targets.clone(), *mask))
            }
            WorkspaceDragKind::FloatingResize { group, edge, .. } => {
                let tx = property_nodes.transform(&PropertyTarget::Group(*group))?;
                let mask = match edge {
                    E::Left | E::BottomLeft => [1.0, 0.0], E::Top | E::TopRight => [0.0, 1.0],
                    E::TopLeft => [1.0, 1.0], _ => return None,
                };
                Some(bind(ctk::DirectTransforms::One(tx), mask))
            }
        }
    }

    pub(crate) fn handle_pointer_in(
        state: &mut HostState, ev: &PointerEvent, hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        use {
            ContactPhase as C, CustomizationAction as CA, WorkspaceClickTarget as CT,
            WorkspaceDragKind as D, WorkspacePart as P,
        };
        let (vp, ui) = (ev.viewport, |a| Update::intent(AppIntent::Ui(a)));
        let cust = |action| ui(UiAction::Customize { action });
        let start_drag = |st: &mut HostState, kind: D, tx: Option<TransformId>| {
            st.generations.bump_glass();
            let intent = kind.action(C::Down, ev, &st.workspace.tab_strips);
            st.workspace.drag = Some(OptimisticDrag::start(kind, tx, ev.pos));
            intent
        };
        let start_group_drag = |st: &mut HostState, group: u32, tid: TransformId, item: DockItem| {
            let tabs = st.workspace.measured_tabs();
            let strip = tabs.groups.get(&group);
            let move_group = matches!(item, DockItem::Group { .. }) || strip.is_some_and(|strip| strip.tabs.len() == 1);
            let tx = move_group.then(|| st.property_nodes.transform(&PropertyTarget::Group(group)).unwrap_or(tid));
            let pending_tab = if matches!(item, DockItem::Panel { .. }) {
                strip.map(|strip| (tabs.hits(), rect_to_bounds(strip.clip)))
            } else { None };
            if move_group {
                st.glass.mark_moving(GlassSurfaceId::Group(group));
            }
            let kind = D::WorkspaceItem {
                item, group_id: Some(group), move_group, pending_tab,
            };
            start_drag(st, kind, tx)
        };
        match ev.phase {
            PointerPhase::Down => match hit.and_then(|h| state.parts.workspace(h)) {
                Some(P::Divider { id, .. }) => {
                    let resettable = state.resolved.as_ref().is_some_and(|r| r.dividers.iter().any(|d| d.id == id && d.owner_side.is_some() && d.axis == Axis::Horizontal));
                    if resettable && state.workspace.last_click.record(CT::Divider(id), ev.pos, ev.now_ns) {
                        return ui(UiAction::ResetColumnWidth { id, viewport: vp });
                    }
                    let Some(mut opt) = state.snapshot.as_deref().map(|s| s.layout.workspace.layout.clone())
                    else { return Update::consumed() };
                    let _ = opt.resize_workspace(id, ev.pos, vp);
                    if let Some(res) = state.resolved.as_ref() {
                        for g in &res.groups { state.shell.glass.mark_moving(GlassSurfaceId::Group(g.id)); }
                    }
                    let mut direct = None;
                    sync_divider_transforms(id, state.resolved.as_ref(), &state.property_nodes, &mut direct);
                    let kind = D::Divider { id, optimistic_layout: Box::new(opt), direct };
                    Update::intent(start_drag(state, kind, None)).with_capture()
                }
                Some(P::GroupGrip { group, transform_id, .. }) => {
                    if state.workspace.last_click.record(CT::Group(group), ev.pos, ev.now_ns) {
                        state.workspace.resize_start = state.resolved.as_ref()
                            .and_then(|r| r.groups.iter().find(|g| g.id == group)).map(|g| (group, g.bounds,
                                state.snapshot.as_ref().map_or(0, |snap| snap.acked_action_seq)));
                        return ui(UiAction::DoubleClickPanelHandle { group, viewport: vp });
                    }
                    let intent = start_group_drag(state, group, transform_id, DockItem::Group { group });
                    Update::intent(intent).with_capture()
                }
                Some(P::PanelTab { group, panel, transform_id, .. }) => {
                    let drag = start_group_drag(state, group, transform_id, DockItem::Panel { panel });
                    ui(UiAction::SelectPanelTab { group, panel }).with_intent(drag).with_capture()
                }
                Some(P::FloatingResize { group, edge }) => {
                    let start_bounds = state.resolved.as_ref()
                        .and_then(|r| r.groups.iter().find(|g| g.id == group)).map_or_default(|g| g.bounds);
                    state.glass.mark_moving(GlassSurfaceId::Group(group));
                    let Some(layout) = state.snapshot.as_ref().map(|s| s.layout.workspace.layout.clone()) else { return Update::consumed() };
                    let kind = D::FloatingResize { group, edge, start_bounds, optimistic_layout: Box::new(layout) };
                    Update::intent(start_drag(state, kind, None)).with_capture()
                }
                Some(P::CollapsedColumnGrip { column, transform_id }) => {
                    if state.workspace.last_click.record(CT::CollapsedColumn(column), ev.pos, ev.now_ns) {
                        let col = state.resolved.as_ref()
                            .and_then(|r| r.collapsed.iter().find(|c| c.id == column))
                            .cloned();
                        if let Some(col) = col {
                            return ui(col.expand_action());
                        }
                    }
                    let tx = state.property_nodes
                        .transform(&PropertyTarget::CollapsedColumn(column)).or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::CollapsedColumn(column));
                    let kind = D::WorkspaceItem {
                        item: DockItem::Column { column }, group_id: None, move_group: true,
                        pending_tab: None,
                    };
                    Update::intent(start_drag(state, kind, tx)).with_capture()
                }
                Some(P::CollapsedColumnBody { column, .. }) => {
                    if state.workspace.last_click.record(CT::CollapsedColumn(column), ev.pos, ev.now_ns) {
                        let col = state.resolved.as_ref()
                            .and_then(|r| r.collapsed.iter().find(|c| c.id == column))
                            .cloned();
                        if let Some(col) = col {
                            return ui(col.expand_action());
                        }
                    }
                    Update::consumed()
                }
                Some(P::CollapsedColumnIcon { group, panel, .. }) => {
                    cust(CA::ToggleColumnDrawer { group, panel })
                }
                Some(P::CanvasViewInfo) => {
                    state.workspace.canvas_view_info_pressed = true;
                    Update::consumed().with_capture()
                }
                Some(P::DrawerBackdrop) => cust(CA::CloseExpanded),
                Some(P::GroupBody { .. }) => Update::consumed(),
                None => Update::ignored(),
            },
            PointerPhase::Move | PointerPhase::Up => {
                if state.workspace.canvas_view_info_pressed {
                    if ev.phase == PointerPhase::Move {
                        return Update::consumed();
                    }
                    state.workspace.canvas_view_info_pressed = false;
                    if crate::targets::target_rect(state, crate::TargetQuery::CanvasViewInfo)
                        .is_some_and(|rect| rect.contains(ev.pos)) {
                        return ui(UiAction::Invoke { command: CommandId::FitCanvas }).with_release();
                    }
                    return Update::consumed().with_release();
                }
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                if ev.phase == PointerPhase::Move {
                    let (delta, dist, tx) = (drag.move_to(ev.pos), drag.distance(), drag.transform_id);
                    if let D::WorkspaceItem { pending_tab, .. } =
                        &mut drag.kind
                    {
                        let mut upd = Update::consumed();
                        if dist >= POLICY_TAB_DRAG_THRESHOLD && let Some((tabs, clip)) = pending_tab.take() {
                            upd.push_intent(AppIntent::Ui(UiAction::BeginTabDrag { tabs, clip }));
                        }
                        upd.push_intent(drag.kind.action(C::Move, ev, &state.workspace.tab_strips));
                        if dist >= POLICY_TAB_DRAG_THRESHOLD {
                            state.shell.set_capture_cursor(Some(CursorIcon::Grabbing));
                        }
                        if let Some(t) = tx {
                            upd.push_effect(Effect::OverrideTransform(t, delta));
                        }
                        upd
                    } else {
                        drag.kind.update_layout(ev.pos, delta, vp);
                        Update::intent(drag.kind.action(C::Move, ev, &state.workspace.tab_strips))
                    }
                } else {
                    let tx = drag.release(ev.pos, state.shell.next_action_seq());
                    let delta = drag.delta();
                    drag.kind.update_layout(ev.pos, delta, vp);
                    let intent = drag.kind.action(C::Up, ev, &state.workspace.tab_strips);
                    state.generations.bump_glass();
                    Update::intent(intent).with_release().with_clear_override_opt(tx)
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if state.workspace.canvas_view_info_pressed {
                    state.workspace.canvas_view_info_pressed = false;
                    return Update::consumed().with_release();
                }
                state.generations.bump_glass();
                state.workspace.cancel_interaction(ev)
            }
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> Update<AppIntent> {
        self.canvas_view_info_pressed = false;
        let Some(drag) = self.drag.take() else { return Update::ignored() };
        Update::intent(drag.kind.action(ContactPhase::Cancel, event, &self.tab_strips))
            .with_release().with_clear_override_opt(drag.transform_id)
    }
}

fn sync_divider_transforms(
    id: u32, resolved: Option<&ResolvedLayout>, properties: &ScenePropertyNodes,
    direct: &mut Option<(ctk::DirectTransforms, [f32; 2])>,
) {
    let Some((layout, divider)) = resolved.and_then(|r| Some((r, r.dividers.iter().find(|d| d.id == id)?))) else {
        *direct = None;
        return;
    };
    let db = divider.bounds;
    let horizontal = divider.axis == Axis::Horizontal;
    let neighbors = |far_edge: bool| layout.groups.iter().filter_map(move |group| {
        let b = group.bounds;
        let (start, end, from, to, edge, divider_edge) = if horizontal {
            (b.y, b.y + b.height, db.y, db.y + db.height,
                if far_edge { b.x } else { b.x + b.width }, if far_edge { db.x + db.width } else { db.x })
        } else {
            (b.x, b.x + b.width, db.x, db.x + db.width, b.y, db.y + db.height)
        };
        (start < to + POLICY_DIVIDER_OVERLAP_TOLERANCE && from < end + POLICY_DIVIDER_OVERLAP_TOLERANCE
            && (edge - divider_edge).abs() <= POLICY_DIVIDER_EDGE_TOLERANCE)
            .then(|| properties.transform(&PropertyTarget::Group(group.id))).flatten()
    });
    let ids = neighbors(!horizontal || neighbors(true).next().is_some());
    let mask = if horizontal { [1.0, 0.0] } else { [0.0, 1.0] };
    if direct.as_ref().is_some_and(|(old, axes)| *axes == mask && ids.clone().eq(old.as_ref().iter().copied())) { return; }
    *direct = ctk::DirectTransforms::from_ids(ids).map(|targets| (targets, mask));
}

fn is_optimistic_group_drag(drag: &OptimisticDrag<WorkspaceDragKind>, group_id: u32) -> bool {
    matches!(drag.kind, WorkspaceDragKind::WorkspaceItem {
        item: DockItem::Group { group }, ..
    } if group == group_id)
}
fn is_group_dragged(
    group_id: u32, drag_pres: Option<&WorkspaceDragPresentation>,
    active_drag: Option<&OptimisticDrag<WorkspaceDragKind>>,
) -> bool {
    if let Some(dg) = drag_pres.and_then(|d| d.group.as_ref()) { return dg.id == group_id; }
    active_drag.is_some_and(|d| is_optimistic_group_drag(d, group_id))
}

fn bridge_span(bridge: &PanelBridge) -> Option<(Rect, f32, f32)> {
    let bw = bridge.width();
    if bw <= 0.5 || bridge.anchor.height <= 0.0 { return None; }
    let x = match bridge.direction {
        Edge::Right => bridge.plane - bw,
        Edge::Left => bridge.plane,
        _ => return None,
    };
    let mut env_top = f32::INFINITY;
    let mut env_bot = f32::NEG_INFINITY;
    for r in &bridge.receivers {
        env_top = env_top.min(r.bounds.y);
        env_bot = env_bot.max(r.bounds.y + r.bounds.height);
    }
    if !env_top.is_finite() || !env_bot.is_finite() {
        env_top = bridge.anchor.y;
        env_bot = bridge.anchor.y + bridge.anchor.height;
    }
    let rect = Rect::new(x, bridge.anchor.y - bw, bw, bridge.anchor.height + bw * 2.0);
    (!rect.is_empty()).then_some((rect, env_top, env_bot))
}
fn bridge_cutout_for_group(resolved: &ResolvedLayout, group_id: u32) -> Option<ShadowCutout> {
    let has_vector = resolved.vector_surfaces.iter().any(|v| v.group == group_id);
    let mut union = Rect::ZERO;
    for (_, _, bridge) in resolved.panel_bridges() {
        if !bridge.receivers.iter().any(|r| r.group == group_id) { continue; }
        if !has_vector && bridge.width() <= 0.5 { continue; }
        let Some((span, _, _)) = bridge_span(&bridge) else { continue };
        let col_rect = bounds_to_rect(bridge.anchor);
        union = union.union(span).union(col_rect);
    }
    (!union.is_empty()).then_some(ShadowCutout {
        rect: union,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
    })
}
fn bridge_cutout_for_column(resolved: &ResolvedLayout, col_id: u32) -> Option<ShadowCutout> {
    let mut union = Rect::ZERO;
    for (cid, _, bridge) in resolved.panel_bridges() {
        if cid != col_id { continue; }
        if let Some((span, _, _)) = bridge_span(&bridge) {
            union = union.union(span);
        }
    }
    (!union.is_empty()).then_some(ShadowCutout {
        rect: union,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
    })
}
fn square_origin_corners(mut radii: Radii, direction: Edge) -> Radii {
    let corners = match direction {
        Edge::Top => [true, true, false, false],
        Edge::Right => [false, true, true, false],
        Edge::Bottom => [false, false, true, true],
        Edge::Left => [true, false, false, true],
    };
    for i in 0..4 {
        if corners[i] { radii.0[i] = 0.0; }
    }
    radii
}
pub(crate) fn bridges_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().resolved.is_some_and(|r| {
        r.panel_bridges().iter().any(|(_, _, b)| bridge_span(b).is_some())
    })
}
pub(crate) fn bridges_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    let vec_count = f.resolved.map_or(0usize, |r| r.vector_surfaces.len());
    s.generations.stamp_with(CHROME_DEP_LAYOUT | CHROME_DEP_GLASS, (
        s.workspace.optimistic_layout_key(), vec_count, f.viewport.map(f32::to_bits),
        f.scale.to_bits(), f.zen_effect, f.colors_fp,
    ))
}
pub(crate) fn build_bridges(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, glass) = (ctx.frame(), &ctx.state().glass);
    let mut union_bounds = Rect::ZERO;
    if let Some(resolved) = f.resolved {
        out.with_effect(f.zen_effect, |out| {
            for (col_id, _, bridge) in resolved.panel_bridges() {
                let Some((span, env_top, env_bot)) = bridge_span(&bridge) else { continue };
                union_bounds = union_bounds.union(span);
                let sid = GlassSurfaceId::CollapsedColumn(col_id);
                let st = GlassState::new(glass.mode_for(sid), glass.include_in_embedded_backdrops(sid));
                panel_bridge_surface(out, &f.theme, &bridge, env_top, env_bot, st);
            }
        });
    }
    out.set_base_rect(union_bounds, false);
}

struct ResolvedCollapsedFrame<'a> {
    snapshot: &'a UiSnapshot, column: &'a CollapsedColumnPlacement,
    rect: Rect, radii: Radii, zen_mode: bool, glass: GlassState,
    open_drawer: Option<(u32, Panel, Edge)>,
    bridge_cutout: Option<ShadowCutout>,
}
fn resolve_collapsed_frame<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<ResolvedCollapsedFrame<'a>> {
    let f = ctx.frame();
    let (snapshot, resolved) = (f.snapshot?, f.resolved?);
    let column = resolved.collapsed.iter().find(|c| c.id == id)?;
    let rect = bounds_to_rect(column.bounds);
    if rect.is_empty() { return None; }
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let sid = GlassSurfaceId::CollapsedColumn(column.id);
    let moving = zen_mode || ctx.state().workspace.surface_animating(sid);
    let (mode, bd) = ctx.state().glass.surface_state(sid, moving);
    let mut radii = concentric_window_radii(
        rect, Radii(column.corner_radii), f.viewport, f.chrome.outer_corner_radius,
    );
    let mut open_drawer = None;
    for drawer in &snapshot.customization.column_drawers {
        if let DrawerAnchor::Column { column: c, group, origin } = drawer.anchor
            && c == column.id
            && let Some(layout) = f.effective_layout
            && let Some(placed) = resolve_drawer_placement(drawer, layout, f.viewport, &f.theme.metrics)
        {
            let sq = placed.source_corners(column.bounds);
            for i in 0..4 {
                if sq[i] { radii.0[i] = 0.0; }
            }
            open_drawer = Some((group, origin, placed.direction));
            break;
        }
    }
    let bridge_cutout = bridge_cutout_for_column(resolved, column.id);
    Some(ResolvedCollapsedFrame {
        snapshot, column, rect, radii, zen_mode, glass: GlassState::new(mode, bd),
        open_drawer, bridge_cutout,
    })
}
pub(crate) fn collapsed_column_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    resolve_collapsed_frame(ctx, id).is_some()
}
pub(crate) fn collapsed_column_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return 0 };
    let (f, s) = (ctx.frame(), ctx.state());
    let mut open_hash = 0xcbf2_9ce4_8422_2325u64;
    for d in &cf.snapshot.customization.column_drawers {
        if let DrawerAnchor::Column { column, group, origin } = d.anchor
            && column == id
        {
            open_hash = hash_key((open_hash, group, origin));
        }
    }
    s.generations.stamp_with(CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION, (
        (
            id, s.workspace.optimistic_layout_key(), rect_bits(cf.rect), cf.radii.0.map(f32::to_bits),
            std::mem::discriminant(&cf.glass.mode), cf.glass.include_in_backdrops,
        ),
        (
            cf.zen_mode, f.zen_effect, f.scale.to_bits(), f.colors_fp, open_hash,
            cf.column.open.is_some(), cf.bridge_cutout.map(|c| rect_bits(c.rect)),
        ),
    ))
}

pub(crate) fn build_collapsed_column(id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    use WorkspacePart as P;
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return };
    let (f, s) = (ctx.frame(), ctx.state());
    let (theme, col, cls) = (&f.theme, cf.column, CapySurface::CollapsedColumn);
    let (cid, owner) = (col.id, ComponentKey::CollapsedColumn(col.id));
    let Some(mount) = out.mount_id(&owner) else { return };
    let tx = s.allocator.id_for(PropertyTarget::CollapsedColumn(cid));
    let mut table = s.parts.take_workspace(mount);
    out.set_root_transform(tx);
    out.with_transform(tx, |out| out.with_effect(f.zen_effect, |out| {
        glass_surface_with_cutout(
            out, theme, cls, cf.rect, cf.radii, ShapeKind::Squircle, cf.glass, cf.bridge_cutout,
        );
        if !cf.zen_mode {
            let p = P::CollapsedColumnBody { column: cid, transform_id: tx };
            out.hit_unconditional_shaped(cf.rect, ShapeKind::Squircle, cf.radii, CursorIcon::Default, reg(&mut table, mount, p));
            out.stamp_owner(ComponentKey::Workspace);
        }
        out.with_clip(bounds_to_rect(col.content), cf.radii, |out| {
            for group in &col.groups {
                let div = bounds_to_rect(group.divider);
                if !div.is_empty() {
                    collapsed_column_divider(out, theme, div);
                }
                for icon in &group.icons {
                    let (ir, pan) = (bounds_to_rect(icon.bounds), icon.panel);
                    let visible = ir.intersect(bounds_to_rect(col.content));
                    if visible.is_empty() { continue; }
                    let drawer_match = cf.open_drawer
                        .filter(|&(g, o, _)| g == group.group && o == pan);
                    let open = (col.open.is_some() && group.active == pan) || drawer_match.is_some();
                    let icon_radii = drawer_match.map_or(
                        Radii(icon.corner_radii),
                        |(_, _, dir)| square_origin_corners(Radii(icon.corner_radii), dir),
                    );
                    let nid = a11y::column_icon_node_id(cid, group.group, pan);
                    let p = P::CollapsedColumnIcon { column: cid, group: group.group, panel: pan };
                    let hit = reg(&mut table, mount, p);
                    let st = out.interaction_for_owned(&owner, &hit, Some(nid));
                    let layout = &cf.snapshot.layout.workspace.layout;
                    let (label, symbol) = layout.panel(pan).map_or_else(
                        |_| (pan.localized_label(&cf.snapshot.settings.localization).to_string(), pan.icon()),
                        |c| (c.title_localized(&cf.snapshot.settings.localization), c.icon()),
                    );
                    collapsed_column_icon(out, theme, ir, icon_radii, symbol, open, st);
                    if !cf.zen_mode {
                        out.hit_unconditional_cursor(visible, CursorIcon::Pointer, hit);
                        out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), nid, || labeled_button(
                            format!("column-icon-{}", a11y::panel_slug(pan)),
                            &label, visible,
                        ));
                    }
                }
            }
        });
        out.stamp_owner(owner);
        let grip = bounds_to_rect(col.grip);
        if !grip.is_empty() {
            panel_grip(out, theme, grip, true);
            if !cf.zen_mode {
                let hit = reg(&mut table, mount, P::CollapsedColumnGrip { column: cid, transform_id: tx });
                out.hit_unconditional_cursor(grip, CursorIcon::Grab, hit);
                out.stamp_owner(ComponentKey::Workspace);
            }
        }
    }));
    s.parts.put_workspace(mount, table);
    out.set_base_rect(cf.rect, false);
}

pub(crate) fn handle_collapsed_column_pointer(
    state: &HostState, hit: Option<LocalHit>, event: &PointerEvent,
) -> Update<AppIntent> {
    if event.phase != PointerPhase::Down { return Update::ignored(); }
    match hit.and_then(|h| state.parts.workspace(h)) {
        Some(WorkspacePart::CollapsedColumnIcon { group, panel, .. }) => Update::intent(AppIntent::Ui(
            UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel } },
        )),
        Some(WorkspacePart::CollapsedColumnBody { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

struct ResolvedGroupFrame<'a> {
    snapshot: &'a UiSnapshot, layout: &'a DockLayout, group: &'a GroupPlacement,
    rect: Rect, radii: Radii, translation: [f32; 2], elevated: bool,
    glass: GlassState, effect: EffectId, interactive: bool,
    drag_pres: Option<&'a WorkspaceDragPresentation>,
}

fn resolve_group_frame<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<ResolvedGroupFrame<'a>> {
    let (f, s) = (ctx.frame(), ctx.state());
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let group = f.resolved?.groups.iter().find(|g| g.id == id)?;
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let (drag_pres, active_drag) = (snapshot.workspace_update.drag.as_ref(), s.workspace.drag.as_ref());
    let drag_group = drag_pres.and_then(|d| d.group.as_ref()).filter(|p| p.id == group.id);
    let effect = if group.zen_kept { EffectId::ROOT } else { f.zen_effect };
    let interactive = !zen_mode || group.zen_kept;
    let (mut bb, mut translation, mut elevated) = (group.bounds, [0.0, 0.0], group.floating);
    if let Some(drag) = active_drag.filter(|d| is_optimistic_group_drag(d, group.id)) {
        translation = drag.delta(); elevated = true;
        if let Some(p) = drag_group { (bb.width, bb.height) = (p.bounds.width, p.bounds.height); }
    } else if let Some(p) = drag_group {
        translation = [p.bounds.x - bb.x, p.bounds.y - bb.y]; elevated = true;
        (bb.width, bb.height) = (p.bounds.width, p.bounds.height);
    }
    let rect = bounds_to_rect(bb);
    if rect.is_empty() { return None; }
    let moving = (elevated && (translation[0].abs() > POLICY_MOVE_SETTLE_EPSILON
        || translation[1].abs() > POLICY_MOVE_SETTLE_EPSILON))
        || matches!(active_drag.map(|d| &d.kind), Some(WorkspaceDragKind::Divider { .. }))
        || s.workspace.surface_animating(GlassSurfaceId::Group(group.id))
        || (zen_mode && !group.zen_kept);
    let (mode, bd) = s.glass.surface_state(GlassSurfaceId::Group(group.id), moving);
    let radii = concentric_window_radii(
        rect.translate(translation[0], translation[1]),
        Radii(group.corner_radii), f.viewport, f.chrome.outer_corner_radius,
    );
    Some(ResolvedGroupFrame {
        snapshot, layout, group, rect, radii, translation, elevated,
        glass: GlassState::new(mode, bd), effect, interactive, drag_pres,
    })
}

fn declare_group_a11y(
    gf: &ResolvedGroupFrame<'_>, group_node_id: NodeId, body_rect: Rect,
    strip: Option<&DockTabAllocation>, out: &mut CapyPaintCtx<'_>,
) {
    let (g, loc) = (gf.group, &gf.snapshot.settings.localization);
    let in_body = |b: Bounds| Rect::new(body_rect.x + b.x, body_rect.y + b.y, b.width, b.height);
    let tile_grip = || g.tiles.as_ref().and_then(|t| t.grip).map(in_body).filter(|r| !r.is_empty());
    let grip_rect = if !gf.interactive { None }
        else if let Some(strip) = strip { Some(strip.grip) }
        else if body_rect.width >= panel::MIN_BODY_EXTENT && body_rect.height >= panel::MIN_BODY_EXTENT
            && gf.layout.panel(g.active).is_ok() && let Some(r) = tile_grip()
        { Some(r) }
        else { g.footer_grip.map(in_body).filter(|r| !r.is_empty()) };
    if let Some(gr) = grip_rect {
        out.a11y(Some(group_node_id), NodeId(a11y::GROUP_GRIP_BASE + u64::from(g.id)), || focusable_node(
            Role::Button, format!("group-grip-{}", g.id),
            loc.text(MessageId::DOCUMENTS_DELIVERY_MOVE_GROUP).as_ref(), gr,
        ));
    }
    if gf.interactive && let Some(strip) = strip {
        declare_dock_tabs(out, group_node_id, g.id, &g.panels, g.active, gf.layout, loc, strip);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn declare_dock_tabs(
    out: &mut CapyPaintCtx<'_>, parent: NodeId, group: u32, panels: &[Panel], active: Panel,
    layout: &DockLayout, loc: &layer_ui::Localizer, strip: &DockTabAllocation,
) {
    if !out.declares_a11y() || !out.interactive || strip.clip.is_empty() { return; }
    let mut children = Vec::with_capacity(panels.len());
    for (idx, &panel) in panels.iter().enumerate() {
        let Some(bounds) = strip.visible_tab(idx) else { continue };
        let tid = a11y::panel_tab_node_id(group, panel);
        out.a11y(None, tid, || {
            let label = layout.panel(panel).map_or_else(|_| panel.localized_label(loc).to_string(), |c| c.title_localized(loc));
            let mut node = a11y::labeled_tab(format!("panel-tab-{}", a11y::panel_slug(panel)), &label, ak_rect(bounds));
            if panel == active { node.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
            if strip.scroll_max > 0.0 { node.add_action(accesskit::Action::ScrollIntoView); }
            node
        });
        children.push(tid);
    }
    if !children.is_empty() {
        out.a11y(Some(parent), NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(group)), || container_node(
            Role::TabList, "", format!("{} Tabs", active.localized_label(loc)), ak_rect(strip.clip), children,
        ));
    }
}

pub(crate) struct GroupComponent {
    pub(crate) id: u32,
    pub(crate) panel_output: PanelRenderOutput,
    pub(crate) inventory: Option<PanelInventory>,
    tab_slides: TabSlideTracker<Panel>,
    slide_active: bool,
}
impl GroupComponent {
    pub(crate) fn new(id: u32) -> Self {
        Self {
            id,
            panel_output: PanelRenderOutput::default(),
            inventory: None,
            tab_slides: TabSlideTracker::new(), slide_active: false,
        }
    }
    pub(crate) fn has_active_slide(&self) -> bool { self.slide_active }
    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool { resolve_group_frame(ctx, self.id).is_some() }
    pub(crate) fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        resolve_group_frame(ctx, self.id).map_or([0.0, 0.0], |gf| gf.translation)
    }
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return 0 };
        let (f, s, active) = (ctx.frame(), ctx.state(), gf.group.active);
        let tab_drag = gf.drag_pres.and_then(|d| d.tab.as_ref()).is_some_and(|t| t.group == gf.group.id)
            || s.workspace.is_dragging_tab_in(gf.group.id);
        let slide_ns = (tab_drag || self.tab_slides.is_active(f.now_ns))
            .then_some(f.now_ns);
        let tab_drag_key = tab_drag.then(|| {
            (s.generations.stamp(CHROME_DEP_WORKSPACE_UPDATE), gf.translation.map(f32::to_bits))
        });
        let bridge_cutout = f.resolved.and_then(|r| bridge_cutout_for_group(r, gf.group.id));
        let sdr = (active == Panel::Color).then_some(f.optimistic_sdr).flatten()
            .map(|r| [r.exposure.to_bits(), r.headroom.to_bits()]);
        s.generations.stamp_with(CHROME_DEP_LOCALIZATION | panel_deps_mask(crate::panels::panel_deps(active)), (
            (
                s.group_gens.get(&gf.group.id), s.panel_config_gens.get(&active),
                rect_bits(gf.rect), gf.radii.0.map(f32::to_bits), gf.elevated, gf.interactive,
            ),
            (
                s.panels.state_revision_for(PanelSlot::Group(gf.group.id), active), sdr,
                std::mem::discriminant(&gf.glass.mode), gf.glass.include_in_backdrops, gf.effect,
            ),
            (
                tab_drag_key, slide_ns, s.workspace.tab_offset(gf.group.id).to_bits(), bridge_cutout.map(|c| rect_bits(c.rect)),
                f.scale.to_bits(), f.colors_fp, f.want_inventory || self.inventory.is_some(),
            ),
        ))
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        use WorkspacePart as P;
        self.panel_output = PanelRenderOutput::default(); self.inventory = None;
        self.slide_active = false;
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return };
        let (f, s) = (ctx.frame(), ctx.state());
        let (theme, m, g) = (&f.theme, &f.theme.metrics, gf.group);
        let (gid, active, slot) = (g.id, g.active, PanelSlot::Group(g.id));
        let Some(group_mount) = out.mount_id(&ComponentKey::Group(gid)) else { return };
        let tx = s.allocator.id_for(PropertyTarget::Group(gid));
        out.set_root_transform(tx);
        let cls = if gf.elevated { CapySurface::PanelElevated } else { CapySurface::Panel };
        let group_node_id = NodeId(a11y::PANEL_GROUP_BASE + u64::from(gid));
        let loc = &gf.snapshot.settings.localization;
        let tab_h = if g.tabs_visible { m.tab_bar_height } else { 0.0 };
        let body =
            Rect::new(gf.rect.x, gf.rect.y + tab_h, gf.rect.width, (gf.rect.height - tab_h).max(0.0));
        let cutout = f.resolved.and_then(|r| bridge_cutout_for_group(r, gid));
        let mut g_table = s.parts.take_workspace(group_mount);
        out.with_transform(tx, |out| out.with_effect(gf.effect, |out| {
            if g.tabs_visible {
                tabbed_glass_shell(out, theme, cls, gf.rect, body, gf.radii, gf.glass, cutout);
            } else {
                glass_surface_with_cutout(
                    out, theme, cls, gf.rect, gf.radii, ShapeKind::Squircle, gf.glass, cutout,
                );
            }
            out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), group_node_id, || labeled_node(
                Role::Group, format!("workspace-group-{gid}"),
                active.localized_label(loc).as_ref(), Some(gf.rect),
            ));
            if gf.interactive {
                let bp = P::GroupBody { group: gid, panel: active, transform_id: tx };
                out.hit_unconditional_shaped(gf.rect, ShapeKind::Squircle, gf.radii, CursorIcon::Default, reg(&mut g_table, group_mount, bp));
                out.stamp_owner(ComponentKey::Group(gid));
            }
            out.with_clip(gf.rect, gf.radii, |out| out.with_interactive(gf.interactive, |out| {
                let allocation = g.tabs_visible.then(|| {
                    let strip = paint_group_tabs(ctx, &gf, tx, &mut self.tab_slides, &mut g_table, group_mount, out);
                    self.slide_active = self.tab_slides.is_active(f.now_ns);
                    out.stamp_owner(ComponentKey::Workspace);
                    strip
                });
                if allocation.is_none() { self.tab_slides.clear(); }
                declare_group_a11y(&gf, group_node_id, body, allocation.as_ref(), out);
                s.workspace.remember_tabs(gid, allocation.filter(|_| gf.interactive), gf.translation);
                let mut inv = f.want_inventory.then(|| PanelInventory::new(format!("{active:?}"), gf.rect));
                paint_mounted_panel(
                    s, f, out, slot, active, body, group_node_id, gf.snapshot,
                    Some((gf.layout, g)), &mut self.panel_output, inv.as_mut(),
                );
                self.inventory = inv;
                if let Some(fg) = g.footer_grip {
                    let lg = Rect::new(body.x + fg.x, body.y + fg.y, fg.width, fg.height);
                    if !lg.is_empty() {
                        panel_grip(out, theme, lg, g.axis == Axis::Vertical);
                        let gp = P::GroupGrip { group: gid, panel: active, transform_id: tx };
                        out.hit_cursor(lg, CursorIcon::Grab, reg(&mut g_table, group_mount, gp));
                    }
                }
                out.stamp_owner(ComponentKey::Workspace);
            }));
            if gf.interactive && g.floating {
                let mut current = g.clone();
                current.interpolate_from(rect_to_bounds(gf.rect), 0.0);
                for handle in &current.resize_handles {
                    let (hr, e) = (bounds_to_rect(handle.bounds), handle.edge);
                    if !hr.is_empty() {
                        let hit = reg(&mut g_table, group_mount, P::FloatingResize { group: gid, edge: e });
                        out.hit_unconditional_cursor(hr, resize_edge_cursor(e), hit);
                    }
                }
                out.stamp_owner(ComponentKey::Workspace);
            }
        }));
        s.parts.put_workspace(group_mount, g_table);
        out.set_base_rect(gf.rect, gf.elevated);
    }
    pub(crate) fn handle_pointer(
        &mut self, state: &HostState, hit: Option<LocalHit>, event: &PointerEvent,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| state.parts.workspace(h));
        if event.phase == PointerPhase::Down && matches!(part, Some(WorkspacePart::GroupBody { .. })) {
            Update::consumed()
        } else { Update::ignored() }
    }
}

fn paint_group_tabs(
    ctx: &CapyCtx<'_>, gf: &ResolvedGroupFrame<'_>, tx: TransformId,
    tab_slides: &mut TabSlideTracker<Panel>,
    table: &mut PartTable<WorkspacePart>, mount: MountId, out: &mut CapyPaintCtx<'_>,
) -> DockTabAllocation {
    let (f, s) = (ctx.frame(), ctx.state());
    let (theme, m, group, rect) = (&f.theme, &f.theme.metrics, gf.group, gf.rect);
    let tab_drag = gf.drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group.id);
    let now_ns = f.now_ns;
    let reduced_motion = s.motion.reduced_motion() || gf.snapshot.settings.reduced_motion;
    let items = dock_tab_items(out, theme, gf.layout, &gf.snapshot.settings.localization,
        &group.panels, group.active, &group.tab_presentations, tab_drag, tab_slides,
        now_ns, reduced_motion, gf.translation[0]);
    let dragging = tab_drag.is_some()
        || is_group_dragged(group.id, gf.drag_pres, s.workspace.drag.as_ref())
        || s.workspace.is_dragging_tab_in(group.id);
    let grip_hit = reg(table, mount, WorkspacePart::GroupGrip { group: group.id, panel: group.active, transform_id: tx });
    dock_tab_bar(
        theme, Rect::new(rect.x, rect.y, rect.width, m.tab_bar_height), gf.radii,
        gf.glass.mode, &items, s.workspace.tab_offset(group.id), dragging,
    ).paint(out, theme, |idx| reg(table, mount, WorkspacePart::PanelTab {
        group: group.id, panel: group.panels[idx], index: idx, transform_id: tx,
    }), || grip_hit)
}

pub(crate) fn workspace_visible(ctx: &CapyCtx<'_>) -> bool { ctx.frame().resolved.is_some() }
pub(crate) fn workspace_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    let (Some(snapshot), Some(_)) = (f.snapshot, f.resolved) else { return 0 };
    let outside_drawer = all_drawers(snapshot).any(|d| d.dismissal == DrawerDismissal::OutsideContact);
    let readout_key = a11y::canvas::camera_readout_key(Some(snapshot));
    let zen_mode = snapshot.layout.workspace.zen_mode;
    s.generations.stamp_with(CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION, (
        s.workspace.optimistic_layout_key(), f.viewport.map(f32::to_bits), f.scale.to_bits(),
        outside_drawer, readout_key, zen_mode, f.zen_effect, f.colors_fp,
    ))
}
pub(crate) fn build_workspace(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let (Some(snapshot), Some(resolved)) = (f.snapshot, f.resolved) else { return };
    let (theme, zen_mode) = (&f.theme, snapshot.layout.workspace.zen_mode);
    let Some(mount) = out.mount_id(&ComponentKey::Workspace) else { return };
    let mut table = s.parts.take_workspace(mount);
    for div in &resolved.dividers {
        if div.fixed { continue; }
        let bounds = bounds_to_rect(div.bounds);
        if bounds.is_empty() { continue; }
        if !zen_mode {
            let part = WorkspacePart::Divider { id: div.id, band: div.band, axis: div.axis };
            let cursor = if div.axis == Axis::Horizontal { CursorIcon::ColResize } else { CursorIcon::RowResize };
            out.hit_unconditional_cursor(bounds, cursor, reg(&mut table, mount, part));
        }
        out.a11y(
            Some(a11y::WORKSPACE_CONTAINER_NODE_ID), NodeId(a11y::DIVIDER_BASE + u64::from(div.id)),
            || focusable_node(Role::Splitter, format!("divider-{}", div.id), "", bounds),
        );
    }
    if resolved.phone.is_none() {
        let pill_rect = a11y::canvas::canvas_view_info_rect_for(Some(resolved), f.viewport);
        if !pill_rect.is_empty() {
            let hit = reg(&mut table, mount, WorkspacePart::CanvasViewInfo);
            let st = out.interaction_for_owned(
                &ComponentKey::Workspace, &hit, Some(a11y::CANVAS_VIEW_INFO_NODE_ID),
            );
            let readout = a11y::canvas::camera_readout(Some(snapshot));
            let pill_glass = if zen_mode {
                GlassState::new(GlassMode::MovingOwnsBlur, false)
            } else {
                GlassState::new(GlassMode::StillContentBlur, true)
            };
            out.with_effect(f.zen_effect, |out| {
                status_bubble_pill(out, theme, pill_rect, &readout, st, pill_glass);
                if !zen_mode {
                    out.hit_unconditional_cursor(pill_rect, CursorIcon::Pointer, hit);
                    let owner = ComponentKey::Canvas;
                    out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_VIEW_INFO_NODE_ID, owner, || {
                        let label = snapshot.settings.localization.text(MessageId::COMMAND_ZOOM);
                        labeled_button("canvas-view-info", label.as_ref(), pill_rect)
                    });
                    out.a11y_owned(Some(a11y::CANVAS_VIEW_INFO_NODE_ID), a11y::CANVAS_CAMERA_NODE_ID, owner, || {
                        a11y::label_node("canvas-camera", &readout, pill_rect)
                    });
                }
            });
            out.set_base_rect(pill_rect, false);
        }
    }
    if all_drawers(snapshot).any(|d| d.dismissal == DrawerDismissal::OutsideContact) {
        let hit = reg(&mut table, mount, WorkspacePart::DrawerBackdrop);
        out.hit_unconditional(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), hit);
    }
    s.parts.put_workspace(mount, table);
}

fn drop_hint_rect(ctx: &CapyCtx<'_>) -> Option<Rect> {
    let hint = ctx.frame().snapshot?.workspace_update.drag.as_ref()?.drop_hint.as_ref()?;
    let rect = bounds_to_rect(hint.bounds);
    (!rect.is_empty()).then_some(rect)
}
pub(crate) fn drop_hint_visible(ctx: &CapyCtx<'_>) -> bool { drop_hint_rect(ctx).is_some() }
pub(crate) fn drop_hint_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let Some(rect) = drop_hint_rect(ctx) else { return 0 };
    hash_key((rect_bits(rect), ctx.frame().colors_fp))
}
pub(crate) fn build_drop_hint(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let Some(rect) = drop_hint_rect(ctx) else { return };
    drop_hint_overlay(out, &ctx.frame().theme, rect);
    out.set_base_rect(rect, false);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk::Effect;
    use ctk_scene::{CursorIcon, DrawCmd};
    use layer_ui::{
        CommandId, ContactPhase, CustomizationAction, DockItem, Localizer, Panel, Platform,
        PointerButton, PreparedWorkspace, ResizeEdge, UiAction, UiChange, UiLanguage, UiSession,
        UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
    };

    use crate::{TargetQuery, WorkspaceHost};

    #[derive(Default)]
    struct StubRenderer;

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<StubRenderer> {
        let mut session = UiSession::blank_localized(
            StubRenderer,
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }

    fn snap(session: &mut UiSession<StubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let next = match prev {
            Some(p) => p.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
        };
        Arc::new(next)
    }

    #[test]
    fn actual_dock_tabs_use_native_selected_and_inactive_hover_tints() {
        for dark in [false, true] {
            let vp = [1600.0, 1000.0];
            let mut session = make_session();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            host.set_accessibility_active(true);
            let initial = snap(&mut session, None, 1);
            host.update_snapshot(initial.clone(), 0);
            let idle = host.build_scene(vp, 1.0, Some(dark), 0);
            let multi = host.resolved_layout().unwrap().groups.iter()
                .find(|g| g.tabs_visible && g.panels.len() > 1).unwrap();
            let tx = host.transform(&crate::PropertyTarget::Group(multi.id)).unwrap();
            let r = host.target_rect(TargetQuery::Tab(multi.active)).unwrap();
            let inactive = multi.panels.iter().copied().find(|&p| p != multi.active).unwrap();
            let ir = host.target_rect(TargetQuery::Tab(inactive)).unwrap();
            let node = super::a11y::panel_tab_node_id(multi.id, inactive);
            let tree = host.build_accessibility_tree();
            let tab = tree.nodes.iter().find(|(id, _)| *id == node).unwrap().1.clone();
            assert_eq!(tab.bounds(), Some(ctk::a11y::ak_rect(ir)));
            assert!(tab.supports_action(accesskit::Action::Focus) && tab.supports_action(accesskit::Action::Click));
            let pos = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            let inactive_pos = [ir.x + ir.width * 0.5, ir.y + ir.height * 0.5];
            let fill = |b: &crate::BuiltScene| {
                b.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::GlassPanel { rect, tint, transform, .. }
                        if transform == tx && rect == r => Some(tint),
                    _ => None,
                }).expect("painted selected tab")
            };
            let inactive_fill = |b: &crate::BuiltScene| {
                b.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::QuadSdf { rect, fill, transform, .. }
                        if transform == tx && rect == ir && fill[3] > 0.0 => Some(fill),
                    _ => None,
                })
            };
            let idle_fill = fill(&idle);
            assert!(inactive_fill(&idle).is_none());
            host.pointer_hover(Some(pos), 10_000_000);
            assert_eq!(fill(&host.build_scene(vp, 1.0, Some(dark), 20_000_000)), idle_fill);
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pos, vp, 30_000_000);
            assert!(down.consumed && host.has_pointer_capture());
            for action in down.actions() { session.dispatch(action).unwrap(); }
            assert_eq!(fill(&host.build_scene(vp, 1.0, Some(dark), 40_000_000)), idle_fill);
            let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pos, vp, 50_000_000);
            for action in up.actions() { session.dispatch(action).unwrap(); }
            assert!(!host.has_pointer_capture());
            let acknowledged = snap(&mut session, Some(&initial), 10);
            host.update_snapshot(acknowledged, 55_000_000);
            host.build_scene(vp, 1.0, Some(dark), 55_000_000);
            assert!(!host.has_active_drag());
            host.pointer_hover(Some(inactive_pos), 60_000_000);
            let hovered = host.build_scene(vp, 1.0, Some(dark), 70_000_000);
            assert_eq!(fill(&hovered), idle_fill);
            assert!((inactive_fill(&hovered).expect("inactive tab hover")[3] - 0.08).abs() < 0.001);
            host.pointer_hover(None, 80_000_000);
            assert!(inactive_fill(&host.build_scene(vp, 1.0, Some(dark), 90_000_000)).is_none());
        }
    }

    #[test]
    fn actual_tab_slide_finishes_without_another_pointer_move() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let initial = snap(&mut session, None, 1);
        host.update_snapshot(initial.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let multi = host.resolved_layout().unwrap().groups.iter().find(|g| g.panels.contains(&Panel::Layers) && g.panels.len() >= 2 && g.tabs_visible).unwrap().clone();
        let (p0, p1) = (multi.panels[0], multi.panels[1]);
        let r0 = host.target_rect(TargetQuery::Tab(p0)).unwrap();
        let r1 = host.target_rect(TargetQuery::Tab(p1)).unwrap();
        let start = [r0.x + r0.width * 0.5, r0.y + r0.height * 0.5];
        let end = [r1.x + r1.width * 0.5, start[1]];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 1_000_000);
        for a in down.actions() { session.dispatch(a).unwrap(); }
        let selected = snap(&mut session, Some(&initial), 2);
        host.update_snapshot(selected.clone(), 2_000_000);
        host.build_scene(vp, 1.0, Some(true), 2_000_000);
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, end, vp, 10_000_000);
        for a in mv.actions() { session.dispatch(a).unwrap(); }
        let dragging = snap(&mut session, Some(&selected), 3);
        let preview = dragging.workspace_update.drag.as_ref().and_then(|d| d.tab.as_ref()).expect("shared attached tab preview");
        assert_ne!(preview.preview.offsets.x(1), 0.0);
        host.update_snapshot(dragging.clone(), 11_000_000);
        let b0 = host.build_scene(vp, 1.0, Some(true), 11_000_000);
        assert!(b0.animating && host.has_active_transitions());
        let tx = host.transform(&crate::PropertyTarget::Group(multi.id)).unwrap();
        let config = dragging.layout.workspace.layout.panel(p1).unwrap();
        let label = config.title_localized(&dragging.settings.localization);
        let symbol = config.icon();
        let label_x = |b: &crate::BuiltScene| b.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, icon, transform, .. } if *transform == tx && icon.as_str() == symbol
                && rect.y >= r1.y && rect.y < r1.max_y() => Some(rect.x),
            DrawCmd::TextRun(run) if run.transform == tx && run.text.as_ref() == label.as_str()
                && run.rect.y >= r1.y && run.rect.y < r1.max_y() => Some(run.rect.x),
            _ => None,
        }).expect("neighbor tab content remains painted");
        let x0 = label_x(&b0);
        let bm = host.build_scene(vp, 1.0, Some(true), 71_000_000);
        let xmid = label_x(&bm);
        let be = host.build_scene(vp, 1.0, Some(true), 150_000_000);
        let xend = label_x(&be);
        assert!(xend < xmid && xmid < x0, "neighbor must slide over elapsed time: {x0}, {xmid}, {xend}");
        let settled = host.build_scene(vp, 1.0, Some(true), 300_000_000);
        assert_eq!(label_x(&settled), xend);
        assert!(!host.has_active_transitions() && !settled.animating);
        assert_eq!(host.target_rect(TargetQuery::Tab(p1)), Some(r1), "reorder decisions keep frozen native slots");
        let cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, end, vp, 310_000_000);
        for a in cancel.actions() { session.dispatch(a).unwrap(); }
    }

    #[test]
    fn mounted_divider_reuses_compositor_targets_across_motion_and_layout() {
        let viewport = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap(&mut session, None, 1), 0);
        host.build_scene(viewport, 1.0, Some(true), 0);
        let edge = host.target_rect(TargetQuery::RightColumnEdge).unwrap();
        let start = [edge.x + edge.width * 0.5, edge.y + edge.height * 0.5];
        let targets = |host: &WorkspaceHost| match host.active_direct_gesture() {
            Some(ctk::DirectGestureBinding::Translate { transforms: ctk::DirectTransforms::Many(ids), .. }) => ids,
            other => panic!("expected the shared divider targets, got {other:?}"),
        };
        assert!(host.touch_event(9, ContactPhase::Down, start, viewport, 1).consumed);
        let initial = targets(&host);
        assert!(initial.len() >= 2);
        for step in 1..4 {
            let position = [start[0] - 10.0 * step as f32, start[1]];
            assert!(host.touch_event(9, ContactPhase::Move, position, viewport, step * 2).needs_rebuild);
            assert!(Arc::ptr_eq(&initial, &targets(&host)));
            host.build_scene(viewport, 1.0, Some(true), step * 2 + 1);
            assert!(Arc::ptr_eq(&initial, &targets(&host)));
        }
        host.touch_event(9, ContactPhase::Up, [start[0] - 30.0, start[1]], viewport, 10);
        assert!(host.active_direct_gesture().is_none());
    }

    #[test]
    fn scrolling_a_mounted_dock_strip_updates_the_next_drag_geometry() {
        use super::{a11y, ak_rect, MessageId, NodeId, Rect, Role};
        let viewport = [1600.0, 1000.0];
        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        let panels: Vec<_> = session.layout(viewport).groups.iter().filter(|g| g.id != group)
            .flat_map(|g| g.panels.iter().copied()).take(8).collect();
        for panel in panels {
            session.dispatch(UiAction::MovePanel {
                panel, target: layer_ui::DockTarget::Tab { group, index: None }, viewport,
            }).unwrap();
        }
        session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetTabStyle { group, style: layer_ui::TabStyle::Name },
        }).unwrap();
        let mut host = WorkspaceHost::new();
        let initial = snap(&mut session, None, 1);
        host.update_snapshot(initial.clone(), 0);
        host.build_scene(viewport, 1.0, Some(true), 1);
        let assert_tabs = |host: &WorkspaceHost| {
            let g = host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group).unwrap();
            let tree = host.build_accessibility_tree();
            let node = |id| tree.nodes.iter().find(|(key, _)| *key == id).map(|(_, node)| node).unwrap();
            let list = node(NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(group)));
            let grip = host.hits().iter().find_map(|(r, hit)| matches!(host.parts().workspace(*hit), Some(super::WorkspacePart::GroupGrip { group: id, .. }) if id == group).then_some(*r)).unwrap();
            assert_eq!(list.role(), Role::TabList);
            assert!(list.bounds().unwrap().x1 <= f64::from(grip.x));
            let selected = initial.settings.localization.text(MessageId::NATIVE_SEARCH_SELECTED);
            let mut hidden = Vec::new();
            for &panel in &g.panels {
                let id = a11y::panel_tab_node_id(group, panel);
                assert!(list.children().contains(&id));
                let tab = node(id);
                assert_eq!(tab.role(), Role::Tab);
                assert!(tab.supports_action(accesskit::Action::Click) && tab.supports_action(accesskit::Action::ScrollIntoView));
                assert!(tab.is_selected().is_none(), "UIA Invoke must remain available");
                assert_eq!(tab.state_description(), (panel == g.active).then_some(selected.as_ref()));
                let hit = host.hits().iter().find_map(|(r, hit)| matches!(host.parts().workspace(*hit), Some(super::WorkspacePart::PanelTab { group: id, panel: p, .. }) if id == group && p == panel).then_some(*r));
                if let Some(hit) = hit { assert_eq!(tab.bounds(), Some(ak_rect(hit))); }
                else {
                    assert_eq!(tab.bounds(), Some(ak_rect(Rect::ZERO)), "offscreen tab may not own the tabbar");
                    hidden.push(panel);
                }
            }
            hidden
        };
        let initially_hidden = assert_tabs(&host);
        assert!(!initially_hidden.is_empty(), "actual native-sized strip must overflow");
        let visible = |host: &WorkspaceHost| host.hits().iter().find_map(|(rect, hit)| {
            matches!(host.parts().workspace(*hit), Some(super::WorkspacePart::PanelTab { group: id, .. }) if id == group)
                .then_some([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])
        }).unwrap();
        let first_x = |out: &crate::host::UiEventOutcome| out.actions_iter().find_map(|action| match action {
            UiAction::DragWorkspace { tabs, .. } => tabs.iter().find(|t| t.group == group && t.index == 0).map(|t| t.bounds.x),
            _ => None,
        }).unwrap();
        let before = visible(&host);
        let old_x = first_x(&host.touch_event(1, ContactPhase::Down, before, viewport, 2));
        host.touch_event(1, ContactPhase::Cancel, before, viewport, 3);
        assert!(host.scroll_event(before, [80.0, 0.0], 4).needs_rebuild);
        host.build_scene(viewport, 1.0, Some(true), 5);
        assert_tabs(&host);
        let after = visible(&host);
        assert!(first_x(&host.touch_event(2, ContactPhase::Down, after, viewport, 6)) < old_x);
        let cancel = host.touch_event(2, ContactPhase::Cancel, after, viewport, 7);
        for action in cancel.actions() { session.dispatch(action).unwrap(); }
        let panel = *initially_hidden.last().unwrap();
        let node = a11y::panel_tab_node_id(group, panel);
        let request = |action| accesskit::ActionRequest { action, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        let reveal = host.apply_accessibility_action(request(accesskit::Action::ScrollIntoView), 8);
        assert!(reveal.consumed && reveal.needs_rebuild && reveal.actions().is_empty());
        host.build_scene(viewport, 1.0, Some(true), 9);
        assert!(!assert_tabs(&host).contains(&panel));
        let select = host.apply_accessibility_action(request(accesskit::Action::Click), 10);
        assert!(select.actions().iter().any(|a| matches!(a, UiAction::SelectPanelTab { group: id, panel: p } if *id == group && *p == panel)));
        for action in select.actions() { session.dispatch(action).unwrap(); }
        host.update_snapshot(snap(&mut session, Some(&initial), 2), 11);
        host.build_scene(viewport, 1.0, Some(true), 12);
        assert_tabs(&host);
        assert_eq!(host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group).unwrap().active, panel);
    }

    #[test]
    fn captured_tab_uses_presented_press_geometry_and_live_drop_slots() {
        let viewport = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let initial = snap(&mut session, None, 1);
        host.update_snapshot(initial.clone(), 0);
        host.build_scene(viewport, 1.0, Some(true), 0);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let groups = &host.resolved_layout().unwrap().groups;
        let retire = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        let retired_group = groups.iter().find(|g| g.id == retire).unwrap();
        let source = groups.iter().find(|g| g.tabs_visible && g.panels.len() >= 2 && (g.bounds.x - retired_group.bounds.x).abs() > 50.0).unwrap();
        let rect = host.target_rect(TargetQuery::Tab(source.active)).unwrap();
        let start = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let destination = groups.iter().find(|g| g.id != retire && g.id != source.id).unwrap().id;
        session.dispatch(UiAction::MoveGroup {
            group: retire, target: layer_ui::DockTarget::Tab { group: destination, index: None }, viewport,
        }).unwrap();
        assert_eq!(session.state().workspace.layout.panel_group(Panel::Layers), Some(destination));
        host.update_snapshot(snap(&mut session, Some(&initial), 2), 2);
        host.build_scene(viewport, 1.0, Some(true), 3);
        assert!(host.resolved_layout().unwrap().groups.iter().all(|g| g.id != retire));
        assert!(host.hits().iter().all(|(_, h)| !matches!(host.parts().workspace(*h),
            Some(super::WorkspacePart::PanelTab { group, .. }) if group == retire)));
        host.record_submitted_scene(2);
        let contact = |phase, dx, ns| ctk::PointerEvent::touch(7, phase, [start[0] + dx, start[1]], viewport, ns);
        let geometry = |out: &crate::host::UiEventOutcome| out.actions_iter().find_map(|a| match a {
            UiAction::DragWorkspace { tabs, .. } => Some(tabs.clone()), _ => None,
        }).unwrap();
        let down = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Down, 0.0, 4), 1);
        let press = geometry(&down);
        assert!(press.iter().any(|tab| tab.group == retire));
        host.ack_scene_presented(2);
        let moved = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Move, 18.0, 5), 0);
        assert!(moved.actions_iter().any(|action| matches!(action, UiAction::BeginTabDrag { tabs, .. } if Arc::ptr_eq(tabs, &press))));
        let live = geometry(&moved);
        assert!(!live.iter().any(|tab| tab.group == retire));
        let next = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Move, 24.0, 6), 0);
        assert!(Arc::ptr_eq(&live, &geometry(&next)));
        let up = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Up, 24.0, 7), 0);
        assert!(Arc::ptr_eq(&live, &geometry(&up)));
    }

    #[test]
    fn single_tab_tear_off_keeps_multi_tab_group_stationary_while_grip_moves_group() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0, 0);
        let built = host.build_scene(vp, 1.0, Some(true), 0);

        let multi = host
            .resolved_layout()
            .unwrap()
            .groups
            .iter()
            .find(|g| g.tabs_visible && g.panels.len() >= 2)
            .cloned()
            .expect("multi-tab group");
        let group_tx = host
            .transform(&crate::PropertyTarget::Group(multi.id))
            .expect("group transform");
        let tab_rect = host
            .hits()
            .iter()
            .find_map(|(r, h)| match host.parts().workspace(*h) {
                Some(super::WorkspacePart::PanelTab { group, panel, .. })
                    if group == multi.id && panel == multi.panels[0] =>
                {
                    Some(*r)
                }
                _ => None,
            })
            .expect("panel tab hit");

        let start = [tab_rect.x + tab_rect.width * 0.5, tab_rect.y + tab_rect.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 1_000_000);
        assert!(down.consumed);
        let mv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [start[0] + 60.0, start[1]],
            vp,
            10_000_000,
        );
        assert!(
            !mv.effects().iter().any(|e| matches!(e, Effect::OverrideTransform(tx, _) if *tx == group_tx)),
            "dragging one tab of a multi-tab group must not override the whole group transform"
        );
        assert!(host.active_direct_gesture().is_none());
        assert!(mv.actions().iter().any(|a| matches!(a, UiAction::BeginTabDrag { .. })));
        assert!(mv.actions().iter().any(|a| matches!(
            a,
            UiAction::DragWorkspace { item: DockItem::Panel { panel }, phase: ContactPhase::Move, .. }
                if *panel == multi.panels[0]
        )));
        let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, start, vp, 20_000_000);

        let grip = host.target_rect(TargetQuery::GroupGrip(multi.active)).expect("group grip");
        let gstart = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, gstart, vp, 30_000_000);
        let gmv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [gstart[0] - 50.0, gstart[1] + 20.0],
            vp,
            40_000_000,
        );
        assert!(gmv.effects().iter().any(|e| matches!(e, Effect::OverrideTransform(tx, _) if *tx == group_tx)));

        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::ConcaveFillet { rect, .. }
                if (rect.width - 6.0).abs() < 0.5 && (rect.height - 6.0).abs() < 0.5
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-grip-symbolic"
        )));
    }

    #[test]
    fn floating_resize_handles_are_reachable_outside_group_clip_with_all_eight_cursors() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Layers)).expect("layers grip");
        let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
        let target = [760.0, 460.0];
        for (phase, pos, t) in [
            (ContactPhase::Down, start, 1_000_000),
            (ContactPhase::Move, target, 10_000_000),
            (ContactPhase::Up, target, 20_000_000),
        ] {
            let out = host.pointer_event(phase, PointerButton::Primary, pos, vp, t);
            for a in out.actions() {
                let _ = session.dispatch(a);
            }
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(s1, 30_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 30_000_000);

        let floating = host
            .resolved_layout()
            .unwrap()
            .groups
            .iter()
            .find(|g| g.floating)
            .cloned()
            .expect("floating group");
        assert_eq!(floating.resize_handles.len(), 8);

        let expected = |edge: ResizeEdge| match edge {
            ResizeEdge::Left | ResizeEdge::Right => CursorIcon::EwResize,
            ResizeEdge::Top | ResizeEdge::Bottom => CursorIcon::NsResize,
            ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorIcon::NwseResize,
            ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorIcon::NeswResize,
        };

        let gb = floating.bounds;
        for handle in &floating.resize_handles {
            let hb = handle.bounds;
            let px = match handle.edge {
                ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft => hb.x + 1.0,
                ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight => hb.x + hb.width - 1.0,
                ResizeEdge::Top | ResizeEdge::Bottom => hb.x + hb.width * 0.5,
            };
            let py = match handle.edge {
                ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight => hb.y + 1.0,
                ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight => hb.y + hb.height - 1.0,
                ResizeEdge::Left | ResizeEdge::Right => hb.y + hb.height * 0.5,
            };
            let outside_group = px < gb.x || px > gb.x + gb.width || py < gb.y || py > gb.y + gb.height;
            assert!(outside_group, "probe point for {:?} must lie outside group clip", handle.edge);
            let _ = host.pointer_hover(Some([px, py]), 40_000_000);
            assert_eq!(host.desired_cursor(), expected(handle.edge), "cursor for {:?}", handle.edge);
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [px, py], vp, 50_000_000);
            assert!(down.actions().iter().any(|a| matches!(
                a,
                UiAction::ResizeFloating { group, edge, phase: ContactPhase::Down, .. }
                    if *group == floating.id && *edge == handle.edge
            )));
            let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, [px, py], vp, 60_000_000);
        }
    }

    #[test]
    fn collapsed_column_double_click_triggers_200ms_expand_and_respects_reduced_motion() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let layers_group = session
            .state()
            .workspace
            .layout
            .panel_group(Panel::Layers)
            .expect("layers group");
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnCollapsed {
                    group: layers_group,
                    collapsed: true,
                },
            })
            .unwrap();
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let col = host
            .resolved_layout()
            .unwrap()
            .collapsed
            .iter().find(|c| c.groups.iter().any(|g| g.group == layers_group))
            .cloned()
            .expect("collapsed Layers column");
        let grip_pt = [col.grip.x + col.grip.width * 0.5, col.grip.y + col.grip.height * 0.5];

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 10_000_000);
        for a in down.actions() { session.dispatch(a).unwrap(); }
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, grip_pt, vp, 20_000_000);
        for a in up.actions() { session.dispatch(a).unwrap(); }
        let released = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(released.clone(), 30_000_000);
        host.build_scene(vp, 1.0, Some(true), 30_000_000);
        let dbl = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 80_000_000);
        assert!(dbl.actions().iter().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { collapsed: false, .. } }
        )));
        for action in dbl.actions() { session.dispatch(action).unwrap(); }
        let s1 = snap(&mut session, Some(&released), 3);
        assert!(s1.layout_input.resolve(vp).groups.iter().any(|g| g.id == layers_group), "owner expanded requested Layers group");
        host.update_snapshot(s1.clone(), 80_000_000);
        let first = host.build_scene(vp, 1.0, Some(true), 80_000_000);
        assert!(first.animating, "first accepted expansion scene must start motion");
        let mid = host.build_scene(vp, 1.0, Some(true), 180_000_000);
        assert!(mid.animating && host.has_active_transitions());
        let width_at = |h: &WorkspaceHost| h.resolved_layout().unwrap().groups.iter()
            .find(|g| g.id == layers_group).expect("expanded Layers group").bounds.width;
        let partial = width_at(&host);
        let settled = host.build_scene(vp, 1.0, Some(true), 300_000_000);
        assert!(!settled.animating);
        let width = width_at(&host);
        assert!(partial > col.bounds.width && partial < width);

        let mut host_rm = WorkspaceHost::new();
        host_rm.set_reduced_motion(true);
        host_rm.update_snapshot(s0, 0);
        let _ = host_rm.build_scene(vp, 1.0, Some(true), 0);
        host_rm.update_snapshot(s1, 80_000_000);
        let after = host_rm.build_scene(vp, 1.0, Some(true), 90_000_000);
        assert!(!after.animating);
        assert_eq!(width_at(&host_rm), width);
    }

    #[test]
    fn visible_status_pill_matches_canvas_view_info_a11y_rect_clicks_fit_and_stays_idle() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0, 0);
        let built = host.build_scene(vp, 1.0, Some(true), 0);

        let tree = host.build_accessibility_tree();
        let node = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("canvas-view-info"))
            .map(|(_, n)| n)
            .expect("canvas-view-info a11y node");
        let ak = node.bounds().expect("canvas-view-info bounds");
        let pill_center = [((ak.x0 + ak.x1) * 0.5) as f32, ((ak.y0 + ak.y1) * 0.5) as f32];

        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.tabular_nums && run.text.contains('%') && run.text.contains('°')
        )));
        let _ = host.pointer_hover(Some(pill_center), 5_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::Pointer);

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pill_center, vp, 10_000_000);
        assert!(down.consumed);
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pill_center, vp, 20_000_000);
        assert!(up.actions().iter().any(|a| matches!(a, UiAction::Invoke { command: CommandId::FitCanvas })));

        let _ = host.pointer_hover(None, 30_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 30_000_000);
        let idle = host.build_scene(vp, 1.0, Some(true), 40_000_000);
        assert!(!idle.scene.full_redraw && idle.scene.dirty_rects.is_empty());
    }
}
