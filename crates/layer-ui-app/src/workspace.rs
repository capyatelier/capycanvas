use accesskit::{NodeId, Rect as AkRect, Role};
use ctk::a11y::{ak_rect, container_node, focusable_node, labeled_button, labeled_node};
pub use ctk::concentric_window_radii;
use ctk::{
    DockTabBar, DockTabItem, DoubleClickTracker, Effect, LocalHit, OptimisticDrag, PartTable,
    PointerEvent, PointerPhase, Separator, Update, hash_key, resize_rect_by_edges,
};
use ctk_scene::{CursorIcon, EffectId, GlassMode, Radii, Rect, ShapeKind, TransformId};
use layer_ui::{
    Axis, Bounds, CollapsedColumnPlacement, ContactPhase, CustomizationAction, DockItem,
    DockLayout, DrawerDismissal, Edge, GroupPlacement, MessageId, Panel, ResizeEdge,
    ResolvedLayout, TabHit, UiAction, UiSnapshot, WorkspaceDragPresentation,
};
use layer_ui_kit::components::surface::{
    GlassState, bridge_surface, collapsed_column_icon, drop_hint_overlay, glass_surface, grip_dots,
};
use layer_ui_kit::metrics::{panel, workspace};
use layer_ui_kit::{
    CAPY_METRICS, CapySeparator, CapySurface, CapyTabBar, bounds_to_rect, rect_to_bounds,
};

use crate::a11y;
use crate::drawers::all_drawers;
use crate::glass::GlassSurfaceId;
use crate::hit::{ComponentKey, SceneHits};
use crate::host::{CapyCtx, DirectGestureBinding, HostState};
use crate::inventory::PanelInventory;
use crate::panel_ctx::{PanelA11y, PanelContentContext, PanelRenderOutput};
use crate::panels::{AppIntent, PanelPart};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::retained::{
    CHROME_DEP_CUSTOMIZATION, CHROME_DEP_GLASS, CHROME_DEP_LAYOUT, CHROME_DEP_LOCALIZATION,
    CHROME_DEP_WORKSPACE_UPDATE, CapyPaintCtx, panel_deps_mask, rect_bits,
};
use crate::targets::ScenePartTables;

const POLICY_DIVIDER_EDGE_TOLERANCE: f32 = 20.0;
const POLICY_DIVIDER_OVERLAP_TOLERANCE: f32 = 16.0;
const POLICY_DIRECT_GESTURE_MAX_DELTA: f32 = 120.0;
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
}

impl WorkspacePart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::GroupBody { group, .. } => hash_key((1u8, *group)),
            Self::GroupGrip { group, .. } => hash_key((2u8, *group)),
            Self::PanelTab { group, panel, .. } => hash_key((3u8, *group, *panel)),
            Self::CollapsedColumnBody { column, .. } => hash_key((4u8, *column)),
            Self::CollapsedColumnGrip { column, .. } => hash_key((5u8, *column)),
            Self::CollapsedColumnIcon { column, group, panel } => {
                hash_key((6u8, *column, *group, *panel))
            }
            Self::Divider { id, .. } => hash_key((7u8, *id)),
            Self::FloatingResize { group, edge } => {
                hash_key((8u8, *group, std::mem::discriminant(edge)))
            }
            Self::DrawerBackdrop => hash_key(9u8),
        }
    }
}

fn resize_edge_cursor(edge: ResizeEdge) -> CursorIcon {
    match edge {
        ResizeEdge::Left => CursorIcon::WResize,
        ResizeEdge::Right => CursorIcon::EResize,
        ResizeEdge::Top => CursorIcon::NResize,
        ResizeEdge::Bottom => CursorIcon::SResize,
        ResizeEdge::TopLeft => CursorIcon::NwResize,
        ResizeEdge::TopRight => CursorIcon::NeResize,
        ResizeEdge::BottomLeft => CursorIcon::SwResize,
        ResizeEdge::BottomRight => CursorIcon::SeResize,
    }
}

#[derive(Clone, Debug)]
enum WorkspaceDragKind {
    Divider { id: u32, optimistic_layout: Box<DockLayout> },
    WorkspaceItem {
        item: DockItem,
        group_id: Option<u32>,
        frozen_tabs: Vec<TabHit>,
        tab_clip: Option<Bounds>,
        started_tab_drag: bool,
    },
    FloatingResize { group: u32, edge: ResizeEdge, start_bounds: Bounds },
}

impl WorkspaceDragKind {
    fn action(&self, phase: ContactPhase, event: &PointerEvent, tabs: Vec<TabHit>) -> AppIntent {
        let (position, viewport) = (event.pos, event.viewport);
        AppIntent::Ui(match *self {
            Self::Divider { id, .. } => UiAction::DragDivider { id, phase, position, viewport },
            Self::WorkspaceItem { item, .. } => {
                UiAction::DragWorkspace { item, phase, position, viewport, tabs }
            }
            Self::FloatingResize { group, edge, .. } => {
                UiAction::ResizeFloating { group, edge, phase, position, viewport }
            }
        })
    }
}

fn optimistic_floating_bounds(
    drag: &OptimisticDrag<WorkspaceDragKind>,
    group_id: u32,
) -> Option<Bounds> {
    let WorkspaceDragKind::FloatingResize { group, edge, start_bounds } = &drag.kind else {
        return None;
    };
    if *group != group_id {
        return None;
    }
    let edges = [
        matches!(edge, ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft),
        matches!(edge, ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight),
        matches!(edge, ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight),
        matches!(edge, ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight),
    ];
    Some(rect_to_bounds(resize_rect_by_edges(
        bounds_to_rect(*start_bounds),
        drag.delta(),
        [layer_ui::TOOL_PANEL_MIN_WIDTH, workspace::FLOATING_MIN_HEIGHT],
        edges,
    )))
}

fn all_tabs(hits: &SceneHits, parts: &ScenePartTables) -> Vec<TabHit> {
    hits.iter()
        .filter_map(|(rect, hit)| match parts.resolve_workspace(*hit) {
            Some(WorkspacePart::PanelTab { group, index, .. }) => {
                Some(TabHit { group, index, bounds: rect_to_bounds(*rect) })
            }
            _ => None,
        })
        .collect()
}

