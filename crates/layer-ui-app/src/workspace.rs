use std::sync::Arc;

use accesskit::NodeId;
use ctk::a11y::{labeled_button, splitter_node};
pub use ctk::concentric_window_radii;
use ctk::{
    DirectDrag,
    LocalHit, MountId, PartTable, PointerEvent, PointerPhase,
    Update, hash_key,
};
use ctk_scene::{CursorIcon, EffectId, GlassMode, Radii, Rect, TransformId};
use layer_ui::{
    Axis, Bounds, BubbleGrab, CollapsedColumnPlacement, ContactPhase, CustomizationAction, DockItem,
    DividerDrag, DockLayout, LayoutResolveInput, EdgeContact, EdgeGrabProgress, EdgeMotion, EdgeTarget, GroupPlacement, MessageId, Panel,
    ResizeEdge, ResolvedLayout, TabHit, ToolbarControl, UiAction, UiSnapshot, WorkspaceDragPresentation,
};
use layer_ui_kit::components::surface::{
    DockTabFrame, DockTabNodes, CollapsedRailFrame, RailIconBinding, paint_collapsed_rail,
    bind_panel_shell, declare_group_grip, dock_panel_shell, group_grip_rects, PanelShellNode, panel_bridge_surface, panel_grip, split_header_body_radii, status_bubble_pill,
};
use layer_ui_kit::components::controls::{ToolbarButton, tile_radii};
use layer_ui_kit::components::dock::{ColumnGive, DockTabSnapshot, DockTabScroll, DockTabInput, MountedDockTabStrip, DockLayoutMotion, DockMotionId};
use layer_ui_kit::{
    CapySurface, CapyTheme, bounds_to_rect,
    rect_to_bounds,
};
use crate::{
    a11y,
    hit::{ComponentKey, PanelSlot},
    host::{CapyCtx, HostState},
    panel_ctx::{PanelRenderOutput, paint_mounted_panel},
    panels::AppIntent,
    property_nodes::PropertyTarget,
    retained::CapyPaintCtx,
};

pub(crate) fn takes_wheel(part: Option<WorkspacePart>) -> bool {
    matches!(part, Some(WorkspacePart::PanelTab { .. } | WorkspacePart::GroupBody { .. } | WorkspacePart::CollapsedColumnIcon { .. } | WorkspacePart::CollapsedColumnBody { .. }))
}

pub(crate) fn wheel(ctx: &mut crate::host::CapyEventCtx<'_>, hit: Option<LocalHit>, scroll: &ctk::ScrollInput) -> Update<AppIntent> {
    let layout = ctx.layout_arc();
    match hit.and_then(|hit| layout.parts.workspace(hit)) {
        Some(WorkspacePart::PanelTab { group, .. } | WorkspacePart::GroupBody { group, .. }) =>
            ctx.state_mut().workspace.tabs.scroll_tabs(&layout.tabs, group, scroll.pos, scroll.delta)
                .map_or_else(Update::ignored, |changed| { let mut update = Update::consumed(); update.rebuild = changed; update }),
        Some(WorkspacePart::CollapsedColumnIcon { column, .. } | WorkspacePart::CollapsedColumnBody { column, .. }) =>
            layout.resolved.as_ref().and_then(|r| r.collapsed.iter().find(|c| c.id == column)).filter(|c| c.scroll_max > 0.0).map_or_else(Update::ignored, |c|
                Update::intent(AppIntent::from(UiAction::MeasureColumnScroll { column: c.id, offset: (c.scroll_offset + scroll.delta[1]).clamp(0.0, c.scroll_max) })).with_rebuild()),
        _ => Update::ignored(),
    }
}

pub(crate) fn previous_tabs(state: &HostState) -> Option<&Arc<DockTabSnapshot>> {
    let current = state.snapshot.as_ref()?;
    state.layout.snapshot.as_ref().filter(|s| s.layout.workspace_id == current.layout.workspace_id)?;
    Some(&state.layout.tabs)
}

const POLICY_MOVE_SETTLE_EPSILON: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ResizeTarget {
    Floating { group: u32 },
    QuickMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspacePart {
    GroupBody { group: u32, panel: Panel, transform_id: TransformId },
    GroupGrip { group: u32, panel: Panel, transform_id: TransformId },
    TabStripDrag { group: u32 },
    PanelTab { group: u32, panel: Panel, index: usize, transform_id: TransformId },
    QuickMenuTab { menu: u32, panel: Panel, index: usize, transform_id: TransformId },
    CollapsedColumnBody { column: u32, transform_id: TransformId },
    CollapsedColumnGrip { column: u32, transform_id: TransformId },
    CollapsedColumnIcon { column: u32, group: u32, panel: Panel },
    ColumnBridge { column: u32 },
    Divider { id: u32, band: bool, axis: Axis },
    Resize { target: ResizeTarget, edge: ResizeEdge },
    DrawerBody { id: crate::hit::DrawerId, transform_id: TransformId },
    DrawerJoint { id: crate::hit::DrawerId },
    PhoneDrawerScroll,
    PhoneSheetGrip { id: crate::hit::DrawerId },
    PhoneSheetFilterAction { context: layer_ui::CanvasBarContext, target: layer_ui_kit::components::header::PhoneFooterTarget, enabled: bool },
    CanvasViewInfo,
    ZoomSurface,
    ZoomScroll(ctk::ScrollAreaKey),
    ZoomItem(usize),
    ZoomField(crate::zoom::CameraField),
    ZoomButton(usize),
}
impl WorkspacePart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::GroupBody { group, .. } => hash_key((1u8, *group)),
            Self::GroupGrip { group, .. } => hash_key((2u8, *group)),
            Self::TabStripDrag { group } => hash_key((12u8, *group)),
            Self::PanelTab { group, panel, .. } => hash_key((3u8, *group, *panel)),
            Self::QuickMenuTab { menu, panel, .. } => hash_key((20u8, *menu, *panel)),
            Self::CollapsedColumnBody { column, .. } => hash_key((4u8, *column)),
            Self::CollapsedColumnGrip { column, .. } => hash_key((5u8, *column)),
            Self::CollapsedColumnIcon { column, group, panel } => hash_key((6u8, *column, *group, *panel)),
            Self::ColumnBridge { column } => hash_key((21u8, *column)),
            Self::Divider { id, .. } => hash_key((7u8, *id)),
            Self::Resize { target, edge } => hash_key((8u8, *target, std::mem::discriminant(edge))),
            Self::CanvasViewInfo => hash_key(10u8),
            Self::DrawerBody { id, .. } => hash_key((11u8, *id)),
            Self::DrawerJoint { id } => hash_key((22u8, *id)),
            Self::PhoneDrawerScroll => hash_key(19u8),
            Self::PhoneSheetGrip { id } => hash_key((17u8, *id)),
            Self::PhoneSheetFilterAction { context, target, .. } => hash_key((18u8, *context, *target)),
            Self::ZoomSurface => hash_key(13u8),
            Self::ZoomScroll(key) => hash_key((17u8, *key)),
            Self::ZoomItem(index) => hash_key((14u8, *index)),
            Self::ZoomField(field) => hash_key((15u8, *field)),
            Self::ZoomButton(index) => hash_key((16u8, *index)),
        }
    }
}
pub(crate) fn reg(table: &mut PartTable<WorkspacePart>, mount: MountId, part: WorkspacePart) -> LocalHit {
    table.register_hit(mount, part.part_key(), part)
}
fn release_drawer_swipe(state: &mut HostState, x: Option<f32>, device_ns: u64, now_ns: u64) -> Option<CustomizationAction> {
    let reduced = state.motion.reduced_motion();
    let swipe = state.drawer_swipe.as_mut().filter(|swipe| swipe.held())?;
    if !swipe.placed() {
        state.drawer_swipe = None;
        return None;
    }
    if swipe.release(x, device_ns, now_ns, reduced) { return None; }
    let crate::hit::DrawerId::Column { group, .. } = swipe.id() else { return None };
    Some(CustomizationAction::ToggleColumnDrawer { group, panel: swipe.panel() })
}

pub(crate) fn resize_edge_cursor(edge: ResizeEdge) -> CursorIcon {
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
    Divider { id: u32, drag: DividerDrag },
    WorkspaceItem {
        item: DockItem, group_id: Option<u32>, move_group: bool,
        pending_tab: Option<(Arc<[TabHit]>, Bounds)>,
        origin_bounds: Bounds,
    },
    QuickMenuTab {
        menu: u32,
        group: u32,
        panel: Panel,
        origin_bounds: Bounds,
        pending: Option<Bounds>,
    },
    QuickMenuControl {
        panel: Panel,
        tile: u32,
        control: ToolbarControl,
        origin_bounds: Bounds,
    },
    Resize { target: ResizeTarget, edge: ResizeEdge, start_bounds: Bounds },
    Cancelled,
}
#[derive(Clone, Debug)]
struct WorkspaceDrag {
    contact: WorkspaceDragKind,
    original: Arc<LayoutResolveInput<'static>>,
    preview: Option<Box<DockLayout>>,
}
impl WorkspaceDrag {
    fn new(contact: WorkspaceDragKind, original: Arc<LayoutResolveInput<'static>>) -> Self {
        let preview = matches!(
            contact,
            WorkspaceDragKind::Divider { .. }
                | WorkspaceDragKind::Resize { target: ResizeTarget::Floating { .. }, .. }
        )
            .then(|| Box::new((**original).clone()));
        Self { contact, original, preview }
    }
    fn action(&self, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2], tabs: &DockTabSnapshot, drop_under: layer_ui::DropSurface) -> UiAction {
        use UiAction as U;
        use WorkspaceDragKind as D;
        match self.contact {
            D::Divider { id, .. } => U::DragDivider { id, phase, position, viewport },
            D::WorkspaceItem { item, .. } => U::DragWorkspace { item, phase, position, viewport, tabs: tabs.hits(), drop_under },
            D::QuickMenuTab { menu, panel, .. } => U::QuickMenu {
                action: layer_ui::QuickMenuAction::DragTab {
                    menu,
                    panel,
                    phase,
                    position,
                    viewport,
                    clip: tabs.strip(layer_ui::quick_menu_tab_group(menu)).map(|s| rect_to_bounds(s.clip)),
                },
            },
            D::QuickMenuControl { control, .. } => U::QuickMenu {
                action: layer_ui::QuickMenuAction::DragControl {
                    control,
                    phase,
                    position,
                    viewport,
                    drop_under,
                },
            },
            D::Resize { target: ResizeTarget::Floating { group }, edge, .. } => {
                U::ResizeFloating { group, edge, phase, position, viewport }
            }
            D::Resize { target: ResizeTarget::QuickMenu, edge, .. } => U::QuickMenu {
                action: layer_ui::QuickMenuAction::Resize { edge, phase, position, viewport },
            },
            D::Cancelled => unreachable!("cancelled gesture has already emitted its terminal action"),
        }
    }
    fn drop_under(
        &self,
        live_layout: &crate::host::LayoutTree,
        offsets: &[ctk::ScrollHitOffset],
        pos: [f32; 2],
        source: Option<ctk::PointerSource>,
    ) -> layer_ui::DropSurface {
        let dragged = match self.contact {
            WorkspaceDragKind::WorkspaceItem { item: DockItem::Group { group }, .. }
            | WorkspaceDragKind::WorkspaceItem { group_id: Some(group), move_group: true, .. } => {
                crate::host::DraggedSurface::Group(group)
            }
            WorkspaceDragKind::WorkspaceItem { item: DockItem::Column { column }, .. } => {
                crate::host::DraggedSurface::Column(column)
            }
            WorkspaceDragKind::WorkspaceItem { .. } | WorkspaceDragKind::QuickMenuControl { .. } => {
                crate::host::DraggedSurface::None
            }
            _ => return layer_ui::DropSurface::Canvas,
        };
        live_layout.drop_surface_at(pos, offsets, source, dragged)
    }
    fn update_layout(&mut self, pos: [f32; 2], delta: [f32; 2], viewport: [f32; 2]) {
        let Some(layout) = self.preview.as_mut() else { return; };
        match &mut self.contact {
            WorkspaceDragKind::Divider { id, drag } => { let _ = layout.drag_divider(*id, pos, viewport, drag, &self.original, &self.original); }
            WorkspaceDragKind::Resize { target: ResizeTarget::Floating { group }, edge, start_bounds } => {
                let _ = layout.resize_floating(*group, *edge, *start_bounds, delta, viewport);
            }
            _ => {}
        }
    }
    fn optimistic_layout(&self) -> Option<&DockLayout> {
        if matches!(self.contact, WorkspaceDragKind::Cancelled) { Some(&self.original) } else { self.preview.as_deref() }
    }
    fn cancel(&mut self) {
        self.contact = WorkspaceDragKind::Cancelled;
        self.preview = None;
    }
}

