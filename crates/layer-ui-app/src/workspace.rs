use std::time::Duration;

use accesskit::{NodeId, Rect as AkRect, Role};
use ctk::a11y::{ak_rect, container_node, focusable_node, labeled_button, labeled_node};
pub use ctk::concentric_window_radii;
use ctk::widget::tab_bar::{TAB_FOOT_RADIUS, TabSlideTracker};
use ctk::{
    AnimProp, AnimTarget, Animation, DockTabBar, DockTabItem, DoubleClickTracker, Effect,
    Interaction, LocalHit, MountId, OptimisticDrag, PartTable, PointerEvent, PointerPhase,
    TabBarCatalog, Transition, Update, hash_key, resize_rect_by_edges,
};
use ctk_scene::{CursorIcon, EffectId, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, TransformId};
use layer_ui::{
    Axis, Bounds, CollapsedColumnPlacement, CommandId, ContactPhase, CustomizationAction, DockItem,
    DockLayout, DrawerAnchor, DrawerDismissal, Edge, GroupPlacement, MessageId, Panel, PanelBridge,
    ResizeEdge, ResolvedLayout, TabHit, UiAction, UiSnapshot, WorkspaceDragPresentation,
};
use layer_ui_kit::components::surface::{
    GlassState, TAB_GRIP_ICON, collapsed_column_divider, collapsed_column_icon, drop_hint_overlay,
    glass_surface_with_cutout, panel_bridge_surface, panel_grip, status_bubble_pill,
    tab_grip_color, tabbed_glass_shell,
};
use layer_ui_kit::{
    CAPY_METRICS, CapySurface, CapyTabBar, bounds_to_rect, metrics::{panel, workspace},
    rect_to_bounds,
};
use crate::{
    a11y,
    drawers::{all_drawers, resolve_drawer_placement},
    glass::GlassSurfaceId,
    hit::{ComponentKey, PanelSlot, SceneHits},
    host::{CapyCtx, DirectGestureBinding, HostState},
    inventory::PanelInventory,
    panel_ctx::{PanelA11y, PanelRenderOutput, paint_mounted_panel},
    panels::AppIntent,
    property_nodes::{PropertyTarget, ScenePropertyNodes},
    retained::{
        CHROME_DEP_GLASS, CHROME_DEP_LAYOUT, CHROME_DEP_LOCALIZATION,
        CHROME_DEP_WORKSPACE_UPDATE, CapyPaintCtx, panel_deps_mask, rect_bits,
    },
    targets::{A11yBinding, ScenePartTables},
};

const POLICY_DIVIDER_EDGE_TOLERANCE: f32 = 20.0;
const POLICY_DIVIDER_OVERLAP_TOLERANCE: f32 = 16.0;
const POLICY_DIRECT_GESTURE_MAX_DELTA: f32 = 120.0;
const POLICY_TAB_DRAG_THRESHOLD: f32 = 4.0;
const POLICY_MOVE_SETTLE_EPSILON: f32 = 0.1;
const POLICY_COLUMN_ANIM_DURATION_NS: u64 = 200_000_000;
const POLICY_COLUMN_SLIDE_FALLBACK: f32 = 240.0;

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
    Divider { id: u32, optimistic_layout: Box<DockLayout> },
    WorkspaceItem {
        item: DockItem, group_id: Option<u32>, move_group: bool, frozen_tabs: Vec<TabHit>,
        tab_clip: Option<Bounds>, started_tab_drag: bool,
    },
    FloatingResize { group: u32, edge: ResizeEdge, start_bounds: Bounds },
}
impl WorkspaceDragKind {
    fn action(&self, phase: ContactPhase, ev: &PointerEvent, tabs: Vec<TabHit>) -> AppIntent {
        use UiAction as U;
        let (position, viewport) = (ev.pos, ev.viewport);
        AppIntent::Ui(match *self {
            Self::Divider { id, .. } => U::DragDivider { id, phase, position, viewport },
            Self::WorkspaceItem { item, .. } => U::DragWorkspace { item, phase, position, viewport, tabs },
            Self::FloatingResize { group, edge, .. } => U::ResizeFloating { group, edge, phase, position, viewport },
        })
    }
}