fn group_tab_clip(
    tabs: &[TabHit],
    resolved: Option<&ResolvedLayout>,
    group: u32,
) -> Option<Bounds> {
    let first = tabs.first()?;
    let width = resolved?.groups.iter().find(|g| g.id == group).map(|g| {
        let grip = CAPY_METRICS.tab_grip_width.max(workspace::TAB_GRIP_MIN_WIDTH);
        (g.bounds.width - grip).max(workspace::TAB_CLIP_MIN_WIDTH)
    })?;
    Some(Bounds { x: first.bounds.x, y: first.bounds.y, width, height: first.bounds.height })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceClickTarget {
    Divider(u32),
    Group(u32),
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    drag: Option<OptimisticDrag<WorkspaceDragKind>>,
    last_click: DoubleClickTracker<WorkspaceClickTarget>,
}

impl WorkspaceController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        match self.drag.as_ref().map(|d| &d.kind) {
            Some(WorkspaceDragKind::Divider { optimistic_layout, .. }) => Some(optimistic_layout),
            _ => None,
        }
    }

    pub(crate) fn optimistic_layout_key(&self) -> Option<(u32, [u32; 2])> {
        let drag = self.drag.as_ref()?;
        match drag.kind {
            WorkspaceDragKind::Divider { id, .. } => Some((id, drag.current.map(f32::to_bits))),
            _ => None,
        }
    }

    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some()
    }

    pub(crate) fn sync_drag_transform(&mut self, property_nodes: &ScenePropertyNodes) {
        if let Some(drag) = self.drag.as_mut()
            && let WorkspaceDragKind::WorkspaceItem { group_id: Some(gid), .. } = drag.kind
        {
            drag.transform_id = property_nodes.transform(&PropertyTarget::Group(gid));
        }
    }

    pub(crate) fn ordered_group_ids(
        &self,
        resolved: &ResolvedLayout,
        drag_pres: Option<&WorkspaceDragPresentation>,
    ) -> Vec<u32> {
        let (mut docked, mut floating, mut dragging) = (Vec::new(), Vec::new(), Vec::new());
        for group in &resolved.groups {
            if is_group_dragged(group.id, drag_pres, self.drag.as_ref()) {
                dragging.push(group.id);
            } else if group.floating {
                floating.push(group.id);
            } else {
                docked.push(group.id);
            }
        }
        docked.extend(floating);
        docked.extend(dragging);
        docked
    }

    pub fn active_direct_gesture(
        &self,
        resolved: Option<&ResolvedLayout>,
        property_nodes: &ScenePropertyNodes,
    ) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref().filter(|d| !d.is_released())?;
        match &drag.kind {
            WorkspaceDragKind::WorkspaceItem { .. } => drag.direct_gesture([0.0, 0.0]),
            WorkspaceDragKind::Divider { id, .. } => {
                let resolved = resolved?;
                let div = resolved.dividers.iter().find(|d| d.id == *id)?;
                let (mut transforms, db) = (Vec::new(), div.bounds);
                let collect = |out: &mut Vec<TransformId>,
                               edge: f32,
                               g_edge: fn(&Bounds) -> f32,
                               overlaps: fn(&Bounds, Bounds) -> bool| {
                    for g in &resolved.groups {
                        if overlaps(&g.bounds, db)
                            && (g_edge(&g.bounds) - edge).abs() <= POLICY_DIVIDER_EDGE_TOLERANCE
                            && let Some(tx) = property_nodes.transform(&PropertyTarget::Group(g.id))
                        {
                            out.push(tx);
                        }
                    }
                };
                let axis_mask = if div.axis == Axis::Horizontal {
                    let over_y = |g: &Bounds, d: Bounds| {
                        g.y < d.y + d.height + POLICY_DIVIDER_OVERLAP_TOLERANCE
                            && g.y + g.height > d.y - POLICY_DIVIDER_OVERLAP_TOLERANCE
                    };
                    collect(&mut transforms, db.x + db.width, |g| g.x, over_y);
                    if transforms.is_empty() {
                        collect(&mut transforms, db.x, |g| g.x + g.width, over_y);
                    }
                    [1.0, 0.0]
                } else {
                    let over_x = |g: &Bounds, d: Bounds| {
                        g.x < d.x + d.width + POLICY_DIVIDER_OVERLAP_TOLERANCE
                            && g.x + g.width > d.x - POLICY_DIVIDER_OVERLAP_TOLERANCE
                    };
                    collect(&mut transforms, db.y + db.height, |g| g.y, over_x);
                    [0.0, 1.0]
                };
                (!transforms.is_empty()).then(|| {
                    DirectGestureBinding::translate(
                        transforms,
                        drag.current,
                        [0.0, 0.0],
                        axis_mask,
                        POLICY_DIRECT_GESTURE_MAX_DELTA,
                    )
                })
            }
            WorkspaceDragKind::FloatingResize { group, edge, .. } => {
                let tx = property_nodes.transform(&PropertyTarget::Group(*group))?;
                let axis_mask = match edge {
                    ResizeEdge::Left | ResizeEdge::BottomLeft => [1.0, 0.0],
                    ResizeEdge::Top | ResizeEdge::TopRight => [0.0, 1.0],
                    ResizeEdge::TopLeft => [1.0, 1.0],
                    ResizeEdge::Right | ResizeEdge::Bottom | ResizeEdge::BottomRight => return None,
                };
                Some(DirectGestureBinding::translate(
                    vec![tx],
                    drag.current,
                    [0.0, 0.0],
                    axis_mask,
                    POLICY_DIRECT_GESTURE_MAX_DELTA,
                ))
            }
        }
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> (bool, Option<TransformId>) {
        OptimisticDrag::reconcile(&mut self.drag, acked_action_seq)
    }

    pub(crate) fn handle_pointer_in(
        state: &mut HostState,
        event: &PointerEvent,
        hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| state.parts.resolve_workspace(h));
        let start_drag = |state: &mut HostState,
                          kind: WorkspaceDragKind,
                          tx: Option<TransformId>,
                          tabs: Vec<TabHit>| {
            let intent = kind.action(ContactPhase::Down, event, tabs);
            state.workspace.drag = Some(OptimisticDrag::start(kind, tx, event.pos));
            intent
        };
        let start_group_drag =
            |state: &mut HostState, group: u32, transform_id: TransformId, item: DockItem| {
                let tx = state
                    .property_nodes
                    .transform(&PropertyTarget::Group(group))
                    .or(Some(transform_id));
                let tabs = all_tabs(&state.hits, &state.parts);
                let frozen_tabs: Vec<_> =
                    tabs.iter().filter(|t| t.group == group).cloned().collect();
                let tab_clip = group_tab_clip(&frozen_tabs, state.resolved.as_ref(), group);
                state.glass.mark_moving(GlassSurfaceId::Group(group));
                state.generations.bump_glass();
                let kind = WorkspaceDragKind::WorkspaceItem {
                    item,
                    group_id: Some(group),
                    frozen_tabs,
                    tab_clip,
                    started_tab_drag: false,
                };
                start_drag(state, kind, tx, tabs)
            };

        match event.phase {
            PointerPhase::Down => match part {
                Some(WorkspacePart::Divider { id, .. }) => {
                    if state.workspace.last_click.record(
                        WorkspaceClickTarget::Divider(id),
                        event.pos,
                        event.now_ns,
                    ) {
                        return Update::intent(AppIntent::Ui(UiAction::ResetColumnWidth {
                            id,
                            viewport: event.viewport,
                        }));
                    }
                    let Some(mut optimistic_layout) =
                        state.snapshot.as_deref().map(|s| s.layout.workspace.layout.clone())
                    else {
                        return Update::consumed();
                    };
                    let _ = optimistic_layout.resize_workspace(id, event.pos, event.viewport);
                    if let Some(res) = state.resolved.as_ref() {
                        for g in &res.groups {
                            state.shell.glass.mark_moving(GlassSurfaceId::Group(g.id));
                        }
                    }
                    state.generations.bump_glass();
                    let kind = WorkspaceDragKind::Divider {
                        id,
                        optimistic_layout: Box::new(optimistic_layout),
                    };
                    let intent = start_drag(state, kind, None, Vec::new());
                    Update::intent(intent).with_capture()
                }
                Some(WorkspacePart::GroupGrip { group, transform_id, .. }) => {
                    if state.workspace.last_click.record(
                        WorkspaceClickTarget::Group(group),
                        event.pos,
                        event.now_ns,
                    ) {
                        return Update::intent(AppIntent::Ui(UiAction::DoubleClickPanelHandle {
                            group,
                            viewport: event.viewport,
                        }));
                    }
                    let intent = start_group_drag(
                        state,
                        group,
                        transform_id,
                        DockItem::Group { group },
                    );
                    Update::intent(intent).with_capture()
                }
                Some(WorkspacePart::PanelTab { group, panel, transform_id, .. }) => {
                    let drag_intent = start_group_drag(
                        state,
                        group,
                        transform_id,
                        DockItem::Panel { panel },
                    );
                    Update::intent(AppIntent::Ui(UiAction::SelectPanelTab { group, panel }))
                        .with_intent(drag_intent)
                        .with_capture()
                }
                Some(WorkspacePart::FloatingResize { group, edge }) => {
                    let start_bounds = state
                        .resolved
                        .as_ref()
                        .and_then(|r| r.groups.iter().find(|g| g.id == group))
                        .map_or_default(|g| g.bounds);
                    state.glass.mark_moving(GlassSurfaceId::Group(group));
                    state.generations.bump_glass();
                    let kind = WorkspaceDragKind::FloatingResize { group, edge, start_bounds };
                    let intent = start_drag(state, kind, None, Vec::new());
                    Update::intent(intent).with_capture()
                }
                Some(WorkspacePart::CollapsedColumnGrip { column, transform_id }) => {
                    let tx = state
                        .property_nodes
                        .transform(&PropertyTarget::CollapsedColumn(column))
                        .or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::CollapsedColumn(column));
                    state.generations.bump_glass();
                    let kind = WorkspaceDragKind::WorkspaceItem {
                        item: DockItem::Column { column },
                        group_id: None,
                        frozen_tabs: Vec::new(),
                        tab_clip: None,
                        started_tab_drag: false,
                    };
                    let intent = start_drag(state, kind, tx, Vec::new());
                    Update::intent(intent).with_capture()
                }
                Some(WorkspacePart::CollapsedColumnIcon { group, panel, .. }) => {
                    Update::intent(AppIntent::Ui(UiAction::Customize {
                        action: CustomizationAction::ToggleColumnDrawer { group, panel },
                    }))
                }
                Some(WorkspacePart::DrawerBackdrop) => {
                    Update::intent(AppIntent::Ui(UiAction::Customize {
                        action: CustomizationAction::CloseExpanded,
                    }))
                }
                Some(WorkspacePart::GroupBody { .. } | WorkspacePart::CollapsedColumnBody { .. }) => {
                    Update::consumed()
                }
                None => Update::ignored(),
            },
            PointerPhase::Move => {
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                let (delta, dist, tx) = (drag.move_to(event.pos), drag.distance(), drag.transform_id);
                match &mut drag.kind {
                    WorkspaceDragKind::Divider { id, optimistic_layout } => {
                        let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                        Update::intent(drag.kind.action(ContactPhase::Move, event, Vec::new()))
                    }
                    WorkspaceDragKind::WorkspaceItem {
                        item,
                        frozen_tabs,
                        tab_clip,
                        started_tab_drag,
                        ..
                    } => {
                        let mut upd = Update::consumed();
                        if matches!(item, DockItem::Panel { .. })
                            && !*started_tab_drag
                            && dist >= POLICY_TAB_DRAG_THRESHOLD
                            && let Some(clip) = *tab_clip
                        {
                            upd.intents.push(AppIntent::Ui(UiAction::BeginTabDrag {
                                tabs: frozen_tabs.clone(),
                                clip,
                            }));
                            *started_tab_drag = true;
                        }
                        let tabs = all_tabs(&state.shell.hits, &state.parts);
                        upd.intents.push(drag.kind.action(ContactPhase::Move, event, tabs));
                        upd.effects.extend(tx.map(|t| Effect::OverrideTransform(t, delta)));
                        upd
                    }
                    WorkspaceDragKind::FloatingResize { .. } => {
                        Update::intent(drag.kind.action(ContactPhase::Move, event, Vec::new()))
                    }
                }
            }
            PointerPhase::Up => {
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                drag.release(event.pos, state.shell.next_action_seq());
                let tx = drag.transform_id;
                if let WorkspaceDragKind::Divider { id, optimistic_layout } = &mut drag.kind {
                    let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                }
                let tabs = match drag.kind {
                    WorkspaceDragKind::WorkspaceItem { .. } => {
                        all_tabs(&state.shell.hits, &state.parts)
                    }
                    _ => Vec::new(),
                };
                let intent = drag.kind.action(ContactPhase::Up, event, tabs);
                state.generations.bump_glass();
                Update::intent(intent).with_release().with_clear_override_opt(tx)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                state.generations.bump_glass();
                state.workspace.cancel_interaction(event)
            }
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> Update<AppIntent> {
        let Some(mut drag) = self.drag.take() else { return Update::ignored() };
        let tabs = match &mut drag.kind {
            WorkspaceDragKind::WorkspaceItem { frozen_tabs, .. } => std::mem::take(frozen_tabs),
            _ => Vec::new(),
        };
        Update::intent(drag.kind.action(ContactPhase::Cancel, event, tabs))
            .with_release()
            .with_clear_override_opt(drag.transform_id)
    }
}