#[derive(Clone, Debug)]
struct EdgeDrag { contact: ctk::PointerSource, anchor: [f32;2], motion: Option<EdgeMotion> }

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    edge_drag: Option<EdgeDrag>,
    drag: Option<DirectDrag<WorkspaceDrag>>,
    pub(crate) zoom: crate::zoom::ZoomPopoverState,
    pub(crate) tabs: DockTabScroll,
    size_transitions: DockLayoutMotion,
    resize_start: Option<(u32, Bounds, u64)>,
    tile_pull: Option<ctk::PointerSource>,
}
impl WorkspaceController {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn has_size_transition(&self) -> bool {
        self.size_transitions.is_active() || self.edge_drag.as_ref().and_then(|e| e.motion.as_ref()).is_some_and(EdgeMotion::moving)
    }
    pub(crate) fn advance_edge(&mut self, now_ns: u64, viewport: [f32;2], tabs: &DockTabSnapshot) -> Option<UiAction> {
        let edge = self.edge_drag.as_mut()?;
        let point = edge.motion.as_mut().filter(|m| m.moving())?.sample(now_ns);
        let drag = self.drag.as_mut().filter(|d| d.is_held() && d.accepts(edge.contact) && d.current() != point)?;
        drag.move_free(point, now_ns, now_ns);
        let delta = drag.delta();
        drag.payload.update_layout(point, delta, viewport);
        Some(drag.payload.action(ContactPhase::Move, point, viewport, tabs, layer_ui::DropSurface::Canvas))
    }
    pub(crate) fn interpolate_layout(
        &mut self, previous: Option<&ResolvedLayout>, resolved: &mut ResolvedLayout, layout: &DockLayout, now_ns: u64, reduced: bool,
        acked_action_seq: u64,
    ) {
        if reduced {
            self.size_transitions.clear();
            self.resize_start = None;
            return;
        }
        let give = self.drag.as_ref().filter(|drag| drag.is_held()).and_then(|drag| match &drag.payload.contact {
            WorkspaceDragKind::Divider { drag, .. } => drag.give(),
            _ => None,
        }).map(|give| ColumnGive { groups: layout.column_groups(give.column), moving_edge: give.moving_edge, under: give.under });
        self.size_transitions.follow_give(give, now_ns, reduced);
        let resize = self.resize_start.filter(|&(_, _, seq)| acked_action_seq >= seq);
        if resize.is_some() { self.resize_start = None; }
        let Some(previous) = previous else { self.size_transitions.clear(); return };
        self.size_transitions.interpolate(previous, resolved, |group| layout.group_edge(group), now_ns, resize.map(|(id, from, _)| (id, from)));
    }
    pub fn has_active_interaction(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| !matches!(drag.payload.contact, WorkspaceDragKind::Cancelled))
            || self.zoom.has_active_interaction()
    }
    pub(crate) fn is_item_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| matches!(drag.payload.contact, WorkspaceDragKind::WorkspaceItem { .. }))
    }
    pub fn reconcile(&mut self, now_ns: u64, acked_action_seq: u64) -> bool {
        DirectDrag::reconcile_slot(&mut self.drag, now_ns, acked_action_seq) | self.zoom.reconcile(acked_action_seq)
    }
    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        self.drag.as_ref().and_then(|d| d.payload.optimistic_layout())
    }
    pub(crate) fn divider_resolver(&self) -> Option<&LayoutResolveInput<'static>> {
        self.drag.as_ref()
            .filter(|d| matches!(d.payload.contact, WorkspaceDragKind::Divider { .. }))
            .map(|d| d.payload.original.as_ref())
    }
    pub(crate) fn drag_presentation<'a>(&self, snap: &'a UiSnapshot) -> Option<&'a WorkspaceDragPresentation> {
        let presentation = snap.workspace_update.drag.as_ref()?;
        match self.drag.as_ref().map(|drag| &drag.payload.contact) {
            Some(WorkspaceDragKind::WorkspaceItem { item, .. }) if *item == presentation.item => Some(presentation),
            None => Some(presentation),
            _ => None,
        }
    }
    pub(crate) fn dragged_tab(&self, group: u32, drag_pres: Option<&WorkspaceDragPresentation>) -> Option<(Panel, f32, f32)> {
        let drag = self.drag.as_ref().filter(|d| d.is_held())?;
        let WorkspaceDragKind::WorkspaceItem { item: DockItem::Panel { panel }, group_id: Some(gid), move_group: false, pending_tab: None, origin_bounds } = drag.payload.contact else { return None };
        if gid != group { return None; }
        match drag_pres {
            Some(p) => p.tab.as_ref().filter(|t| t.group == group && t.panel == panel)
                .map(|tab| (panel, tab.preview.bounds.x + drag.current()[0] - p.position[0], tab.preview.bounds.width)),
            None => Some((panel, origin_bounds.x + drag.delta()[0], origin_bounds.width)),
        }
    }
    pub(crate) fn dragged_quick_menu_tab(
        &self,
        group: u32,
        tab_pres: Option<&layer_ui::WorkspaceTabPresentation>,
    ) -> Option<(Panel, f32, f32)> {
        let drag = self.drag.as_ref().filter(|d| d.is_held())?;
        let WorkspaceDragKind::QuickMenuTab { group: gid, panel, origin_bounds, pending: None, .. } = drag.payload.contact else {
            return None;
        };
        if gid != group {
            return None;
        }
        match tab_pres {
            Some(tab) if tab.group == group && tab.panel == panel => {
                Some((panel, tab.preview.bounds.x, tab.preview.bounds.width))
            }
            _ => Some((panel, origin_bounds.x + drag.delta()[0], origin_bounds.width)),
        }
    }
    pub(crate) fn group_content_moving(
        &self,
        group: &GroupPlacement,
        snapshot: &UiSnapshot,
        translation: [f32; 2],
        elevated: bool,
        external_motion: bool,
    ) -> bool {
        let resize_released = self.drag.as_ref().is_some_and(|d| {
            matches!(
                d.payload.contact,
                WorkspaceDragKind::Divider { .. }
                    | WorkspaceDragKind::Resize { target: ResizeTarget::Floating { .. }, .. }
            )
                && d.is_released()
        });
        if resize_released {
            return false;
        }
        let resize_held = self.drag.as_ref().is_some_and(|d| match d.payload.contact {
            WorkspaceDragKind::Divider { .. } => d.is_held(),
            WorkspaceDragKind::Resize { target: ResizeTarget::Floating { group: gid }, .. } => gid == group.id && d.is_held(),
            _ => false,
        });
        let dragged = self.active_drag_group(snapshot) == Some(group.id)
            || self.drag.as_ref().is_some_and(|d| d.is_held() && is_optimistic_group_drag(d, group.id))
            || (elevated
                && (translation[0].abs() > POLICY_MOVE_SETTLE_EPSILON
                    || translation[1].abs() > POLICY_MOVE_SETTLE_EPSILON));
        resize_held
            || dragged
            || external_motion
            || self.size_transitions.contains(DockMotionId::Group(group.id))
    }
    pub(crate) fn active_drag_group(&self, snap: &UiSnapshot) -> Option<u32> {
        if self.drag.as_ref().is_some_and(DirectDrag::is_released) {
            return None;
        }
        self.drag_presentation(snap).and_then(|d| d.group.as_ref()).map(|g| g.id)
    }
    pub(crate) fn tab_strip_dragging(&self, group: u32, drag_pres: Option<&WorkspaceDragPresentation>) -> bool {
        drag_pres.and_then(|d| d.tab.as_ref()).is_some_and(|tab| tab.group == group)
            || is_group_dragged(group, drag_pres, self.drag.as_ref()) || self.is_dragging_tab_in(group)
    }
    pub(crate) fn is_dragging_tab_in(&self, group: u32) -> bool {
        self.drag.as_ref().is_some_and(|d| {
            d.is_held()
                && matches!(
                    d.payload.contact,
                    WorkspaceDragKind::WorkspaceItem {
                        item: DockItem::Panel { .. },
                        group_id: Some(gid),
                        pending_tab: None,
                        ..
                    }
                    | WorkspaceDragKind::QuickMenuTab { group: gid, pending: None, .. }
                        if gid == group
                )
        })
    }
    pub(crate) fn dragged_group_id(&self, resolved: &ResolvedLayout, snap: &UiSnapshot) -> Option<u32> {
        let drag_pres = self.drag_presentation(snap);
        resolved.groups.iter().find(|g| is_group_dragged(g.id, drag_pres, self.drag.as_ref())).map(|g| g.id)
    }
    pub(crate) fn dragged_column(&self, resolved: &ResolvedLayout) -> Option<u32> {
        resolved.collapsed.iter().map(|c| c.id).find(|&id| self.column_drag(id).is_some())
    }
    fn column_drag(&self, column: u32) -> Option<[f32; 2]> {
        let drag = self.drag.as_ref()?;
        match drag.payload.contact {
            WorkspaceDragKind::WorkspaceItem { item: DockItem::Column { column: id }, origin_bounds, .. } if id == column => {
                let delta = drag.delta();
                Some([origin_bounds.x + delta[0], origin_bounds.y + delta[1]])
            }
            _ => None,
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

    pub(crate) fn directional_claim(ctx: &crate::host::CapyEventCtx<'_>, leaf: &ctk::RoutedHit<LocalHit, ComponentKey>,
        rect: Rect, ev: &PointerEvent) -> Option<ctk::DirectionalClaim<crate::scene::CapyComponent>> {
        use ctk::ClaimProgress as P;
        use WorkspacePart as W;
        let layout = ctx.layout();
        let resolved = layout.resolved.as_ref()?;
        let snapshot = layout.snapshot.as_ref()?;
        let origin = ev.pos;
        if !ctx.state().layout.parts.contains(leaf.target) || !ctx.state().snapshot.as_ref().is_some_and(|s| s.layout.workspace_id == snapshot.layout.workspace_id) { return None; }
        let ws = layout.parts.workspace(leaf.target);
        if matches!(ws, Some(W::Divider { .. } | W::Resize { .. })) { return None; }
        let (kind, contact) = (layer_ui_kit::pointer_kind(ev.source)?, edge_contact(layout, leaf.target, rect, origin)?);
        let inward = if let Some(W::CollapsedColumnIcon { column, .. }) = ws && snapshot.layout.workspace.layout.column_stack(column).drawers {
            Some((resolved.work_area.x + resolved.work_area.width * 0.5 - origin[0]).signum())
        } else { None };
        let rail = matches!(ws, Some(W::CollapsedColumnIcon { .. }));
        let pressed = leaf.clone();
        let revision = snapshot.edge_workspace_revision;
        let qm_grab = move |layout: &crate::host::LayoutTree, snap: &UiSnapshot| {
            let drawer = snap.customization.quick_menu.as_ref()?;
            let bounds = layout.quick_menu_bounds()?;
            let active = drawer.columns.first().and_then(|c| c.first()).copied()?;
            let scrolls = active.kind() == layer_ui::PanelKind::Content && !matches!(active, Panel::Color | Panel::Navigator);
            layer_ui::quick_menu_edge_grab_at(bounds, drawer.tabs.is_some(), scrolls, origin, kind, contact, snap.finger_drawing())
        };
        let mut edge = qm_grab(layout, snapshot)
            .or_else(|| resolved.edge_grab_at(origin, kind, contact, snapshot.finger_drawing()).filter(|grab| !grab.must_cross));
        if edge.is_none() && inward.is_none() { return None; }
        let original = ctx.layout_arc();
        let (down_device_ns, down_ns) = (ev.device_ns, ev.now_ns);
        let axes = [
            inward.is_some() || edge.is_some_and(|e| e.resizes(ctk::GestureAxis::Horizontal)),
            edge.is_some_and(|e| e.resizes(ctk::GestureAxis::Vertical)),
        ];
        Some(ctk::DirectionalClaim { axes, track: Box::new(move |ctx, ev, axis| {
            if !ctx.state().snapshot.as_ref().is_some_and(|s| s.edge_workspace_revision == revision) { return P::Cancelled; }
            if ctx.state().workspace.held_by_other(ev) || ctx.state().drawer_swipe.is_some_and(|s| s.held() && ev.yields_to(s.contact())) { return P::Declined; }
            let dx = ev.pos[0] - origin[0];
            if axis == ctk::GestureAxis::Horizontal && let Some(inward) = inward.filter(|inward| *inward == dx.signum()) {
                if !ctx.state().layout.hits.iter().any(|(r, h)| *h == pressed.target && *r == rect) { return P::Cancelled; }
                if let Some(W::CollapsedColumnIcon { column, group, panel }) = ws {
                    let id = crate::hit::DrawerId::Column { column, group };
                    let state = ctx.state_mut();
                    let reduced = state.motion.reduced_motion();
                    state.drawer_swipe = (!reduced && state.snapshot.as_ref().is_some_and(|snap| crate::drawers::find_drawer(snap, id).is_none())).then(|| {
                        let mut swipe = crate::drawers::DrawerSwipe::press(id, panel, ev.source, origin[0], inward, down_device_ns, down_ns);
                        swipe.drag(ev.pos[0], ev.device_ns, ev.now_ns, reduced);
                        swipe
                    });
                }
                return P::Accepted((pressed.clone(), rect));
            }
            let Some(grab) = edge.as_mut() else { return P::Declined };
            match grab.track(ev.pos) {
                EdgeGrabProgress::Pending => P::Pending,
                EdgeGrabProgress::Abandoned => P::Declined,
                EdgeGrabProgress::Claimed(target) => {
                    let current = ctx.state().snapshot.as_ref().and_then(|s| {
                        qm_grab(&ctx.state().layout, s).or_else(|| {
                            ctx.state().layout.resolved.as_ref()?
                                .edge_grab_at(origin, kind, contact, s.finger_drawing())
                                .filter(|grab| !grab.must_cross)
                        })
                    });
                    if !current.is_some_and(|live| live.source_revision(revision) == grab.source_revision(revision)) { return P::Cancelled; }
                    let binding = original.hits.iter_owned().find_map(|(bounds, owner, hit)| {
                        let edge = match original.parts.workspace(*hit)? {
                            W::Divider { id, axis, .. } => EdgeTarget::Divider { id, axis },
                            W::Resize { target: ResizeTarget::Floating { group }, edge } => EdgeTarget::Floating { group, edge },
                            W::Resize { target: ResizeTarget::QuickMenu, edge } => EdgeTarget::QuickMenu { edge },
                            _ => return None,
                        };
                        (edge == target).then_some((ctk::RoutedHit { owner: *owner, target: *hit }, *bounds))
                    });
                    let Some(binding) = binding else { return P::Cancelled };
                    ctx.state_mut().workspace.edge_drag = Some(EdgeDrag { contact: ev.source, anchor: grab.anchor(ev.pos),
                        motion: (!rail).then(|| EdgeMotion::new(*grab, ev.pos, ev.now_ns)) });
                    P::Accepted(binding)
                }
            }
        }) })
    }
    pub(crate) fn handle_pointer_in(
        state: &mut HostState, layout: &crate::host::LayoutTree, ev: &PointerEvent, hit: Option<LocalHit>, hit_rect: Rect,
    ) -> Update<AppIntent> {
        use {
            ContactPhase as C, CustomizationAction as CA,
            WorkspaceDragKind as D, WorkspacePart as P,
        };
        if layout.snapshot.as_ref().map(|s| &s.layout.workspace_id) != state.snapshot.as_ref().map(|s| &s.layout.workspace_id) {
            return Update::ignored();
        }
        let (vp, ui) = (ev.viewport, |a| Update::intent(AppIntent::from(a)));
        let cust = |action| ui(UiAction::Customize { action });
        let presented_resolver = || presented_resolver(layout);
        let start_drag = |st: &mut HostState, contact: D, original, origin| {
            let kind = WorkspaceDrag::new(contact, original);
            let mut offsets = Vec::new();
            st.layout.scroll_hit_offsets(Some(st), None, &mut offsets);
            let drop_under = kind.drop_under(&st.layout, &offsets, origin, Some(ev.source));
            let intent = AppIntent::from(kind.action(C::Down, origin, vp, &layout.tabs, drop_under));
            st.workspace.drag = Some(DirectDrag::start(kind, origin, origin, Some(ev.source), ev.device_ns, ev.now_ns));
            intent
        };
        let start_group_drag = |st: &mut HostState, group: u32, item: DockItem, tab_index: Option<usize>, container: ctk::ContainerDrag| {
            let tabs = layout.tabs.clone();
            let strip = tabs.strip(group);
            let move_group = container.handle() != ctk::ContainerHandle::Tab;
            let pending_tab = if matches!(item, DockItem::Panel { .. }) {
                strip.map(|strip| (tabs.hits(), rect_to_bounds(strip.clip)))
            } else { None };
            let original = presented_resolver()?;
            let origin_bounds = tab_index.filter(|_| !move_group)
                .and_then(|idx| strip?.visible_tab(idx).map(rect_to_bounds))
                .or_else(|| layout.resolved.as_ref()?.groups.iter().find(|g| g.id == group).map(|g| g.bounds))
                .or_else(|| strip.map(|s| rect_to_bounds(s.clip)))?;
            let kind = D::WorkspaceItem {
                item, group_id: Some(group), move_group, pending_tab, origin_bounds,
            };
            Some(start_drag(st, kind, original, ev.pos))
        };
        let pos = state.workspace.edge_drag.as_mut().filter(|edge| edge.contact == ev.source).map_or(ev.pos, |edge| match ev.phase {
            PointerPhase::Down => edge.anchor,
            PointerPhase::Move if let Some(motion) = &mut edge.motion => { motion.point = ev.pos; motion.sample(ev.now_ns) }
            _ => ev.pos,
        });
        let target = hit.and_then(|h| layout.parts.workspace(h));
        let on_phone_grip = matches!(target, Some(P::PhoneSheetGrip { .. }));
        if let Some(upd) = crate::phone::handle_sheet_grip_pointer(state, layout, ev, on_phone_grip, false) {
            return upd;
        }
        if let Some(P::PhoneSheetFilterAction { context, target, enabled }) = target {
            return crate::phone::footer_target_pointer_update((state.presented_snapshot(layout), state.snapshot.as_deref()), context, target, enabled, ev, hit, hit_rect);
        }
        if matches!(target, Some(P::CanvasViewInfo)) {
            return ctk::button_pointer_update(ev, || state.workspace.zoom.toggle());
        }
        if let Some(snap) = state.snapshot.clone() {
            let rect = hit.and_then(|h| layout.hits.iter().find_map(|(r, x)| (*x == h).then_some(*r)));
            if let Some(update) = state.workspace.zoom.handle_pointer(ev, target, rect, &snap, || state.shell.next_action_seq()) {
                return update;
            }
        }
        let handle_double_click = |st: &mut HostState| match target {
            Some(P::GroupGrip { group, .. } | P::TabStripDrag { group }) => {
                st.workspace.resize_start = layout.resolved.as_ref()
                    .and_then(|r| r.groups.iter().find(|g| g.id == group))
                    .map(|g| (group, g.bounds, st.shell.next_action_seq()));
                Some(UiAction::DoubleClickPanelHandle { group, viewport: vp })
            }
            Some(P::CollapsedColumnGrip { column, .. } | P::CollapsedColumnBody { column, .. }) => layout.resolved.as_ref()
                .and_then(|r| r.collapsed.iter().find(|c| c.id == column))
                .map(CollapsedColumnPlacement::expand_action),
            _ => None,
        };
        let held_by_other = state.workspace.held_by_other(ev);
        match ev.phase {
            PointerPhase::Down => match target {
                Some(P::Divider { .. } | P::GroupGrip { .. } | P::TabStripDrag { .. } | P::QuickMenuTab { .. }
                    | P::PanelTab { .. } | P::Resize { .. } | P::CollapsedColumnGrip { .. } | P::CollapsedColumnBody { .. }) if held_by_other => Update::consumed(),
                Some(P::CollapsedColumnIcon { .. }) if held_by_other && ev.gesture == Some(ctk::GestureIntent::Hold) => Update::consumed(),
                Some(P::Divider { id, .. }) => {
                    let Some(original) = presented_resolver() else { return Update::consumed() };
                    let original = Arc::new(original.for_divider_drag(vp));
                    let Ok(drag) = original.begin_divider_drag(id, pos, vp) else { return Update::consumed() };
                    let kind = D::Divider { id, drag };
                    Update::intent(start_drag(state, kind, original, pos)).with_capture()
                }
                Some(P::GroupGrip { group, .. } | P::TabStripDrag { group }) => {
                    if ev.is_double_click() {
                        return handle_double_click(state).map_or_else(Update::consumed, ui);
                    }
                    let Some(intent) = ev.container_drag().and_then(|container| start_group_drag(state, group, DockItem::Group { group }, None, container)) else {
                        return Update::consumed().with_capture();
                    };
                    Update::intent(intent).with_capture()
                }
                Some(P::QuickMenuTab { menu, panel, index, .. }) => {
                    let Some(original) = presented_resolver() else {
                        return ui(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::SelectTab {
                                menu,
                                panel,
                                top_left: layout.quick_menu_top_left(),
                            },
                        });
                    };
                    let group = layer_ui::quick_menu_tab_group(menu);
                    let strip = layout.tabs.strip(group);
                    let pending = strip
                        .map(|s| rect_to_bounds(s.clip))
                        .or_else(|| {
                            layout.quick_menu_bounds().map(|b| Bounds {
                                height: layer_ui::TAB_BAR_HEIGHT.min(b.height),
                                ..b
                            })
                        });
                    let origin_bounds = strip
                        .and_then(|s| s.visible_tab(index).map(rect_to_bounds))
                        .unwrap_or_else(|| rect_to_bounds(hit_rect));
                    let kind = WorkspaceDrag::new(
                        D::QuickMenuTab { menu, group, panel, origin_bounds, pending },
                        original,
                    );
                    state.workspace.drag = Some(DirectDrag::start(kind, ev.pos, ev.pos, Some(ev.source), ev.device_ns, ev.now_ns));
                    Update::consumed().with_capture()
                }
                Some(P::PanelTab { group, panel, index, .. }) => {
                    let Some(drag) = ev.container_drag().and_then(|container| start_group_drag(state, group, DockItem::Panel { panel }, Some(index), container))
                        else { return Update::ignored() };
                    if state.workspace.tab_press_pending() { Update::consumed().with_capture() } else { Update::intent(drag).with_capture() }
                }
                Some(P::Resize { target, edge }) => {
                    let start_bounds = match target {
                        ResizeTarget::Floating { group } => layout.resolved.as_ref()
                            .and_then(|r| r.groups.iter().find(|g| g.id == group)).map_or_default(|g| g.bounds),
                        ResizeTarget::QuickMenu => layout.quick_menu_bounds().unwrap_or_default(),
                    };
                    let Some(original) = presented_resolver() else { return Update::consumed() };
                    let kind = D::Resize { target, edge, start_bounds };
                    Update::intent(start_drag(state, kind, original, pos)).with_capture()
                }
                Some(P::CollapsedColumnGrip { column, .. } | P::CollapsedColumnBody { column, .. }) => {
                    if ev.is_double_click() {
                        return handle_double_click(state).map_or_else(Update::consumed, ui);
                    }
                    let column_placement = || layout.resolved.as_ref()
                        .and_then(|r| r.collapsed.iter().find(|c| c.id == column));
                    let Some(container) = ev.container_drag() else {
                        return Update::consumed().with_capture();
                    };
                    let Some(original) = presented_resolver() else { return Update::consumed() };
                    let Some(origin_bounds) = column_placement().map(|c| c.bounds) else { return Update::consumed() };
                    let kind = D::WorkspaceItem {
                        item: DockItem::Column { column }, group_id: None, move_group: container.handle() != ctk::ContainerHandle::Tab,
                        pending_tab: None, origin_bounds,
                    };
                    Update::intent(start_drag(state, kind, original, pos)).with_capture()
                }
                Some(P::CollapsedColumnIcon { column, group, panel }) => {
                    if matches!(ev.gesture, Some(ctk::GestureIntent::Drag(_))) && state.snapshot.as_ref()
                        .and_then(|snap| crate::drawers::find_drawer(snap, crate::hit::DrawerId::Column {column, group}))
                        .is_some_and(|drawer| drawer.columns.iter().flatten().any(|shown| *shown == panel) && drawer.tabs.as_ref().is_none_or(|t| t.active == panel))
                    { return Update::consumed(); }
                    if ev.gesture == Some(ctk::GestureIntent::Hold) {
                        let (Some(original), Some(container)) = (presented_resolver(), ev.container_drag()) else { return Update::consumed() };
                        let kind = D::WorkspaceItem { item: DockItem::Panel { panel }, group_id: Some(group), move_group: container.handle() != ctk::ContainerHandle::Tab,
                            pending_tab: None, origin_bounds: Bounds::default() };
                        return Update::intent(start_drag(state, kind, original, pos)).with_capture();
                    }
                    let id = crate::hit::DrawerId::Column { column, group };
                    if matches!(ev.gesture, Some(ctk::GestureIntent::Drag(_))) && state.drawer_swipe.is_some_and(|swipe| swipe.id() == id && swipe.held()) {
                        return cust(CA::ToggleColumnDrawer { group, panel }).with_capture();
                    }
                    cust(CA::ToggleColumnDrawer { group, panel })
                }
                Some(P::GroupBody { .. } | P::ColumnBridge { .. } | P::DrawerBody { .. } | P::DrawerJoint { .. } | P::PhoneDrawerScroll | P::PhoneSheetGrip { .. } | P::PhoneSheetFilterAction { .. } | P::CanvasViewInfo | P::ZoomSurface | P::ZoomScroll(_) | P::ZoomItem(_) | P::ZoomField(_) | P::ZoomButton(_)) => Update::consumed(),
                None => Update::ignored(),
            },
            PointerPhase::Move | PointerPhase::Up => {
                let up = ev.phase == PointerPhase::Up;
                if up { let _ = state.workspace.edge_drag.take_if(|e| e.contact == ev.source); }
                let handle_target = matches!(target, Some(P::GroupGrip { .. } | P::TabStripDrag { .. } | P::CollapsedColumnGrip { .. } | P::CollapsedColumnBody { .. }));
                if up && ev.is_double_click() && handle_target {
                    let mut out = state.workspace.cancel_interaction(ev, &layout.tabs, state.shell.next_action_seq());
                    if let Some(action) = handle_double_click(state) { out.merge(ui(action)); }
                    return out.with_release();
                }
                let reduced = state.motion.reduced_motion();
                if let Some(swipe) = state.drawer_swipe.as_mut().filter(|swipe| swipe.is_owned_by(ev.source)) {
                    if !up {
                        swipe.drag(ev.pos[0], ev.device_ns, ev.now_ns, reduced);
                        return Update::consumed().with_rebuild();
                    }
                    return release_drawer_swipe(state, Some(ev.pos[0]), ev.device_ns, ev.now_ns).map_or_else(Update::consumed, cust).with_release().with_rebuild();
                }
                let mut live_offsets = Vec::new();
                state.layout.scroll_hit_offsets(Some(state), None, &mut live_offsets);
                let live_layout = &state.layout;
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| d.is_held() && d.accepts(ev.source)) else {
                    return if handle_target && !held_by_other {
                        if up { Update::consumed().with_release() } else { Update::consumed() }
                    } else {
                        Update::ignored()
                    };
                };
                let (phase, delta) = if up {
                    drag.release_free_at(pos, ev.device_ns, ev.now_ns, state.shell.next_action_seq());
                    (C::Up, drag.delta())
                } else {
                    drag.move_free(pos, ev.device_ns, ev.now_ns);
                    (C::Move, drag.delta())
                };
                let origin = drag.origin();
                let mut update = Update::consumed();
                if !up && ev.moved_past(origin) {
                    let mut grabbed = false;
                    let mut started_workspace_item = None;
                    match &mut drag.payload.contact {
                        D::WorkspaceItem { pending_tab, item, .. } => {
                            if let Some((tabs, clip)) = pending_tab.take() {
                                started_workspace_item = Some((*item, tabs, clip));
                            }
                            grabbed = true;
                        }
                        D::QuickMenuTab { menu, panel, pending, .. } => {
                            if let Some(clip) = pending.take() {
                                update.push_intent(AppIntent::from(UiAction::QuickMenu {
                                    action: layer_ui::QuickMenuAction::DragTab {
                                        menu: *menu,
                                        panel: *panel,
                                        phase: C::Down,
                                        position: origin,
                                        viewport: vp,
                                        clip: Some(clip),
                                    },
                                }));
                            }
                            grabbed = true;
                        }
                        _ => {}
                    }
                    if let Some((item, tabs, clip)) = started_workspace_item {
                        let origin_drop = drag.payload.drop_under(live_layout, &live_offsets, origin, Some(ev.source));
                        update.push_intent(AppIntent::from(UiAction::DragWorkspace {
                            item,
                            phase: C::Down,
                            position: origin,
                            viewport: vp,
                            tabs: tabs.clone(),
                            drop_under: origin_drop,
                        }));
                        update.push_intent(AppIntent::from(UiAction::BeginTabDrag { tabs, clip }));
                    }
                    if grabbed {
                        state.shell.set_capture_cursor(Some(CursorIcon::Grabbing));
                    }
                }
                if let D::WorkspaceItem { item: DockItem::Panel { panel }, group_id: Some(group), pending_tab: Some(_), .. } = drag.payload.contact {
                    if !up { return update; }
                    state.workspace.drag = None;
                    let selected = ev.activation().map(|_| AppIntent::from(UiAction::SelectPanelTab { group, panel }));
                    return selected.map_or_else(Update::consumed, Update::intent).with_release().with_rebuild();
                }
                if let D::QuickMenuTab { menu, panel, pending: Some(_), .. } = drag.payload.contact {
                    if !up { return update; }
                    state.workspace.drag = None;
                    let selected = ev.activation().map(|_| {
                        AppIntent::from(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::SelectTab {
                                menu,
                                panel,
                                top_left: layout.quick_menu_top_left(),
                            },
                        })
                    });
                    return selected.map_or_else(Update::consumed, Update::intent).with_release().with_rebuild();
                }
                drag.payload.update_layout(pos, delta, vp);
                let drop_under = drag.payload.drop_under(live_layout, &live_offsets, pos, Some(ev.source));
                update.push_intent(drag.payload.action(phase, pos, vp, &layout.tabs, drop_under).into());
                if up {
                    update = update.with_release();
                }
                update.with_rebuild()
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let closing = state.drawer_swipe.is_some_and(|s| s.is_owned_by(ev.source))
                    .then(|| release_drawer_swipe(state, None, ev.device_ns, ev.now_ns)).flatten();
                let mut update = state.workspace.cancel_interaction(ev, &layout.tabs, state.shell.next_action_seq());
                if let Some(action) = closing { update.push_intent(AppIntent::from(UiAction::Customize { action })); }
                update
            }
        }
    }

    pub(crate) fn tile_pointer(
        state: &mut HostState, layout: &crate::host::LayoutTree, ev: &PointerEvent, pressed: Option<(Panel, u32, ToolbarControl, Rect)>,
    ) -> Option<Update<AppIntent>> {
        if state.workspace.tile_pull == Some(ev.source) && ev.phase != PointerPhase::Down {
            let (step, update) = crate::bubbles::BubblesController::track_pull_in(state, layout, ev);
            if !matches!(step, ctk::PullStep::Pending | ctk::PullStep::Pulled | ctk::PullStep::Following) { state.workspace.tile_pull = None; }
            return Some(update);
        }
        let start_tile_drag = |state: &mut HostState, contact: WorkspaceDragKind, original: Arc<LayoutResolveInput<'static>>| {
            if state.workspace.held_by_other(ev) { return Some(Update::consumed()); }
            let kind = WorkspaceDrag::new(contact, original);
            let mut offsets = Vec::new();
            state.layout.scroll_hit_offsets(Some(state), None, &mut offsets);
            let drop_under = kind.drop_under(&state.layout, &offsets, ev.pos, Some(ev.source));
            let intent = AppIntent::from(kind.action(ContactPhase::Down, ev.pos, ev.viewport, &layout.tabs, drop_under));
            state.workspace.drag = Some(DirectDrag::pointer(kind, ev, ev.pos));
            state.shell.set_capture_cursor(Some(CursorIcon::Grabbing));
            Some(Update::intent(intent).with_capture().with_rebuild())
        };
        if let Some((panel, tile, control, grab)) = pressed
            .filter(|(_, _, control, _)| matches!(ev.gesture, Some(ctk::GestureIntent::Drag(_))) && ev.phase == PointerPhase::Down && control.slider().is_none())
        {
            let snapshot = layout.snapshot.as_ref()?;
            let quick_menu_open = snapshot.customization.quick_menu.is_some();
            let in_quick_menu = matches!(panel, Panel::QuickMenuToolbar(_));
            if layer_ui::BubbleSource::tears_without_hold(control) {
                let source = if in_quick_menu {
                    layout.quick_menu_rect().unwrap_or(grab)
                } else if quick_menu_open {
                    grab
                } else {
                    snapshot.layout.workspace.layout.panel_group(panel)
                        .and_then(|group| layout.resolved.as_ref()?.groups.iter().find(|g| g.id == group).map(|g| bounds_to_rect(g.bounds)))
                        .unwrap_or(grab)
                };
                state.bubbles.interaction.press_pull(BubbleGrab::Tile { panel, tile }, ev, source);
                state.workspace.tile_pull = Some(ev.source);
                return Some(Update::consumed().with_capture());
            }
            if quick_menu_open && !in_quick_menu {
                return start_tile_drag(
                    state,
                    WorkspaceDragKind::QuickMenuControl { panel, tile, control, origin_bounds: rect_to_bounds(grab) },
                    presented_resolver(layout)?,
                );
            }
        }
        if let Some((panel, tile, _, grab)) = pressed.filter(|_| ctk::Pickup::Hold.lifts(ev)) {
            let (snapshot, original) = (layout.snapshot.as_ref()?, presented_resolver(layout)?);
            let item = DockItem::Tile { panel, tile };
            return start_tile_drag(
                state,
                WorkspaceDragKind::WorkspaceItem {
                    item, group_id: snapshot.layout.workspace.layout.panel_group(panel), move_group: false, pending_tab: None,
                    origin_bounds: rect_to_bounds(grab),
                },
                original,
            );
        }
        state.workspace.dragged_tile()?;
        (ev.phase != PointerPhase::Down && state.workspace.drag.as_ref().is_some_and(|d| d.accepts(ev.source)))
            .then(|| Self::handle_pointer_in(state, layout, ev, None, Rect::ZERO))
    }
    fn held_by_other(&self, event: &PointerEvent) -> bool { self.drag.as_ref().is_some_and(|d| d.is_held() && event.yields_to(d.contact())) }
    pub(crate) fn dragged_tile(&self) -> Option<(Panel, u32, Rect)> {
        let drag = self.drag.as_ref().filter(|d| d.is_held())?;
        let (panel, tile, origin_bounds) = match drag.payload.contact {
            WorkspaceDragKind::WorkspaceItem { item: DockItem::Tile { panel, tile }, origin_bounds, .. } => (panel, tile, origin_bounds),
            WorkspaceDragKind::QuickMenuControl { panel, tile, origin_bounds, .. } => (panel, tile, origin_bounds),
            _ => return None,
        };
        let [dx, dy] = drag.delta();
        Some((panel, tile, bounds_to_rect(origin_bounds).translate(dx, dy)))
    }
    pub(crate) fn tab_press_pending(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| matches!(
            d.payload.contact,
            WorkspaceDragKind::WorkspaceItem { pending_tab: Some(_), .. }
                | WorkspaceDragKind::QuickMenuTab { pending: Some(_), .. }
        ))
    }
    fn cancel_interaction(&mut self, event: &PointerEvent, tabs: &DockTabSnapshot, seq: u64) -> Update<AppIntent> {
        let _ = self.edge_drag.take_if(|e| e.contact == event.source);
        let tab_pending = self.tab_press_pending();
        let Some(drag) = self.drag.as_mut().filter(|d| d.is_held() && d.accepts(event.source)) else { return Update::ignored() };
        if tab_pending {
            self.drag = None;
            return Update::consumed().with_release().with_rebuild();
        }
        let intent = drag.payload.action(ContactPhase::Cancel, event.pos, event.viewport, tabs, layer_ui::DropSurface::Canvas);
        drag.payload.cancel();
        drag.cancel(seq);
        Update::intent(intent.into()).with_release().with_rebuild()
    }
}

fn plain_button(layout: &crate::host::LayoutTree, target: LocalHit) -> bool {
    use crate::panels::PanelPart as P;
    layout.parts.with_panel(target, |_, part| matches!(part, P::Action { .. } | P::CircleAction { .. } | P::LocalButton { .. }
        | P::LayerBlendButton { .. } | P::LayerFooterMore { .. } | P::ProofMode { .. })) == Some(true)
}

fn edge_contact(layout: &crate::host::LayoutTree, target: LocalHit, rect: Rect, point: [f32; 2]) -> Option<EdgeContact> {
    use WorkspacePart as W;
    if plain_button(layout, target) { return Some(EdgeContact::Free); }
    match layout.parts.workspace(target) {
        Some(
            W::Divider { .. }
            | W::Resize { .. }
            | W::GroupBody { .. }
            | W::DrawerBody { id: crate::hit::DrawerId::QuickMenu, .. }
            | W::CollapsedColumnBody { .. }
            | W::CollapsedColumnIcon { .. }
        ) => Some(EdgeContact::Free),
        Some(W::PanelTab { .. } | W::QuickMenuTab { .. } | W::TabStripDrag { .. }) => Some(EdgeContact::Pickup),
        None => layout.parts.with_panel(target, |_, part| match part {
            crate::panels::PanelPart::ScrollArea { .. } => Some(EdgeContact::Free),
            crate::panels::PanelPart::LayerRow { geometry, .. } if !geometry.at_hit(rect).grip.is_some_and(|r| r.contains(point)) => Some(EdgeContact::Pickup),
            _ => None,
        })?,
        _ => None,
    }
}

pub(crate) fn edge_reset_tap_key(workspace_id: Option<&str>, id: u32) -> u64 { hash_key(("ws-edge", workspace_id, id)) }