fn optimistic_floating_bounds(drag: &OptimisticDrag<WorkspaceDragKind>, group_id: u32) -> Option<Bounds> {
    use ResizeEdge as E;
    let WorkspaceDragKind::FloatingResize { group, edge, start_bounds } = &drag.kind else { return None };
    if *group != group_id { return None; }
    let edges = [
        matches!(edge, E::Left | E::TopLeft | E::BottomLeft),
        matches!(edge, E::Right | E::TopRight | E::BottomRight),
        matches!(edge, E::Top | E::TopLeft | E::TopRight),
        matches!(edge, E::Bottom | E::BottomLeft | E::BottomRight),
    ];
    Some(rect_to_bounds(resize_rect_by_edges(
        bounds_to_rect(*start_bounds), drag.delta(),
        [layer_ui::TOOL_PANEL_MIN_WIDTH, workspace::FLOATING_MIN_HEIGHT], edges,
    )))
}
fn all_tabs(hits: &SceneHits, parts: &ScenePartTables) -> Vec<TabHit> {
    hits.iter().filter_map(|(rect, hit)| match parts.workspace(*hit) {
        Some(WorkspacePart::PanelTab { group, index, .. }) => {
            Some(TabHit { group, index, bounds: rect_to_bounds(*rect) })
        }
        _ => None,
    }).collect()
}
fn group_tab_clip(tabs: &[TabHit], resolved: Option<&ResolvedLayout>, group: u32) -> Option<Bounds> {
    let first = tabs.first()?;
    let width = resolved?.groups.iter().find(|g| g.id == group).map(|g| {
        let grip = CAPY_METRICS.tab_grip_width.max(workspace::TAB_GRIP_MIN_WIDTH);
        (g.bounds.width - grip).max(workspace::TAB_CLIP_MIN_WIDTH)
    })?;
    Some(Bounds { x: first.bounds.x, y: first.bounds.y, width, height: first.bounds.height })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceClickTarget { Divider(u32), Group(u32), CollapsedColumn(u32) }

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    drag: Option<OptimisticDrag<WorkspaceDragKind>>,
    last_click: DoubleClickTracker<WorkspaceClickTarget>,
    canvas_view_info_pressed: bool,
}
impl WorkspaceController {
    pub fn new() -> Self { Self::default() }
    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some() || self.canvas_view_info_pressed
    }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> (bool, Option<TransformId>) {
        OptimisticDrag::reconcile(&mut self.drag, acked_action_seq)
    }
    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        match self.drag.as_ref().map(|d| &d.kind) {
            Some(WorkspaceDragKind::Divider { optimistic_layout, .. }) => Some(optimistic_layout),
            _ => None,
        }
    }
    pub(crate) fn optimistic_layout_key(&self) -> Option<(u32, [u32; 2])> {
        let d = self.drag.as_ref()?;
        match d.kind {
            WorkspaceDragKind::Divider { id, .. } => Some((id, d.current.map(f32::to_bits))),
            _ => None,
        }
    }
    pub(crate) fn is_dragging_tab_in(&self, group: u32) -> bool {
        self.drag.as_ref().is_some_and(|d| {
            !d.is_released()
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
    pub(crate) fn sync_drag_transform(&mut self, property_nodes: &ScenePropertyNodes) {
        if let Some(d) = self.drag.as_mut()
            && let WorkspaceDragKind::WorkspaceItem { group_id: Some(gid), move_group: true, .. } = d.kind
        {
            d.transform_id = property_nodes.transform(&PropertyTarget::Group(gid));
        }
    }
    pub(crate) fn ordered_group_ids(
        &self, resolved: &ResolvedLayout, drag_pres: Option<&WorkspaceDragPresentation>,
    ) -> Vec<u32> {
        let (mut docked, mut floating, mut dragging) = (Vec::new(), Vec::new(), Vec::new());
        for g in &resolved.groups {
            if is_group_dragged(g.id, drag_pres, self.drag.as_ref()) { dragging.push(g.id); }
            else if g.floating { floating.push(g.id); }
            else { docked.push(g.id); }
        }
        docked.extend(floating);
        docked.extend(dragging);
        docked
    }

    pub fn active_direct_gesture(
        &self, resolved: Option<&ResolvedLayout>, property_nodes: &ScenePropertyNodes,
    ) -> Option<DirectGestureBinding> {
        use ResizeEdge as E;
        let drag = self.drag.as_ref().filter(|d| !d.is_released())?;
        let bind = |txs, mask| DirectGestureBinding::translate(
            txs, drag.current, [0.0, 0.0], mask, POLICY_DIRECT_GESTURE_MAX_DELTA,
        );
        match &drag.kind {
            WorkspaceDragKind::WorkspaceItem { move_group: false, .. } => None,
            WorkspaceDragKind::WorkspaceItem { .. } => drag.direct_gesture([0.0, 0.0]),
            WorkspaceDragKind::Divider { id, .. } => {
                let resolved = resolved?;
                let div = resolved.dividers.iter().find(|d| d.id == *id)?;
                let (mut txs, db, tol) = (Vec::new(), div.bounds, POLICY_DIVIDER_OVERLAP_TOLERANCE);
                let collect = |out: &mut Vec<TransformId>, edge: f32,
                               g_edge: fn(&Bounds) -> f32, horiz: bool| {
                    for g in &resolved.groups {
                        let (a0, al, b0, bl) = if horiz {
                            (g.bounds.y, g.bounds.height, db.y, db.height)
                        } else { (g.bounds.x, g.bounds.width, db.x, db.width) };
                        if a0 < b0 + bl + tol && a0 + al > b0 - tol
                            && (g_edge(&g.bounds) - edge).abs() <= POLICY_DIVIDER_EDGE_TOLERANCE
                            && let Some(tx) = property_nodes.transform(&PropertyTarget::Group(g.id))
                        { out.push(tx); }
                    }
                };
                let mask = if div.axis == Axis::Horizontal {
                    collect(&mut txs, db.x + db.width, |g| g.x, true);
                    if txs.is_empty() { collect(&mut txs, db.x, |g| g.x + g.width, true); }
                    [1.0, 0.0]
                } else { collect(&mut txs, db.y + db.height, |g| g.y, false); [0.0, 1.0] };
                (!txs.is_empty()).then(|| bind(txs, mask))
            }
            WorkspaceDragKind::FloatingResize { group, edge, .. } => {
                let tx = property_nodes.transform(&PropertyTarget::Group(*group))?;
                let mask = match edge {
                    E::Left | E::BottomLeft => [1.0, 0.0], E::Top | E::TopRight => [0.0, 1.0],
                    E::TopLeft => [1.0, 1.0], _ => return None,
                };
                Some(bind(vec![tx], mask))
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
        let start_column_slide = |st: &mut HostState, tx: TransformId, dx: f32| {
            if st.shell.motion.reduced_motion()
                || st.snapshot.as_deref().is_some_and(|s| s.settings.reduced_motion)
            {
                return;
            }
            let tr = Transition::new(
                AnimProp::Translation,
                CAPY_METRICS.motion.ease_out,
                Duration::from_nanos(POLICY_COLUMN_ANIM_DURATION_NS),
            );
            st.shell.motion.start(Animation::tween(
                AnimTarget::Transform(tx),
                tr,
                [dx, 0.0],
                [0.0, 0.0],
                ev.now_ns,
            ));
        };
        let start_drag = |st: &mut HostState, kind: D, tx: Option<TransformId>, tabs: Vec<TabHit>| {
            st.generations.bump_glass();
            let intent = kind.action(C::Down, ev, tabs);
            st.workspace.drag = Some(OptimisticDrag::start(kind, tx, ev.pos));
            intent
        };
        let start_group_drag = |st: &mut HostState, group: u32, tid: TransformId, item: DockItem, move_group: bool| {
            let tx = move_group.then(|| {
                st.property_nodes.transform(&PropertyTarget::Group(group)).unwrap_or(tid)
            });
            let tabs = all_tabs(&st.hits, &st.parts);
            let frozen: Vec<_> = tabs.iter().filter(|t| t.group == group).cloned().collect();
            let tab_clip = group_tab_clip(&frozen, st.resolved.as_ref(), group);
            if move_group {
                st.glass.mark_moving(GlassSurfaceId::Group(group));
            }
            let kind = D::WorkspaceItem {
                item, group_id: Some(group), move_group, frozen_tabs: frozen, tab_clip,
                started_tab_drag: false,
            };
            start_drag(st, kind, tx, tabs)
        };
        match ev.phase {
            PointerPhase::Down => match hit.and_then(|h| state.parts.workspace(h)) {
                Some(P::Divider { id, .. }) => {
                    if state.workspace.last_click.record(CT::Divider(id), ev.pos, ev.now_ns) {
                        return ui(UiAction::ResetColumnWidth { id, viewport: vp });
                    }
                    let Some(mut opt) = state.snapshot.as_deref().map(|s| s.layout.workspace.layout.clone())
                    else { return Update::consumed() };
                    let _ = opt.resize_workspace(id, ev.pos, vp);
                    if let Some(res) = state.resolved.as_ref() {
                        for g in &res.groups { state.shell.glass.mark_moving(GlassSurfaceId::Group(g.id)); }
                    }
                    let kind = D::Divider { id, optimistic_layout: Box::new(opt) };
                    Update::intent(start_drag(state, kind, None, Vec::new())).with_capture()
                }
                Some(P::GroupGrip { group, transform_id, .. }) => {
                    if state.workspace.last_click.record(CT::Group(group), ev.pos, ev.now_ns) {
                        let slide_dx = state.resolved.as_ref()
                            .and_then(|r| r.groups.iter().find(|g| g.id == group))
                            .map_or(0.0, |g| {
                                let w = g.bounds.width.max(CAPY_METRICS.tile_size);
                                if g.bounds.x + g.bounds.width * 0.5 < vp[0] * 0.5 { w } else { -w }
                            });
                        if slide_dx.abs() > POLICY_MOVE_SETTLE_EPSILON {
                            let col_tx = state.allocator.id_for(PropertyTarget::CollapsedColumn(group));
                            start_column_slide(state, col_tx, slide_dx);
                        }
                        return ui(UiAction::DoubleClickPanelHandle { group, viewport: vp });
                    }
                    let intent = start_group_drag(state, group, transform_id, DockItem::Group { group }, true);
                    Update::intent(intent).with_capture()
                }
                Some(P::PanelTab { group, panel, transform_id, .. }) => {
                    let multi_tab = state.resolved.as_ref()
                        .and_then(|r| r.groups.iter().find(|g| g.id == group))
                        .is_some_and(|g| g.panels.len() > 1);
                    let drag = start_group_drag(
                        state, group, transform_id, DockItem::Panel { panel }, !multi_tab,
                    );
                    ui(UiAction::SelectPanelTab { group, panel }).with_intent(drag).with_capture()
                }
                Some(P::FloatingResize { group, edge }) => {
                    let start_bounds = state.resolved.as_ref()
                        .and_then(|r| r.groups.iter().find(|g| g.id == group)).map_or_default(|g| g.bounds);
                    state.glass.mark_moving(GlassSurfaceId::Group(group));
                    let kind = D::FloatingResize { group, edge, start_bounds };
                    Update::intent(start_drag(state, kind, None, Vec::new())).with_capture()
                }
                Some(P::CollapsedColumnGrip { column, transform_id }) => {
                    if state.workspace.last_click.record(CT::CollapsedColumn(column), ev.pos, ev.now_ns) {
                        let col = state.resolved.as_ref()
                            .and_then(|r| r.collapsed.iter().find(|c| c.id == column))
                            .cloned();
                        if let Some(col) = col {
                            let dx = if col.bounds.x + col.bounds.width * 0.5 < vp[0] * 0.5 {
                                -POLICY_COLUMN_SLIDE_FALLBACK
                            } else {
                                POLICY_COLUMN_SLIDE_FALLBACK
                            };
                            for g in &col.groups {
                                let gtx = state.allocator.id_for(PropertyTarget::Group(g.group));
                                start_column_slide(state, gtx, dx);
                            }
                            return ui(col.expand_action());
                        }
                    }
                    let tx = state.property_nodes
                        .transform(&PropertyTarget::CollapsedColumn(column)).or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::CollapsedColumn(column));
                    let kind = D::WorkspaceItem {
                        item: DockItem::Column { column }, group_id: None, move_group: true,
                        frozen_tabs: Vec::new(), tab_clip: None, started_tab_drag: false,
                    };
                    Update::intent(start_drag(state, kind, tx, Vec::new())).with_capture()
                }
                Some(P::CollapsedColumnBody { column, .. }) => {
                    if state.workspace.last_click.record(CT::CollapsedColumn(column), ev.pos, ev.now_ns) {
                        let col = state.resolved.as_ref()
                            .and_then(|r| r.collapsed.iter().find(|c| c.id == column))
                            .cloned();
                        if let Some(col) = col {
                            let dx = if col.bounds.x + col.bounds.width * 0.5 < vp[0] * 0.5 {
                                -POLICY_COLUMN_SLIDE_FALLBACK
                            } else {
                                POLICY_COLUMN_SLIDE_FALLBACK
                            };
                            for g in &col.groups {
                                let gtx = state.allocator.id_for(PropertyTarget::Group(g.group));
                                start_column_slide(state, gtx, dx);
                            }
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
                    let rect = a11y::canvas::canvas_view_info_rect_for(state.resolved.as_ref(), vp);
                    if rect.contains(ev.pos) {
                        return ui(UiAction::Invoke { command: CommandId::FitCanvas }).with_release();
                    }
                    return Update::consumed().with_release();
                }
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                if ev.phase == PointerPhase::Move {
                    let (delta, dist, tx) = (drag.move_to(ev.pos), drag.distance(), drag.transform_id);
                    if let D::WorkspaceItem { item, move_group, frozen_tabs, tab_clip, started_tab_drag, .. } =
                        &mut drag.kind
                    {
                        let do_move = *move_group;
                        let mut upd = Update::consumed();
                        if matches!(item, DockItem::Panel { .. }) && !*started_tab_drag
                            && dist >= POLICY_TAB_DRAG_THRESHOLD && let Some(clip) = *tab_clip
                        {
                            upd.push_intent(AppIntent::Ui(
                                UiAction::BeginTabDrag { tabs: frozen_tabs.clone(), clip },
                            ));
                            *started_tab_drag = true;
                        }
                        let tabs = all_tabs(&state.shell.hits, &state.parts);
                        upd.push_intent(drag.kind.action(C::Move, ev, tabs));
                        if do_move && let Some(t) = tx {
                            upd.push_effect(Effect::OverrideTransform(t, delta));
                        }
                        upd
                    } else {
                        if let D::Divider { id, optimistic_layout } = &mut drag.kind {
                            let _ = optimistic_layout.resize_workspace(*id, ev.pos, vp);
                        }
                        Update::intent(drag.kind.action(C::Move, ev, Vec::new()))
                    }
                } else {
                    let tx = drag.release(ev.pos, state.shell.next_action_seq());
                    if let D::Divider { id, optimistic_layout } = &mut drag.kind {
                        let _ = optimistic_layout.resize_workspace(*id, ev.pos, vp);
                    }
                    let tabs = if matches!(drag.kind, D::WorkspaceItem { .. }) {
                        all_tabs(&state.shell.hits, &state.parts)
                    } else { Vec::new() };
                    let intent = drag.kind.action(C::Up, ev, tabs);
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
        let Some(mut drag) = self.drag.take() else { return Update::ignored() };
        let tabs = match &mut drag.kind {
            WorkspaceDragKind::WorkspaceItem { frozen_tabs, .. } => std::mem::take(frozen_tabs),
            _ => Vec::new(),
        };
        Update::intent(drag.kind.action(ContactPhase::Cancel, event, tabs))
            .with_release().with_clear_override_opt(drag.transform_id)
    }
}

fn is_optimistic_group_drag(drag: &OptimisticDrag<WorkspaceDragKind>, group_id: u32) -> bool {
    matches!(drag.kind, WorkspaceDragKind::WorkspaceItem {
        item: DockItem::Group { .. }, group_id: Some(gid), move_group: true, ..
    } if gid == group_id)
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
    let (mode, bd) = ctx.state().glass.surface_state(GlassSurfaceId::CollapsedColumn(column.id), zen_mode);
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
    let mut bindings = s.a11y_bindings.take(mount);
    out.set_root_transform(tx);
    out.with_transform(tx, |out| out.with_effect(f.zen_effect, |out| {
        glass_surface_with_cutout(
            out, theme, cls, cf.rect, cf.radii, ShapeKind::Squircle, cf.glass, cf.bridge_cutout,
        );
        if !cf.zen_mode {
            let p = P::CollapsedColumnBody { column: cid, transform_id: tx };
            out.hit_unconditional(cf.rect, reg(&mut table, mount, p));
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
                    if ir.is_empty() { continue; }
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
                    collapsed_column_icon(out, theme, ir, icon_radii, pan.icon(), open, st);
                    if !cf.zen_mode {
                        out.hit_unconditional_cursor(ir, CursorIcon::Pointer, hit);
                        bindings.insert(nid, A11yBinding::CollapsedColumnIcon {
                            group: group.group, panel: pan,
                        });
                        out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), nid, || labeled_button(
                            format!("column-icon-{}", a11y::panel_slug(pan)),
                            pan.localized_label(&cf.snapshot.settings.localization).as_ref(), ir,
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
    s.a11y_bindings.put(mount, bindings);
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
    if let Some(opt) = active_drag.and_then(|d| optimistic_floating_bounds(d, group.id)) {
        bb = opt; elevated = true;
    } else if let Some(drag) = active_drag.filter(|d| is_optimistic_group_drag(d, group.id)) {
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
    tab_grip_rect: Option<Rect>, tab_rects: Option<&[Rect]>, out: &mut CapyPaintCtx<'_>,
) {
    let (g, loc) = (gf.group, &gf.snapshot.settings.localization);
    let in_body = |b: Bounds| Rect::new(body_rect.x + b.x, body_rect.y + b.y, b.width, b.height);
    let tile_grip = || g.tiles.as_ref().and_then(|t| t.grip).map(in_body).filter(|r| !r.is_empty());
    let grip_rect = if !gf.interactive { None }
        else if let Some(gr) = tab_grip_rect { Some(gr) }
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
    if !out.declares_a11y() { return; }
    let tabbar_ak = AkRect::new(
        f64::from(gf.rect.x), f64::from(gf.rect.y),
        f64::from(gf.rect.x + gf.rect.width), f64::from(gf.rect.y + workspace::TAB_A11Y_BAR_HEIGHT),
    );
    let mut tab_ids = Vec::with_capacity(g.panels.len());
    for (idx, &panel) in g.panels.iter().enumerate() {
        let tid = a11y::panel_tab_node_id(g.id, panel);
        let bounds = tab_rects.filter(|_| gf.interactive)
            .and_then(|rects| rects.get(idx)).map_or(tabbar_ak, |r| ak_rect(*r));
        out.a11y(None, tid, || a11y::labeled_tab(
            format!("panel-tab-{}", a11y::panel_slug(panel)), panel.localized_label(loc).as_ref(), bounds,
        ));
        tab_ids.push(tid);
    }
    if !tab_ids.is_empty() {
        let tablist_id = NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(g.id));
        out.a11y(Some(group_node_id), tablist_id, || container_node(
            Role::TabList, "", format!("{} Tabs", g.active.localized_label(loc)), tabbar_ak, tab_ids,
        ));
    }
}

pub(crate) struct GroupComponent {
    pub(crate) id: u32,
    pub(crate) panel_output: PanelRenderOutput,
    pub(crate) inventory: Option<PanelInventory>,
    tab_slides: TabSlideTracker<Panel>,
}
impl GroupComponent {
    pub(crate) fn new(id: u32) -> Self {
        Self {
            id,
            panel_output: PanelRenderOutput::default(),
            inventory: None,
            tab_slides: TabSlideTracker::new(),
        }
    }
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
        let sdr = (active == Panel::Color).then_some(f.panel_input.optimistic_sdr).flatten()
            .map(|r| [r.exposure.to_bits(), r.headroom.to_bits()]);
        s.generations.stamp_with(CHROME_DEP_LOCALIZATION | panel_deps_mask(s.panels.deps(active)), (
            (
                s.group_gens.get(&gf.group.id), s.panel_config_gens.get(&active),
                rect_bits(gf.rect), gf.radii.0.map(f32::to_bits), gf.elevated, gf.interactive,
            ),
            (
                s.panels.state_revision_for(PanelSlot::Group(gf.group.id), active), sdr,
                std::mem::discriminant(&gf.glass.mode), gf.glass.include_in_backdrops, gf.effect,
            ),
            (
                tab_drag_key, slide_ns, bridge_cutout.map(|c| rect_bits(c.rect)),
                f.scale.to_bits(), f.colors_fp, f.want_inventory || self.inventory.is_some(),
            ),
        ))
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        use WorkspacePart as P;
        self.panel_output = PanelRenderOutput::default(); self.inventory = None;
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
                out.hit_unconditional(gf.rect, reg(&mut g_table, group_mount, bp));
                out.stamp_owner(ComponentKey::Group(gid));
            }
            out.with_clip(gf.rect, gf.radii, |out| out.with_interactive(gf.interactive, |out| {
                let (mut tab_grip, mut tab_rects) = (None, None);
                if g.tabs_visible {
                    let (gr, tr) = paint_group_tabs(
                        ctx, &gf, tx, &mut self.tab_slides, &mut g_table, group_mount, out,
                    );
                    (tab_grip, tab_rects) = (Some(gr), Some(tr));
                    out.stamp_owner(ComponentKey::Workspace);
                } else {
                    self.tab_slides.clear();
                }
                declare_group_a11y(&gf, group_node_id, body, tab_grip, tab_rects.as_deref(), out);
                let mut inv = f.want_inventory.then(|| PanelInventory::new(format!("{active:?}"), gf.rect));
                paint_mounted_panel(
                    s, f, out, slot, active, body, PanelA11y::group(g), gf.snapshot,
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
                for handle in &g.resize_handles {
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
) -> (Rect, Vec<Rect>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let (theme, m, group, rect) = (&f.theme, &f.theme.metrics, gf.group, gf.rect);
    let tab_drag = gf.drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group.id);
    let now_ns = f.now_ns;
    let reduced_motion = s.motion.reduced_motion() || gf.snapshot.settings.reduced_motion;
    if tab_drag.is_none() {
        tab_slides.clear();
    } else {
        tab_slides.retain(|p| group.panels.contains(p));
    }
    let (world_origin_x, loc) = (rect.x + gf.translation[0], &gf.snapshot.settings.localization);
    let tab_style = theme.tab_bar_style(CapyTabBar::Dock, out.tone, Interaction::NONE);
    let icon_size = m.icon.sm;
    let items: Vec<_> = group.panels.iter().enumerate().map(|(idx, &panel)| {
        let pres = group.tab_presentations.get(idx);
        let (show_icon, show_name, label) = (
            pres.is_none_or(|p| p.show_icon), pres.is_none_or(|p| p.show_name), panel.localized_label(loc),
        );
        let natural_w = if show_name {
            let w = out.measure_text(label.as_ref(), tab_style.text, None).width;
            DockTabBar::natural_item_width(w, show_icon, icon_size, &tab_style)
                .clamp(m.tab_natural_min_width, m.tab_natural_max_width)
        } else { m.tab_icon_only_width };
        let target_dx = tab_drag.and_then(|td| td.preview.offsets.iter().find(|o| o.index == idx))
            .map_or(0.0, |o| o.x);
        let preview_dx = if tab_drag.is_some() {
            tab_slides.set_target(panel, target_dx, now_ns, reduced_motion);
            tab_slides.sample(&panel, target_dx, now_ns)
        } else { 0.0 };
        let dragged_x_w = tab_drag.filter(|td| td.panel == panel).map(|td| {
            (rect.x + (td.preview.bounds.x - world_origin_x), td.preview.bounds.width)
        });
        DockTabItem {
            natural_w,
            label,
            icon: panel.icon(),
            active: panel == group.active,
            show_icon,
            show_name,
            hover_bottom: pres.map_or([0, 0], |p| p.hover_bottom),
            preview_dx,
            dragged_x_w,
        }
    }).collect();
    let dragging = tab_drag.is_some()
        || is_group_dragged(group.id, gf.drag_pres, s.workspace.drag.as_ref())
        || s.workspace.is_dragging_tab_in(group.id);
    let gp = WorkspacePart::GroupGrip { group: group.id, panel: group.active, transform_id: tx };
    let grip_hit = reg(table, mount, gp);
    DockTabBar {
        class: CapyTabBar::Dock,
        rect: Rect::new(rect.x, rect.y, rect.width, m.tab_bar_height),
        radii: gf.radii,
        top_radius: m.radius.surface,
        foot_radius: TAB_FOOT_RADIUS,
        icon_size,
        grip_slot_width: m.tab_grip_width,
        grip_icon: TAB_GRIP_ICON,
        grip_color: Some(tab_grip_color(theme)),
        glass_mode: Some(gf.glass.mode),
        dragging,
        items: &items,
    }.paint(out, theme, |idx| reg(table, mount, WorkspacePart::PanelTab {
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
    s.generations.stamp_with(CHROME_DEP_LAYOUT, (
        s.workspace.optimistic_layout_key(), f.viewport.map(f32::to_bits), f.scale.to_bits(),
        outside_drawer, readout_key, zen_mode, f.zen_effect, f.colors_fp,
    ))
}
pub(crate) fn build_workspace(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let (Some(snapshot), Some(resolved)) = (f.snapshot, f.resolved) else { return };
    let (theme, m, zen_mode) = (&f.theme, &f.theme.metrics, snapshot.layout.workspace.zen_mode);
    let Some(mount) = out.mount_id(&ComponentKey::Workspace) else { return };
    let mut table = s.parts.take_workspace(mount);
    for div in &resolved.dividers {
        if div.fixed { continue; }
        let (base, t, ml) = (bounds_to_rect(div.bounds), m.divider_hit_thickness, m.divider_hit_min_length);
        let horiz = div.axis == Axis::Horizontal;
        let hit_rect = if horiz {
            Rect::new(base.x + (base.width - t) * 0.5, base.y, t, base.height.max(ml))
        } else {
            Rect::new(base.x, base.y + (base.height - t) * 0.5, base.width.max(ml), t)
        };
        if !zen_mode && !hit_rect.is_empty() {
            let p = WorkspacePart::Divider { id: div.id, band: div.band, axis: div.axis };
            let cur = if horiz { CursorIcon::ColResize } else { CursorIcon::RowResize };
            out.hit_unconditional_cursor(hit_rect, cur, reg(&mut table, mount, p));
        }
        let a11y_rect = if !zen_mode && !hit_rect.is_empty() { hit_rect } else { base };
        if !a11y_rect.is_empty() {
            out.a11y(
                Some(a11y::WORKSPACE_CONTAINER_NODE_ID), NodeId(a11y::DIVIDER_BASE + u64::from(div.id)),
                || focusable_node(Role::Splitter, format!("divider-{}", div.id), "", a11y_rect),
            );
        }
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
            .first()
            .cloned()
            .expect("collapsed column");
        let grip_pt = [col.grip.x + col.grip.width * 0.5, col.grip.y + col.grip.height * 0.5];

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 10_000_000);
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, grip_pt, vp, 20_000_000);
        let dbl = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 80_000_000);
        assert!(dbl.actions().iter().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { collapsed: false, .. } }
        )));
        let mid = host.build_scene(vp, 1.0, Some(true), 180_000_000);
        assert!(mid.motion.is_active(), "200ms column expand animation must be active at 100ms");
        let settled = host.build_scene(vp, 1.0, Some(true), 300_000_000);
        assert!(!settled.motion.is_active(), "200ms column expand animation must settle after 200ms");

        let mut host_rm = WorkspaceHost::new();
        host_rm.set_reduced_motion(true);
        host_rm.update_snapshot(s0, 0);
        let _ = host_rm.build_scene(vp, 1.0, Some(true), 0);
        let _ = host_rm.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 10_000_000);
        let _ = host_rm.pointer_event(ContactPhase::Up, PointerButton::Primary, grip_pt, vp, 20_000_000);
        let _ = host_rm.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 80_000_000);
        let after = host_rm.build_scene(vp, 1.0, Some(true), 90_000_000);
        assert!(!after.motion.is_active(), "reduced motion must cut column expand immediately");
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