fn is_group_dragged(
    group_id: u32,
    drag_pres: Option<&WorkspaceDragPresentation>,
    active_drag: Option<&OptimisticDrag<WorkspaceDragKind>>,
) -> bool {
    if let Some(drag_group) = drag_pres.and_then(|d| d.group.as_ref()) {
        return drag_group.id == group_id;
    }
    matches!(
        active_drag.map(|d| &d.kind),
        Some(WorkspaceDragKind::WorkspaceItem {
            item: DockItem::Group { .. },
            group_id: Some(gid),
            ..
        }) if *gid == group_id
    )
}

fn collect_bridge_rects(ctx: &CapyCtx<'_>) -> Vec<(Rect, GlassMode, bool)> {
    let Some(resolved) = ctx.frame().resolved else { return Vec::new() };
    let glass = &ctx.state().glass;
    let mut out = Vec::new();
    for (col_id, _, bridge) in resolved.panel_bridges() {
        let width = bridge.width();
        if width <= 0.5 {
            continue;
        }
        let x = match bridge.direction {
            Edge::Right => bridge.anchor.x + bridge.anchor.width,
            Edge::Left => bridge.plane,
            _ => continue,
        };
        let rect = Rect::new(x, bridge.anchor.y, width, bridge.anchor.height);
        if rect.is_empty() {
            continue;
        }
        let sid = GlassSurfaceId::CollapsedColumn(col_id);
        out.push((rect, glass.mode_for(sid), glass.include_in_embedded_backdrops(sid)));
    }
    out
}