pub(crate) fn edge_reset_for_tap_key(state: &HostState, layout: &crate::host::LayoutTree, key: u64) -> Option<u32> {
    if state.workspace.edge_drag.is_some()
        || layout.snapshot.as_ref().map(|s| &s.layout.workspace_id) != state.snapshot.as_ref().map(|s| &s.layout.workspace_id)
    {
        return None;
    }
    let ws_id = layout.snapshot.as_ref().and_then(|s| s.layout.workspace_id.as_deref());
    layout.resolved.as_ref()?.dividers.iter()
        .find(|d| d.axis == Axis::Horizontal && edge_reset_tap_key(ws_id, d.id) == key)
        .map(|d| d.id)
}

pub(crate) fn eligible_edge_reset(state: &HostState, layout: &crate::host::LayoutTree, target: LocalHit, rect: Rect, ev: &PointerEvent) -> Option<u32> {
    if ev.source.contact_device().is_none()
        || layout.snapshot.as_ref().map(|s| &s.layout.workspace_id) != state.snapshot.as_ref().map(|s| &s.layout.workspace_id)
        || matches!(layout.parts.workspace(target), Some(WorkspacePart::CollapsedColumnIcon { .. }))
        || plain_button(layout, target)
    {
        return None;
    }
    let resolved = layout.resolved.as_ref()?;
    let finger_drawing = layout.snapshot.as_ref().is_some_and(|s| s.finger_drawing());
    let id = resolved.edge_reset_at(ev.pos, layer_ui_kit::pointer_kind(ev.source)?, edge_contact(layout, target, rect, ev.pos)?, finger_drawing)?;
    let column = resolved.dividers.iter().any(|d| d.id == id && d.axis == Axis::Horizontal);
    (column && state.workspace.edge_drag.is_none()).then_some(id)
}

fn presented_resolver(layout: &crate::host::LayoutTree) -> Option<Arc<LayoutResolveInput<'static>>> {
    let snapshot = layout.snapshot.as_ref()?;
    Some(match layout.optimistic_layout.as_deref() {
        Some(opt) => Arc::new(snapshot.layout_input.with_layout(opt).into_owned()),
        None => snapshot.layout_input.clone(),
    })
}
fn is_optimistic_group_drag(drag: &DirectDrag<WorkspaceDrag>, group_id: u32) -> bool {
    matches!(drag.payload.contact, WorkspaceDragKind::WorkspaceItem {
        group_id: Some(group), move_group: true, ..
    } if group == group_id)
}
fn is_group_dragged(
    group_id: u32, drag_pres: Option<&WorkspaceDragPresentation>,
    active_drag: Option<&DirectDrag<WorkspaceDrag>>,
) -> bool {
    if let Some(dg) = drag_pres.and_then(|d| d.group.as_ref()) { return dg.id == group_id; }
    active_drag.is_some_and(|d| is_optimistic_group_drag(d, group_id))
}

pub(crate) fn group_translation_for(group: &GroupPlacement, workspace: &WorkspaceController, snapshot: &UiSnapshot) -> [f32; 2] {
    project_group(group, workspace, snapshot).map_or([0.0, 0.0], |p| p.translation)
}

pub(crate) fn bridges_visible(ctx: &CapyCtx<'_>) -> bool { !ctx.frame().bridges.is_empty() }
pub(crate) fn build_bridges(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Bridges) else { return };
    let theme = inputs.read(|ctx| ctx.frame().theme);
    let effect = inputs.read(|ctx| ctx.frame().zen_effect);
    let zen_hidden = inputs.read(|ctx| ctx.frame().zen_hidden);
    let bridges = inputs.read(|ctx| ctx.frame().bridges.iter().cloned().collect::<Vec<_>>());
    let mut table = PartTable::new();
    let mut bounds = Rect::ZERO;
    out.with_effect(effect, |out| for bridge in bridges {
        bounds = bounds.union(bridge.bounds);
        let hit = (!zen_hidden).then(|| reg(&mut table, mount, WorkspacePart::ColumnBridge { column: bridge.column }));
        panel_bridge_surface(out, &theme, &bridge, ctk::SurfaceSlot(bridge.column), ComponentKey::Workspace, hit);
    });
    inputs.publish((mount, table), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Workspace(parts)));
    out.set_base_rect(bounds, false);
}

fn collapsed_column<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<&'a CollapsedColumnPlacement> {
    ctx.frame().resolved?.collapsed.iter().find(|c| c.id == id)
}
fn collapsed_translation(workspace: &WorkspaceController, column: &CollapsedColumnPlacement) -> [f32; 2] {
    workspace.column_drag(column.id).map_or([0.0, 0.0], |[x, y]| [x - column.bounds.x, y - column.bounds.y])
}
pub(crate) fn collapsed_column_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    collapsed_column(ctx, id).map_or([0.0, 0.0], |column| collapsed_translation(&ctx.state().workspace, column))
}
pub(crate) fn collapsed_column_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    collapsed_column(ctx, id).is_some_and(|column| !bounds_to_rect(column.bounds).is_empty())
}

pub(crate) fn build_collapsed_column(id: u32, inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>, dividers: &mut Vec<Rect>) {
    dividers.clear();
    use WorkspacePart as P;
    let Some((rect, radii, zen_mode, open_drawer, cutouts, content, grip, groups, open, elevated, stack)) = inputs.read(move |ctx| {
        let f = ctx.frame();
        let column = collapsed_column(ctx, id)?;
        let rect = bounds_to_rect(column.bounds);
        let mut radii = concentric_window_radii(rect, Radii(column.corner_radii), f.viewport, f.chrome.outer_corner_radius);
        let open_drawer = f.drawers.iter().find_map(|d| match d.anchor {
            layer_ui::DrawerAnchor::Column { column: c, group, origin } if c == id => Some((group, origin, d.source()?)),
            _ => None,
        });
        if let Some((_, _, source)) = open_drawer {
            radii = radii.squared(source.corners(column.bounds));
        }
        let stack = f.snapshot.expect("mounted collapsed column").layout.workspace.layout.column_stack(id).column;
        Some((rect, radii, f.zen_hidden, open_drawer, f.bridges.column_cutouts(id),
            column.content, column.grip, column.groups.clone(), column.open.is_some(), ctx.state().workspace.column_drag(id).is_some(), stack))
    }) else { return };
    let cid = id;
    let want_inventory = inputs.read(|ctx| ctx.frame().want_inventory);
    let owner = ComponentKey::CollapsedColumn(cid);
    let Some(mount) = out.mount_id(&owner) else { return };
    inputs.publish(cid, |ctx, cid| { ctx.state().allocator.id_for(PropertyTarget::CollapsedColumn(cid)); });
    let Some(tx) = inputs.read(move |ctx| ctx.state().allocator.lookup(&PropertyTarget::CollapsedColumn(cid))) else { return };
    let theme = &inputs.read(|ctx| ctx.frame().theme);
    let effect = inputs.read(|ctx| ctx.frame().zen_effect);
    let mut table = PartTable::new();
    let body_hit = (!zen_mode).then(|| reg(&mut table, mount, P::CollapsedColumnBody { column: cid, transform_id: tx }));
    let grip_hit = (!zen_mode && !bounds_to_rect(grip).is_empty()).then(|| reg(&mut table, mount, P::CollapsedColumnGrip { column: cid, transform_id: tx }));
    out.set_root_transform(tx);
    out.with_transform(tx, |out| out.with_effect(effect, |out| {
        out.with_steer(Some(ctk_scene::SteerTarget::keep(layer_ui::steer_column_stack(stack))), |out| {
            paint_collapsed_rail(out, theme,
                CollapsedRailFrame { rect, radii, content: bounds_to_rect(content), grip: bounds_to_rect(grip),
                    groups: &groups, open, open_drawer, cutouts: &cutouts, interactive: !zen_mode, elevated },
                crate::hit::SURFACE_SLOT_PRIMARY,
                (ComponentKey::Workspace, a11y::WORKSPACE_CONTAINER_NODE_ID), (body_hit, grip_hit),
                |group, panel| {
                    let (label, icon) = inputs.read(move |ctx| {
                        let snapshot = ctx.frame().snapshot.expect("mounted collapsed column");
                        snapshot.layout.workspace.layout.panel_label_icon(panel, &snapshot.settings.localization)
                    });
                    RailIconBinding { hit: reg(&mut table, mount, P::CollapsedColumnIcon { column: cid, group, panel }),
                        node: a11y::column_icon_node_id(cid, group, panel), label, icon }
                }, |line| { if want_inventory { dividers.push(line); } });
        });
    }));
    inputs.publish((mount, table), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Workspace(parts)));
    out.set_base_rect(rect, elevated);
}

pub(crate) fn presented_bridges(workspace: &WorkspaceController, snapshot: &UiSnapshot, mut layout: ResolvedLayout,
    vectors: &mut layer_ui::PanelVectorCache, scale: f32) -> (ResolvedLayout, layer_ui_kit::components::surface::PanelBridgeLayout) {
    let mut displaced = None;
    let detached = layout.collapsed.iter_mut().find_map(|column| {
        (collapsed_translation(workspace, column) != [0., 0.]).then(|| (column.id, column.open.take()))
    });
    if layout.collapsed.iter().any(|c| c.open.is_some()) {
        for (index, group) in layout.groups.iter_mut().enumerate() {
            let Some(p) = project_group(group, workspace, snapshot) else { continue };
            if p.translation == [0., 0.] { continue; }
            let bounds = layer_ui_kit::theme::rect_to_bounds(p.rect.translate(p.translation[0], p.translation[1]));
            displaced = Some((index, std::mem::replace(&mut group.bounds, bounds)));
            break;
        }
    }
    let mut layout = layout.with_panel_bridges();
    vectors.resolve(&mut layout, scale);
    let shapes = layer_ui_kit::components::surface::PanelBridgeLayout::resolve(Some(&layout));
    if let Some((index, bounds)) = displaced { layout.groups[index].bounds = bounds.snapped(scale); }
    if let Some((id, open)) = detached && let Some(c) = layout.collapsed.iter_mut().find(|c| c.id == id) { c.open = open; }
    (layout, shapes)
}

struct GroupProjection<'a> {
    group: &'a GroupPlacement, rect: Rect, translation: [f32; 2], elevated: bool,
    drag_pres: Option<&'a WorkspaceDragPresentation>,
}

fn group_projection<'a>(ctx: &'a CapyCtx<'_>, id: u32) -> Option<GroupProjection<'a>> {
    let (f, s) = (ctx.frame(), ctx.state());
    let snapshot = f.snapshot?;
    let group = f.resolved?.groups.iter().find(|g| g.id == id)?;
    project_group(group, &s.workspace, snapshot)
}

fn project_group<'a>(group: &'a GroupPlacement, workspace: &WorkspaceController, snapshot: &'a UiSnapshot) -> Option<GroupProjection<'a>> {
    let (drag_pres, active_drag) = (workspace.drag_presentation(snapshot), workspace.drag.as_ref());
    let drag_group = drag_pres.and_then(|d| d.group.as_ref()).filter(|p| p.id == group.id);
    let (mut bb, mut translation, mut elevated) = (group.bounds, [0.0, 0.0], group.floating);
    if let Some(p) = drag_group {
        let correction = active_drag.map_or([0.0, 0.0], |d| {
            let sample = drag_pres.unwrap().position;
            let cur = d.current();
            [cur[0] - sample[0], cur[1] - sample[1]]
        });
        translation = [p.bounds.x - bb.x + correction[0], p.bounds.y - bb.y + correction[1]];
        elevated = true;
        (bb.width, bb.height) = (p.bounds.width, p.bounds.height);
    } else if let Some(drag) = active_drag.filter(|d| is_optimistic_group_drag(d, group.id))
        && let WorkspaceDragKind::WorkspaceItem { origin_bounds, .. } = drag.payload.contact
    {
        let delta = drag.delta();
        translation = [origin_bounds.x + delta[0] - bb.x, origin_bounds.y + delta[1] - bb.y];
        elevated = true;
    }
    if let Some(origin) = active_drag.and_then(|d| match d.payload.contact {
        WorkspaceDragKind::WorkspaceItem { origin_bounds, move_group: true, .. } if elevated && is_group_dragged(group.id, drag_pres, Some(d)) => Some(origin_bounds),
        _ => None,
    }) {
        translation = [bb.x + translation[0] - origin.x, bb.y + translation[1] - origin.y];
        (bb.x, bb.y) = (origin.x, origin.y);
    }
    let rect = bounds_to_rect(bb);
    if rect.is_empty() { return None; }
    Some(GroupProjection { group, rect, translation, elevated, drag_pres })
}

pub(crate) struct SurfaceMount {
    key: ComponentKey,
    mount: MountId,
    pub tx: TransformId,
    table: PartTable<WorkspacePart>,
}
impl SurfaceMount {
    pub(crate) fn register(&mut self, part: WorkspacePart) -> LocalHit { reg(&mut self.table, self.mount, part) }
    pub(crate) fn tab_strip_drag(&mut self, group: u32) -> LocalHit {
        self.register(WorkspacePart::TabStripDrag { group })
    }
    pub(crate) fn grip(&mut self, group: u32, panel: Panel) -> LocalHit {
        self.register(WorkspacePart::GroupGrip { group, panel, transform_id: self.tx })
    }
    pub(crate) fn bind_body<R>(
        &mut self, out: &mut CapyPaintCtx<'_>, surface: ctk::SurfaceSlot, (rect, radii): (Rect, Radii),
        part: Option<WorkspacePart>, node: Option<PanelShellNode<'_>>,
        paint: impl FnOnce(&mut CapyPaintCtx<'_>, &mut Self, Option<ctk_scene::NodeId>) -> R,
    ) -> R {
        let hit = part.map(|p| self.register(p));
        let key = self.key;
        bind_panel_shell(out, surface, rect, radii, hit, key, node, |out, region| paint(out, self, region))
    }
}

pub(crate) fn register_resize_handles(
    out: &mut CapyPaintCtx<'_>,
    surface: &mut SurfaceMount,
    rect: Rect,
    radii: Radii,
    target: ResizeTarget,
) {
    let clamped = radii.clamped(rect.width, rect.height).0;
    for handle in ResizeEdge::handles(rect_to_bounds(rect), clamped) {
        let (hr, e) = (bounds_to_rect(handle.bounds), handle.edge);
        if hr.is_empty() { continue; }
        let hit = surface.register(WorkspacePart::Resize { target, edge: e });
        let cursor = resize_edge_cursor(e);
        let (r, center) = match e {
            ResizeEdge::TopLeft => (clamped[0], [hr.width, hr.height]),
            ResizeEdge::TopRight => (clamped[1], [0.0, hr.height]),
            ResizeEdge::BottomRight => (clamped[2], [0.0, 0.0]),
            ResizeEdge::BottomLeft => (clamped[3], [hr.width, 0.0]),
            _ => (0.0, [0.0, 0.0]),
        };
        if r > 0.0 {
            out.hit_unconditional_masked(hr, ctk_scene::HitMask::OutsideCorner { center, radius: r }, cursor, hit);
        } else {
            out.hit_unconditional_cursor(hr, cursor, hit);
        }
    }
    out.stamp_owner(ComponentKey::Workspace);
}

pub(crate) fn compose_surface(out: &mut CapyPaintCtx<'_>, state: &HostState,
    key: ComponentKey, target: PropertyTarget, effect: EffectId,
    paint: impl FnOnce(&mut CapyPaintCtx<'_>, &mut SurfaceMount),
) {
    let Some(mount) = out.mount_id(&key) else { return };
    let tx = state.allocator.id_for(target);
    let table = crate::targets::MountedParts::take_workspace(&state.parts_builder, mount);
    let mut surface = SurfaceMount { key, mount, tx, table };
    out.set_root_transform(tx);
    out.with_transform(tx, |out| out.with_effect(effect, |out| paint(out, &mut surface)));
    state.parts_builder.publish(mount, crate::targets::MountedParts::Workspace(surface.table));
}

pub(crate) struct DockTabMount {
    pub group: u32, pub parent: NodeId, pub grip: Option<(LocalHit, LocalHit)>, pub grip_node: bool,
    pub quick_menu: bool,
}

pub(crate) fn paint_mounted_tabs(tabs: &mut MountedDockTabStrip, state: &HostState, out: &mut CapyPaintCtx<'_>, theme: &CapyTheme,
    surface: &mut SurfaceMount, binding: DockTabMount, frame: DockTabFrame<'_>,
) {
    let DockTabMount { group, parent, grip, grip_node, quick_menu } = binding;
    let nodes = Some(DockTabNodes {
        parent, grip: grip_node.then_some((NodeId(a11y::GROUP_GRIP_BASE + u64::from(group)), group)),
        list: if quick_menu {
            ctk::a11y::keyed_node(a11y::PANEL_TABLIST_OFFSET, ("quick-menu", group))
        } else {
            NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(group))
        },
        node_for: |panel| a11y::panel_tab_node_id(group, panel),
    });
    let tab_steer = (!quick_menu).then(|| ctk_scene::SteerTarget::keep(layer_ui::steer_panel_tab(group)));
    tabs.paint(out, theme, frame, DockTabInput { group, previous: previous_tabs(state).map(Arc::as_ref), scroll: &state.workspace.tabs, tab_steer }, nodes,
        (surface.key, |index| surface.register(if quick_menu {
            WorkspacePart::QuickMenuTab {
                menu: layer_ui::quick_menu_id_from_tab_group(group).unwrap_or(group),
                panel: frame.panels[index],
                index,
                transform_id: surface.tx,
            }
        } else {
            WorkspacePart::PanelTab { group, panel: frame.panels[index], index, transform_id: surface.tx }
        }), grip));
}

#[derive(Default)]
pub(crate) struct MountedDockSurface {
    pub(crate) panel_output: PanelRenderOutput,
    pub(crate) tabs: MountedDockTabStrip,
}
impl MountedDockSurface {
    pub(crate) fn begin_build(&mut self) {
        self.panel_output = PanelRenderOutput::default();
        self.tabs.begin_build();
    }
    pub(crate) fn build_group(&mut self, id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        use WorkspacePart as P;
        self.begin_build();
        let Some(GroupProjection { group: g, rect, translation, elevated, drag_pres }) = group_projection(ctx, id) else { return };
        let (f, s) = (ctx.frame(), ctx.state());
        let (Some(snapshot), Some(layout)) = (f.snapshot, f.effective_layout) else { return };
        let interactive = !f.zen_hidden || g.zen_kept;
        let effect = if g.zen_kept { f.canvas_chrome_effect } else { f.zen_effect };
        let expansion_moving = s.expansion.moving() && f.expansion.is_some_and(|(e, _)| e.group == g.id);
        let external_motion = expansion_moving || (f.zen_fading && !g.zen_kept) || f.splice_moved.contains(&ComponentKey::Group(g.id));
        let content_moving = (f.zen_hidden && !g.zen_kept)
            || s.workspace.group_content_moving(g, snapshot, translation, elevated, external_motion);
        let glass = if elevated { GlassMode::ElevatedBlur } else { GlassMode::CanvasBlur };
        let configuration = f.expansion.filter(|(e, view)| e.group == g.id && view.id == g.active);
        let (rect, outer) = configuration.map_or((rect, rect), |(e, _)| (bounds_to_rect(e.preview).translate(e.bounds.x, e.bounds.y), bounds_to_rect(e.bounds)));
        let presented = rect.translate(translation[0], translation[1]);
        let radii = f.drawers.iter().filter_map(|d| match d.anchor {
            layer_ui::DrawerAnchor::Tile { panel, .. } if panel == g.active => d.source(), _ => None,
        }).fold(concentric_window_radii(presented, Radii(g.corner_radii), f.viewport, f.chrome.outer_corner_radius),
            |r, source| r.squared(source.corners(layer_ui_kit::theme::rect_to_bounds(presented))));
        let joined = configuration.map(|presented| {
            let e = presented.0;
            let config = bounds_to_rect(e.configuration).translate(e.bounds.x, e.bounds.y);
            let (config_radii, preview_square) = layer_ui_kit::components::panel_configuration::joined_radii(&f.theme, &e);
            (config, config_radii, presented, preview_square)
        });
        let radii = joined.map_or(radii, |(.., corners)| radii.squared(corners));
        let theme = &if joined.is_some() { f.theme.with_opaque_panels() } else { f.theme };
        let (gid, active, slot) = (g.id, g.active, PanelSlot::Group(g.id));
        let docked_floating = joined.is_none() && layout.group_band(gid).is_some_and(|band| band.alignment.is_some());
        let cls = if elevated { CapySurface::PanelElevated } else if docked_floating { CapySurface::HeaderWorkspaces } else { CapySurface::Panel };
        let group_node_id = NodeId(a11y::PANEL_GROUP_BASE + u64::from(gid));
        let loc = &snapshot.settings.localization;
        let cutouts = f.bridges.group_cutouts(gid);
        compose_surface(out, s, ComponentKey::Group(gid), PropertyTarget::Group(gid), effect, |out, surface| {
            let body = dock_panel_shell(out, theme, cls, (rect, radii), glass, g.tabs_visible, &cutouts);
            if let Some((config, config_radii, (expansion, _), _)) = joined {
                let visible = config.intersect(outer);
                if !visible.is_empty() {
                    dock_panel_shell(out, theme, cls, (visible, config_radii), glass, false, &[]);
                    if expansion.concave_join {
                        out.with_clip(outer, Radii::ZERO, |out| {
                            layer_ui_kit::components::panel_configuration::paint_join(out, theme, rect, config);
                        });
                    }
                }
            }
            let shell_label = active.localized_label(loc);
            let shell_node = PanelShellNode {
                parent: a11y::WORKSPACE_CONTAINER_NODE_ID, node: group_node_id, author: format!("workspace-group-{gid}"), label: shell_label.as_ref(),
            };
            let paint_tabs = |tabs: &mut MountedDockTabStrip, out: &mut CapyPaintCtx<'_>, surface: &mut SurfaceMount| {
                if g.tabs_visible {
                    let tab_drag = drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == gid);
                    let grip = surface.grip(gid, active);
                    let drag = surface.tab_strip_drag(gid);
                    paint_mounted_tabs(tabs, s, out, theme, surface, DockTabMount {
                        group: gid, parent: group_node_id, grip: Some((drag, grip)), grip_node: true, quick_menu: false,
                    }, DockTabFrame {
                        colors: crate::panels::color::color_pair(snapshot, f.optimistic_sdr),
                        rect, radii, glass, layout, localizer: loc,
                        panels: &g.panels, active, presentations: &g.tab_presentations,
                        drag: tab_drag, dragged_tab: s.workspace.dragged_tab(gid, drag_pres), translation,
                        dragging: s.workspace.tab_strip_dragging(gid, drag_pres),
                        now_ns: f.now_ns, reduced_motion: s.motion.reduced_motion() || snapshot.settings.reduced_motion,
                    });
                } else {
                    tabs.clear();
                }
            };
            let paint_body_contents = |panel_output: &mut PanelRenderOutput, out: &mut CapyPaintCtx<'_>, surface: &mut SurfaceMount| {
                let (footer_grip, preferred_grip) = group_grip_rects(body, g, interactive && !g.tabs_visible && layout.panel(g.active).is_ok());
                if interactive && !g.tabs_visible && let Some(grip) = preferred_grip {
                    declare_group_grip(out, group_node_id, NodeId(a11y::GROUP_GRIP_BASE + u64::from(gid)), gid, grip, loc);
                }
                panel_output.inventory_panel(f.want_inventory, active, rect);
                out.with_surface_motion(content_moving, |out| {
                    paint_mounted_panel(s, f, theme, out, slot, active, (body, radii), group_node_id, snapshot,
                        Some((layout, g)), joined.map(|(config, _, view, _)| (view, config)), panel_output);
                });
                if let Some(grip) = footer_grip {
                    panel_grip(out, theme, grip, g.axis == Axis::Vertical);
                    out.hit_cursor(grip, CursorIcon::Grab, surface.grip(gid, active));
                }
                out.stamp_owner(ComponentKey::Workspace);
            };
            if let Some((config, config_radii, ..)) = joined {
                let visible = config.intersect(outer);
                let (header_radii, body_radii) = split_header_body_radii(radii, g.tabs_visible);
                out.a11y(Some(shell_node.parent), shell_node.node, || {
                    ctk::a11y::labeled_node(accesskit::Role::Group, shell_node.author, shell_node.label, Some(outer))
                });
                if g.tabs_visible {
                    let header = Rect { height: (body.y - rect.y).max(0.0), ..rect };
                    surface.bind_body(
                        out, crate::hit::SURFACE_SLOT_PRIMARY, (header, header_radii),
                        interactive.then_some(P::GroupBody { group: gid, panel: active, transform_id: surface.tx }),
                        None,
                        |out, surface, header_region| out.with_hit_parent(header_region, |out| out.with_clip(header, header_radii, |out| out.with_interactive(interactive, |out| {
                            paint_tabs(&mut self.tabs, out, surface);
                            out.stamp_owner(ComponentKey::Workspace);
                        }))),
                    );
                } else {
                    self.tabs.clear();
                }
                surface.bind_body(
                    out, crate::hit::SURFACE_SLOT_EXPANDED, (body, body_radii),
                    interactive.then_some(P::GroupBody { group: gid, panel: active, transform_id: surface.tx }),
                    None,
                    |out, surface, body_region| {
                        if !visible.is_empty() {
                            let config_hit = interactive.then(|| surface.register(P::GroupBody { group: gid, panel: active, transform_id: surface.tx }));
                            bind_panel_shell(out, crate::hit::SURFACE_SLOT_EXPANDED, visible, config_radii, config_hit, ComponentKey::Group(gid), None, |_, _| {});
                        }
                        out.with_hit_parent(body_region, |out| out.with_clip(outer, Radii::ZERO, |out| out.with_interactive(interactive, |out| {
                            paint_body_contents(&mut self.panel_output, out, surface);
                        })));
                    },
                );
            } else {
                surface.bind_body(
                    out, crate::hit::SURFACE_SLOT_PRIMARY, (outer, radii),
                    interactive.then_some(P::GroupBody { group: gid, panel: active, transform_id: surface.tx }),
                    Some(shell_node),
                    |out, surface, body_region| {
                        out.with_hit_parent(body_region, |out| out.with_clip(outer, radii, |out| out.with_interactive(interactive, |out| {
                            paint_tabs(&mut self.tabs, out, surface);
                            paint_body_contents(&mut self.panel_output, out, surface);
                        })));
                        if interactive && g.floating {
                            register_resize_handles(out, surface, rect, radii, ResizeTarget::Floating { group: gid });
                        }
                    },
                );
            }
            out.set_base_rect(outer, elevated);
        });
    }
}