pub(crate) fn bridges_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().resolved.is_some_and(|r| {
        r.panel_bridges().into_iter().any(|(_, _, b)| {
            b.width() > 0.5 && matches!(b.direction, Edge::Left | Edge::Right) && b.anchor.height > 0.0
        })
    })
}

pub(crate) fn bridges_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    s.generations.stamp_with(
        CHROME_DEP_LAYOUT | CHROME_DEP_GLASS,
        (
            s.workspace.optimistic_layout_key(),
            f.viewport.map(f32::to_bits),
            f.scale.to_bits(),
            f.zen_effect,
            f.colors_fp,
        ),
    )
}

pub(crate) fn build_bridges(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let f = ctx.frame();
    let mut union_bounds = Rect::ZERO;
    out.with_effect(f.zen_effect, |out| {
        for (rect, mode, include_in_backdrops) in collect_bridge_rects(ctx) {
            union_bounds = union_bounds.union(rect);
            bridge_surface(out, &f.theme, rect, GlassState::new(mode, include_in_backdrops));
        }
    });
    out.set_base_rect(union_bounds, false);
}

struct ResolvedCollapsedFrame<'a> {
    snapshot: &'a UiSnapshot,
    column: &'a CollapsedColumnPlacement,
    rect: Rect,
    radii: Radii,
    zen_mode: bool,
    mode: GlassMode,
    include_in_backdrops: bool,
}

fn resolve_collapsed_frame<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<ResolvedCollapsedFrame<'a>> {
    let f = ctx.frame();
    let snapshot = f.snapshot?;
    let column = f.resolved?.collapsed.iter().find(|c| c.id == id)?;
    let rect = bounds_to_rect(column.bounds);
    if rect.is_empty() {
        return None;
    }
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let (mode, include_in_backdrops) =
        ctx.state().glass.surface_state(GlassSurfaceId::CollapsedColumn(column.id), zen_mode);
    let radii = concentric_window_radii(
        rect,
        Radii(column.corner_radii),
        f.viewport,
        f.chrome.outer_corner_radius,
    );
    Some(ResolvedCollapsedFrame {
        snapshot,
        column,
        rect,
        radii,
        zen_mode,
        mode,
        include_in_backdrops,
    })
}

pub(crate) fn collapsed_column_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    resolve_collapsed_frame(ctx, id).is_some()
}

pub(crate) fn collapsed_column_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return 0 };
    let (f, s) = (ctx.frame(), ctx.state());
    s.generations.stamp_with(
        CHROME_DEP_LAYOUT | CHROME_DEP_CUSTOMIZATION | CHROME_DEP_LOCALIZATION,
        (
            id,
            s.workspace.optimistic_layout_key(),
            rect_bits(cf.rect),
            cf.radii.0.map(f32::to_bits),
            std::mem::discriminant(&cf.mode),
            cf.include_in_backdrops,
            cf.zen_mode,
            f.zen_effect,
            f.scale.to_bits(),
            f.colors_fp,
        ),
    )
}

pub(crate) fn build_collapsed_column(id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return };
    let (f, s) = (ctx.frame(), ctx.state());
    let (theme, column) = (&f.theme, cf.column);
    let tx = s.allocator.id_for(PropertyTarget::CollapsedColumn(column.id));
    let mount = s.parts.mount_for(ComponentKey::CollapsedColumn(column.id));
    let mut collapsed_tables = s.parts.collapsed.borrow_mut();
    let table = collapsed_tables.entry(column.id).or_default();
    table.clear();
    out.set_root_transform(tx);

    out.with_transform(tx, |out| {
        out.with_effect(f.zen_effect, |out| {
            glass_surface(
                out,
                theme,
                CapySurface::CollapsedColumn,
                cf.rect,
                cf.radii,
                ShapeKind::Squircle,
                GlassState::new(cf.mode, cf.include_in_backdrops),
            );
            if !cf.zen_mode {
                let p = WorkspacePart::CollapsedColumnBody { column: column.id, transform_id: tx };
                let hit = table.register_hit(mount, p.part_key(), p);
                out.hit_unconditional(cf.rect, hit);
            }
            out.with_clip(bounds_to_rect(column.content), cf.radii, |out| {
                for group in &column.groups {
                    let div = bounds_to_rect(group.divider);
                    if !div.is_empty() {
                        Separator { class: CapySeparator::Divider, rect: div }.paint(out, theme);
                    }
                    for icon in &group.icons {
                        let ir = bounds_to_rect(icon.bounds);
                        if ir.is_empty() {
                            continue;
                        }
                        let open = cf.snapshot.customization.column_drawers.iter().any(|d| {
                            matches!(
                                d.anchor,
                                layer_ui::DrawerAnchor::Column { column: c, group: g, origin }
                                    if c == column.id && g == group.group && origin == icon.panel
                            )
                        });
                        let cid = a11y::column_icon_node_id(column.id, group.group, icon.panel);
                        let part = WorkspacePart::CollapsedColumnIcon {
                            column: column.id,
                            group: group.group,
                            panel: icon.panel,
                        };
                        let hit = table.register_hit(mount, part.part_key(), part);
                        let state = out.interaction_for_owned(
                            &ComponentKey::CollapsedColumn(column.id),
                            &hit,
                            Some(cid),
                        );
                        collapsed_column_icon(
                            out,
                            theme,
                            ir,
                            Radii(icon.corner_radii),
                            icon.panel.icon(),
                            open,
                            state,
                        );
                        if !cf.zen_mode {
                            out.hit_unconditional_cursor(ir, CursorIcon::Pointer, hit);
                            out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), cid, || {
                                labeled_button(
                                    format!("column-icon-{}", a11y::panel_slug(icon.panel)),
                                    icon.panel
                                        .localized_label(&cf.snapshot.settings.localization)
                                        .as_ref(),
                                    ir,
                                )
                            });
                        }
                    }
                }
            });
            out.stamp_owner(ComponentKey::CollapsedColumn(column.id));

            let grip_rect = bounds_to_rect(column.grip);
            if !grip_rect.is_empty() {
                grip_dots(out, theme, grip_rect, false);
                if !cf.zen_mode {
                    let p = WorkspacePart::CollapsedColumnGrip { column: column.id, transform_id: tx };
                    let hit = table.register_hit(mount, p.part_key(), p);
                    out.hit_unconditional_cursor(grip_rect, CursorIcon::Grab, hit);
                    out.stamp_owner(ComponentKey::Workspace);
                }
            }
        });
    });
    out.set_base_rect(cf.rect, false);
}