pub(crate) fn group_translation(ctx: &CapyCtx<'_>, id: u32) -> [f32; 2] {
    group_projection(ctx, id).map_or([0.0, 0.0], |gf| gf.translation)
}

pub(crate) fn workspace_visible(ctx: &CapyCtx<'_>) -> bool { ctx.frame().resolved.is_some() }
pub(crate) fn build_workspace(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Workspace) else { return };
    let mut table = PartTable::new();
    let zen_mode = inputs.read(|ctx| ctx.frame().zen_hidden);
    let dividers = inputs.read(|ctx| {
        let f = ctx.frame();
        let layout = f.effective_layout;
        f.resolved.into_iter().flat_map(|r| r.dividers.iter())
            .filter(|d| !d.fixed)
            .map(|d| (d.id, d.band, d.axis, bounds_to_rect(d.bounds), layout.and_then(|l| l.divider_open_column(d.id, d.band, d.axis))))
            .collect::<Vec<_>>()
    });
    for (id, band, axis, bounds, open_column) in dividers {
        if bounds.is_empty() { continue; }
        if !zen_mode {
            let part = WorkspacePart::Divider { id, band, axis };
            let columns = axis == Axis::Horizontal;
            let hit = reg(&mut table, mount, part);
            let steer = open_column.map(|col| ctk_scene::SteerTarget::keep(layer_ui::steer_column_divider(col)));
            out.with_steer(steer, |out| {
                out.body_hit_cursor(bounds, ctk::CursorRole::Divider { columns }.icon(), hit);
            });
            ctk::paint::MountedFocus::Numeric.register(out, ComponentKey::Workspace, hit, a11y::divider_node_id(id));
            out.a11y(
                Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::divider_node_id(id),
                || splitter_node(format!("divider-{id}"), bounds, columns),
            );
        }
    }
    let status_area = inputs.read(|ctx| {
        let f = ctx.frame();
        let layout = f.effective_layout?;
        f.resolved.filter(|r| layout.canvas_info.visible && r.phone.is_none())
            .map(|r| bounds_to_rect(r.work_area).union(bounds_to_rect(r.status)))
            .filter(|r| !r.is_empty())
    });
    if let Some(area) = status_area {
        let (zoom, degrees) = inputs.read(|ctx| a11y::canvas::camera_readout_key(ctx.frame().snapshot));
        let readout = a11y::canvas::format_camera_readout(zoom, degrees);
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let pill_rect = layer_ui_kit::components::surface::canvas_view_info_rect(out, &theme, area, &readout);
        let hit = reg(&mut table, mount, WorkspacePart::CanvasViewInfo);
        let st = out.interaction_for_owned(
            &ComponentKey::Workspace, &hit, Some(a11y::CANVAS_VIEW_INFO_NODE_ID),
        );
        let effect = inputs.read(|ctx| ctx.frame().zen_effect);
        out.with_effect(effect, |out| {
            status_bubble_pill(out, &theme, pill_rect, &readout, st);
            if !zen_mode {
                out.with_steer(Some(ctk_scene::SteerTarget::keep(crate::zoom::ZOOM_STEER)), |out| {
                    out.hit_unconditional(pill_rect, hit);
                });
                let owner = ComponentKey::Canvas;
                let label = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.text(MessageId::COMMAND_ZOOM)).unwrap_or_default());
                let expanded = inputs.read(|ctx| ctx.state().workspace.zoom.is_open());
                out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_VIEW_INFO_NODE_ID, owner, || {
                    let mut node = labeled_button("canvas-view-info", label.as_ref(), pill_rect);
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node.set_expanded(expanded);
                    node
                });
                out.a11y_owned(Some(a11y::CANVAS_VIEW_INFO_NODE_ID), a11y::CANVAS_CAMERA_NODE_ID, owner, || {
                    a11y::label_node("canvas-camera", &readout, pill_rect)
                });
            }
        });
        out.set_base_rect(pill_rect, false);
        if !zen_mode && inputs.read(|ctx| (ctx.state().workspace.zoom.is_open(), ctx.state().workspace.zoom.scroll().offset_y().to_bits())).0 {
            crate::zoom::build(inputs.current_frame(), out, &mut table, mount, pill_rect);
        }
    }
    inputs.publish((mount, table), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Workspace(parts)));
}

fn drop_hint(ctx: &CapyCtx<'_>) -> Option<(Rect, Option<ctk_scene::Radii>)> {
    let snap = ctx.frame().snapshot?;
    let hint = snap
        .customization
        .quick_menu_drag
        .as_ref()
        .and_then(|d| d.drop_hint.as_ref())
        .or_else(|| ctx.state().workspace.drag_presentation(snap)?.drop_hint.as_ref());
    let shown = hint.map(|hint| (bounds_to_rect(hint.bounds), None))
        .or_else(|| ctx.state().show_under_rect().map(|rect| (rect, Some(tile_radii(rect, None)))));
    shown.filter(|(rect, _)| !rect.is_empty())
}
pub(crate) fn drop_hint_visible(ctx: &CapyCtx<'_>) -> bool {
    drop_hint(ctx).is_some()
        || ctx.state().workspace.dragged_tile().is_some()
        || ctx.frame().snapshot.is_some_and(|s| s.customization.quick_menu_drag.is_some())
}

fn carried_control(state: &HostState, snap: &UiSnapshot) -> Option<layer_ui::ToolbarControl> {
    if let Some(grab) = state.bubbles.interaction.pulled_grab() {
        return match grab {
            BubbleGrab::Tile { panel, tile } => snap.layout.workspace.layout.anchor_control(layer_ui::DrawerAnchor::Tile { panel, tile }),
            BubbleGrab::Header { id } => snap.layout.workspace.layout.anchor_control(layer_ui::DrawerAnchor::Header { id }),
            BubbleGrab::Variant { variant } => layer_ui::BubbleSource::for_variant(variant)?.control(),
            _ => None,
        };
    }
    let lifted = snap.bubble_placements.iter().find(|p| p.lifted)?;
    snap.bubbles.iter().find(|b| b.view.id == lifted.id)?.view.source.control()
}