pub(crate) fn handle_collapsed_column_pointer(
    state: &HostState,
    hit: Option<LocalHit>,
    event: &PointerEvent,
) -> Update<AppIntent> {
    if event.phase != PointerPhase::Down {
        return Update::ignored();
    }
    match hit.and_then(|h| state.parts.resolve_workspace(h)) {
        Some(WorkspacePart::CollapsedColumnIcon { group, panel, .. }) => {
            Update::intent(AppIntent::Ui(UiAction::Customize {
                action: CustomizationAction::ToggleColumnDrawer { group, panel },
            }))
        }
        Some(WorkspacePart::CollapsedColumnBody { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

struct ResolvedGroupFrame<'a> {
    snapshot: &'a UiSnapshot,
    layout: &'a DockLayout,
    group: &'a GroupPlacement,
    rect: Rect,
    radii: Radii,
    translation: [f32; 2],
    elevated: bool,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    effect: EffectId,
    interactive: bool,
    drag_pres: Option<&'a WorkspaceDragPresentation>,
}

fn resolve_group_frame<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<ResolvedGroupFrame<'a>> {
    let (f, s) = (ctx.frame(), ctx.state());
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let group = f.resolved?.groups.iter().find(|g| g.id == id)?;
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let drag_pres = snapshot.workspace_update.drag.as_ref();
    let drag_group = drag_pres.and_then(|d| d.group.as_ref()).filter(|p| p.id == group.id);
    let active_drag = s.workspace.drag.as_ref();

    let effect = if group.zen_kept { EffectId::ROOT } else { f.zen_effect };
    let interactive = !zen_mode || group.zen_kept;
    let mut base_bounds = group.bounds;
    let mut translation: [f32; 2] = [0.0, 0.0];
    let mut elevated = group.floating;

    if let Some(opt_bounds) = active_drag.and_then(|d| optimistic_floating_bounds(d, group.id)) {
        base_bounds = opt_bounds;
        elevated = true;
    } else if let Some(drag) = active_drag
        && matches!(
            drag.kind,
            WorkspaceDragKind::WorkspaceItem {
                item: DockItem::Group { .. },
                group_id: Some(gid),
                ..
            } if gid == group.id
        )
    {
        translation = drag.delta();
        if let Some(pos) = drag_group {
            base_bounds.width = pos.bounds.width;
            base_bounds.height = pos.bounds.height;
        }
        elevated = true;
    } else if let Some(pos) = drag_group {
        translation = [pos.bounds.x - base_bounds.x, pos.bounds.y - base_bounds.y];
        base_bounds.width = pos.bounds.width;
        base_bounds.height = pos.bounds.height;
        elevated = true;
    }

    let rect = bounds_to_rect(base_bounds);
    if rect.is_empty() {
        return None;
    }

    let moving_now = (elevated
        && (translation[0].abs() > POLICY_MOVE_SETTLE_EPSILON
            || translation[1].abs() > POLICY_MOVE_SETTLE_EPSILON))
        || matches!(active_drag.map(|d| &d.kind), Some(WorkspaceDragKind::Divider { .. }))
        || (zen_mode && !group.zen_kept);
    let (glass_mode, include_in_backdrops) =
        s.glass.surface_state(GlassSurfaceId::Group(group.id), moving_now);
    let radii = concentric_window_radii(
        rect.translate(translation[0], translation[1]),
        Radii(group.corner_radii),
        f.viewport,
        f.chrome.outer_corner_radius,
    );

    Some(ResolvedGroupFrame {
        snapshot,
        layout,
        group,
        rect,
        radii,
        translation,
        elevated,
        glass_mode,
        include_in_backdrops,
        effect,
        interactive,
        drag_pres,
    })
}

fn declare_group_a11y(
    gf: &ResolvedGroupFrame<'_>,
    group_node_id: NodeId,
    body_rect: Rect,
    tab_grip_rect: Option<Rect>,
    tab_rects: Option<&[Rect]>,
    out: &mut CapyPaintCtx<'_>,
) {
    let loc = &gf.snapshot.settings.localization;
    let in_body = |b: Bounds| Rect::new(body_rect.x + b.x, body_rect.y + b.y, b.width, b.height);
    let tile_grip = || {
        gf.group.tiles.as_ref().and_then(|t| t.grip).map(in_body).filter(|r| !r.is_empty())
    };
    let grip_a11y_rect = if !gf.interactive {
        None
    } else if let Some(gr) = tab_grip_rect {
        Some(gr)
    } else if body_rect.width >= panel::MIN_BODY_EXTENT
        && body_rect.height >= panel::MIN_BODY_EXTENT
        && gf.layout.panel(gf.group.active).is_ok()
        && let Some(r) = tile_grip()
    {
        Some(r)
    } else {
        gf.group.footer_grip.map(in_body).filter(|r| !r.is_empty())
    };
    if let Some(grip_r) = grip_a11y_rect {
        let grip_id = NodeId(a11y::GROUP_GRIP_BASE + u64::from(gf.group.id));
        out.a11y(Some(group_node_id), grip_id, || {
            focusable_node(
                Role::Button,
                format!("group-grip-{}", gf.group.id),
                loc.text(MessageId::DOCUMENTS_DELIVERY_MOVE_GROUP).as_ref(),
                grip_r,
            )
        });
    }

    if !out.declares_a11y() {
        return;
    }
    let tabbar_ak = AkRect::new(
        f64::from(gf.rect.x),
        f64::from(gf.rect.y),
        f64::from(gf.rect.x + gf.rect.width),
        f64::from(gf.rect.y + workspace::TAB_A11Y_BAR_HEIGHT),
    );
    let mut tab_ids = Vec::with_capacity(gf.group.panels.len());
    for (idx, &panel) in gf.group.panels.iter().enumerate() {
        let tid = a11y::panel_tab_node_id(gf.group.id, panel);
        let bounds = tab_rects
            .filter(|_| gf.interactive)
            .and_then(|rects| rects.get(idx))
            .map_or(tabbar_ak, |r| ak_rect(*r));
        out.a11y(None, tid, || {
            a11y::labeled_tab(
                format!("panel-tab-{}", a11y::panel_slug(panel)),
                panel.localized_label(loc).as_ref(),
                bounds,
            )
        });
        tab_ids.push(tid);
    }
    if !tab_ids.is_empty() {
        let tablist_id = NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(gf.group.id));
        out.a11y(Some(group_node_id), tablist_id, || {
            container_node(
                Role::TabList,
                "",
                format!("{} Tabs", gf.group.active.localized_label(loc)),
                tabbar_ak,
                tab_ids,
            )
        });
    }
}

pub(crate) struct GroupComponent {
    pub(crate) id: u32,
    pub(crate) panel_output: PanelRenderOutput,
    pub(crate) inventory: Option<PanelInventory>,
}

impl GroupComponent {
    pub(crate) fn new(id: u32) -> Self {
        Self { id, panel_output: PanelRenderOutput::default(), inventory: None }
    }

    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool {
        resolve_group_frame(ctx, self.id).is_some()
    }

    pub(crate) fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        resolve_group_frame(ctx, self.id).map_or([0.0, 0.0], |gf| gf.translation)
    }

    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return 0 };
        let (f, s) = (ctx.frame(), ctx.state());
        let active_panel = gf.group.active;
        let tab_drag =
            gf.drag_pres.and_then(|d| d.tab.as_ref()).is_some_and(|t| t.group == gf.group.id);
        let tab_drag_key = tab_drag.then(|| {
            (s.generations.stamp(CHROME_DEP_WORKSPACE_UPDATE), gf.translation.map(f32::to_bits))
        });
        let sdr = (active_panel == Panel::Color)
            .then_some(f.panel_input.optimistic_sdr)
            .flatten()
            .map(|r| [r.exposure.to_bits(), r.headroom.to_bits()]);
        s.generations.stamp_with(
            CHROME_DEP_LOCALIZATION | panel_deps_mask(s.panels.deps(active_panel)),
            (
                (
                    s.group_gens.get(&gf.group.id),
                    s.panel_config_gens.get(&active_panel),
                    rect_bits(gf.rect),
                    gf.radii.0.map(f32::to_bits),
                    gf.elevated,
                    gf.interactive,
                ),
                (
                    s.panels.state_revision(active_panel),
                    sdr,
                    std::mem::discriminant(&gf.glass_mode),
                    gf.include_in_backdrops,
                    gf.effect,
                ),
                (
                    tab_drag_key,
                    f.scale.to_bits(),
                    f.colors_fp,
                    f.want_inventory || self.inventory.is_some(),
                ),
            ),
        )
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        self.panel_output = PanelRenderOutput::default();
        self.inventory = None;
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return };
        let (f, s) = (ctx.frame(), ctx.state());
        let (theme, m) = (&f.theme, &f.theme.metrics);
        let tx = s.allocator.id_for(PropertyTarget::Group(gf.group.id));
        let group_mount = s.parts.mount_for(ComponentKey::Group(gf.group.id));
        let panel_mount = s.parts.mount_for(ComponentKey::Panel(gf.group.active));
        out.set_root_transform(tx);

        let surface_class = if gf.elevated { CapySurface::PanelElevated } else { CapySurface::Panel };
        let group_node_id = NodeId(a11y::PANEL_GROUP_BASE + u64::from(gf.group.id));
        let loc = &gf.snapshot.settings.localization;
        let tab_h = if gf.group.tabs_visible { m.tab_bar_height } else { 0.0 };
        let body_rect = Rect::new(
            gf.rect.x,
            gf.rect.y + tab_h,
            gf.rect.width,
            (gf.rect.height - tab_h).max(0.0),
        );

        let mut group_tables = s.parts.groups.borrow_mut();
        let g_table = group_tables.entry(gf.group.id).or_default();
        g_table.clear();

        out.with_transform(tx, |out| {
            out.with_effect(gf.effect, |out| {
                glass_surface(
                    out,
                    theme,
                    surface_class,
                    gf.rect,
                    gf.radii,
                    ShapeKind::Squircle,
                    GlassState::new(gf.glass_mode, gf.include_in_backdrops),
                );
                out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), group_node_id, || {
                    labeled_node(
                        Role::Group,
                        format!("workspace-group-{}", gf.group.id),
                        gf.group.active.localized_label(loc).as_ref(),
                        Some(gf.rect),
                    )
                });
                if gf.interactive {
                    let bp = WorkspacePart::GroupBody {
                        group: gf.group.id,
                        panel: gf.group.active,
                        transform_id: tx,
                    };
                    let hit = g_table.register_hit(group_mount, bp.part_key(), bp);
                    out.hit_unconditional(gf.rect, hit);
                    out.stamp_owner(ComponentKey::Group(gf.group.id));
                }

                out.with_clip(gf.rect, gf.radii, |out| {
                    out.with_interactive(gf.interactive, |out| {
                        let (mut tab_grip_rect, mut tab_rects_opt) = (None, None);
                        if gf.group.tabs_visible {
                            let (grip_rect, tab_rects) =
                                paint_group_tabs(ctx, &gf, tx, g_table, group_mount, out);
                            tab_grip_rect = Some(grip_rect);
                            tab_rects_opt = Some(tab_rects);
                            out.stamp_owner(ComponentKey::Workspace);
                        }

                        declare_group_a11y(
                            &gf,
                            group_node_id,
                            body_rect,
                            tab_grip_rect,
                            tab_rects_opt.as_deref(),
                            out,
                        );

                        let mut panel_inv = f
                            .want_inventory
                            .then(|| PanelInventory::new(format!("{:?}", gf.group.active), gf.rect));
                        let mut panel_tables = s.parts.panels.borrow_mut();
                        let p_table = panel_tables.entry(gf.group.active).or_default();
                        p_table.clear();
                        {
                            let mut panel_ctx = PanelContentContext {
                                paint: out.reborrow(),
                                parts: p_table,
                                panel_mount,
                                container_mount: group_mount,
                                panel: gf.group.active,
                                snapshot: gf.snapshot,
                                layout: None,
                                group: None,
                                theme,
                                optimistic_sdr: f.panel_input.optimistic_sdr,
                                panel_scroll_offset: 0.0,
                                slider_overrides: Vec::new(),
                                allocator: &s.allocator,
                                a11y: PanelA11y::group(gf.group),
                                requested_thumbnails: &mut self.panel_output.requested_thumbnails,
                                navigator_overviews: &mut self.panel_output.navigator_overviews,
                                inventory: panel_inv.as_mut(),
                                visible_clip: body_rect,
                                show_scrollbars: f.show_scrollbars,
                            };
                            if body_rect.width >= panel::MIN_BODY_EXTENT
                                && body_rect.height >= panel::MIN_BODY_EXTENT
                            {
                                s.panels.paint_group_body(gf.layout, gf.group, body_rect, &mut panel_ctx);
                            }
                        }
                        self.inventory = panel_inv;
                        out.stamp_hit_owners(|hit| {
                            if p_table
                                .resolve_hit(*hit)
                                .is_some_and(|p| matches!(p, PanelPart::TileGrip { .. }))
                            {
                                ComponentKey::Workspace
                            } else {
                                ComponentKey::Panel(gf.group.active)
                            }
                        });
                        drop(panel_tables);

                        if let Some(fg) = gf.group.footer_grip {
                            let local_grip =
                                Rect::new(body_rect.x + fg.x, body_rect.y + fg.y, fg.width, fg.height);
                            if !local_grip.is_empty() {
                                grip_dots(out, theme, local_grip, gf.group.axis == Axis::Vertical);
                                let gp = WorkspacePart::GroupGrip {
                                    group: gf.group.id,
                                    panel: gf.group.active,
                                    transform_id: tx,
                                };
                                let hit = g_table.register_hit(group_mount, gp.part_key(), gp);
                                out.hit_cursor(local_grip, CursorIcon::Grab, hit);
                            }
                        }

                        if gf.group.floating {
                            for handle in &gf.group.resize_handles {
                                let hr = bounds_to_rect(handle.bounds);
                                if !hr.is_empty() {
                                    let rp = WorkspacePart::FloatingResize {
                                        group: gf.group.id,
                                        edge: handle.edge,
                                    };
                                    let hit = g_table.register_hit(group_mount, rp.part_key(), rp);
                                    out.hit_cursor(hr, resize_edge_cursor(handle.edge), hit);
                                }
                            }
                        }
                        out.stamp_owner(ComponentKey::Workspace);
                    });
                });
            });
        });

        out.set_base_rect(gf.rect, gf.elevated);
    }

    pub(crate) fn handle_pointer(
        &mut self,
        state: &HostState,
        hit: Option<LocalHit>,
        event: &PointerEvent,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| state.parts.resolve_workspace(h));
        if event.phase == PointerPhase::Down && matches!(part, Some(WorkspacePart::GroupBody { .. })) {
            Update::consumed()
        } else {
            Update::ignored()
        }
    }
}