pub(crate) fn build_drop_hint(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let theme = inputs.read(|ctx| ctx.frame().theme);
    let hint = inputs.read(drop_hint);
    let mut covered = hint.map_or(Rect::ZERO, |(rect, _)| rect);
    match hint {
        Some((rect, Some(radii))) => ctk::DropIndicator { rect }.paint_rounded(out, &theme, radii),
        Some((rect, None)) => ctk::DropIndicator { rect }.paint(out, &theme),
        None => {}
    }
    let has_overlay = inputs.read(|ctx| ctx.frame().snapshot.is_some_and(|s| s.customization.quick_menu_drag.is_some()));
    let ghost = inputs.read(|ctx| ctx.state().workspace.dragged_tile());
    if !has_overlay && ghost.is_none() {
        out.set_base_rect(covered, false);
        return;
    }
    let ctx = inputs.current_frame();
    let (state, frame) = (ctx.state(), ctx.frame());
    let overlay = frame.snapshot.and_then(|s| s.customization.quick_menu_drag.as_ref());
    if let Some(overlay) = overlay
        && let Some(bin) = overlay.bin
    {
        let bin_r = bounds_to_rect(bin);
        ctk::RemoveTarget { rect: bin_r, active: overlay.bin_hovered }.paint(out, &theme);
        covered = covered.union(bin_r);
    }
    let copy = overlay.is_some_and(|d| d.copy);
    if let Some((panel, tile, rect)) = ghost {
        let tile_view = frame.snapshot.and_then(|snap| {
            let panel_cfg = snap.layout.workspace.layout.panel(panel).ok()?;
            let control = panel_cfg.tiles().iter().find(|t| t.id == tile)?.control;
            let style = frame
                .resolved
                .and_then(|r| r.groups.iter().find(|g| g.active == panel))
                .and_then(|g| g.tiles.as_ref())
                .map_or(panel_cfg.tile_style, |t| t.tile_style);
            Some((style, snap.toolbar_tile(panel, tile, control)?, crate::panels::color::color_pair(snap, frame.optimistic_sdr)))
        });
        let removing = overlay.is_some_and(|d| d.bin_hovered);
        ctk::PickupGhost { rect, removing }.paint(out, &theme, |out, rect| if let Some((style, view, colors)) = tile_view {
            ToolbarButton { key: 0, rect, style, state: ctk::Interaction::NONE, drawer_source: None }.paint(out, &theme, &view.choice, colors, |_, _, _| {});
        });
        covered = covered.union(rect);
        if copy {
            covered = covered.union(ctk::CopyBadge::on_rect(rect).paint(out, &theme));
        }
    } else if let Some(overlay) = overlay.filter(|d| d.copy) {
        let badge = if let Some(control) = frame.snapshot.and_then(|snap| carried_control(state, snap)) {
            let size = layer_ui::TileStyle::Medium.size();
            let rect = Rect::new(overlay.position[0] - size[0] * 0.5, overlay.position[1] - size[1] * 0.5, size[0], size[1]);
            ctk::PickupGhost { rect, removing: false }.paint(out, &theme, |out, rect| {
                if let Some(snap) = frame.snapshot {
                    let choice = layer_ui::tool_choice_localized(control, &snap.settings.localization);
                    let colors = crate::panels::color::color_pair(snap, frame.optimistic_sdr);
                    ToolbarButton { key: 0, rect, style: layer_ui::TileStyle::Medium, state: ctk::Interaction::NONE, drawer_source: None }
                        .paint(out, &theme, &choice, colors, |_, _, _| {});
                }
            });
            covered = covered.union(rect);
            Some(ctk::CopyBadge::on_rect(rect))
        } else if let Some(rect) = state.phone.quick_menu_drag_ghost {
            Some(ctk::CopyBadge::on_rect(rect))
        } else if frame.snapshot.and_then(|s| state.workspace.drag_presentation(s)).is_some() {
            Some(ctk::CopyBadge::beside_pointer(overlay.position))
        } else {
            None
        };
        if let Some(badge) = badge {
            covered = covered.union(badge.paint(out, &theme));
        }
    }
    out.set_base_rect(covered, false);
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;
    use ctk::a11y::ak_rect;

    use ctk_scene::{CursorIcon, DrawCmd};
    use layer_ui::{
        ContactPhase, CustomizationAction, DockItem, Localizer, Panel, Platform,
        PointerButton, PreparedWorkspace, ResizeEdge, ResolvedLayout, UiAction, UiChange, UiLanguage, UiSession,
        UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
    };

    use crate::{TargetQuery, WorkspaceHost};
    use layer_ui_kit::components::dock::COLUMN_GIVE;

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
        session.set_host_attention(true);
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

    fn adopt_preset(session: &mut UiSession<StubRenderer>, preset: WorkspacePreset, id: &str) {
        let layout = preset.layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        session.adopt_workspace(prepared).unwrap();
        session.configure_workspace_manager(layer_ui::ManagedWorkspace {
            id: id.into(), name: preset.name().into(), baseline: layout, choices: vec![], switcher: vec![], switcher_phone_grids: Default::default(),
        }).unwrap();
    }

    #[test]
    fn toolbars_docked_to_an_edge_centre_or_corner_draw_the_switcher_surface_and_column_toolbars_do_not() {
        use layer_ui::{DockTarget, Edge, EdgeAlignment};
        let vp = [1600.0, 1000.0];
        let surfaces = |session: &mut UiSession<StubRenderer>, dark: bool| {
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snap(session, None, 1), 0);
            let (built, inventory) = host.build_scene_with_inventory(vp, 1.0, Some(dark), 1);
            let scene = &built.scene;
            let at = |target: ctk_scene::Rect| {
                let world = |rect, transform| crate::tests::world_rect_of_cmd(scene, rect, transform);
                let shadow = scene.display_list.commands.iter().any(|c| matches!(*c,
                    DrawCmd::ShadowSdf { rect, transform, color, .. } if color[3] > 0.0 && world(rect, transform) == target));
                scene.display_list.commands.iter().find_map(|c| match *c {
                    DrawCmd::GlassPanel { rect, transform, tint, contrast, border_color, border_width, mode, .. } if world(rect, transform) == target =>
                        Some((tint, contrast, border_color, border_width, mode, shadow)),
                    _ => None,
                })
            };
            let switcher = at(ctk_scene::Rect::from_array(inventory.header.workspace_switcher.expect("workspace switcher"))).expect("switcher surface");
            let layout = &session.state().workspace.layout;
            host.resolved_layout().unwrap().groups.iter().filter(|g| g.tiles.is_some()).map(|g| (
                g.active,
                layout.group_band(g.id).and_then(|band| band.alignment),
                at(layer_ui_kit::bounds_to_rect(g.bounds)).unwrap_or_else(|| panic!("toolbar {:?} surface", g.active)) == switcher,
            )).collect::<Vec<_>>()
        };
        for (dark, high_contrast) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = format!("dark={dark} high_contrast={high_contrast}");
            let mut session = make_session();
            session.dispatch(UiAction::SystemContrastChanged { high_contrast }).unwrap();
            let columns = surfaces(&mut session, dark);
            assert!(!columns.is_empty() && columns.iter().all(|&(_, alignment, switcher)| alignment.is_none() && !switcher),
                "{case} column toolbars keep the panel surface: {columns:?}");

            adopt_preset(&mut session, WorkspacePreset::Painter, "builtin:workspace:painter");
            let centre = surfaces(&mut session, dark);
            assert!(centre.iter().any(|&(_, alignment, _)| alignment == Some(EdgeAlignment::Center)), "{case} {centre:?}");
            assert!(centre.iter().all(|&(_, alignment, switcher)| alignment.is_some() && switcher),
                "{case} centre toolbars draw the switcher surface: {centre:?}");

            let panel = centre[0].0;
            session.dispatch(UiAction::MovePanel { panel, target: DockTarget::CompactEdge { edge: Edge::Right, alignment: EdgeAlignment::Start }, viewport: vp }).unwrap();
            let corner = surfaces(&mut session, dark);
            assert!(corner.contains(&(panel, Some(EdgeAlignment::Start), true)), "{case} corner toolbar draws the switcher surface: {corner:?}");
        }
    }

    #[test]
    fn photo_to_paint_does_not_animate_unrelated_groups_or_keep_old_workspace_contacts() {
        let vp = [1440.0, 900.0];
        for capture in [false, true] {
            let mut session = make_session();
            adopt_preset(&mut session, WorkspacePreset::Photographer, "builtin:workspace:photographer");
            let photo = snap(&mut session, None, 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(photo.clone(), 0);
            host.build_scene(vp, 1.0, Some(true), 0);
            host.record_submitted_scene(1);
            host.ack_scene_presented(1);
            let photo_layout = host.resolved_layout().unwrap().clone();
            let rail = host.target_rect(TargetQuery::Collapsed(Panel::Brushes)).unwrap();
            let contact = [rail.x + rail.width * 0.5, rail.y + rail.height * 0.5];
            let edge = host.target_rect(TargetQuery::RightColumnEdge).unwrap();
            let edge_contact = [edge.x + edge.width * 0.5, edge.y + edge.height * 0.5];
            if capture {
                let down = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(
                    ctk::MouseButton::Primary, ctk::PointerPhase::Down, contact, vp, 1_000_000), 1, None);
                assert!(down.consumed && down.ui_actions().next().is_none());
                assert!(host.has_pointer_capture());
            }
            adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
            let paint = snap(&mut session, Some(&photo), 2);
            assert_ne!(photo.layout.workspace_id, paint.layout.workspace_id);
            let mut fresh = WorkspaceHost::new();
            fresh.update_snapshot(paint.clone(), 10_000_000);
            let final_frame = fresh.build_scene(vp, 1.0, Some(true), 10_000_001);
            let expected = fresh.resolved_layout().unwrap();
            assert!(photo_layout.collapsed.iter().flat_map(|c| &c.groups)
                .any(|c| expected.groups.iter().any(|g| g.id == c.group)), "real preset ID collision");
            host.update_snapshot(paint, 10_000_000);
            let switched = host.build_scene(vp, 1.0, Some(true), 10_000_001);
            let actual = host.resolved_layout().unwrap();
            let geometry = |r: &ResolvedLayout| r.groups.iter().map(|g| (g.id, g.bounds)).collect::<Vec<_>>();
            assert_eq!(geometry(actual), geometry(expected), "unrelated workspace groups must first paint at new bounds");
            let group_glass = |built: &crate::BuiltScene, rect: ctk_scene::Rect| {
                built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::GlassPanel { mode, .. } => {
                        let b = cmd.world_bounds(&built.scene.transforms);
                        (b.x == rect.x && b.width == rect.width && b.max_y() == rect.max_y()).then_some((b, *mode))
                    }
                    _ => None,
                })
            };
            for g in expected.groups.iter().filter(|g| photo_layout.collapsed.iter()
                .flat_map(|c| &c.groups).any(|c| c.group == g.id)) {
                let rect = super::bounds_to_rect(g.bounds);
                let expected_glass = group_glass(&final_frame, rect).expect("fresh dock group has its glass panel");
                assert_eq!(group_glass(&switched, rect), Some(expected_glass), "group {} inherited stale workspace glass state", g.id);
            }
            assert!(!host.has_pointer_capture());
            let up = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(
                ctk::MouseButton::Primary, ctk::PointerPhase::Up, contact, vp, 20_000_000), 1, None);
            assert!(up.ui_actions().next().is_none());
            let stale = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(
                ctk::MouseButton::Primary, ctk::PointerPhase::Down, edge_contact, vp, 30_000_000), 1, None);
            assert!(stale.ui_actions().next().is_none(), "old workspace divider hit must not mutate the new owner");
            assert!(!host.has_pointer_capture());
        }
    }

    #[test]
    fn color_and_palettes_tabs_allocate_their_mounted_artwork() {
        ctk::with_shared_measurer(|measurer| measurer.fonts().wait_until_ready());
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let snapshot = crate::tests::apply_host_measurements(&mut session, [1440., 900.], 1., 1);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snapshot.clone(), 0);
        let scene = host.build_scene([1440., 900.], 1., Some(false), 0);
        let color = host.target_rect(TargetQuery::Tab(Panel::Color)).unwrap();
        let palettes = host.target_rect(TargetQuery::Tab(Panel::Palettes)).unwrap();
        assert_eq!(color.max_x(), palettes.x);
        let group = snapshot.layout.workspace.layout.panel_group(Panel::Color).unwrap();
        let transform = host.latest_layout().group_grip_transform(group).unwrap();
        let theme = layer_ui_kit::CapyTheme::light_default();
        for (panel, tab, icon_width) in [(Panel::Color, color, 16.), (Panel::Palettes, palettes, 14.)] {
            let (label, _) = snapshot.layout.workspace.layout.panel_label_icon(panel, &snapshot.settings.localization);
            let text_width = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(
                &label, theme.metrics.typography.header.into())).width.ceil());
            assert_eq!(tab.width, 8. + icon_width + 6. + text_width + 8.);
            assert!(scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                DrawCmd::TextRun(run) if run.transform == transform && run.text.as_ref() == label
                    && run.rect.x == tab.x + 8. + icon_width + 6. && run.rect.y >= tab.y && run.rect.y < tab.max_y())));
        }
        let discs: Vec<_> = scene.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, shape: ctk_scene::ShapeKind::Circle, transform: tx, .. }
                if *tx == transform && rect.x >= color.x + 8. && rect.max_x() <= color.x + 24.
                    && rect.y >= color.y && rect.max_y() <= color.max_y() => Some(rect.width),
            _ => None,
        }).collect();
        assert!(discs.contains(&12.) && discs.contains(&8.5), "managed color pair {discs:?}");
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
            let tx = host.latest_layout().group_grip_transform(multi.id).unwrap();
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
                        if transform == tx && rect == ctk_scene::Rect::new(r.x, r.y, r.width, r.height + 1.0) => Some(tint),
                    _ => None,
                }).expect("painted selected tab")
            };
            let inactive_fill = |b: &crate::BuiltScene| {
                b.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::GlassPanel { rect, tint, transform, contrast: Some(contrast), .. }
                        if transform == tx && rect == ir && contrast.step.is_some() && tint[3] > 0.0 => Some(tint),
                    DrawCmd::QuadSdf { rect, fill, transform, .. }
                        if transform == tx && rect == ir && fill[3] > 0.0 => panic!("inactive tab tinted instead of glass: {fill:?}"),
                    _ => None,
                })
            };
            let idle_fill = fill(&idle);
            assert!(inactive_fill(&idle).is_none());
            host.pointer_hover(Some(pos), 10_000_000);
            assert_eq!(fill(&host.build_scene(vp, 1.0, Some(dark), 20_000_000)), idle_fill);
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pos, vp, 30_000_000);
            assert!(down.consumed && host.has_pointer_capture());
            for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
            assert_eq!(fill(&host.build_scene(vp, 1.0, Some(dark), 40_000_000)), idle_fill);
            let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pos, vp, 50_000_000);
            for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
            assert!(!host.has_pointer_capture());
            let acknowledged = snap(&mut session, Some(&initial), 10);
            host.update_snapshot(acknowledged, 55_000_000);
            host.build_scene(vp, 1.0, Some(dark), 55_000_000);
            assert!(!host.has_active_drag());
            host.pointer_hover(Some(inactive_pos), 60_000_000);
            let hovered = host.build_scene(vp, 1.0, Some(dark), 70_000_000);
            assert_eq!(fill(&hovered), idle_fill);
            assert!(inactive_fill(&hovered).expect("inactive tab hover glass")[3] > 0.0);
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
        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
        let selected = snap(&mut session, Some(&initial), 2);
        host.update_snapshot(selected.clone(), 2_000_000);
        host.build_scene(vp, 1.0, Some(true), 2_000_000);
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, end, vp, 10_000_000);
        for a in mv.into_ui_actions() { session.dispatch(a).unwrap(); }
        let dragging = snap(&mut session, Some(&selected), 3);
        let preview = dragging.workspace_update.drag.as_ref().and_then(|d| d.tab.as_ref()).expect("shared attached tab preview");
        assert_ne!(preview.preview.offsets.x(1), 0.0);
        host.update_snapshot(dragging.clone(), 11_000_000);
        let b0 = host.build_scene(vp, 1.0, Some(true), 11_000_000);
        assert!(b0.animating && host.has_active_transitions());
        let tx = host.latest_layout().group_grip_transform(multi.id).unwrap();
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
        let be = host.build_scene(vp, 1.0, Some(true), 400_000_000);
        let xend = label_x(&be);
        assert!(xend < xmid && xmid < x0, "neighbor must slide over elapsed time: {x0}, {xmid}, {xend}");
        let settled = host.build_scene(vp, 1.0, Some(true), 600_000_000);
        assert_eq!(label_x(&settled), xend);
        assert!(!host.has_active_transitions() && !settled.animating);
        assert_eq!(host.target_rect(TargetQuery::Tab(p1)), Some(r1), "reorder decisions keep frozen native slots");
        let cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, end, vp, 610_000_000);
        for a in cancel.into_ui_actions() { session.dispatch(a).unwrap(); }
    }

    #[test]
    fn collapsed_rail_moves_before_hold_into_shared_edge_drag_instead_of_toggling_drawer() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        let column = session.state().workspace.layout.column_for_group(group).unwrap();
        for action in [
            CustomizationAction::SetColumnDrawers { column, drawers: false },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] { session.dispatch(UiAction::Customize { action }).unwrap(); }
        let mut host = WorkspaceHost::new();
        let snap0 = snap(&mut session, None, 1);
        host.update_snapshot(snap0.clone(), 0);
        host.build_scene(vp, 1.0, Some(true), 0);
        let r = host.target_rect(TargetQuery::Collapsed(Panel::Layers)).unwrap();
        let p = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p, vp, 1_000_000);
        assert!(down.ui_actions().next().is_none() && host.has_pointer_capture());
        let q = [p[0]-220.0, p[1]];
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, q, vp, 80_000_000);
        assert!(mv.ui_actions().any(|a| matches!(a, UiAction::DragDivider { phase: ContactPhase::Down, .. })));
        assert!(!mv.ui_actions().any(|a| matches!(a, UiAction::Customize { .. })));
        for action in mv.into_ui_actions() { session.dispatch(action).unwrap(); }
        host.build_scene(vp, 1.0, Some(true), 81_000_000);
        assert!(!host.resolved_layout().unwrap().collapsed.iter().any(|c| c.id == column));
        assert!(!session.layout(vp).collapsed.iter().any(|c| c.id == column));
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, q, vp, 90_000_000);
        for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
    }

    #[test]
    fn inward_touch_on_collapsed_icon_opens_its_drawer_while_the_contact_is_held() {
        use ctk::{PointerEvent, PointerPhase as Phase};
        let viewport = [1600., 1000.];
        let mut session = make_session();
        let panel = Panel::Layers;
        let group = session.state().workspace.layout.panel_group(panel).unwrap();
        let column = session.state().workspace.layout.column_for_group(group).unwrap();
        for action in [CustomizationAction::SetColumnDrawers { column, drawers: true },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true }] {
            session.dispatch(UiAction::Customize { action }).unwrap();
        }
        let mut host = WorkspaceHost::new();
        let mut snapshot = snap(&mut session, None, 1);
        let id = crate::hit::DrawerId::Column { column, group };
        assert!(crate::drawers::find_drawer(&snapshot, id).is_none());
        host.set_reduced_motion(true);
        for sequence in 1..=2 {
            host.update_snapshot(snapshot.clone(), sequence);
            host.build_scene(viewport, 1.5, Some(true), sequence);
            host.record_submitted_scene(sequence);
            host.ack_scene_presented(sequence);
            let rect = host.target_rect(TargetQuery::Collapsed(panel)).unwrap();
            let from = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let canvas = host.resolved_layout().unwrap().work_area;
            let to = [from[0] + (canvas.x + canvas.width * 0.5 - from[0]).signum() * 32., from[1]];
            let event = |phase, pos, t| PointerEvent::touch(13, phase, pos, viewport, sequence * 100_000_000 + t);
            let down = host.dispatch_pointer_for_scene(event(Phase::Down, from, 1), sequence, None);
            assert!(down.consumed && down.ui_actions().next().is_none());
            let held = host.dispatch_pointer_for_scene(event(Phase::Move, to, 16_000_000), sequence, None);
            let mut actions = held.into_ui_actions();
            if sequence == 1 {
                let open = actions.next().expect("inward swipe opens the drawer before release");
                assert!(matches!(&open, UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: g, panel: p } } if *g == group && *p == panel));
                session.dispatch(open).unwrap();
            }
            assert!(actions.next().is_none());
            let up = host.dispatch_pointer_for_scene(event(Phase::Up, to, 19_000_000), sequence, None);
            assert!(up.ui_actions().next().is_none() && !host.has_pointer_capture());
            snapshot = snap(&mut session, Some(&snapshot), sequence + 1);
            assert!(crate::drawers::find_drawer(&snapshot, id).is_some_and(|d| d.columns.iter().flatten().any(|&p| p == panel)));
        }
    }

    #[test]
    fn a_drawer_swiped_from_its_icon_follows_the_finger_and_settles_open_or_closed_by_position_and_speed() {
        use ctk::{PointerEvent, PointerPhase as Phase};
        let viewport = [1600., 1000.];
        for (reach, step_ms, open) in [(0.8, 16, true), (0.3, 90, false), (0.25, 2, true)] {
            let mut session = make_session();
            let panel = Panel::Layers;
            let group = session.state().workspace.layout.panel_group(panel).unwrap();
            let column = session.state().workspace.layout.column_for_group(group).unwrap();
            for action in [CustomizationAction::SetColumnDrawers { column, drawers: true },
                CustomizationAction::SetColumnCollapsed { group: column, collapsed: true }] {
                session.dispatch(UiAction::Customize { action }).unwrap();
            }
            let id = crate::hit::DrawerId::Column { column, group };
            let mut host = WorkspaceHost::new();
            let mut snapshot = snap(&mut session, None, 1);
            let mut seq = 1;
            let mut t = 1_000_000;
            let mut frame = |host: &mut WorkspaceHost, session: &mut UiSession<StubRenderer>, snapshot: &mut Arc<UiSnapshot>, actions: Vec<UiAction>, t: u64| {
                for action in actions { session.dispatch(action).unwrap(); }
                seq += 1;
                *snapshot = snap(session, Some(snapshot), seq);
                host.update_snapshot(snapshot.clone(), t);
                host.build_scene(viewport, 1.0, Some(true), t);
            };
            frame(&mut host, &mut session, &mut snapshot, Vec::new(), t);
            let icon = host.target_rect(TargetQuery::Collapsed(panel)).unwrap();
            let from = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
            let inward = (host.resolved_layout().unwrap().work_area.x + host.resolved_layout().unwrap().work_area.width * 0.5 - from[0]).signum();
            let event = |phase, x: f32, t| PointerEvent::touch(13, phase, [x, from[1]], viewport, t);
            let _ = host.dispatch_pointer(event(Phase::Down, from[0], t));
            t += 16_000_000;
            let claimed: Vec<_> = host.dispatch_pointer(event(Phase::Move, from[0] + inward * 32., t)).into_ui_actions().collect();
            assert!(claimed.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { .. } })), "the swipe opens the drawer");
            frame(&mut host, &mut session, &mut snapshot, claimed, t);
            let full = crate::drawers::find_drawer(&snapshot, id).and_then(|drawer| crate::drawers::with_content_measure(&snapshot, |content| {
                crate::drawers::resolve_drawer_placement(drawer, &snapshot.layout_input, viewport,
                    crate::panels::color::hdr_paint(&snapshot), &layer_ui_kit::CAPY_METRICS, content)
            })).map(|placement| placement.bounds.width).unwrap();
            let mut edges = Vec::new();
            for step in 1..=6 {
                t += step_ms * 1_000_000;
                let x = from[0] + inward * (32. + (full * reach - 32.) * step as f32 / 6.);
                let moved: Vec<_> = host.dispatch_pointer(event(Phase::Move, x, t)).into_ui_actions().collect();
                frame(&mut host, &mut session, &mut snapshot, moved, t);
                edges.push(host.target_rect(TargetQuery::Drawer).map_or(0., |r| if inward < 0. { r.x } else { r.x + r.width }));
            }
            assert!(edges.windows(2).all(|pair| (pair[1] - pair[0] - inward * (full * reach - 32.) / 6.).abs() < 1.5),
                "the held drawer's edge follows the finger to {reach} of {full}: {edges:?}");
            t += 4_000_000;
            let released: Vec<_> = host.dispatch_pointer(event(Phase::Up, from[0] + inward * full * reach, t)).into_ui_actions().collect();
            assert_eq!(released.is_empty(), open, "a release past half or a flick keeps it open, otherwise it closes: {released:?}");
            frame(&mut host, &mut session, &mut snapshot, released, t);
            let settle = (layer_ui_kit::CAPY_METRICS.motion.navigation.curve().spring_settle_from(-full, 0.0, 0.25).unwrap() * 1e9) as u64;
            let mut shown = Vec::new();
            for _ in 0..40 {
                t += 16_000_000;
                frame(&mut host, &mut session, &mut snapshot, Vec::new(), t);
                shown.push(host.target_rect(TargetQuery::Drawer).map_or(0., |r| r.width));
                if !host.has_animating_drawers() { break; }
            }
            assert!(!host.has_animating_drawers() && shown.len() as u64 * 16_000_000 <= settle + 32_000_000, "the drawer settles on its spring: {shown:?}");
            assert_eq!(crate::drawers::find_drawer(&snapshot, id).is_some(), open);
            assert!(if open { shown.windows(2).all(|p| p[1] >= p[0]) } else { shown.windows(2).all(|p| p[1] <= p[0]) }, "it settles without bouncing: {shown:?}");
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum SwipeStart { DrawerIcon, RailBody, OpenMember, ColumnBody }

    struct Swipe { session: UiSession<StubRenderer>, host: WorkspaceHost, snapshot: Arc<UiSnapshot>, from: [f32; 2], travel: f32, panel: Panel }

    fn swipe_from(start: SwipeStart, viewport: [f32; 2]) -> Swipe {
        let mut session = make_session();
        if let SwipeStart::OpenMember = start {
            adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
            if session.layout(viewport).collapsed.iter().all(|c| c.open.is_none()) {
                let icon = session.layout(viewport).collapsed[0].groups[0].icons[0].clone();
                let group = session.state().workspace.layout.panel_group(icon.panel).unwrap();
                session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: icon.panel } }).unwrap();
            }
        } else {
            let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
            let column = session.state().workspace.layout.column_for_group(group).unwrap();
            for action in [CustomizationAction::SetColumnDrawers { column, drawers: matches!(start, SwipeStart::DrawerIcon) },
                CustomizationAction::SetColumnCollapsed { group: column, collapsed: !matches!(start, SwipeStart::ColumnBody) }] {
                session.dispatch(UiAction::Customize { action }).unwrap();
            }
        }
        let mut host = WorkspaceHost::new();
        let snapshot = snap(&mut session, None, 1);
        host.update_snapshot(snapshot.clone(), 1);
        host.build_scene(viewport, 1.5, Some(true), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let r = host.resolved_layout().unwrap();
        let toward_canvas = |x: f32| (r.work_area.x + r.work_area.width * 0.5 - x).signum();
        let (from, travel, panel) = match start {
            SwipeStart::OpenMember => {
                let open = r.collapsed.iter().find_map(|c| c.open.clone()).unwrap();
                let edge = r.dividers.iter().find(|d| r.open_column_at_divider(d.id) == Some(open.column)).unwrap().bounds;
                let inward = if open.direction == layer_ui::Edge::Left { 1. } else { -1. };
                let from = [edge.x + edge.width * (0.5 + inward * 0.5) + inward * 20., open.bounds.y + 200.];
                let member = r.groups.iter().find(|g| g.bounds.contains(from[0], from[1])).unwrap().active;
                (from, inward * open.bounds.width, member)
            }
            SwipeStart::ColumnBody => {
                let column = r.groups.iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds;
                let from = [column.x + 20., column.y + column.height - 60.];
                (from, -toward_canvas(from[0]) * 250., Panel::Layers)
            }
            SwipeStart::DrawerIcon | SwipeStart::RailBody => {
                let icon = host.target_rect(TargetQuery::Collapsed(Panel::Layers)).unwrap();
                let rail = r.collapsed.iter().find(|c| c.bounds.contains(icon.x, icon.y)).unwrap();
                let x = icon.x + icon.width * 0.5;
                let y = if let SwipeStart::RailBody = start { rail.bounds.y + rail.bounds.height - rail.grip.height - 30. } else { icon.y + icon.height * 0.5 };
                ([x, y], toward_canvas(x) * 90., Panel::Layers)
            }
        };
        Swipe { session, host, snapshot, from, travel, panel }
    }

    #[test]
    fn pen_and_mouse_open_and_close_columns_with_the_claims_and_snaps_of_touch() {
        use ctk::{MouseButton, PointerEvent, PointerPhase as Phase, PointerSource};
        let viewport = [1600., 1000.];
        let swipe = |start: SwipeStart, source: PointerSource| {
            let Swipe { mut session, mut host, from, travel, .. } = swipe_from(start, viewport);
            let leaf = host.hit_probe(&[from])[0].clone().unwrap();
            let mut actions = Vec::new();
            for (phase, part, ms) in [(Phase::Down, 0., 1), (Phase::Move, 0.15, 16), (Phase::Move, 0.4, 32), (Phase::Move, 1., 48), (Phase::Up, 1., 60)] {
                let event = PointerEvent::from_source(source, phase, [from[0] + travel * part, from[1]], viewport, ms * 1_000_000);
                actions.extend(host.dispatch_pointer_for_scene(event, 1, None).into_ui_actions());
            }
            for action in actions.clone() { session.dispatch(action).unwrap(); }
            let rails = session.layout(viewport).collapsed.iter().map(|c| (c.groups.iter().flat_map(|g| g.icons.iter().map(|i| i.panel)).collect::<Vec<_>>(),
                c.open.as_ref().map(|o| o.column))).collect::<Vec<_>>();
            (leaf, actions, session.state().workspace.layout.clone(), rails, session.state().customization.column_drawers.len())
        };
        for start in [SwipeStart::DrawerIcon, SwipeStart::RailBody, SwipeStart::OpenMember] {
            let touch = swipe(start, PointerSource::Touch { id: 5 });
            let (leaf, actions, _, rails, drawers) = &touch;
            let claimed = match start {
                SwipeStart::DrawerIcon => *drawers == 1,
                SwipeStart::RailBody => leaf.contains("CollapsedColumnBody") && !rails.iter().any(|(panels, _)| panels.contains(&Panel::Layers)),
                SwipeStart::OpenMember => leaf.contains("GroupBody") && rails.iter().all(|(_, open)| open.is_none()),
                SwipeStart::ColumnBody => unreachable!(),
            };
            assert!(claimed, "{start:?}: touch {leaf} {actions:?}");
            for source in [PointerSource::Pen { tool_id: 3 }, PointerSource::Mouse { button: MouseButton::Primary }] {
                assert!(swipe(start, source) == touch, "{start:?}: {source:?} differs from touch");
            }
        }
    }

    #[test]
    fn the_toolbar_and_canvas_follow_the_animated_column_and_a_rail_stays_put_while_its_member_opens_and_closes() {
        use ctk::{PointerEvent, PointerPhase as Phase, PointerSource};
        let viewport = [1600., 1000.];
        let ns = |ms: u64| 10_000_000 + ms * 1_000_000;
        for start in [SwipeStart::ColumnBody, SwipeStart::RailBody, SwipeStart::OpenMember] {
            let Swipe { mut session, mut host, mut snapshot, from, travel, panel } = swipe_from(start, viewport);
            let rail_x = host.resolved_layout().unwrap().collapsed.first().map(|c| c.bounds.x);
            let rounds = if let SwipeStart::OpenMember = start {
                let icon = host.target_rect(TargetQuery::Collapsed(panel)).unwrap();
                session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer {
                    group: session.state().workspace.layout.panel_group(panel).unwrap(), panel } }).unwrap();
                snapshot = snap(&mut session, Some(&snapshot), 2);
                host.update_snapshot(snapshot.clone(), ns(0));
                host.build_scene(viewport, 1.5, Some(true), ns(0));
                host.build_scene(viewport, 1.5, Some(true), ns(400));
                let center = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
                vec![vec![(Phase::Down, center, 500), (Phase::Up, center, 520)], vec![(Phase::Down, center, 1000), (Phase::Up, center, 1020)]]
            } else {
                vec![std::iter::once((Phase::Down, from, 0)).chain([0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 1., 1.5, 2., 2.5].into_iter().enumerate()
                    .map(|(step, part)| (Phase::Move, [from[0] + travel * part, from[1]], step as u64 * 16 + 16))).collect()]
            };
            let frame = |host: &mut WorkspaceHost, ms: u64| {
                host.build_scene(viewport, 1.5, Some(true), ns(ms));
                let r = host.resolved_layout().unwrap();
                let toolbar = r.groups.iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap().bounds;
                let member = r.groups.iter().find(|g| g.panels.contains(&panel)).map(|g| g.bounds);
                let column = member.map(|b| b.x).into_iter().chain(r.collapsed.iter().map(|c| c.bounds.x)).fold(f32::INFINITY, f32::min);
                let (toolbar, canvas) = (toolbar.x + toolbar.width, r.work_area.x + r.work_area.width);
                assert!(toolbar <= column && column - toolbar <= layer_ui::WORKSPACE_SPACING + 0.01, "{start:?} at {ms} ms: toolbar edge {toolbar} against column {column}");
                assert!((canvas - toolbar).abs() < 1., "{start:?} at {ms} ms: canvas edge {canvas} against toolbar {toolbar}");
                (column, member, r.collapsed.first().map(|c| c.bounds.x))
            };
            let mut seq = 3;
            for (round, contact) in rounds.into_iter().enumerate() {
                let last = contact.last().unwrap().2;
                for (phase, point, ms) in contact {
                    let pen = PointerEvent::from_source(PointerSource::Pen { tool_id: 3 }, phase, point, viewport, ns(ms));
                    for action in host.dispatch_pointer(pen).into_ui_actions() { session.dispatch(action).unwrap(); }
                    seq += 1;
                    snapshot = snap(&mut session, Some(&snapshot), seq);
                    host.update_snapshot(snapshot.clone(), ns(ms));
                    frame(&mut host, ms);
                }
                let frames = [16, 64, 400].map(|ms| frame(&mut host, last + ms));
                assert_ne!(frames[0].0, frames[2].0, "{start:?}: the column was still moving");
                if let SwipeStart::OpenMember = start {
                    let members: Vec<_> = frames.iter().filter_map(|&(_, member, rail)| member.map(|m| (m.width, rail, m.x + m.width))).collect();
                    assert!(members.iter().all(|(_, rail, inner)| *rail == rail_x && (inner + layer_ui::WORKSPACE_SPACING - rail_x.unwrap()).abs() < 0.01),
                        "the rail stays put and the member moves beside it: {members:?}");
                    let opening = round == 0;
                    assert_eq!(members.len(), if opening { 3 } else { 2 }, "{members:?}");
                    assert!(members.windows(2).all(|w| if opening { w[0].0 < w[1].0 } else { w[0].0 > w[1].0 }), "round {round}: {members:?}");
                }
            }
        }
    }

    #[test]
    fn a_held_swipe_animates_the_column_or_member_it_closes_or_opens() {
        use ctk::{PointerEvent, PointerPhase as Phase, PointerSource};
        let viewport = [1600., 1000.];
        let ns = |ms: u64| 10_000_000 + ms * 1_000_000;
        for (start, opening) in [(SwipeStart::ColumnBody, false), (SwipeStart::OpenMember, false), (SwipeStart::RailBody, true)] {
            let Swipe { mut session, mut host, mut snapshot, from, travel, panel } = swipe_from(start, viewport);
            let inner_edge = |host: &WorkspaceHost| {
                let r = host.resolved_layout().unwrap();
                r.groups.iter().filter(|g| g.panels.contains(&panel)).map(|g| g.bounds.x)
                    .chain(r.collapsed.iter().filter(|c| c.groups.iter().any(|g| g.icons.iter().any(|i| i.panel == panel))).map(|c| c.bounds.x))
                    .fold(f32::INFINITY, f32::min)
            };
            for (step, part) in [0., 0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 1.].into_iter().enumerate() {
                let phase = if step == 0 { Phase::Down } else { Phase::Move };
                let pen = PointerEvent::from_source(PointerSource::Pen { tool_id: 3 }, phase, [from[0] + travel * part, from[1]], viewport, ns(step as u64 * 16));
                for action in host.dispatch_pointer(pen).into_ui_actions() { session.dispatch(action).unwrap(); }
                snapshot = snap(&mut session, Some(&snapshot), step as u64 + 2);
                host.update_snapshot(snapshot.clone(), ns(step as u64 * 16));
                host.build_scene(viewport, 1.5, Some(true), ns(step as u64 * 16));
            }
            assert!(host.has_pointer_capture(), "{start:?}: the contact is still held");
            assert_eq!(session.layout(viewport).groups.iter().any(|g| g.panels.contains(&panel)), opening, "{start:?}: committed before the frames");
            let edges = [0, 16, 64, 400].map(|ms| { host.build_scene(viewport, 1.5, Some(true), ns(112 + ms)); inner_edge(&host) });
            assert!(edges.windows(2).all(|e| if opening { e[0] > e[1] } else { e[0] < e[1] }), "{start:?}: {edges:?}");
        }
    }

    #[test]
    fn held_touch_from_the_presented_tab_strip_moves_the_edge_then_reaches_quiet() {
        use ctk::{PointerEvent, PointerPhase as Phase};
        let viewport = [1600., 1000.];
        let mut session = make_session();
        adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
        let mut host = WorkspaceHost::new();
        let snapshot = snap(&mut session, None, 1);
        host.update_snapshot(snapshot, 1);
        host.build_scene(viewport, 1.5, Some(true), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let resolved = host.resolved_layout().unwrap();
        let brushes = resolved.groups.iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds;
        let gap = resolved.dividers.iter().find(|d| !d.band && d.axis == layer_ui::Axis::Vertical &&
            (d.bounds.y - brushes.y - brushes.height).abs() < 0.5).unwrap();
        let id = gap.id;
        let start = [gap.bounds.x + gap.bounds.width * 0.5, gap.bounds.y + gap.bounds.height + 3.];
        let held = [start[0], start[1] + 30.];
        let contact = |phase, point, ns| PointerEvent::touch(19, phase, point, viewport, ns);
        let down = host.dispatch_pointer_for_scene(contact(Phase::Down, start, 1), 1, None);
        assert!(down.consumed && down.ui_actions().next().is_none());
        let pending = host.dispatch_pointer_for_scene(contact(Phase::Move, [held[0], start[1]+9.], 10_000_000), 1, None);
        assert!(pending.ui_actions().next().is_none());
        let claim = host.dispatch_pointer_for_scene(contact(Phase::Move, held, 20_000_000), 1, None);
        let anchor = claim.ui_actions().find_map(|action| match action {
            UiAction::DragDivider { id: edge, phase: ContactPhase::Down, position, .. } if *edge == id => Some(position[1]),
            _ => None,
        }).expect("vertical drag claims the original tab strip's adjacent edge");
        assert!(anchor < start[1]);
        assert!(claim.ui_actions().all(|a| matches!(a, UiAction::DragDivider { .. })));
        let positions = [95_000_000, 190_000_000, 220_000_000].map(|ns| {
            let frame = host.build_scene(viewport, 1.5, Some(true), ns);
            frame.actions.iter().find_map(|a| match a {
                UiAction::DragDivider { id: edge, phase: ContactPhase::Move, position, .. } if *edge == id => Some(position[1]),
                _ => None,
            })
        });
        assert!(positions[0].is_some_and(|y| y > anchor && y < held[1]));
        assert_eq!(positions[1], Some(held[1]));
        assert_eq!(positions[2], None);
        let up = host.dispatch_pointer_for_scene(contact(Phase::Up, held, 230_000_000), 1, None);
        assert!(up.ui_actions().any(|a| matches!(a, UiAction::DragDivider { id: edge, phase: ContactPhase::Up, .. } if *edge == id)));
        assert!(!host.has_pointer_capture());
    }

    #[test]
    fn held_paint_column_resize_refits_color_before_owner_ack() {
        let vp = [1440., 1200.];
        for (narrow, end) in [(false, ContactPhase::Up), (true, ContactPhase::Up), (true, ContactPhase::Cancel)] {
            let mut session = make_session();
            adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
            session.set_viewport(vp, [1440, 1200]).unwrap();
            if narrow {
                for panel in [Panel::ToolSettings, Panel::Palettes, Panel::Stats, Panel::Sizes] {
                    session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: false } }).unwrap();
                }
            }
            let initial = snap(&mut session, None, 1);
            let measurements = crate::measure_panel_batch(&initial, vp, 1., false, 1);
            session.dispatch(UiAction::MeasurePanels { measurements }).unwrap();
            let snapshot = snap(&mut session, Some(&initial), 2);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snapshot, 0);
            host.build_scene(vp, 1., Some(false), 0);
            let color = |layout: &ResolvedLayout| {
                layout.groups.iter().find(|group| group.panels.contains(&Panel::Color)).unwrap().body()
            };
            let layout = host.resolved_layout().unwrap();
            let original = color(layout);
            let divider = layout.dividers.iter().find(|d| d.band && d.bounds.x == original.x + original.width).unwrap();
            let start = [divider.bounds.x + divider.bounds.width * 0.5, original.y + original.height * 0.5];
            let small = if narrow { 180. } else { layer_ui::PANEL_MIN_WIDTH };
            for (index, (phase, width)) in [(ContactPhase::Down, original.width), (ContactPhase::Move, 242.),
                (ContactPhase::Move, 320.), (ContactPhase::Move, small), (ContactPhase::Move, 242.), (end, 242.)].into_iter().enumerate() {
                let time = (index as u64 + 1) * 10_000_000;
                let point = [start[0] + width - original.width, start[1]];
                let update = host.pointer_event(phase, PointerButton::Primary, point, vp, time);
                for action in update.into_ui_actions() { session.dispatch(action).unwrap(); }
                host.build_scene(vp, 1., Some(false), time + 1);
                let body = color(host.resolved_layout().unwrap());
                let allocated = if phase == ContactPhase::Cancel { original.width } else { width };
                assert_eq!(body.width, allocated, "{phase:?} column width");
                if phase != ContactPhase::Down {
                    assert_eq!(body.height, allocated, "{phase:?} SDR Color at {allocated}");
                }
                assert_eq!(body, color(&session.layout(vp)), "{phase:?} owner");
            }
        }
    }

    #[test]
    fn a_column_dragged_below_its_minimum_resizes_its_content_with_resistance_then_springs_closed() {
        let vp = [1440., 1200.];
        let mut session = make_session();
        adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
        session.set_viewport(vp, [1440, 1200]).unwrap();
        let initial = snap(&mut session, None, 1);
        let measurements = crate::measure_panel_batch(&initial, vp, 1., false, 1);
        session.dispatch(UiAction::MeasurePanels { measurements }).unwrap();
        let snapshot = snap(&mut session, Some(&initial), 2);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snapshot, 0);
        let initial_scene = host.build_scene(vp, 1., Some(false), 0).scene;
        let group = host.resolved_layout().unwrap().groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap().clone();
        let divider = host.resolved_layout().unwrap().dividers.iter().find(|d| d.band && d.bounds.x == group.bounds.x + group.bounds.width).unwrap().clone();
        let start = [divider.bounds.x + divider.bounds.width * 0.5, group.bounds.y + group.bounds.height * 0.5];
        let bounds = |host: &WorkspaceHost| host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group.id).map(|g| g.bounds);
        let session_bounds = |session: &UiSession<StubRenderer>| session.layout(vp).groups.iter().find(|g| g.id == group.id).map(|g| g.bounds);
        let mut time = 10_000_000;
        let mut drag = |host: &mut WorkspaceHost, session: &mut UiSession<StubRenderer>, phase, inward: f32| {
            time += 8_000_000;
            let update = host.pointer_event(phase, PointerButton::Primary, [start[0] - inward, start[1]], vp, time);
            for action in update.into_ui_actions() { session.dispatch(action).unwrap(); }
            let scene = host.build_scene(vp, 1., Some(false), time + 1);
            (time + 1, scene.scene)
        };
        let group_clips = |scene: &ctk_scene::SceneTransaction, shown: layer_ui::Bounds| -> Vec<ctk_scene::ClipId> {
            let mut ids = Vec::new();
            for cmd in &scene.display_list.commands {
                let Some(clip) = cmd.clip() else { continue };
                if let Some((rect, _)) = scene.clips.resolved(clip, &scene.transforms)
                    && (rect.x - shown.x).abs() < 1. && (rect.y - shown.y).abs() < 1.
                    && (rect.height - shown.height).abs() < 1. && !ids.contains(&clip)
                {
                    ids.push(clip);
                }
            }
            ids
        };
        let mut clips_at_min = group_clips(&initial_scene, group.bounds).len();
        drag(&mut host, &mut session, ContactPhase::Down, 0.);
        let mut inward = 0.;
        let mut min_bounds = group.bounds;
        let mut wheel_at_min = host.target_rect(TargetQuery::ColorWheel).expect("color wheel");
        let mut grip_inset_at_min = {
            let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Color)).expect("color group grip");
            (group.bounds.x + group.bounds.width) - (grip.x + grip.width)
        };
        let minimum = loop {
            inward += 4.;
            let (_, scene) = drag(&mut host, &mut session, ContactPhase::Move, inward);
            let shown = bounds(&host).expect("group shown");
            let clamped = session_bounds(&session).expect("session group");
            if shown.width < clamped.width - 0.01 {
                break clamped.width;
            }
            min_bounds = shown;
            wheel_at_min = host.target_rect(TargetQuery::ColorWheel).expect("color wheel at min");
            let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Color)).expect("color group grip at min");
            grip_inset_at_min = (shown.x + shown.width) - (grip.x + grip.width);
            clips_at_min = group_clips(&scene, shown).len();
            assert!(inward < group.bounds.width, "the column reaches its minimum");
        };
        let mut gives = Vec::new();
        let closed_at = loop {
            inward += 6.;
            let (now, scene) = drag(&mut host, &mut session, ContactPhase::Move, inward);
            let Some(shown) = bounds(&host).filter(|_| session_bounds(&session).is_some()) else { break now };
            assert_eq!((shown.x, shown.y, shown.height), (min_bounds.x, min_bounds.y, min_bounds.height), "the give trims only the dragged edge");
            let give = minimum - shown.width;
            let wheel = host.target_rect(TargetQuery::ColorWheel).expect("color wheel during give");
            assert!(wheel.width < wheel_at_min.width - 0.5,
                "color wheel must resize at dragged width {:.1} (give {:.1}), got wheel width {:.1} vs min {:.1}",
                shown.width, give, wheel.width, wheel_at_min.width);
            let wheel_center = wheel.x + wheel.width * 0.5;
            let shown_center = shown.x + shown.width * 0.5;
            assert!((wheel_center - shown_center).abs() <= 1.0,
                "color wheel center {wheel_center:.1} must track dragged width center {shown_center:.1}");
            let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Color)).expect("color group grip during give");
            let grip_inset = (shown.x + shown.width) - (grip.x + grip.width);
            assert!((grip_inset - grip_inset_at_min).abs() <= 1.0,
                "tab-bar grip must move with the dragged edge instead of clipping: right {:.1} vs shown right {:.1}",
                grip.x + grip.width, shown.x + shown.width);
            let clips = group_clips(&scene, shown);
            assert_eq!(clips.len(), clips_at_min, "dragging below minimum adds no extra clip rect");
            for cmd in &scene.display_list.commands {
                if !matches!(cmd, ctk_scene::DrawCmd::ShadowSdf { .. })
                    && cmd.clip().is_some_and(|c| clips.contains(&c))
                {
                    let wb = cmd.world_bounds(&scene.transforms);
                    assert!(wb.x >= shown.x - 1.0 && wb.x + wb.width <= shown.x + shown.width + 1.0,
                        "interior command {wb:?} must fit inside dragged width {shown:?} without clipping overhang");
                }
            }
            gives.push(give);
        };
        assert!(gives.len() > 2 && gives.windows(2).all(|pair| pair[1] >= pair[0]) && gives[0] < gives[gives.len() - 1] && gives.iter().all(|give| *give > 0. && *give <= COLUMN_GIVE),
            "a heavy give of at most {COLUMN_GIVE} px: {gives:?}");
        let rail = |host: &WorkspaceHost| host.resolved_layout().unwrap().collapsed.iter().find(|c| c.groups.iter().any(|g| g.group == group.id)).map(|c| c.bounds);
        let closing = rail(&host).expect("the column closes into its rail");
        assert!((closing.width - (minimum - gives.last().unwrap())).abs() < 6., "it closes from where the give left it: {closing:?}");
        assert!(host.workspace().has_size_transition());
        let settled = closed_at + 400_000_000;
        host.build_scene(vp, 1., Some(false), settled);
        assert!(rail(&host).unwrap().width < closing.width && !host.workspace().has_size_transition(), "the spring finishes closed");
        drag(&mut host, &mut session, ContactPhase::Up, inward);
    }

    #[test]
    fn mounted_divider_held_reversal_and_cancel_match_owner_geometry_before_ack() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        let column = session.state().workspace.layout.column_for_group(group).unwrap();
        for action in [
            CustomizationAction::SetColumnDrawers { column, drawers: false },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] { session.dispatch(UiAction::Customize { action }).unwrap(); }
        let mut host = WorkspaceHost::new();
        let mut snapshot = snap(&mut session, None, 1);
        host.update_snapshot(snapshot.clone(), 0);
        host.build_scene(vp, 1.0, Some(true), 0);
        let geometry = |layout: &ResolvedLayout| {
            let mut layout = layout.clone();
            layer_ui::PanelVectorCache::default().resolve(&mut layout, 1.0);
            (layout.groups.iter().map(|g| (g.id, g.bounds)).collect::<Vec<_>>(),
             layout.collapsed.iter().map(|c| (c.id, c.bounds, c.open.as_ref().map(|o| o.bounds))).collect::<Vec<_>>(),
             layout.dividers.iter().map(|d| (d.id, d.bounds, d.fixed)).collect::<Vec<_>>())
        };
        let initial = geometry(&session.layout(vp));
        let edge = host.target_rect(TargetQuery::RightColumnEdge).unwrap();
        let start = [edge.x + 1.0, edge.y + edge.height * 0.5];
        let mut expanded = false;
        for (i, (phase, pos)) in [
            (ContactPhase::Down, start),
            (ContactPhase::Move, [start[0] - 220.0, start[1]]),
            (ContactPhase::Move, [vp[0] - 8.0, start[1]]),
            (ContactPhase::Move, [start[0] - 220.0, start[1]]),
            (ContactPhase::Move, [vp[0] - 8.0, start[1]]),
            (ContactPhase::Cancel, start),
        ].into_iter().enumerate() {
            let t = (i as u64 + 1) * 1_000_000_000;
            let settled = t + layer_ui_kit::CAPY_METRICS.motion.emphasized.as_nanos() as u64;
            let out = host.touch_event(9, phase, pos, vp, t);
            assert!(out.consumed, "{phase:?}");
            for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
            host.build_scene(vp, 1.0, Some(true), t + 1);
            host.build_scene(vp, 1.0, Some(true), settled + 1);
            let expected = geometry(&session.layout(vp));
            assert_eq!(geometry(host.resolved_layout().unwrap()), expected, "optimistic {phase:?} before owner ack");
            if phase == ContactPhase::Down || phase == ContactPhase::Cancel { assert_eq!(expected, initial); }
            if phase == ContactPhase::Move { expanded |= expected.1.len() < initial.1.len(); }
            snapshot = snap(&mut session, Some(&snapshot), 20 + i as u64);
            host.update_snapshot(snapshot.clone(), settled + 2);
            host.build_scene(vp, 1.0, Some(true), settled + 3);
            assert_eq!(geometry(host.resolved_layout().unwrap()), expected, "accepted {phase:?}");
        }
        assert!(expanded, "the contact exercised a real expansion/reversal");
        assert!(!host.has_active_drag() && !host.has_pointer_capture());
    }

    #[test]
    fn scrolling_a_mounted_dock_strip_updates_the_next_drag_geometry() {
        use super::{a11y, MessageId, NodeId, Rect};
        use accesskit::Role;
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
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let first_receipt = host.presented_layout().unwrap();
        let original = first_receipt.tabs.strip(group).unwrap().clone();
        host.build_scene(viewport, 1.0, Some(true), 1);
        assert!(Arc::ptr_eq(&first_receipt.tabs, &host.latest_layout().tabs));
        let assert_tabs = |host: &WorkspaceHost| {
            let g = host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group).unwrap();
            let tree = host.build_accessibility_tree();
            let node = |id| tree.nodes.iter().find(|(key, _)| *key == id).map(|(_, node)| node).unwrap();
            let list = node(NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(group)));
            let grip = host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(host.latest_layout().parts.workspace(*hit), Some(super::WorkspacePart::GroupGrip { group: id, .. }) if id == group).then_some(*r)).unwrap();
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
                let hit = host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(host.latest_layout().parts.workspace(*hit), Some(super::WorkspacePart::PanelTab { group: id, panel: p, .. }) if id == group && p == panel).then_some(*r));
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
        let visible = |host: &WorkspaceHost| host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(host.latest_layout().parts.workspace(*hit), Some(super::WorkspacePart::PanelTab { group: id, .. }) if id == group)
                .then_some([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])
        }).unwrap();
        let first_x = |out: &crate::host::UiEventOutcome| out.ui_actions().find_map(|action| match action {
            UiAction::DragWorkspace { tabs, .. } => tabs.iter().find(|t| t.group == group && t.index == 0).map(|t| t.bounds.x),
            _ => None,
        }).unwrap();
        let before = visible(&host);
        host.touch_event(1, ContactPhase::Down, before, viewport, 2);
        let old_x = first_x(&host.touch_event(1, ContactPhase::Move, [before[0] + 20.0, before[1]], viewport, 2));
        host.touch_event(1, ContactPhase::Cancel, before, viewport, 3);
        assert!(host.scroll_event(before, [80.0, 0.0], 4).needs_rebuild);
        host.build_scene(viewport, 1.0, Some(true), 5);
        host.record_submitted_scene(2);
        assert_eq!(host.presented_layout().unwrap().tabs.strip(group), Some(&original));
        host.ack_scene_presented(2);
        let scrolled = host.presented_layout().unwrap();
        let strip = scrolled.tabs.strip(group).unwrap();
        assert!(strip.scroll_offset > original.scroll_offset);
        assert_eq!(strip.clip, original.clip);
        assert_eq!(strip.grip, original.grip);
        assert_eq!(first_receipt.tabs.strip(group), Some(&original));
        assert_tabs(&host);
        let after = visible(&host);
        host.touch_event(2, ContactPhase::Down, after, viewport, 6);
        assert!(first_x(&host.touch_event(2, ContactPhase::Move, [after[0] + 20.0, after[1]], viewport, 6)) < old_x);
        let cancel = host.touch_event(2, ContactPhase::Cancel, after, viewport, 7);
        for action in cancel.into_ui_actions() { session.dispatch(action).unwrap(); }
        let panel = *initially_hidden.last().unwrap();
        let node = a11y::panel_tab_node_id(group, panel);
        let request = |action| accesskit::ActionRequest { action, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        let reveal = host.apply_accessibility_action(request(accesskit::Action::ScrollIntoView), 8);
        assert!(reveal.consumed && reveal.needs_rebuild && reveal.ui_actions().next().is_none());
        host.build_scene(viewport, 1.0, Some(true), 9);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        assert!(!assert_tabs(&host).contains(&panel));
        let select = host.apply_accessibility_action(request(accesskit::Action::Click), 10);
        assert!(select.ui_actions().any(|a| matches!(a, UiAction::SelectPanelTab { group: id, panel: p } if *id == group && *p == panel)));
        for action in select.into_ui_actions() { session.dispatch(action).unwrap(); }
        host.update_snapshot(snap(&mut session, Some(&initial), 2), 11);
        host.build_scene(viewport, 1.0, Some(true), 12);
        host.record_submitted_scene(4);
        host.ack_scene_presented(4);
        assert_tabs(&host);
        assert_eq!(host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group).unwrap().active, panel);
    }

    #[test]
    fn retiring_drawer_cannot_remove_the_remounted_group_tab_geometry() {
        let viewport = [1600.0, 1000.0];
        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        let other = session.layout(viewport).groups.iter().find(|g| g.id != group).unwrap().active;
        session.dispatch(UiAction::MovePanel { panel: other, target: layer_ui::DockTarget::Tab { group, index: None }, viewport }).unwrap();
        let customize = |s: &mut UiSession<StubRenderer>, action| { s.dispatch(UiAction::Customize { action }).unwrap(); };
        customize(&mut session, CustomizationAction::SetColumnCollapsed { group, collapsed: true });
        let column = session.state().workspace.layout.collapsed[0].root;
        customize(&mut session, CustomizationAction::SetColumnDrawers { column, drawers: true });
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let closed = snap(&mut session, None, 1);
        host.update_snapshot(closed.clone(), 0);
        host.build_scene(viewport, 1.0, Some(true), 0);
        assert!(host.latest_layout().tabs.strip(group).is_none());
        customize(&mut session, CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers });
        let open = snap(&mut session, Some(&closed), 2);
        host.update_snapshot(open.clone(), 1_000_000);
        host.build_scene(viewport, 1.0, Some(true), 400_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let presented = host.presented_layout().unwrap();
        assert!(presented.tabs.strip(group).is_some());
        let old = open.customization.column_drawers[0].tabs.as_ref().unwrap();
        let moved = *old.panels.last().unwrap();
        let request = || accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT,
            target_node: super::a11y::panel_tab_node_id(group, moved), data: None };
        assert!(host.apply_accessibility_action(request(), 401_000_000).ui_actions().any(|a|
            matches!(a, UiAction::SelectPanelTab { group: id, panel } if *id == group && *panel == moved)));
        session.dispatch(UiAction::MovePanel { panel: moved, target: layer_ui::DockTarget::Tab { group, index: Some(0) }, viewport }).unwrap();
        let reordered = snap(&mut session, Some(&open), 3);
        let new_tabs = reordered.customization.column_drawers[0].tabs.as_ref().unwrap();
        assert_ne!(old.panels, new_tabs.panels);
        host.update_snapshot(reordered.clone(), 402_000_000);
        host.build_scene(viewport, 1.0, Some(true), 403_000_000);
        host.record_submitted_scene(2);
        assert!(host.apply_accessibility_action(request(), 404_000_000).ui_actions().next().is_none());
        host.ack_scene_presented(2);
        assert!(host.apply_accessibility_action(request(), 405_000_000).ui_actions().any(|a|
            matches!(a, UiAction::SelectPanelTab { group: id, panel } if *id == group && *panel == moved)));
        let drawer_receipt = host.presented_layout().unwrap();
        customize(&mut session, CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers });
        customize(&mut session, CustomizationAction::SetColumnCollapsed { group, collapsed: false });
        host.update_snapshot(snap(&mut session, Some(&reordered), 4), 410_000_000);
        host.build_scene(viewport, 1.0, Some(true), 510_000_000);
        assert!(host.has_animating_drawers());
        let layout = host.latest_layout();
        let strip = layout.tabs.strip(group).expect("live remounted group owns tab allocation while drawer retires");
        assert!(layout.hits.iter().any(|(rect, hit)| matches!(layout.parts.workspace(*hit),
            Some(super::WorkspacePart::PanelTab { group: id, index, .. }) if id == group && strip.visible_tab(index) == Some(*rect))));
        assert!(Arc::ptr_eq(&drawer_receipt.tabs, &host.presented_layout().unwrap().tabs));
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        assert!(!Arc::ptr_eq(&drawer_receipt.tabs, &host.presented_layout().unwrap().tabs));
        host.build_scene(viewport, 1.0, Some(true), 800_000_000);
        assert!(!host.has_animating_drawers());
        assert!(host.latest_layout().tabs.strip(group).is_some());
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
        assert!(host.latest_layout().hits.iter().all(|(_, h)| !matches!(host.latest_layout().parts.workspace(*h),
            Some(super::WorkspacePart::PanelTab { group, .. }) if group == retire)));
        host.record_submitted_scene(2);
        let contact = |phase, dx, ns| ctk::PointerEvent::touch(7, phase, [start[0] + dx, start[1]], viewport, ns);
        let geometry = |out: &crate::host::UiEventOutcome| out.ui_actions().find_map(|a| match a {
            UiAction::DragWorkspace { tabs, .. } => Some(tabs.clone()), _ => None,
        }).unwrap();
        let down = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Down, 0.0, 4), 1, None);
        assert!(down.ui_actions().next().is_none(), "a tab press tells the session nothing until it moves past slop");
        host.ack_scene_presented(2);
        let moved = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Move, 18.0, 5), 0, None);
        let phased = |phase| moved.ui_actions().find_map(|a| match a {
            UiAction::DragWorkspace { tabs, phase: p, .. } if *p == phase => Some(tabs.clone()), _ => None,
        }).unwrap();
        let press = phased(ContactPhase::Down);
        assert!(press.iter().any(|tab| tab.group == retire));
        assert!(moved.ui_actions().any(|action| matches!(action, UiAction::BeginTabDrag { tabs, .. } if Arc::ptr_eq(tabs, &press))));
        let live = phased(ContactPhase::Move);
        assert!(!live.iter().any(|tab| tab.group == retire));
        let next = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Move, 24.0, 6), 0, None);
        assert!(Arc::ptr_eq(&live, &geometry(&next)));
        let up = host.dispatch_pointer_for_scene(contact(ctk::PointerPhase::Up, 24.0, 7), 0, None);
        assert!(Arc::ptr_eq(&live, &geometry(&up)));
    }

    #[test]
    fn dragging_a_tab_slides_it_in_its_strip_for_one_or_many_tabs_while_grip_moves_group() {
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
            .latest_layout().group_grip_transform(multi.id)
            .expect("group transform");
        let tab_drag = |host: &mut WorkspaceHost, group: u32, panel: Panel, at: u64| {
            let tab_rect = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.workspace(*h) {
                Some(super::WorkspacePart::PanelTab { group: g, panel: p, .. }) if g == group && p == panel => Some(*r),
                _ => None,
            }).expect("panel tab hit");
            let tx = host.latest_layout().group_grip_transform(group).expect("group transform");
            let start = [tab_rect.x + tab_rect.width * 0.5, tab_rect.y + tab_rect.height * 0.5];
            assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, at).consumed);
            let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] + 60.0, start[1]], vp, at + 9_000_000);
            let frame = host.build_scene(vp, 1.0, Some(true), at + 9_000_001);
            assert_eq!(frame.scene.transforms.get(tx).unwrap().translation, [0.0, 0.0],
                "dragging the tab of {panel:?} slides the tab, not the whole group");
            assert!(mv.ui_actions().any(|a| matches!(a, UiAction::BeginTabDrag { .. })), "{panel:?} starts a tab slide");
            assert!(mv.ui_actions().any(|a| matches!(a,
                UiAction::DragWorkspace { item: DockItem::Panel { panel: p }, phase: ContactPhase::Move, .. } if *p == panel)));
            let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, start, vp, at + 10_000_000);
        };
        tab_drag(&mut host, multi.id, multi.panels[0], 1_000_000);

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
        assert!(gmv.needs_rebuild);
        let group_frame = host.build_scene(vp, 1.0, Some(true), 40_000_001);
        assert_eq!(group_frame.scene.transforms.get(group_tx).unwrap().translation, [-50.0, 20.0]);

        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::GlassPanel { rect, radii, .. }
                if (rect.width - 7.0).abs() < 0.5 && (rect.height - 7.0).abs() < 0.5 && radii.0.iter().any(|r| *r < 0.0)
        )), "the selected tab keeps a concave foot reaching one unit into the tab and the body");
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-grip-symbolic"
        )));
        let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, gstart, vp, 50_000_000);

        let single = host.resolved_layout().unwrap().groups.iter().find(|g| g.tabs_visible && g.panels.len() == 1).cloned().expect("a group with one tab");
        tab_drag(&mut host, single.id, single.panels[0], 70_000_000);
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
            for a in out.into_ui_actions() {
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
        let handles = ResizeEdge::handles(floating.bounds, floating.corner_radii);
        assert_eq!(handles.len(), 8);

        let expected = |edge: ResizeEdge| match edge {
            ResizeEdge::Left | ResizeEdge::Right => CursorIcon::EwResize,
            ResizeEdge::Top | ResizeEdge::Bottom => CursorIcon::NsResize,
            ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorIcon::NwseResize,
            ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorIcon::NeswResize,
        };

        let gb = floating.bounds;
        for handle in &handles {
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
            assert!(down.ui_actions().any(|a| matches!(
                a,
                UiAction::ResizeFloating { group, edge, phase: ContactPhase::Down, .. }
                    if *group == floating.id && *edge == handle.edge
            )));
            let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, [px, py], vp, 60_000_000);
        }

        let curve = layer_ui::CAPY_CORNER_CURVE;
        let diag = std::f32::consts::FRAC_1_SQRT_2;
        let corners = [
            (ResizeEdge::TopLeft, [gb.x, gb.y], [-1.0_f32, -1.0_f32], floating.corner_radii[0]),
            (ResizeEdge::TopRight, [gb.x + gb.width, gb.y], [1.0, -1.0], floating.corner_radii[1]),
            (ResizeEdge::BottomRight, [gb.x + gb.width, gb.y + gb.height], [1.0, 1.0], floating.corner_radii[2]),
            (ResizeEdge::BottomLeft, [gb.x, gb.y + gb.height], [-1.0, 1.0], floating.corner_radii[3]),
        ];
        for (edge, corner, dir, r) in corners {
            let inset = r * curve.safe_interior_inset();
            let on_curve = [corner[0] - dir[0] * inset, corner[1] - dir[1] * inset];
            for d in [1.0_f32, 3.0, 5.0] {
                let pt = [on_curve[0] + dir[0] * d * diag, on_curve[1] + dir[1] * d * diag];
                let _ = host.pointer_hover(Some(pt), 70_000_000);
                assert_eq!(host.desired_cursor(), expected(edge), "{edge:?} +{d}px cursor");
                let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, vp, 80_000_000);
                assert!(
                    down.ui_actions().any(|a| matches!(
                        a,
                        UiAction::ResizeFloating { group, edge: got, phase: ContactPhase::Down, .. }
                            if *group == floating.id && *got == edge
                    )),
                    "{edge:?} +{d}px hits resize handle"
                );
                let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, pt, vp, 90_000_000);
            }
            let inside = [on_curve[0] - dir[0] * 2.0 * diag, on_curve[1] - dir[1] * 2.0 * diag];
            let _ = host.pointer_hover(Some(inside), 100_000_000);
            assert_ne!(host.desired_cursor(), expected(edge), "{edge:?} -2px stays inside body");
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, inside, vp, 110_000_000);
            assert!(
                !down.ui_actions().any(|a| matches!(a, UiAction::ResizeFloating { .. })),
                "{edge:?} -2px must not start resize"
            );
            let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, inside, vp, 120_000_000);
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
        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, grip_pt, vp, 20_000_000);
        for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
        let released = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(released.clone(), 30_000_000);
        host.build_scene(vp, 1.0, Some(true), 30_000_000);
        let dbl_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip_pt, vp, 80_000_000);
        assert!(!dbl_down.ui_actions().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { collapsed: false, .. } }
        )));
        let dbl = host.pointer_event(ContactPhase::Up, PointerButton::Primary, grip_pt, vp, 90_000_000);
        assert!(dbl.ui_actions().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { collapsed: false, .. } }
        )));
        for action in dbl_down.into_ui_actions().chain(dbl.into_ui_actions()) { session.dispatch(action).unwrap(); }
        let s1 = snap(&mut session, Some(&released), 3);
        assert!(s1.layout_input.resolve(vp).groups.iter().any(|g| g.id == layers_group), "owner expanded requested Layers group");
        host.update_snapshot(s1.clone(), 80_000_000);
        let first = host.build_scene(vp, 1.0, Some(true), 80_000_000);
        assert!(first.animating, "first accepted expansion scene must start motion");
        let mid = host.build_scene(vp, 1.0, Some(true), 180_000_000);
        assert!(mid.animating && host.has_active_transitions());
        let bounds_at = |h: &WorkspaceHost| h.resolved_layout().unwrap().groups.iter()
            .find(|g| g.id == layers_group).expect("expanded Layers group").bounds;
        let partial = bounds_at(&host);
        let resized_viewport = [vp[0] + 160.0, vp[1]];
        let retargeted = host.build_scene(resized_viewport, 1.0, Some(true), 190_000_000);
        assert!(retargeted.animating);
        let continued = bounds_at(&host);
        let settled = host.build_scene(resized_viewport, 1.0, Some(true), 410_000_000);
        assert!(!settled.animating);
        let final_bounds = bounds_at(&host);
        assert!(partial.width > col.bounds.width && partial.width < final_bounds.width);
        assert!((partial.width..final_bounds.width).contains(&continued.width), "a retarget continues from the painted geometry");
        assert_ne!(partial.x, final_bounds.x);

        let mut host_rm = WorkspaceHost::new();
        host_rm.set_reduced_motion(true);
        host_rm.update_snapshot(s0, 0);
        let _ = host_rm.build_scene(vp, 1.0, Some(true), 0);
        host_rm.update_snapshot(s1, 80_000_000);
        let after = host_rm.build_scene(resized_viewport, 1.0, Some(true), 90_000_000);
        assert!(!after.animating);
        assert_eq!(bounds_at(&host_rm), final_bounds);
    }

    #[test]
    fn workspace_preset_controls_camera_readout_paint_hit_and_accessibility() {
        let mut session = make_session();
        for dark in [false, true] {
            let mut host = WorkspaceHost::new();
            host.set_accessibility_active(true);
            host.set_reduced_motion(true);
            let mut previous = None;
            for (index, preset) in [WorkspacePreset::Illustrator, WorkspacePreset::Painter, WorkspacePreset::Photographer].into_iter().enumerate() {
                adopt_preset(&mut session, preset, preset.name());
                let expected = session.state().workspace.layout.canvas_info.visible;
                let next = snap(&mut session, previous.as_deref(), index as u64 + 1);
                previous = Some(next.clone());
                let tick = index as u64 * 1_000_000;
                host.update_snapshot(next, tick);
                let frame = host.build_scene([1440.0, 900.0], 1.0, Some(dark), tick);
                let readout = frame.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.contains('%') && run.text.contains('°') => Some(run),
                    _ => None,
                });
                let accessible = host.build_accessibility_tree().nodes.iter()
                    .any(|(_, node)| node.author_id() == Some("canvas-view-info"));
                assert_eq!((readout.is_some(), host.target_rect(TargetQuery::CanvasViewInfo).is_some(), accessible),
                    (expected, expected, expected), "{preset:?} dark={dark}");
            }
        }
    }

    #[test]
    fn visible_status_pill_matches_canvas_view_info_a11y_rect_opens_zoom_menu_and_stays_idle() {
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
            DrawCmd::TextRun(run) if run.font_weight == 700.0 && run.tabular_nums && run.text.contains('%') && run.text.contains('°')
        )));
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Pen { tool_id: 42 }] {
            host.pointer_hover_with(Some(pill_center), Some(source), Default::default(), 5_000_000);
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{source:?} over status button");
        }

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pill_center, vp, 10_000_000);
        assert!(down.consumed);
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pill_center, vp, 20_000_000);
        assert!(up.ui_actions().next().is_none() && up.needs_rebuild);

        let _ = host.pointer_hover(None, 30_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 30_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 300_000_000);
        let idle = host.build_scene(vp, 1.0, Some(true), 310_000_000);
        assert!(!idle.scene.full_redraw && idle.scene.dirty_rects.is_empty());
    }

    #[test]
    fn tearing_off_a_tab_requests_full_backdrop_cache_and_settles_on_release() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut cur_snap = snap(&mut session, None, seq);
        host.update_snapshot(cur_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        assert!(!host.has_active_drag());

        let mut dispatch = |actions: Vec<UiAction>, t: u64, host: &mut WorkspaceHost| {
            for action in actions {
                let _ = session.dispatch(action);
            }
            seq += 1;
            cur_snap = snap(&mut session, Some(&cur_snap), seq);
            host.update_snapshot(cur_snap.clone(), t);
        };

        let tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).expect("Palettes tab");
        let start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 10_000_000);
        dispatch(down.into_ui_actions().collect(), 10_000_000, &mut host);

        let mid = [720.0, 360.0];
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, mid, vp, 20_000_000);
        dispatch(mv.into_ui_actions().collect(), 20_000_000, &mut host);
        let dragging = host.build_scene(vp, 1.0, Some(true), 20_000_000);
        assert!(host.has_active_drag(), "tearing off a tab must keep workspace drag active");
        assert!(dragging.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. }
        )));

        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, mid, vp, 30_000_000);
        dispatch(up.into_ui_actions().collect(), 30_000_000, &mut host);
        let settled = host.build_scene(vp, 1.0, Some(true), 40_000_000);
        assert!(!host.has_active_drag(), "released torn tab must clear workspace drag");
        assert!(settled.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. }
        )));

        let floating_tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).expect("floating Palettes tab");
        let start2 = [floating_tab.x + floating_tab.width * 0.5, floating_tab.y + floating_tab.height * 0.5];
        let down2 = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start2, vp, 50_000_000);
        dispatch(down2.into_ui_actions().collect(), 50_000_000, &mut host);
        let mv2 = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [880.0, 420.0], vp, 60_000_000);
        dispatch(mv2.into_ui_actions().collect(), 60_000_000, &mut host);
        let redrag = host.build_scene(vp, 1.0, Some(true), 60_000_000);
        assert!(host.has_active_drag(), "re-dragging a floating panel by its tab must keep workspace drag active");
        assert!(redrag.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. }
        )));
    }

    #[test]
    fn every_workspace_draggable_moves_every_frame_without_owner_acks_across_mouse_pen_and_touch() {
        const FRAME: u64 = 16_666_667;
        let vp = [1600.0, 1000.0];
        let send = |host: &mut WorkspaceHost, device: u8, phase: ContactPhase, pos: [f32; 2], at: u64| match device {
            0 => host.pointer_event(phase, PointerButton::Primary, pos, vp, at),
            1 => {
                let p = match phase { ContactPhase::Down => ctk::PointerPhase::Down, ContactPhase::Move => ctk::PointerPhase::Move, ContactPhase::Up => ctk::PointerPhase::Up, ContactPhase::Cancel => ctk::PointerPhase::Cancel };
                host.dispatch_pointer(ctk::PointerEvent::pen(41, p, pos, vp, at))
            }
            _ => host.touch_event(42, phase, pos, vp, at),
        };
        let drag_and_assert = |label: &str, host: &mut WorkspaceHost, device: u8, start: [f32; 2], first_step: [f32; 2], step: [f32; 2], measure: &dyn Fn(&WorkspaceHost) -> [f32; 2]| {
            let mut t = 1_000_000_000u64;
            let _ = send(host, device, ContactPhase::Down, start, t);
            t += FRAME;
            let mut pos = [start[0] + first_step[0], start[1] + first_step[1]];
            let _ = send(host, device, ContactPhase::Move, pos, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let mut prev = measure(host);
            for i in 1..=4 {
                t += FRAME;
                pos = [pos[0] + step[0], pos[1] + step[1]];
                let out = send(host, device, ContactPhase::Move, pos, t);
                assert!(out.needs_rebuild, "{label} move {i} must rebuild");
                let _ = host.build_scene(vp, 1.0, Some(true), t);
                let next = measure(host);
                assert!((next[0] - prev[0]).hypot(next[1] - prev[1]) > 0.5, "{label} froze at move {i}: prev={prev:?} next={next:?}");
                prev = next;
            }
            t += FRAME;
            let _ = send(host, device, ContactPhase::Up, pos, t);
        };

        for (name, device) in [("mouse", 0u8), ("pen", 1), ("touch", 2)] {
            let mut session = make_session();
            let s0 = snap(&mut session, None, 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let resolved = host.resolved_layout().unwrap().clone();
            let color_group = resolved.groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap();
            let divider = resolved.dividers.iter().find(|d| d.band && (d.bounds.x - (color_group.bounds.x + color_group.bounds.width)).abs() <= 2.0).unwrap();
            let div_start = [divider.bounds.x + divider.bounds.width * 0.5, color_group.bounds.y + color_group.bounds.height * 0.5];
            drag_and_assert(&format!("divider-{name}"), &mut host, device, div_start, [8., 0.], [12., 0.], &|h| {
                let g = h.resolved_layout().unwrap().groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap();
                [g.bounds.width, 0.0]
            });

            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
            let grip_start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
            drag_and_assert(&format!("group-grip-{name}"), &mut host, device, grip_start, [-24., 10.], [-18., 8.], &|h| {
                let r = h.target_rect(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
                [r.x, r.y]
            });

            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let palettes_icon = s0.layout.workspace.layout.panel_label_icon(Panel::Palettes, &s0.settings.localization).1;
            let tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).unwrap();
            let tab_start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
            let mut t = 1_000_000_000u64;
            let _ = send(&mut host, device, ContactPhase::Down, tab_start, t);
            t += FRAME;
            let mut tab_pos = [tab_start[0] - 20., tab_start[1]];
            let _ = send(&mut host, device, ContactPhase::Move, tab_pos, t);
            let tab_x = |built: &crate::host::BuiltScene| built.scene.display_list.commands.iter().find_map(|c| match c {
                DrawCmd::Icon { icon, rect, .. } if icon.as_str() == palettes_icon && rect.y >= tab.y - 2. && rect.y <= tab.max_y() + 2. => Some(rect.x),
                _ => None,
            }).expect("palettes tab icon");
            let mut prev_x = tab_x(&host.build_scene(vp, 1.0, Some(true), t));
            for i in 1..=4 {
                t += FRAME;
                tab_pos[0] -= 12.0;
                let out = send(&mut host, device, ContactPhase::Move, tab_pos, t);
                assert!(out.needs_rebuild, "tab-{name} move {i} must rebuild");
                let x = tab_x(&host.build_scene(vp, 1.0, Some(true), t));
                assert!((x - prev_x).abs() > 0.5, "tab-{name} froze without owner acks at move {i}: prev={prev_x} next={x}");
                prev_x = x;
            }
            t += FRAME;
            let _ = send(&mut host, device, ContactPhase::Up, tab_pos, t);

            let mut session = make_session();
            let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
            session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
            let s_col = snap(&mut session, None, 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s_col, 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let rail = host.resolved_layout().unwrap().collapsed[0].grip;
            let rail_start = [rail.x + rail.width * 0.5, rail.y + rail.height * 0.5];
            drag_and_assert(&format!("collapsed-column-{name}"), &mut host, device, rail_start, [-24., 12.], [-16., 8.], &|h| {
                let r = h.target_rect(TargetQuery::Collapsed(Panel::Layers)).unwrap();
                [r.x, r.y]
            });

            let mut session = make_session();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Open }).unwrap();
            let mut s_bs = snap(&mut session, None, 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s_bs.clone(), 0);
            let first = host.build_scene(vp, 1.0, Some(true), 0);
            for action in first.actions { let _ = session.dispatch(action); }
            s_bs = snap(&mut session, Some(&s_bs), 2);
            host.update_snapshot(s_bs.clone(), 1);
            let _ = host.build_scene(vp, 1.0, Some(true), 1);
            let _ = host.build_scene(vp, 1.0, Some(true), 600_000_000);
            let grip_rect = |h: &WorkspaceHost| {
                h.latest_layout().hits.iter().find_map(|(r, hit)| h.latest_layout().parts.with_overlay(*hit, |p| matches!(p, crate::overlays::OverlayPart::Form(f) if f.item == crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Grip) && f.target == layer_ui_kit::components::form::FormTarget::Activate)).unwrap_or(false).then_some(*r)).expect("brush settings grip")
            };
            let bs_grip = grip_rect(&host);
            let grip_pt = [bs_grip.x + 6.0, bs_grip.y + bs_grip.height * 0.5];
            drag_and_assert(&format!("brush-settings-floating-{name}"), &mut host, device, grip_pt, [20., 14.], [18., 12.], &|h| {
                let r = grip_rect(h);
                [r.x, r.y]
            });

            let mut session = make_session();
            let mut host = WorkspaceHost::new();
            let s0_float = snap(&mut session, None, 1);
            host.update_snapshot(s0_float.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let lgrip = host.target_rect(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
            let lstart = [lgrip.x + lgrip.width * 0.5, lgrip.y + lgrip.height * 0.5];
            for (phase, pos, t) in [(ContactPhase::Down, lstart, 1_000_000), (ContactPhase::Move, [760., 460.], 10_000_000), (ContactPhase::Up, [760., 460.], 20_000_000)] {
                for a in host.pointer_event(phase, PointerButton::Primary, pos, vp, t).into_ui_actions() { let _ = session.dispatch(a); }
            }
            let s_float = snap(&mut session, Some(&s0_float), 10);
            host.update_snapshot(s_float, 30_000_000);
            let _ = host.build_scene(vp, 1.0, Some(true), 30_000_000);
            let floating = host.resolved_layout().unwrap().groups.iter().find(|g| g.floating && g.panels.contains(&Panel::Layers)).unwrap().clone();
            let handle = ResizeEdge::handles(floating.bounds, floating.corner_radii).into_iter().find(|h| h.edge == ResizeEdge::Right).unwrap().bounds;
            let h_start = [handle.x + handle.width * 0.5, handle.y + handle.height * 0.5];
            drag_and_assert(&format!("floating-resize-{name}"), &mut host, device, h_start, [12., 0.], [16., 0.], &|h| {
                let g = h.resolved_layout().unwrap().groups.iter().find(|g| g.id == floating.id).unwrap();
                [g.bounds.width, 0.0]
            });
        }

        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        let s_dr = snap(&mut session, None, 1);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s_dr.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let icon = host.target_rect(TargetQuery::Collapsed(Panel::Layers)).unwrap();
        let start = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
        let mut t = 1_000_000_000u64;
        let _ = host.touch_event(51, ContactPhase::Down, start, vp, t);
        t += FRAME;
        let claimed = host.touch_event(51, ContactPhase::Move, [start[0] - 24., start[1]], vp, t);
        for a in claimed.into_ui_actions() { session.dispatch(a).unwrap(); }
        let s_open = snap(&mut session, Some(&s_dr), 2);
        host.update_snapshot(s_open, t);
        let _ = host.build_scene(vp, 1.0, Some(true), t);
        let mut prev_w = host.target_rect(TargetQuery::Drawer).expect("swiping drawer").width;
        for step in 1..=4 {
            t += FRAME;
            let _ = host.touch_event(51, ContactPhase::Move, [start[0] - 24. - step as f32 * 22., start[1]], vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let w = host.target_rect(TargetQuery::Drawer).expect("swiping drawer").width;
            assert!(w > prev_w + 1.0, "drawer swipe froze at step {step}: prev={prev_w} next={w}");
            prev_w = w;
        }
        t += FRAME;
        let _ = host.touch_event(51, ContactPhase::Up, [start[0] - 112., start[1]], vp, t);
        let mut settled_frames = 0usize;
        for _ in 0..8 {
            t += FRAME;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let w = host.target_rect(TargetQuery::Drawer).expect("settling drawer").width;
            if (w - prev_w).abs() > 0.5 { settled_frames += 1; }
            prev_w = w;
        }
        assert!(settled_frames >= 2, "drawer swipe release must settle without owner acks");

        let mut form = layer_ui_kit::components::form::FormHost::<u32>::default();
        form.press_swipe([100., 300.], 240., true, 0, 0);
        let mut prev = 0.0f32;
        for step in 1..=4 {
            let t = step * FRAME;
            assert!(form.drag_swipe([100., 300. + step as f32 * 28.], t, t, false));
            let ctk::PageSwipe::Active { settle, .. } = form.page_swipe() else { panic!("active sheet swipe") };
            let cur = settle.sample(t);
            assert!(cur > prev + 1.0, "sheet swipe froze at step {step}: prev={prev} cur={cur}");
            prev = cur;
        }
        let release_t = 5 * FRAME;
        let up = ctk::PointerEvent::touch(61, ctk::PointerPhase::Up, [100., 412.], [400., 600.], release_t);
        let _ = form.swipe_pointer(&up, false);
        let ctk::PageSwipe::Active { settle, .. } = form.page_swipe() else { panic!("settling sheet swipe") };
        assert!((settle.sample(release_t + 2 * FRAME) - settle.sample(release_t)).abs() > 1.0, "sheet swipe must settle on release without owner acks");
    }

    #[test]
    fn widening_paint_left_column_in_fractional_steps_never_triggers_give_spring_or_mid_drag_glass_settle() {
        let vp = [1440., 1000.];
        for active_tab in [Panel::Color, Panel::Palettes] {
            let mut session = make_session();
            adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
            session.set_viewport(vp, [1440, 1000]).unwrap();
            let initial = snap(&mut session, None, 1);
            let measurements = crate::measure_panel_batch(&initial, vp, 1., false, 1);
            let context = measurements.context.clone();
            session.dispatch(UiAction::MeasurePanels { measurements }).unwrap();
            let color_group = session.layout(vp).groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap().id;
            session.dispatch(UiAction::SelectPanelTab { group: color_group, panel: active_tab }).unwrap();
            for (w, h) in [(242., 430.), (300., 310.), (340., 250.), (280., 360.)] {
                let mut req = session.layout_resolve_input().panel_measurement_requests(vp, &context).unwrap()
                    .into_iter().find(|r| r.identity.panel == Panel::Palettes).unwrap();
                req.width = w;
                let report = layer_ui::PanelMeasurementReport {
                    request: req, context: context.clone(), tab_widths: Some([96., 36.]),
                    body: Some(layer_ui::PanelBodyMeasurement { actual_width: w, content_height: h, scroll: None }),
                };
                session.dispatch(UiAction::MeasurePanels {
                    measurements: layer_ui::PanelMeasurementBatch { context: context.clone(), reports: vec![report] },
                }).unwrap();
            }
            let snapshot = snap(&mut session, Some(&initial), 2);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snapshot, 0);
            host.build_scene(vp, 1., Some(false), 0);
            let group = host.resolved_layout().unwrap().groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap().clone();
            let divider = host.resolved_layout().unwrap().dividers.iter()
                .find(|d| d.band && (d.bounds.x - (group.bounds.x + group.bounds.width)).abs() <= 1.0).unwrap().clone();
            let start = [divider.bounds.x + divider.bounds.width * 0.5, group.bounds.y + group.bounds.height * 0.5];
            let mut t = 16_000_000u64;
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, t);
            for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
            host.build_scene(vp, 1., Some(false), t + 1);
            let mut prev_w = group.bounds.width;
            let mut prev_h = group.bounds.height;
            let mut prev_wheel = host.target_rect(TargetQuery::ColorWheel).map(|r| r.width);
            for step in 1..=140 {
                t += 16_000_000;
                let x = start[0] + step as f32 * 0.37;
                let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [x, start[1]], vp, t);
                for action in mv.into_ui_actions() { session.dispatch(action).unwrap(); }
                let _ = host.build_scene(vp, 1., Some(false), t + 1);
                assert!(!host.workspace().has_size_transition(), "{active_tab:?} step {step}: widening must never trigger GiveMotion or COLUMN_SPRING");
                assert!(host.has_active_drag(), "{active_tab:?} step {step}: widening must keep drag active throughout drag");
                let shown = host.resolved_layout().unwrap().groups.iter().find(|g| g.id == group.id).unwrap().bounds;
                let owner = session.layout(vp).groups.iter().find(|g| g.id == group.id).unwrap().bounds;
                assert_eq!(shown, owner, "{active_tab:?} step {step}: host and owner bounds must match");
                assert!(shown.width >= prev_w, "{active_tab:?} step {step}: width regressed {prev_w} -> {}", shown.width);
                assert!(shown.height >= prev_h, "{active_tab:?} step {step}: height flashed {prev_h} -> {}", shown.height);
                if let (Some(prev), Some(now)) = (prev_wheel, host.target_rect(TargetQuery::ColorWheel).map(|r| r.width)) {
                    assert!(now >= prev, "{active_tab:?} step {step}: wheel width regressed {prev} -> {now}");
                    prev_wheel = Some(now);
                }
                prev_w = shown.width;
                prev_h = shown.height;
            }
            assert!(prev_w > group.bounds.width + 45.0);
            t += 16_000_000;
            let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [start[0] + 140.0 * 0.37, start[1]], vp, t);
            for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
        }
    }

    #[test]
    fn tearing_a_tab_out_leaves_the_remaining_tab_active() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let group = session.state().workspace.layout.panel_group(Panel::Palettes).unwrap();
        let mut host = WorkspaceHost::new();
        let mut cur_snap = snap(&mut session, None, 1);
        host.update_snapshot(cur_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).expect("Palettes tab");
        let start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
        let mut drag_to = |host: &mut WorkspaceHost, phase, point: [f32; 2], seq: u64, t: u64| {
            for action in host.pointer_event(phase, PointerButton::Primary, point, vp, t).into_ui_actions() {
                let _ = session.dispatch(action);
            }
            cur_snap = snap(&mut session, Some(&cur_snap), seq);
            host.update_snapshot(cur_snap.clone(), t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
        };
        drag_to(&mut host, ContactPhase::Down, start, 2, 10_000_000);
        drag_to(&mut host, ContactPhase::Move, [start[0] + 4.0, start[1] + 30.0], 3, 15_000_000);
        assert_eq!(host.dragged_tab(group), Some(Panel::Palettes), "a tab dragged along its strip is drawn as the active tab");
        drag_to(&mut host, ContactPhase::Move, [720.0, 360.0], 4, 20_000_000);
        let remaining = host.resolved_layout().and_then(|layout| layout.groups.iter().find(|g| g.id == group)).expect("the group keeps its other tab");
        assert!(!remaining.panels.contains(&Panel::Palettes), "the torn-out tab left its group");
        assert_eq!(host.dragged_tab(group), None, "once torn out, the group draws its remaining tab {:?} as active", remaining.active);
    }

    #[test]
    fn floating_panel_uses_elevated_blur_at_rest_and_sits_in_front_while_dragged() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut cur_snap = snap(&mut session, None, seq);
        host.update_snapshot(cur_snap.clone(), 0);
        let initial = host.build_scene(vp, 1.0, Some(true), 0);
        assert_eq!(initial.scene.display_list.blur_levels, cur_snap.settings.palette_for(layer_ui::Theme::Dark).glass.blur.levels);
        assert_eq!(initial.scene.display_list.blur_offset, cur_snap.settings.palette_for(layer_ui::Theme::Dark).glass.blur.offset);

        let mut dispatch = |actions: Vec<UiAction>, t: u64, host: &mut WorkspaceHost| {
            for action in actions {
                let _ = session.dispatch(action);
            }
            seq += 1;
            cur_snap = snap(&mut session, Some(&cur_snap), seq);
            host.update_snapshot(cur_snap.clone(), t);
        };

        let tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).expect("Palettes tab");
        let start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 10_000_000);
        dispatch(down.into_ui_actions().collect(), 10_000_000, &mut host);
        let mid = [720.0, 360.0];
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, mid, vp, 20_000_000);
        dispatch(mv.into_ui_actions().collect(), 20_000_000, &mut host);
        let dragging = host.build_scene(vp, 1.0, Some(true), 20_000_000);
        let next = [mid[0] + 6.0, mid[1] + 4.0];
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, next, vp, 36_000_000);
        dispatch(mv.into_ui_actions().collect(), 36_000_000, &mut host);
        let dragged_further = host.build_scene(vp, 1.0, Some(true), 36_000_000);

        let surface_root = |t: &ctk_scene::TransformTree, mut id: ctk_scene::TransformId| {
            while let Some(parent) = t.get(id).and_then(|n| n.parent).filter(|&p| p != ctk_scene::TransformId::ROOT && p != id) {
                id = parent;
            }
            id
        };
        let beneath_dragged = |scene: &ctk_scene::SceneTransaction| {
            let commands = &scene.display_list.commands;
            let first = commands
                .iter()
                .position(|cmd| matches!(cmd, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. }))
                .expect("dragged floating panel must emit ElevatedBlur");
            let root = surface_root(&scene.transforms, commands[first].transform());
            let split = commands[..first].iter().rposition(|cmd| surface_root(&scene.transforms, cmd.transform()) != root).map_or(0, |i| i + 1);
            let last_still = commands
                .iter()
                .rposition(|cmd| matches!(cmd, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::CanvasBlur, .. }))
                .expect("workspace must have canvas glass beneath dragged panel");
            assert!(first > last_still, "dragged panel ({first}) must sit in front of base UI ({last_still})");
            assert!(
                !commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. }) && surface_root(&scene.transforms, cmd.transform()) != root),
                "only the dragged floating panel is elevated while it moves",
            );
            let placed: Vec<_> = commands[..split].iter().map(|cmd| (cmd.clone(), scene.transforms.world_offset(cmd.transform()))).collect();
            placed
        };
        assert_eq!(
            beneath_dragged(&dragging.scene),
            beneath_dragged(&dragged_further.scene),
            "dragging a floating panel over still UI must leave everything beneath it unchanged so its blurred backdrop stays cached",
        );

        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, next, vp, 40_000_000);
        dispatch(up.into_ui_actions().collect(), 40_000_000, &mut host);
        let settled = host.build_scene(vp, 1.0, Some(true), 50_000_000);
        let elevated_bounds = settled
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. } => {
                    Some(cmd.world_bounds(&settled.scene.transforms))
                }
                _ => None,
            })
            .expect("resting floating panel must emit ElevatedBlur");
        assert!(elevated_bounds.width > 0.0 && elevated_bounds.height > 0.0);
    }

    #[test]
    fn column_drawer_tab_drag_keeps_drawer_elevated_and_readout_resize_uses_measured_bounds() {
        let mut session = make_session();
        let vp = [1400., 900.];
        session.set_viewport(vp, [1400, 900]).unwrap();
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut cur_snap = snap(&mut session, None, seq);
        let layout = cur_snap.layout.workspace.layout.clone();
        let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
        for action in [
            CustomizationAction::SetColumnDrawers { column, drawers: true },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] {
            session.dispatch(UiAction::Customize { action }).unwrap();
        }
        seq += 1;
        cur_snap = snap(&mut session, Some(&cur_snap), seq);
        host.update_snapshot(cur_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let icon = host.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("collapsed Layers icon");
        let click = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, click, vp, 10_000_000);
        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, click, vp, 20_000_000);
        for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
        seq += 1;
        cur_snap = snap(&mut session, Some(&cur_snap), seq);
        host.update_snapshot(cur_snap.clone(), 20_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 20_000_000);
        let settled = host.build_scene(vp, 1.0, Some(true), 2_000_000_000);
        let drawer_rect = settled.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. } => Some(cmd.world_bounds(&settled.scene.transforms)),
            _ => None,
        }).expect("settled column drawer must paint ElevatedBlur");
        assert!(drawer_rect.width > 0.0 && drawer_rect.height > 0.0);

        let tab = host.target_rect(TargetQuery::Tab(Panel::Layers)).expect("drawer Layers tab");
        let start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 2_010_000_000);
        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
        let moved = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] - 28.0, start[1]], vp, 2_020_000_000);
        for a in moved.into_ui_actions() { session.dispatch(a).unwrap(); }
        seq += 1;
        cur_snap = snap(&mut session, Some(&cur_snap), seq);
        host.update_snapshot(cur_snap.clone(), 2_020_000_000);
        let dragging = host.build_scene(vp, 1.0, Some(true), 2_020_000_000);
        assert!(host.has_active_drag(), "dragging a tab in a settled column drawer must keep drag active");
        assert!(
            dragging.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::ElevatedBlur, .. })),
            "dragging a tab in a settled column drawer keeps drawer glass ElevatedBlur"
        );
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [start[0] - 28.0, start[1]], vp, 2_030_000_000);
        for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
        seq += 1;
        cur_snap = snap(&mut session, Some(&cur_snap), seq);
        host.update_snapshot(cur_snap.clone(), 2_030_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 3_000_000_000);

        let mut base_snap = (*cur_snap).clone();
        Arc::make_mut(&mut base_snap.camera).zoom = 0.99;
        host.update_snapshot(Arc::new(base_snap.clone()), 3_010_000_000);
        let pill_before = host.build_scene(vp, 1.0, Some(true), 3_010_000_000);
        let pill_rect = host.target_rect(TargetQuery::CanvasViewInfo).expect("camera view info pill");
        let has_pill_glass = |built: &crate::BuiltScene, rect: ctk_scene::Rect| {
            built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::CanvasBlur, .. })
                && !cmd.world_bounds(&built.scene.transforms).intersect(rect).is_empty())
        };
        assert!(has_pill_glass(&pill_before, pill_rect), "steady 99% readout emits CanvasBlur glass");

        let mut next_snap = base_snap;
        Arc::make_mut(&mut next_snap.camera).zoom = 1.0;
        host.update_snapshot(Arc::new(next_snap.clone()), 3_020_000_000);
        let discrete = host.build_scene(vp, 1.0, Some(true), 3_020_000_000);
        let pill_after = host.target_rect(TargetQuery::CanvasViewInfo).expect("camera view info pill at 100%");
        assert_ne!(pill_rect.width, pill_after.width, "99% -> 100% must change measured readout width");
        assert!(has_pill_glass(&discrete, pill_after), "discrete readout width change updates CanvasBlur bounds");

        let mut hold_snap = next_snap;
        Arc::make_mut(&mut hold_snap.camera).zoom = 0.99;
        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [pill_after.x + 4.0, pill_after.y + 4.0], vp, 3_025_000_000);
        host.update_snapshot(Arc::new(hold_snap), 3_030_000_000);
        let held_resized = host.build_scene(vp, 1.0, Some(true), 3_030_000_000);
        let pill_held = host.target_rect(TargetQuery::CanvasViewInfo).expect("held 99% pill");
        assert_eq!(pill_held.width, pill_rect.width, "held 99% pill returns to measured 99% width");
        assert!(has_pill_glass(&held_resized, pill_held), "held readout keeps CanvasBlur glass");
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [pill_after.x + 4.0, pill_after.y + 4.0], vp, 3_035_000_000);
        let steady_after = host.build_scene(vp, 1.0, Some(true), 3_040_000_000);
        assert!(has_pill_glass(&steady_after, pill_held), "readout keeps CanvasBlur glass on release");
    }

    #[test]
    fn navigator_and_histogram_keep_motion_standins_through_drag_resize_release_and_settle() {
        use layer_ui::WorkspacePreset;
        use layer_ui_kit::components::charts::{NAVIGATOR_STAND_IN_TEXTURE_ID, NAVIGATOR_TEXTURE_ID};

        let vp = [1600.0, 1000.0];
        let has_tex = |built: &crate::BuiltScene, id: u64| {
            built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Image { texture_id, .. } if *texture_id == id))
        };

        let mut session = make_session();
        adopt_preset(&mut session, WorkspacePreset::Illustrator, "builtin:workspace:illustrator");
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut cur = snap(&mut session, None, seq);
        host.update_snapshot(cur.clone(), 0);
        let rest_nav = host.build_scene(vp, 1.0, Some(true), 0);
        let nav_group = cur.layout.workspace.layout.panel_group(Panel::Navigator).expect("Navigator group in Illustrator");
        assert!(has_tex(&rest_nav, NAVIGATOR_TEXTURE_ID), "resting Navigator paints live overview");
        assert!(rest_nav.panels.navigator_overviews.iter().all(|o| !o.is_stand_in()), "resting Navigator overview is live");

        let edge = host.target_rect(TargetQuery::RightColumnEdge).expect("right column edge");
        let start = [edge.x + edge.width * 0.5, edge.y + edge.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 10_000_000);
        for a in down.into_ui_actions() { let _ = session.dispatch(a); }
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] - 48.0, start[1]], vp, 26_000_000);
        for a in mv.into_ui_actions() { let _ = session.dispatch(a); }
        let dragging_nav = host.build_scene(vp, 1.0, Some(true), 26_000_000);
        assert!(has_tex(&dragging_nav, NAVIGATOR_STAND_IN_TEXTURE_ID) && !has_tex(&dragging_nav, NAVIGATOR_TEXTURE_ID), "divider drag keeps Navigator stand-in active");
        assert!(dragging_nav.panels.navigator_overviews.iter().all(|o| o.is_stand_in()), "divider drag marks Navigator overview as stand-in");

        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [start[0] - 48.0, start[1]], vp, 42_000_000);
        let released_nav = host.build_scene(vp, 1.0, Some(true), 42_000_000);
        assert!(has_tex(&released_nav, NAVIGATOR_TEXTURE_ID), "releasing divider restores live Navigator before owner ack");
        assert!(released_nav.panels.navigator_overviews.iter().all(|o| !o.is_stand_in()));
        for a in up.into_ui_actions() { let _ = session.dispatch(a); }
        seq += 1;
        cur = snap(&mut session, Some(&cur), seq);
        host.update_snapshot(cur.clone(), 58_000_000);
        let settled_nav = host.build_scene(vp, 1.0, Some(true), 58_000_000);
        assert!(has_tex(&settled_nav, NAVIGATOR_TEXTURE_ID), "settled Navigator paints live overview");
        assert!(settled_nav.panels.navigator_overviews.iter().all(|o| !o.is_stand_in()));

        let nav_placement = host.resolved_layout().unwrap().groups.iter().find(|g| g.id == nav_group).unwrap().clone();
        assert!(!host.workspace().group_content_moving(&nav_placement, &cur, [0., 0.], false, false));
        assert!(host.workspace().group_content_moving(&nav_placement, &cur, [0., 0.], false, true));
        assert!(host.workspace().group_content_moving(&nav_placement, &cur, [8., 0.], true, false));

        let mut photo = make_session();
        adopt_preset(&mut photo, WorkspacePreset::Photographer, "builtin:workspace:photographer");
        let wf_group = photo.state().workspace.layout.panel_group(Panel::Waveform).expect("Waveform group in Photographer");
        photo.dispatch(UiAction::SelectPanelTab { group: wf_group, panel: Panel::Waveform }).unwrap();
        let make_wf_data = |pixels: u64| {
            let mut h = layer_core::color::histogram::Histogram::new(layer_core::color::DocumentColor::default());
            h.pixels = pixels;
            h.waveform = Some(layer_core::color::histogram::Waveform {
                counts: vec![1; layer_core::color::histogram::Waveform::WORDS],
            });
            Arc::new(h)
        };
        let mut photo_host = WorkspaceHost::new();
        let mut pseq = 1u64;
        let mut psnap = snap(&mut photo, None, pseq);
        let mut s1 = (*psnap).clone();
        Arc::make_mut(&mut s1.histograms).waveform.data = Some(make_wf_data(10));
        photo_host.update_snapshot(Arc::new(s1), 0);
        let prime_wf = photo_host.build_scene(vp, 1.0, Some(true), 0);
        let rev1 = prime_wf.panels.waveform_request.as_ref().and_then(|r| r.live()).expect("prime waveform request").revision;
        let stale_wf_tex = 0x5746_0001u64;
        photo_host.set_waveform_texture(rev1, stale_wf_tex, 256, 128);
        assert!(ctk::async_results::take_invalidation(), "registering active waveform texture succeeds");

        pseq += 1;
        psnap = snap(&mut photo, Some(&psnap), pseq);
        let mut s2 = (*psnap).clone();
        Arc::make_mut(&mut s2.histograms).waveform.data = Some(make_wf_data(20));
        let psnap2 = Arc::new(s2);
        photo_host.update_snapshot(psnap2.clone(), 5_000_000);
        let rest_wf = photo_host.build_scene(vp, 1.0, Some(true), 5_000_000);
        assert!(!has_tex(&rest_wf, stale_wf_tex), "resting Waveform ignores stale stand-in texture");
        assert!(rest_wf.panels.waveform_request.as_ref().is_some_and(|r| !r.is_stand_in()));

        let p_edge = photo_host.target_rect(TargetQuery::RightColumnEdge).expect("Photographer right column edge");
        let p_start = [p_edge.x + p_edge.width * 0.5, p_edge.y + p_edge.height * 0.5];
        let p_down = photo_host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 10_000_000);
        for a in p_down.into_ui_actions() { let _ = photo.dispatch(a); }
        let p_mv = photo_host.pointer_event(ContactPhase::Move, PointerButton::Primary, [p_start[0] - 40.0, p_start[1]], vp, 26_000_000);
        for a in p_mv.into_ui_actions() { let _ = photo.dispatch(a); }
        let drag_wf = photo_host.build_scene(vp, 1.0, Some(true), 26_000_000);
        assert!(has_tex(&drag_wf, stale_wf_tex), "divider drag shows cached Waveform stand-in texture");
        assert!(drag_wf.panels.waveform_request.as_ref().is_some_and(|r| r.is_stand_in()));

        let p_up = photo_host.pointer_event(ContactPhase::Up, PointerButton::Primary, [p_start[0] - 40.0, p_start[1]], vp, 42_000_000);
        let rel_wf = photo_host.build_scene(vp, 1.0, Some(true), 42_000_000);
        assert!(!has_tex(&rel_wf, stale_wf_tex), "divider release drops Waveform stand-in before owner ack");
        assert!(rel_wf.panels.waveform_request.as_ref().is_some_and(|r| !r.is_stand_in()));
        for a in p_up.into_ui_actions() { let _ = photo.dispatch(a); }
        pseq += 1;
        psnap = snap(&mut photo, Some(&psnap), pseq);
        let mut s3 = (*psnap).clone();
        Arc::make_mut(&mut s3.histograms).waveform.data = Some(make_wf_data(20));
        photo_host.update_snapshot(Arc::new(s3), 58_000_000);
        let settling_wf = photo_host.build_scene(vp, 1.0, Some(true), 58_000_000);
        if photo_host.workspace().has_size_transition() {
            assert!(has_tex(&settling_wf, stale_wf_tex), "active size transition keeps Waveform stand-in");
            assert!(settling_wf.panels.waveform_request.as_ref().is_some_and(|r| r.is_stand_in()));
        }
        let settled_wf = photo_host.build_scene(vp, 1.0, Some(true), 600_000_000);
        assert!(!photo_host.workspace().has_size_transition(), "Waveform size transition settled");
        assert!(!has_tex(&settled_wf, stale_wf_tex), "settled Waveform stays on live texture");
        assert!(settled_wf.panels.waveform_request.as_ref().is_some_and(|r| !r.is_stand_in()));

        let b_interaction = layer_ui_kit::components::bubble::BubbleInteraction::default();
        let make_placement = |id, lifted, homing, displaced| layer_ui::BubblePlacement {
            id,
            center: [400.0, 400.0],
            lifted,
            homing,
            displaced,
        };
        assert!(!b_interaction.card_content_moving(7, &[make_placement(7, false, false, false)], false));
        assert!(b_interaction.card_content_moving(7, &[make_placement(7, true, false, false)], false));
        assert!(b_interaction.card_content_moving(7, &[make_placement(7, false, true, false)], false));
        assert!(b_interaction.card_content_moving(7, &[make_placement(7, false, false, true)], false));
        assert!(b_interaction.card_content_moving(7, &[make_placement(7, false, false, false)], true));
    }

    #[test]
    fn tablet_paint_omits_top_toolbar_divider_hit_and_reaches_over_the_canvas_for_every_finger_mode() {
        use super::WorkspacePart;
        use ctk::pointer::ContentGestureRegion;
        use layer_ui::Axis;
        let vp = [1280., 800.];
        let mut session = crate::tests::test_session_with_preset(Platform::Ios, [1280, 800], WorkspacePreset::Illustrator);
        session.set_device_class(layer_ui::DeviceClass::Tablet);
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Ios);
        let s1 = crate::tests::snap_from(&mut session, None, 1);
        assert!(s1.finger_drawing());
        host.update_snapshot(s1.clone(), 1);
        host.build_scene(vp, 1.0, Some(false), 1);

        let resolved = host.resolved_layout().unwrap();
        let top_div = resolved.dividers.iter().find(|d| d.band && d.axis == Axis::Vertical).unwrap();
        assert!(top_div.fixed);
        let top_mid = [top_div.bounds.x + top_div.bounds.width * 0.5, top_div.bounds.y + top_div.bounds.height * 0.5];
        let layout_tree = host.latest_layout();
        assert!(
            !layout_tree.hits.iter().any(|(_, hit)| matches!(layout_tree.parts.workspace(*hit), Some(WorkspacePart::Divider { id, .. }) if id == top_div.id)),
            "fixed top toolbar band divider must not emit a divider hit or resize cursor"
        );
        assert_eq!(layout_tree.content_revision([772., 90.]), None);

        let layers = resolved.groups.iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds;
        let layers_div = resolved.dividers.iter().find(|d| d.axis == Axis::Horizontal && (d.bounds.x + d.bounds.width - layers.x).abs() < 0.5).unwrap();
        let layers_mid = [layers_div.bounds.x + layers_div.bounds.width * 0.5, layers_div.bounds.y + layers_div.bounds.height * 0.5];
        let near_layers = [layers_div.bounds.x - 20., 400.];
        assert!(resolved.work_area.contains(near_layers[0], near_layers[1]));
        let drawing = layout_tree.content_revision(near_layers);
        assert!(drawing.is_some(), "a drawing finger can start a swipe beside the Layers column");
        assert!(layout_tree.content_revision([layers.x + 12., 400.]).is_some(), "panel side still reaches the Layers column edge while finger drawing");

        host.pointer_hover(Some(top_mid), 10_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        host.pointer_hover(Some(layers_mid), 20_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::ColResize);

        session.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(
                    layer_ui::FingerDrawing::ALL.iter().position(|m| *m == layer_ui::FingerDrawing::MoveCanvas).unwrap() as u32,
                ),
            },
        }).unwrap();
        let s2 = crate::tests::snap_from(&mut session, Some(&s1), 2);
        assert!(!s2.finger_drawing());
        host.update_snapshot(s2, 2);
        host.build_scene(vp, 1.0, Some(false), 2);
        let navigating = host.latest_layout().content_revision(near_layers);
        assert!(navigating.is_some() && navigating != drawing, "a grab shown under one finger mode is stale under another");
        assert_eq!(host.latest_layout().content_revision([772., 90.]), None, "top toolbar band remains fixed even when navigating");
    }

    #[test]
    fn inactive_dock_and_drawer_tabs_invalidate_hover_honoring_needs_rebuild_and_support_a11y_selection() {
        use super::WorkspacePart;
        use ctk_scene::Rect;
        use layer_ui::CustomizationAction;
        let vp = [1600.0, 1000.0];
        let has_hover_glass = |scene: &crate::BuiltScene, tx: ctk_scene::TransformId, tab_rect: Rect| {
            scene.scene.display_list.commands.iter().any(|cmd| matches!(
                *cmd,
                DrawCmd::GlassPanel { rect, tint, transform, contrast: Some(contrast), .. }
                    if transform == tx && rect == tab_rect && contrast.step.is_some() && tint[3] > 0.0
            ))
        };

        for dark in [false, true] {
            let mut session = make_session();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            host.set_accessibility_active(true);
            let initial = snap(&mut session, None, 1);
            host.update_snapshot(initial.clone(), 0);
            let mut seq = 1u64;
            let mut scene = host.build_scene(vp, 1.0, Some(dark), 0);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);

            let resolved = host.resolved_layout().unwrap();
            let canvas_pt = [
                resolved.work_area.x + resolved.work_area.width * 0.5,
                resolved.work_area.y + resolved.work_area.height * 0.5,
            ];
            let multi = resolved.groups.iter().find(|g| g.tabs_visible && g.panels.len() > 1).unwrap().clone();
            let tx = host.latest_layout().group_grip_transform(multi.id).unwrap();
            let inactive = multi.panels.iter().copied().find(|&p| p != multi.active).unwrap();
            let tab_rect = host.target_rect(TargetQuery::Tab(inactive)).unwrap();
            let tab_pt = [tab_rect.x + tab_rect.width * 0.5, tab_rect.y + tab_rect.height * 0.5];

            let over_canvas = host.pointer_hover(Some(canvas_pt), 10_000_000);
            if over_canvas.needs_rebuild {
                seq += 1;
                scene = host.build_scene(vp, 1.0, Some(dark), 10_000_000);
                host.record_submitted_scene(seq);
                host.ack_scene_presented(seq);
            }
            assert!(!has_hover_glass(&scene, tx, tab_rect), "dark={dark}: rest dock tab has no hover glass");

            let enter = host.pointer_hover(Some(tab_pt), 20_000_000);
            assert!(enter.needs_rebuild, "dark={dark}: canvas -> inactive dock tab must request rebuild");
            seq += 1;
            scene = host.build_scene(vp, 1.0, Some(dark), 20_000_000);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            assert!(has_hover_glass(&scene, tx, tab_rect), "dark={dark}: hovered inactive dock tab paints hover glass");

            let leave = host.pointer_hover(Some(canvas_pt), 30_000_000);
            assert!(leave.needs_rebuild, "dark={dark}: inactive dock tab -> canvas must request rebuild");
            seq += 1;
            scene = host.build_scene(vp, 1.0, Some(dark), 30_000_000);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            assert!(!has_hover_glass(&scene, tx, tab_rect), "dark={dark}: leaving dock tab clears hover glass");

            let active_rect = host.target_rect(TargetQuery::Tab(multi.active)).unwrap();
            let active_pt = [active_rect.x + active_rect.width * 0.5, active_rect.y + active_rect.height * 0.5];
            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, active_pt, vp, 40_000_000);
            if down.needs_rebuild {
                seq += 1;
                let _ = host.build_scene(vp, 1.0, Some(dark), 40_000_000);
                host.record_submitted_scene(seq);
                host.ack_scene_presented(seq);
            }
            let up_over_tab = host.pointer_event(ContactPhase::Up, PointerButton::Primary, tab_pt, vp, 50_000_000);
            if up_over_tab.needs_rebuild {
                seq += 1;
                let _ = host.build_scene(vp, 1.0, Some(dark), 50_000_000);
                host.record_submitted_scene(seq);
                host.ack_scene_presented(seq);
            }
            let reconciled = host.presented_hover(
                Some((tab_pt, ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::KeyModifiers::default())),
                55_000_000,
            );
            assert!(reconciled.needs_rebuild, "dark={dark}: presented hover over inactive dock tab after release must request rebuild");
            seq += 1;
            scene = host.build_scene(vp, 1.0, Some(dark), 55_000_000);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            assert!(has_hover_glass(&scene, tx, tab_rect), "dark={dark}: releasing over inactive dock tab hovers it");

            let tab_node = super::a11y::panel_tab_node_id(multi.id, inactive);
            let select = host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: tab_node,
                data: None,
            }, 60_000_000);
            assert!(select.ui_actions().any(|a| *a == UiAction::SelectPanelTab { group: multi.id, panel: inactive }),
                "dark={dark}: accessible Click selects inactive dock tab");

            let press_tab = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tab_pt, vp, 70_000_000);
            assert!(press_tab.consumed && host.has_pointer_capture());
            let mut switched = (*initial).clone();
            let layout = std::sync::Arc::make_mut(&mut switched.layout);
            layout.workspace_id = Some(format!("{}-next", layout.workspace_id.as_deref().unwrap_or("")));
            host.update_snapshot(std::sync::Arc::new(switched), 80_000_000);
            assert!(!host.has_pointer_capture(), "dark={dark}: switching workspace cancels captured dock tab");
        }

        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        host.set_accessibility_active(true);
        let init_snap = snap(&mut session, None, 1);
        host.update_snapshot(init_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let multi = host.resolved_layout().unwrap().groups.iter()
            .find(|g| g.tabs_visible && g.panels.len() >= 2).cloned().unwrap();
        let (first_panel, second_panel) = (multi.panels[0], multi.panels[1]);
        let before_cols = session.state().workspace.layout.collapsed.len();
        session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed { group: multi.id, collapsed: true },
        }).unwrap();
        let col_id = session.state().workspace.layout.collapsed[before_cols].root;
        session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers { column: col_id, drawers: true },
        }).unwrap();
        session.dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group: multi.id, panel: first_panel },
        }).unwrap();
        let opened = snap(&mut session, Some(&init_snap), 2);
        session.dispatch(crate::drawers::measure_column_drawers_action(&opened, vp)).unwrap();
        let s0 = snap(&mut session, Some(&opened), 3);
        host.update_snapshot(s0, 10_000_000);
        let mut seq = 1u64;
        let mut scene = host.build_scene(vp, 1.0, Some(true), 400_000_000);
        host.record_submitted_scene(seq);
        host.ack_scene_presented(seq);

        let resolved = host.resolved_layout().unwrap();
        let canvas_pt = [
            resolved.work_area.x + resolved.work_area.width * 0.5,
            resolved.work_area.y + resolved.work_area.height * 0.5,
        ];
        let (tab_rect, tx) = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.workspace(*h) {
            Some(WorkspacePart::PanelTab { group, panel, transform_id, .. }) if group == multi.id && panel == second_panel => Some((*r, transform_id)),
            _ => None,
        }).expect("inactive drawer tab hit");
        let tab_pt = [tab_rect.x + tab_rect.width * 0.5, tab_rect.y + tab_rect.height * 0.5];

        let has_drawer_hover_fill = |scene: &crate::BuiltScene, tx: ctk_scene::TransformId, tab_rect: Rect| {
            scene.scene.display_list.commands.iter().any(|cmd| matches!(
                *cmd,
                DrawCmd::QuadSdf { rect, fill, transform, .. }
                    if transform == tx && rect == tab_rect && fill[3] > 0.0
            ))
        };

        let over_canvas = host.pointer_hover(Some(canvas_pt), 410_000_000);
        if over_canvas.needs_rebuild {
            seq += 1;
            scene = host.build_scene(vp, 1.0, Some(true), 410_000_000);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
        }
        assert!(!has_drawer_hover_fill(&scene, tx, tab_rect), "rest drawer tab has no hover fill");

        let enter = host.pointer_hover(Some(tab_pt), 420_000_000);
        assert!(enter.needs_rebuild, "canvas -> inactive drawer tab must request rebuild");
        seq += 1;
        scene = host.build_scene(vp, 1.0, Some(true), 420_000_000);
        host.record_submitted_scene(seq);
        host.ack_scene_presented(seq);
        assert!(has_drawer_hover_fill(&scene, tx, tab_rect), "hovered inactive drawer tab paints hover fill");

        let leave = host.pointer_hover(Some(canvas_pt), 430_000_000);
        assert!(leave.needs_rebuild, "inactive drawer tab -> canvas must request rebuild");
        seq += 1;
        scene = host.build_scene(vp, 1.0, Some(true), 430_000_000);
        host.record_submitted_scene(seq);
        host.ack_scene_presented(seq);
        assert!(!has_drawer_hover_fill(&scene, tx, tab_rect), "leaving drawer tab clears hover fill");

        let drawer_tab_node = super::a11y::panel_tab_node_id(multi.id, second_panel);
        let select = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: drawer_tab_node,
            data: None,
        }, 440_000_000);
        assert!(select.ui_actions().any(|a| *a == UiAction::SelectPanelTab { group: multi.id, panel: second_panel }),
            "accessible Click selects inactive drawer tab");
    }
}