fn paint_group_tabs(
    ctx: &CapyCtx<'_>,
    gf: &ResolvedGroupFrame<'_>,
    tx: TransformId,
    table: &mut PartTable<WorkspacePart>,
    mount: ctk::MountId,
    out: &mut CapyPaintCtx<'_>,
) -> (Rect, Vec<Rect>) {
    let (theme, m, group, rect) =
        (&ctx.frame().theme, &ctx.frame().theme.metrics, gf.group, gf.rect);
    let tab_drag = gf.drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group.id);
    let world_origin_x = rect.x + gf.translation[0];
    let loc = &gf.snapshot.settings.localization;
    let items: Vec<_> = group
        .panels
        .iter()
        .enumerate()
        .map(|(idx, &panel)| {
            let pres = group.tab_presentations.get(idx);
            let show_name = pres.is_none_or(|p| p.show_name);
            let label = panel.localized_label(loc);
            let natural_w = if show_name {
                let measured = out.measure_text(label.as_ref(), m.typography.header, None).width;
                (measured + workspace::TAB_LABEL_EXTRA_PAD)
                    .clamp(m.tab_natural_min_width, m.tab_natural_max_width)
            } else {
                m.tab_icon_only_width
            };
            let preview_dx = tab_drag
                .and_then(|td| td.preview.offsets.iter().find(|o| o.index == idx))
                .map_or(0.0, |o| o.x);
            let dragged_x_w = tab_drag.filter(|td| td.panel == panel).map(|td| {
                (rect.x + (td.preview.bounds.x - world_origin_x), td.preview.bounds.width)
            });
            DockTabItem {
                natural_w,
                label,
                icon: panel.icon(),
                active: panel == group.active,
                show_icon: pres.is_none_or(|p| p.show_icon),
                show_name,
                preview_dx,
                dragged_x_w,
            }
        })
        .collect();
    let tab_hits: Vec<LocalHit> = group
        .panels
        .iter()
        .enumerate()
        .map(|(idx, &panel)| {
            let p = WorkspacePart::PanelTab { group: group.id, panel, index: idx, transform_id: tx };
            table.register_hit(mount, p.part_key(), p)
        })
        .collect();
    let grip_hit = {
        let p = WorkspacePart::GroupGrip { group: group.id, panel: group.active, transform_id: tx };
        table.register_hit(mount, p.part_key(), p)
    };
    DockTabBar {
        class: CapyTabBar::Dock,
        rect: Rect::new(rect.x, rect.y, rect.width, m.tab_bar_height),
        radii: gf.radii,
        items: &items,
    }
    .paint(out, theme, |idx| tab_hits[idx], || grip_hit)
}

pub(crate) fn workspace_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().resolved.is_some()
}

pub(crate) fn workspace_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    if f.snapshot.is_none() || f.resolved.is_none() {
        return 0;
    }
    s.generations.stamp_with(
        CHROME_DEP_LAYOUT | CHROME_DEP_CUSTOMIZATION,
        (
            s.workspace.optimistic_layout_key(),
            f.viewport.map(f32::to_bits),
            f.scale.to_bits(),
        ),
    )
}

pub(crate) fn build_workspace(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let (Some(snapshot), Some(resolved)) = (f.snapshot, f.resolved) else { return };
    let (m, zen_mode) = (&f.theme.metrics, snapshot.layout.workspace.zen_mode);
    let mount = s.parts.mount_for(ComponentKey::Workspace);
    let mut table = s.parts.workspace.borrow_mut();
    table.clear();
    for div in &resolved.dividers {
        if div.fixed {
            continue;
        }
        let (base, half) = (bounds_to_rect(div.bounds), m.divider_hit_thickness * 0.5);
        let hit_rect = if div.axis == Axis::Horizontal {
            Rect::new(
                base.x + base.width * 0.5 - half,
                base.y,
                m.divider_hit_thickness,
                base.height.max(m.divider_hit_min_length),
            )
        } else {
            Rect::new(
                base.x,
                base.y + base.height * 0.5 - half,
                base.width.max(m.divider_hit_min_length),
                m.divider_hit_thickness,
            )
        };
        if !zen_mode && !hit_rect.is_empty() {
            let p = WorkspacePart::Divider { id: div.id, band: div.band, axis: div.axis };
            let hit = table.register_hit(mount, p.part_key(), p);
            let cursor = if div.axis == Axis::Horizontal {
                CursorIcon::ColResize
            } else {
                CursorIcon::RowResize
            };
            out.hit_unconditional_cursor(hit_rect, cursor, hit);
        }
        let a11y_rect = if !zen_mode && !hit_rect.is_empty() { hit_rect } else { base };
        if !a11y_rect.is_empty() {
            out.a11y(
                Some(a11y::WORKSPACE_CONTAINER_NODE_ID),
                NodeId(a11y::DIVIDER_BASE + u64::from(div.id)),
                || focusable_node(Role::Splitter, format!("divider-{}", div.id), "", a11y_rect),
            );
        }
    }
    if all_drawers(snapshot).any(|d| d.dismissal == DrawerDismissal::OutsideContact) {
        let p = WorkspacePart::DrawerBackdrop;
        let hit = table.register_hit(mount, p.part_key(), p);
        out.hit_unconditional(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), hit);
    }
}

fn drop_hint_rect(ctx: &CapyCtx<'_>) -> Option<Rect> {
    let hint = ctx.frame().snapshot?.workspace_update.drag.as_ref()?.drop_hint.as_ref()?;
    let rect = bounds_to_rect(hint.bounds);
    (!rect.is_empty()).then_some(rect)
}

pub(crate) fn drop_hint_visible(ctx: &CapyCtx<'_>) -> bool {
    drop_hint_rect(ctx).is_some()
}

pub(crate) fn drop_hint_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let Some(rect) = drop_hint_rect(ctx) else { return 0 };
    hash_key((rect_bits(rect), ctx.frame().colors_fp))
}

pub(crate) fn build_drop_hint(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let Some(rect) = drop_hint_rect(ctx) else { return };
    drop_hint_overlay(out, &ctx.frame().theme, rect);
    out.set_base_rect(rect, false);
}
