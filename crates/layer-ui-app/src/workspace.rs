use std::hash::{Hash, Hasher};

use accesskit::{Action, Node, NodeId, Rect as AkRect, Role};
use layer_ui::{
    Axis, Bounds, CollapsedColumnPlacement, ContactPhase, CustomizationAction, DockItem,
    DockLayout, DrawerDismissal, Edge, GroupPlacement, MessageId, Panel, ResizeEdge,
    ResolvedLayout, TabHit, ToolbarControl, UiAction, UiSnapshot, WorkspaceDragPresentation,
};
use ctk_scene::{
    ClipId, ClipNode, Color, DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind,
    TextAlign, TransformId,
};
use ctk::a11y::{ak_rect, labeled_button};
use ctk::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, Effect, EventResponse, PointerEvent, PointerPhase,
    StillBackdropRect,
};
pub use ctk::concentric_window_radii;

use crate::a11y;
use crate::hit::{ComponentKey, HitTarget};
use crate::host::{CapyCtx, DirectGestureBinding, HostState};
use crate::inventory::PanelInventory;
use crate::panel_ctx::{PanelA11y, PanelContentContext, PanelRenderOutput};
use crate::panels::AppMsg;
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::glass::GlassSurfaceId;
use crate::retained::{CHROME_DEP_LOCALIZATION, SubtreeBuilder, bounds_bits, rect_bits};
use crate::theme::{CapyTokens, bounds_to_rect, rect_to_bounds};

#[derive(Clone, Debug)]
enum WorkspaceChromeDrag {
    Divider {
        id: u32,
        current: [f32; 2],
        optimistic_layout: DockLayout,
        release_pending_seq: Option<u64>,
    },
    WorkspaceItem {
        item: DockItem,
        group_id: Option<u32>,
        transform_id: Option<TransformId>,
        origin: [f32; 2],
        current: [f32; 2],
        frozen_tabs: Vec<TabHit>,
        tab_clip: Option<Bounds>,
        started_tab_drag: bool,
        release_pending_seq: Option<u64>,
    },
    FloatingResize {
        group: u32,
        edge: ResizeEdge,
        origin: [f32; 2],
        current: [f32; 2],
        start_bounds: Bounds,
        release_pending_seq: Option<u64>,
    },
}

impl WorkspaceChromeDrag {
    fn release_pending_seq(&self) -> Option<u64> {
        match self {
            Self::Divider { release_pending_seq, .. }
            | Self::WorkspaceItem { release_pending_seq, .. }
            | Self::FloatingResize { release_pending_seq, .. } => *release_pending_seq,
        }
    }

    fn is_released(&self) -> bool { self.release_pending_seq().is_some() }

    fn optimistic_floating_bounds(&self, group_id: u32) -> Option<Bounds> {
        let Self::FloatingResize { group, edge, origin, current, start_bounds, .. } = self else {
            return None;
        };
        if *group != group_id { return None; }
        let (dx, dy) = (current[0] - origin[0], current[1] - origin[1]);
        let mut b = *start_bounds;
        let (min_w, min_h) = (layer_ui::TOOL_PANEL_MIN_WIDTH, 80.0_f32);
        match edge {
            ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft => {
                let new_w = (b.width - dx).max(min_w);
                b.x += b.width - new_w;
                b.width = new_w;
            }
            ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight => {
                b.width = (b.width + dx).max(min_w);
            }
            _ => {}
        }
        match edge {
            ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight => {
                let new_h = (b.height - dy).max(min_h);
                b.y += b.height - new_h;
                b.height = new_h;
            }
            ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight => {
                b.height = (b.height + dy).max(min_h);
            }
            _ => {}
        }
        Some(b)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceClickTarget {
    Divider(u32),
    Group(u32),
}

#[derive(Clone, Copy, Debug)]
struct WorkspaceClickMemory {
    target: WorkspaceClickTarget,
    time_ns: u64,
    pos: [f32; 2],
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    drag: Option<WorkspaceChromeDrag>,
    last_click: Option<WorkspaceClickMemory>,
}

impl WorkspaceController {
    pub fn new() -> Self { Self::default() }

    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        match &self.drag {
            Some(WorkspaceChromeDrag::Divider { optimistic_layout, .. }) => Some(optimistic_layout),
            _ => None,
        }
    }

    pub fn has_active_interaction(&self) -> bool { self.drag.is_some() }

    pub(crate) fn sync_drag_transform(&mut self, property_nodes: &ScenePropertyNodes) {
        if let Some(WorkspaceChromeDrag::WorkspaceItem { group_id: Some(gid), transform_id, .. }) = self.drag.as_mut() {
            *transform_id = property_nodes.group_transform(*gid);
        }
    }

    pub(crate) fn ordered_group_ids(&self, resolved: &ResolvedLayout, drag_pres: Option<&WorkspaceDragPresentation>) -> Vec<u32> {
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
        match drag {
            WorkspaceChromeDrag::WorkspaceItem { transform_id: Some(tx), origin, .. } => {
                Some(DirectGestureBinding::Translate {
                    transforms: vec![*tx], origin: *origin, base_offset: [0.0, 0.0],
                    axis_mask: [1.0, 1.0], clamp_min: [-1.0e6, -1.0e6], clamp_max: [1.0e6, 1.0e6],
                })
            }
            WorkspaceChromeDrag::Divider { id, current, .. } => {
                let resolved = resolved?;
                let div = resolved.dividers.iter().find(|d| d.id == *id)?;
                let mut transforms = Vec::new();
                let axis_mask = if div.axis == Axis::Horizontal {
                    let right_x = div.bounds.x + div.bounds.width;
                    for g in &resolved.groups {
                        let overlaps_y = g.bounds.y < div.bounds.y + div.bounds.height + 16.0
                            && g.bounds.y + g.bounds.height > div.bounds.y - 16.0;
                        if overlaps_y && (g.bounds.x - right_x).abs() <= 20.0
                            && let Some(tx) = property_nodes.group_transform(g.id)
                        {
                            transforms.push(tx);
                        }
                    }
                    if transforms.is_empty() {
                        for g in &resolved.groups {
                            let overlaps_y = g.bounds.y < div.bounds.y + div.bounds.height + 16.0
                                && g.bounds.y + g.bounds.height > div.bounds.y - 16.0;
                            if overlaps_y && ((g.bounds.x + g.bounds.width) - div.bounds.x).abs() <= 20.0
                                && let Some(tx) = property_nodes.group_transform(g.id)
                            {
                                transforms.push(tx);
                            }
                        }
                    }
                    [1.0, 0.0]
                } else {
                    let bottom_y = div.bounds.y + div.bounds.height;
                    for g in &resolved.groups {
                        let overlaps_x = g.bounds.x < div.bounds.x + div.bounds.width + 16.0
                            && g.bounds.x + g.bounds.width > div.bounds.x - 16.0;
                        if overlaps_x && (g.bounds.y - bottom_y).abs() <= 20.0
                            && let Some(tx) = property_nodes.group_transform(g.id)
                        {
                            transforms.push(tx);
                        }
                    }
                    [0.0, 1.0]
                };
                (!transforms.is_empty()).then_some(DirectGestureBinding::Translate {
                    transforms, origin: *current, base_offset: [0.0, 0.0],
                    axis_mask, clamp_min: [-120.0, -120.0], clamp_max: [120.0, 120.0],
                })
            }
            WorkspaceChromeDrag::FloatingResize { group, edge, current, .. } => {
                let tx = property_nodes.group_transform(*group)?;
                let axis_mask = match edge {
                    ResizeEdge::Left | ResizeEdge::BottomLeft => [1.0, 0.0],
                    ResizeEdge::Top | ResizeEdge::TopRight => [0.0, 1.0],
                    ResizeEdge::TopLeft => [1.0, 1.0],
                    ResizeEdge::Right | ResizeEdge::Bottom | ResizeEdge::BottomRight => return None,
                };
                Some(DirectGestureBinding::Translate {
                    transforms: vec![tx], origin: *current, base_offset: [0.0, 0.0],
                    axis_mask, clamp_min: [-120.0, -120.0], clamp_max: [120.0, 120.0],
                })
            }
            _ => None,
        }
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> (bool, Option<TransformId>) {
        if !self.drag.as_ref().and_then(WorkspaceChromeDrag::release_pending_seq).is_some_and(|seq| acked_action_seq >= seq) {
            return (false, None);
        }
        let tx = match self.drag.take() {
            Some(WorkspaceChromeDrag::WorkspaceItem { transform_id, .. }) => transform_id,
            _ => None,
        };
        (true, tx)
    }

    fn is_double_click(&mut self, target: WorkspaceClickTarget, pos: [f32; 2], now_ns: u64) -> bool {
        let same = self.last_click.is_some_and(|prev| {
            prev.target == target
                && now_ns.saturating_sub(prev.time_ns) <= DEFAULT_DOUBLE_CLICK_NS
                && (pos[0] - prev.pos[0]).hypot(pos[1] - prev.pos[1]) <= DEFAULT_DOUBLE_CLICK_DIST
        });
        self.last_click = (!same).then_some(WorkspaceClickMemory { target, time_ns: now_ns, pos });
        same
    }

    pub(crate) fn handle_pointer_in(state: &mut HostState, event: &PointerEvent, hit: Option<&HitTarget>) -> EventResponse<AppMsg> {
        let group_tabs = &state.group_tabs;
        let all_tabs = || -> Vec<TabHit> {
            group_tabs.values().flat_map(|(tabs, _)| tabs.iter().cloned()).collect()
        };

        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::Divider { id, .. }) => {
                    if state.workspace.is_double_click(WorkspaceClickTarget::Divider(*id), event.pos, event.now_ns) {
                        return EventResponse::action(AppMsg::Ui(UiAction::ResetColumnWidth { id: *id, viewport: event.viewport }));
                    }
                    let Some(mut optimistic_layout) = state.snapshot.as_deref().map(|s| s.layout.workspace.layout.clone()) else {
                        return EventResponse::consumed();
                    };
                    let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                    if let Some(res) = state.resolved.as_ref() {
                        for g in &res.groups { state.glass.mark_moving(GlassSurfaceId::Group(g.id)); }
                    }
                    state.workspace.drag = Some(WorkspaceChromeDrag::Divider {
                        id: *id, current: event.pos, optimistic_layout, release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                        id: *id, phase: ContactPhase::Down, position: event.pos, viewport: event.viewport,
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::GroupGrip { group, transform_id, .. }) => {
                    if state.workspace.is_double_click(WorkspaceClickTarget::Group(*group), event.pos, event.now_ns) {
                        return EventResponse::action(AppMsg::Ui(UiAction::DoubleClickPanelHandle { group: *group, viewport: event.viewport }));
                    }
                    let tx = state.property_nodes.group_transform(*group).or(Some(*transform_id));
                    let (frozen_tabs, tab_clip) = group_tabs.get(group).cloned().map(|(t, c)| (t, Some(c))).unwrap_or_default();
                    let item = DockItem::Group { group: *group };
                    state.glass.mark_moving(GlassSurfaceId::Group(*group));
                    state.workspace.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item, group_id: Some(*group), transform_id: tx, origin: event.pos, current: event.pos,
                        frozen_tabs, tab_clip, started_tab_drag: false, release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                        item, phase: ContactPhase::Down, position: event.pos, viewport: event.viewport, tabs: all_tabs(),
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::PanelTab { group, panel, tab_clip, transform_id, .. }) => {
                    let tx = state.property_nodes.group_transform(*group).or(Some(*transform_id));
                    let frozen_tabs = group_tabs.get(group).map_or_else(Vec::new, |(t, _)| t.clone());
                    let item = DockItem::Panel { panel: *panel };
                    state.glass.mark_moving(GlassSurfaceId::Group(*group));
                    state.workspace.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item, group_id: Some(*group), transform_id: tx, origin: event.pos, current: event.pos,
                        frozen_tabs, tab_clip: Some(*tab_clip), started_tab_drag: false, release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::SelectPanelTab { group: *group, panel: *panel }))
                        .with_msg(AppMsg::Ui(UiAction::DragWorkspace {
                            item, phase: ContactPhase::Down, position: event.pos, viewport: event.viewport, tabs: all_tabs(),
                        }))
                        .with_capture()
                        .with_glass_changed()
                }
                Some(HitTarget::FloatingResize { group, edge }) => {
                    let start_bounds = state.resolved.as_ref()
                        .and_then(|r| r.groups.iter().find(|g| g.id == *group))
                        .map_or_default(|g| g.bounds);
                    state.glass.mark_moving(GlassSurfaceId::Group(*group));
                    state.workspace.drag = Some(WorkspaceChromeDrag::FloatingResize {
                        group: *group, edge: *edge, origin: event.pos, current: event.pos,
                        start_bounds, release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                        group: *group, edge: *edge, phase: ContactPhase::Down, position: event.pos, viewport: event.viewport,
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::CollapsedColumnGrip { column, transform_id }) => {
                    let tx = state.property_nodes.collapsed_column_transform(*column).or(Some(*transform_id));
                    let item = DockItem::Column { column: *column };
                    state.glass.mark_moving(GlassSurfaceId::CollapsedColumn(*column));
                    state.workspace.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item, group_id: None, transform_id: tx, origin: event.pos, current: event.pos,
                        frozen_tabs: Vec::new(), tab_clip: None, started_tab_drag: false, release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                        item, phase: ContactPhase::Down, position: event.pos, viewport: event.viewport, tabs: Vec::new(),
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::CollapsedColumnIcon { group, panel, .. }) => EventResponse::action(AppMsg::Ui(UiAction::Customize {
                    action: CustomizationAction::ToggleColumnDrawer { group: *group, panel: *panel },
                })),
                Some(HitTarget::DrawerBackdrop) => EventResponse::action(AppMsg::Ui(UiAction::Customize {
                    action: CustomizationAction::CloseExpanded,
                })),
                Some(HitTarget::GroupBody { .. } | HitTarget::CollapsedColumnBody { .. } | HitTarget::DrawerBody { .. }) => {
                    EventResponse::consumed()
                }
                _ => EventResponse::default(),
            },
            PointerPhase::Move => {
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return EventResponse::default();
                };
                match drag {
                    WorkspaceChromeDrag::Divider { id, current, optimistic_layout, .. } => {
                        *current = event.pos;
                        let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                        EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                            id: *id, phase: ContactPhase::Move, position: event.pos, viewport: event.viewport,
                        }))
                    }
                    WorkspaceChromeDrag::WorkspaceItem { item, transform_id, origin, current, frozen_tabs, tab_clip, started_tab_drag, .. } => {
                        *current = event.pos;
                        let delta = [event.pos[0] - origin[0], event.pos[1] - origin[1]];
                        let mut resp = EventResponse::consumed().with_rebuild();
                        if matches!(item, DockItem::Panel { .. }) && !*started_tab_drag && delta[0].hypot(delta[1]) >= 4.0 {
                            if let Some(clip) = *tab_clip {
                                resp.messages.push(AppMsg::Ui(UiAction::BeginTabDrag { tabs: frozen_tabs.clone(), clip }));
                                *started_tab_drag = true;
                            }
                        }
                        resp.messages.push(AppMsg::Ui(UiAction::DragWorkspace {
                            item: *item, phase: ContactPhase::Move, position: event.pos, viewport: event.viewport, tabs: all_tabs(),
                        }));
                        resp.effects.extend(transform_id.map(|tx| Effect::OverrideTransform(tx, delta)));
                        resp
                    }
                    WorkspaceChromeDrag::FloatingResize { group, edge, current, .. } => {
                        *current = event.pos;
                        EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                            group: *group, edge: *edge, phase: ContactPhase::Move, position: event.pos, viewport: event.viewport,
                        }))
                    }
                }
            }
            PointerPhase::Up => {
                let Some(drag) = state.workspace.drag.as_mut().filter(|d| !d.is_released()) else {
                    return EventResponse::default();
                };
                let seq = state.next_action_seq;
                state.next_action_seq += 1;
                match drag {
                    WorkspaceChromeDrag::Divider { id, current, optimistic_layout, release_pending_seq } => {
                        *current = event.pos;
                        let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                            id: *id, phase: ContactPhase::Up, position: event.pos, viewport: event.viewport,
                        }))
                        .with_release()
                        .with_glass_changed()
                    }
                    WorkspaceChromeDrag::WorkspaceItem { item, transform_id, current, release_pending_seq, .. } => {
                        *current = event.pos;
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                            item: *item, phase: ContactPhase::Up, position: event.pos, viewport: event.viewport, tabs: all_tabs(),
                        }))
                        .with_release()
                        .with_clear_override_opt(*transform_id)
                        .with_glass_changed()
                    }
                    WorkspaceChromeDrag::FloatingResize { group, edge, current, release_pending_seq, .. } => {
                        *current = event.pos;
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                            group: *group, edge: *edge, phase: ContactPhase::Up, position: event.pos, viewport: event.viewport,
                        }))
                        .with_release()
                        .with_glass_changed()
                    }
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => state.workspace.cancel_interaction(event),
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> EventResponse<AppMsg> {
        let Some(drag) = self.drag.take() else { return EventResponse::default(); };
        match drag {
            WorkspaceChromeDrag::Divider { id, .. } => EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                id, phase: ContactPhase::Cancel, position: event.pos, viewport: event.viewport,
            }))
            .with_release()
            .with_glass_changed(),
            WorkspaceChromeDrag::WorkspaceItem { item, transform_id, frozen_tabs, .. } => {
                EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                    item, phase: ContactPhase::Cancel, position: event.pos, viewport: event.viewport, tabs: frozen_tabs,
                }))
                .with_release()
                .with_clear_override_opt(transform_id)
                .with_glass_changed()
            }
            WorkspaceChromeDrag::FloatingResize { group, edge, .. } => {
                EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                    group, edge, phase: ContactPhase::Cancel, position: event.pos, viewport: event.viewport,
                }))
                .with_release()
                .with_glass_changed()
            }
        }
    }
}

fn is_group_dragged(group_id: u32, drag_pres: Option<&WorkspaceDragPresentation>, active_drag: Option<&WorkspaceChromeDrag>) -> bool {
    if let Some(drag_group) = drag_pres.and_then(|d| d.group.as_ref()) {
        return drag_group.id == group_id;
    }
    matches!(active_drag, Some(WorkspaceChromeDrag::WorkspaceItem { item: DockItem::Group { .. }, group_id: Some(gid), .. }) if *gid == group_id)
}

fn collect_bridge_rects(ctx: &CapyCtx<'_>) -> Vec<(Rect, GlassMode, bool)> {
    let Some(resolved) = ctx.frame().resolved else { return Vec::new(); };
    let glass = &ctx.state().glass;
    let mut out = Vec::new();
    for (col_id, _, bridge) in resolved.panel_bridges() {
        let width = bridge.width();
        if width <= 0.5 { continue; }
        let x = match bridge.direction {
            Edge::Right => bridge.anchor.x + bridge.anchor.width,
            Edge::Left => bridge.plane,
            _ => continue,
        };
        let rect = Rect::new(x, bridge.anchor.y, width, bridge.anchor.height);
        if rect.is_empty() { continue; }
        let sid = GlassSurfaceId::CollapsedColumn(col_id);
        out.push((rect, glass.mode_for(sid), glass.include_in_canvas_backdrops(sid)));
    }
    out
}

pub(crate) fn bridges_visible(ctx: &CapyCtx<'_>) -> bool { !collect_bridge_rects(ctx).is_empty() }

pub(crate) fn bridges_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let f = ctx.frame();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (rect, mode, include_in_backdrops) in collect_bridge_rects(ctx) {
        rect_bits(rect).hash(&mut h);
        std::mem::discriminant(&mode).hash(&mut h);
        include_in_backdrops.hash(&mut h);
    }
    f.zen_effect.hash(&mut h);
    f.colors_fp.hash(&mut h);
    h.finish()
}

pub(crate) fn build_bridges(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let f = ctx.frame();
    let mut union_bounds = Rect::ZERO;
    for (rect, mode, include_in_backdrops) in collect_bridge_rects(ctx) {
        union_bounds = union_bounds.union(rect);
        out.content_damage_base.push(rect);
        if include_in_backdrops {
            out.still_backdrops.push(StillBackdropRect { rect, radii: Radii::ZERO });
        }
        out.list.push(DrawCmd::GlassPanel {
            rect, radii: Radii::ZERO, tint: f.tokens.color.surface.0, border_color: [0.0; 4],
            border_width: 0.0, mode, transform: TransformId::ROOT, clip: None, effect: f.zen_effect,
        });
    }
    out.base_rect = union_bounds;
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
    if rect.is_empty() { return None; }
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let sid = GlassSurfaceId::CollapsedColumn(column.id);
    let glass = &ctx.state().glass;
    let mode = if zen_mode { GlassMode::MovingOwnsBlur } else { glass.mode_for(sid) };
    let include_in_backdrops = !zen_mode && glass.include_in_canvas_backdrops(sid);
    let radii = concentric_window_radii(rect, Radii(column.corner_radii), f.viewport, f.chrome.outer_corner_radius);
    Some(ResolvedCollapsedFrame { snapshot, column, rect, radii, zen_mode, mode, include_in_backdrops })
}

fn collapsed_column_items_fingerprint(snapshot: &UiSnapshot, column: &CollapsedColumnPlacement) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    column.id.hash(&mut h);
    for group in &column.groups {
        group.group.hash(&mut h);
        bounds_bits(group.divider).hash(&mut h);
        for icon in &group.icons {
            icon.panel.hash(&mut h);
            bounds_bits(icon.bounds).hash(&mut h);
            icon.corner_radii.map(f32::to_bits).hash(&mut h);
            let open = snapshot.customization.column_drawers.iter().any(|d| {
                matches!(d.anchor, layer_ui::DrawerAnchor::Column { column: c, group: g, origin } if c == column.id && g == group.group && origin == icon.panel)
            });
            open.hash(&mut h);
        }
    }
    h.finish()
}

fn collapsed_icon_base_seq(resolved: &ResolvedLayout, column_id: u32) -> u64 {
    resolved
        .collapsed
        .iter()
        .take_while(|c| c.id != column_id)
        .filter(|c| !bounds_to_rect(c.bounds).is_empty())
        .flat_map(|c| c.groups.iter().flat_map(|g| g.icons.iter()))
        .filter(|ic| !bounds_to_rect(ic.bounds).is_empty())
        .count() as u64
}

pub(crate) fn collapsed_column_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    resolve_collapsed_frame(ctx, id).is_some()
}

pub(crate) fn collapsed_column_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return 0; };
    let (f, s) = (ctx.frame(), ctx.state());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bounds_bits(cf.column.bounds).hash(&mut h);
    bounds_bits(cf.column.content).hash(&mut h);
    bounds_bits(cf.column.grip).hash(&mut h);
    cf.radii.0.map(f32::to_bits).hash(&mut h);
    collapsed_column_items_fingerprint(cf.snapshot, cf.column).hash(&mut h);
    f.resolved.map(|r| collapsed_icon_base_seq(r, id)).hash(&mut h);
    s.generations.stamp(CHROME_DEP_LOCALIZATION).hash(&mut h);
    std::mem::discriminant(&cf.mode).hash(&mut h);
    cf.include_in_backdrops.hash(&mut h);
    cf.zen_mode.hash(&mut h);
    f.zen_effect.hash(&mut h);
    f.colors_fp.hash(&mut h);
    h.finish()
}

pub(crate) fn build_collapsed_column(id: u32, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let Some(cf) = resolve_collapsed_frame(ctx, id) else { return; };
    let (f, s) = (ctx.frame(), ctx.state());
    let (colors, theme, column) = (&f.tokens.color, &f.tokens, cf.column);
    let tx = s.allocator.id_for(PropertyTarget::CollapsedColumn(column.id));
    out.set_root_transform(tx);
    out.push_glass_surface(cf.rect, cf.radii, ShapeKind::Squircle, theme.capy_color.source_glass.0, colors.border.0, theme.border.standard, false, cf.mode, cf.include_in_backdrops, theme, tx, f.zen_effect);

    if !cf.zen_mode {
        out.hits.push(cf.rect, true, None, HitTarget::CollapsedColumnBody { column: column.id, transform_id: tx });
    }
    let clip = out.clips.push(ClipNode { parent: None, rect: bounds_to_rect(column.content), radii: cf.radii, transform: tx });
    let mut icon_seq = f.resolved.map_or(0, |r| collapsed_icon_base_seq(r, column.id));

    for group in &column.groups {
        let div = bounds_to_rect(group.divider);
        if !div.is_empty() {
            out.push_quad(div, Radii::ZERO, ShapeKind::Squircle, colors.divider.0, [0.0; 4], 0.0, tx, Some(clip), f.zen_effect);
        }
        for icon in &group.icons {
            let ir = bounds_to_rect(icon.bounds);
            if ir.is_empty() { continue; }
            let open = cf.snapshot.customization.column_drawers.iter().any(|d| {
                matches!(d.anchor, layer_ui::DrawerAnchor::Column { column: c, group: g, origin } if c == column.id && g == group.group && origin == icon.panel)
            });
            if open {
                out.push_quad(ir, Radii(icon.corner_radii), ShapeKind::Squircle, colors.selection.0, colors.accent.0, theme.border.standard, tx, Some(clip), f.zen_effect);
            }
            let glyph_sz = theme.icon.md.min(ir.width - theme.spacing.md).max(theme.icon.xs);
            out.push_icon(
                Rect::new(ir.x + (ir.width - glyph_sz) * 0.5, ir.y + (ir.height - glyph_sz) * 0.5, glyph_sz, glyph_sz),
                icon.panel.icon(), if open { colors.accent.0 } else { colors.text.0 }, tx, Some(clip), f.zen_effect,
            );
            if !cf.zen_mode {
                out.hits.push(ir, true, None, HitTarget::CollapsedColumnIcon { column: column.id, group: group.group, panel: icon.panel });
                let cid = NodeId(a11y::COLUMN_ICON_BASE + icon_seq);
                icon_seq += 1;
                out.push_a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), cid, || {
                    labeled_button(
                        format!("column-icon-{}", a11y::panel_slug(icon.panel)),
                        icon.panel.localized_label(&cf.snapshot.settings.localization).as_ref(),
                        ir,
                    )
                });
            }
        }
    }
    out.stamp_owner(ComponentKey::CollapsedColumn(column.id));

    let grip_rect = bounds_to_rect(column.grip);
    if !grip_rect.is_empty() {
        paint_grip_dots(grip_rect, GripDotsStyle { axis: Axis::Horizontal, color: colors.secondary_text.0, tx, clip: None, effect: f.zen_effect }, theme, &mut out.list);
        if !cf.zen_mode {
            out.hits.push(grip_rect, true, None, HitTarget::CollapsedColumnGrip { column: column.id, transform_id: tx });
            out.stamp_owner(ComponentKey::Workspace);
        }
    }
    out.base_rect = cf.rect;
}

pub(crate) fn handle_collapsed_column_pointer(hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down { return EventResponse::ignored(); }
    match hit {
        Some(HitTarget::CollapsedColumnIcon { group, panel, .. }) => EventResponse::action(AppMsg::Ui(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group: *group, panel: *panel },
        })),
        Some(HitTarget::CollapsedColumnBody { .. }) => EventResponse::consumed(),
        _ => EventResponse::ignored(),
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
    let active_drag = s.workspace.drag.as_ref();

    let effect = if group.zen_kept { EffectId::ROOT } else { f.zen_effect };
    let interactive = !zen_mode || group.zen_kept;
    let mut base_bounds = group.bounds;
    let mut translation = [0.0_f32, 0.0_f32];
    let mut elevated = group.floating;

    if let Some(opt_bounds) = active_drag.and_then(|d| d.optimistic_floating_bounds(group.id)) {
        base_bounds = opt_bounds;
        elevated = true;
    } else if let Some(WorkspaceChromeDrag::WorkspaceItem { item: DockItem::Group { .. }, group_id: Some(gid), origin, current, .. }) = active_drag && *gid == group.id {
        translation = [current[0] - origin[0], current[1] - origin[1]];
        if let Some(pos) = drag_pres.and_then(|d| d.group.as_ref()).filter(|p| p.id == group.id) {
            base_bounds.width = pos.bounds.width;
            base_bounds.height = pos.bounds.height;
        }
        elevated = true;
    } else if let Some(pos) = drag_pres.and_then(|d| d.group.as_ref()).filter(|p| p.id == group.id) {
        translation = [pos.bounds.x - base_bounds.x, pos.bounds.y - base_bounds.y];
        base_bounds.width = pos.bounds.width;
        base_bounds.height = pos.bounds.height;
        elevated = true;
    }

    let rect = bounds_to_rect(base_bounds);
    if rect.is_empty() { return None; }

    let surface_id = GlassSurfaceId::Group(group.id);
    let moving_now = (elevated && (translation[0].abs() > 0.1 || translation[1].abs() > 0.1))
        || matches!(active_drag, Some(WorkspaceChromeDrag::Divider { .. }))
        || (zen_mode && !group.zen_kept);
    let glass_mode = if moving_now { GlassMode::MovingOwnsBlur } else { s.glass.mode_for(surface_id) };
    let include_in_backdrops = !moving_now && s.glass.include_in_canvas_backdrops(surface_id);
    let radii = concentric_window_radii(rect.translate(translation[0], translation[1]), Radii(group.corner_radii), f.viewport, f.chrome.outer_corner_radius);

    Some(ResolvedGroupFrame {
        snapshot, layout, group, rect, radii, translation, elevated,
        glass_mode, include_in_backdrops, effect, interactive, drag_pres,
    })
}

fn hash_toolbar_control(control: ToolbarControl, h: &mut impl Hasher) {
    std::mem::discriminant(&control).hash(h);
    match control {
        ToolbarControl::ToolSlot { slot } => std::mem::discriminant(&slot).hash(h),
        ToolbarControl::Command { command } => std::mem::discriminant(&command).hash(h),
        ToolbarControl::Brush { id } => id.hash(h),
        ToolbarControl::Size { tenths } => tenths.hash(h),
        ToolbarControl::ToolOptions { style } => (style.text, style.sliders).hash(h),
        ToolbarControl::Panel { panel } => panel.hash(h),
        ToolbarControl::Color | ToolbarControl::ColorPicker | ToolbarControl::BrushSizeSlider
        | ToolbarControl::BrushStrengthSlider | ToolbarControl::Divider => {}
    }
}

fn hash_group_tiles(layout: &DockLayout, group: &GroupPlacement, h: &mut impl Hasher) {
    let Some(tile_layout) = group.tiles.as_ref() else { false.hash(h); return; };
    let Ok(config) = layout.panel(group.active) else { false.hash(h); return; };
    true.hash(h);
    tile_layout.presentation.tile_corner_radius.to_bits().hash(h);
    tile_layout.presentation.tile_icon_size.hash(h);
    tile_layout.grip.map(bounds_bits).hash(h);
    for (t, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
        t.id.hash(h);
        hash_toolbar_control(t.control, h);
        bounds_bits(*tb).hash(h);
    }
}

fn hash_tab_drag(group_id: u32, translation: [f32; 2], drag_pres: Option<&WorkspaceDragPresentation>, h: &mut impl Hasher) {
    let Some(td) = drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group_id) else {
        false.hash(h);
        return;
    };
    true.hash(h);
    td.panel.hash(h);
    bounds_bits(td.preview.bounds).hash(h);
    translation.map(f32::to_bits).hash(h);
    for o in &td.preview.offsets {
        o.index.hash(h);
        o.x.to_bits().hash(h);
    }
}

fn group_tab_base_seq(resolved: &ResolvedLayout, group_id: u32) -> u64 {
    resolved
        .groups
        .iter()
        .take_while(|g| g.id != group_id)
        .map(|g| g.panels.len() as u64)
        .sum()
}

pub(crate) struct GroupComponent {
    pub(crate) id: u32,
    pub(crate) panel_output: PanelRenderOutput,
    pub(crate) group_tabs: Option<(Vec<TabHit>, Bounds)>,
    pub(crate) inventory: Option<PanelInventory>,
}

impl GroupComponent {
    pub(crate) fn new(id: u32) -> Self {
        Self { id, panel_output: PanelRenderOutput::default(), group_tabs: None, inventory: None }
    }

    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool { resolve_group_frame(ctx, self.id).is_some() }

    pub(crate) fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        resolve_group_frame(ctx, self.id).map_or([0.0, 0.0], |gf| gf.translation)
    }

    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return 0; };
        let (f, s) = (ctx.frame(), ctx.state());
        let active_panel = gf.group.active;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rect_bits(gf.rect).hash(&mut h);
        gf.radii.0.map(f32::to_bits).hash(&mut h);
        active_panel.hash(&mut h);
        gf.group.panels.hash(&mut h);
        gf.group.tabs_visible.hash(&mut h);
        for p in &gf.group.tab_presentations { (p.show_icon, p.show_name).hash(&mut h); }
        std::mem::discriminant(&gf.group.axis).hash(&mut h);
        gf.group.floating.hash(&mut h);
        gf.elevated.hash(&mut h);
        gf.group.zen_kept.hash(&mut h);
        gf.interactive.hash(&mut h);
        gf.group.footer_grip.map(bounds_bits).hash(&mut h);
        for rh in &gf.group.resize_handles {
            std::mem::discriminant(&rh.edge).hash(&mut h);
            bounds_bits(rh.bounds).hash(&mut h);
        }
        hash_group_tiles(gf.layout, gf.group, &mut h);
        f.resolved.map(|r| group_tab_base_seq(r, gf.group.id)).hash(&mut h);
        s.generations.stamp(CHROME_DEP_LOCALIZATION).hash(&mut h);
        s.generations.deps_fingerprint(s.panels.deps(active_panel)).hash(&mut h);
        s.panels.state_revision(active_panel).hash(&mut h);
        (active_panel == Panel::Color).then_some(f.panel_input.optimistic_sdr).flatten()
            .map(|r| [r.exposure.to_bits(), r.headroom.to_bits()]).hash(&mut h);
        std::mem::discriminant(&gf.glass_mode).hash(&mut h);
        gf.include_in_backdrops.hash(&mut h);
        gf.effect.hash(&mut h);
        hash_tab_drag(gf.group.id, gf.translation, gf.drag_pres, &mut h);
        f.scale.to_bits().hash(&mut h);
        f.colors_fp.hash(&mut h);
        (f.want_inventory || self.inventory.is_some()).hash(&mut h);
        h.finish()
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        self.panel_output = PanelRenderOutput::default();
        self.group_tabs = None;
        self.inventory = None;
        let Some(gf) = resolve_group_frame(ctx, self.id) else { return; };
        let (f, s) = (ctx.frame(), ctx.state());
        let (colors, theme) = (&f.tokens.color, &f.tokens);
        let tx = s.allocator.id_for(PropertyTarget::Group(gf.group.id));
        out.set_root_transform(tx);
        out.push_glass_surface(gf.rect, gf.radii, ShapeKind::Squircle, colors.surface.0, colors.border.0, theme.border.standard, gf.elevated, gf.glass_mode, gf.include_in_backdrops, theme, tx, gf.effect);

        let group_node_id = NodeId(a11y::PANEL_GROUP_BASE + u64::from(gf.group.id));
        let tablist_id = NodeId(a11y::PANEL_TABLIST_OFFSET + u64::from(gf.group.id));
        let loc = &gf.snapshot.settings.localization;
        let tabbar_ak = AkRect::new(
            f64::from(gf.rect.x),
            f64::from(gf.rect.y),
            f64::from(gf.rect.x + gf.rect.width),
            f64::from(gf.rect.y + 28.0),
        );
        out.push_a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), group_node_id, || {
            let mut region = Node::new(Role::Group);
            region.set_author_id(format!("workspace-group-{}", gf.group.id));
            region.set_label(gf.group.active.localized_label(loc).as_ref());
            region.set_bounds(ak_rect(gf.rect));
            region
        });

        let base_tab_seq = f.resolved.map_or(0, |r| group_tab_base_seq(r, gf.group.id));
        let tab_h = if gf.group.tabs_visible { theme.tab_bar_height } else { 0.0 };
        let body_rect = Rect::new(gf.rect.x, gf.rect.y + tab_h, gf.rect.width, (gf.rect.height - tab_h).max(0.0));

        let group_clip = out.clips.push(ClipNode { parent: None, rect: gf.rect, radii: gf.radii, transform: tx });
        if gf.interactive {
            out.hits.push(gf.rect, true, None, HitTarget::GroupBody { group: gf.group.id, panel: gf.group.active, transform_id: tx });
            out.stamp_owner(ComponentKey::Group(gf.group.id));
        }

        let mut tab_grip_rect: Option<Rect> = None;
        let mut tab_rects_opt: Option<Vec<Rect>> = None;
        if gf.group.tabs_visible {
            let (tabs_meta, grip_rect, tab_rects) = paint_group_tabs(ctx, &gf, tx, group_clip, out);
            self.group_tabs = Some(tabs_meta);
            tab_grip_rect = Some(grip_rect);
            tab_rects_opt = Some(tab_rects);
            out.stamp_owner(ComponentKey::Workspace);
        }

        let grip_a11y_rect = if !gf.interactive {
            None
        } else if let Some(gr) = tab_grip_rect {
            Some(gr)
        } else if body_rect.width >= 4.0
            && body_rect.height >= 4.0
            && gf.layout.panel(gf.group.active).is_ok()
            && let Some(grip) = gf.group.tiles.as_ref().and_then(|t| t.grip)
            && !Rect::new(body_rect.x + grip.x, body_rect.y + grip.y, grip.width, grip.height).is_empty()
        {
            Some(Rect::new(body_rect.x + grip.x, body_rect.y + grip.y, grip.width, grip.height))
        } else {
            gf.group.footer_grip.and_then(|fg| {
                let r = Rect::new(body_rect.x + fg.x, body_rect.y + fg.y, fg.width, fg.height);
                (!r.is_empty()).then_some(r)
            })
        };
        if let Some(grip_r) = grip_a11y_rect {
            let grip_id = NodeId(a11y::GROUP_GRIP_BASE + u64::from(gf.group.id));
            out.push_a11y(Some(group_node_id), grip_id, || {
                let mut grip = Node::new(Role::Button);
                grip.set_author_id(format!("group-grip-{}", gf.group.id));
                grip.set_label(loc.text(MessageId::DOCUMENTS_DELIVERY_MOVE_GROUP).as_ref());
                grip.set_bounds(ak_rect(grip_r));
                grip.add_action(Action::Focus);
                grip
            });
        }

        if out.declares_a11y() {
            let mut tab_ids = Vec::with_capacity(gf.group.panels.len());
            for (idx, &panel) in gf.group.panels.iter().enumerate() {
                let tid = NodeId(a11y::PANEL_TAB_BASE + base_tab_seq + idx as u64);
                let bounds = tab_rects_opt
                    .as_ref()
                    .filter(|_| gf.interactive)
                    .and_then(|rects| rects.get(idx))
                    .map_or(tabbar_ak, |r| ak_rect(*r));
                out.push_a11y(None, tid, || {
                    a11y::labeled_tab(format!("panel-tab-{}", a11y::panel_slug(panel)), panel.localized_label(loc).as_ref(), bounds)
                });
                tab_ids.push(tid);
            }
            if !tab_ids.is_empty() {
                out.push_a11y(Some(group_node_id), tablist_id, || {
                    let mut tablist = Node::new(Role::TabList);
                    tablist.set_label(format!("{} Tabs", gf.group.active.localized_label(loc)));
                    tablist.set_bounds(tabbar_ak);
                    tablist.set_children(tab_ids);
                    tablist
                });
            }
        }

        let mut panel_inv = f.want_inventory.then(|| PanelInventory::new(format!("{:?}", gf.group.active), gf.rect));
        let mut panel_ctx = PanelContentContext {
            panel: gf.group.active,
            snapshot: gf.snapshot,
            colors,
            theme,
            tx,
            clip: group_clip,
            effect: gf.effect,
            interactive: gf.interactive,
            optimistic_sdr: f.panel_input.optimistic_sdr,
            panel_scroll_offset: 0.0,
            slider_overrides: Vec::new(),
            allocator: &s.allocator,
            out,
            a11y: PanelA11y::group(gf.group),
            scroll_bindings: &mut self.panel_output.scroll_bindings,
            slider_bindings: &mut self.panel_output.slider_bindings,
            requested_thumbnails: &mut self.panel_output.requested_thumbnails,
            layer_row_transforms: &mut self.panel_output.layer_row_transforms,
            navigator_overviews: &mut self.panel_output.navigator_overviews,
            inline_rename_rect: &mut self.panel_output.inline_rename_rect,
            inventory: panel_inv.as_mut(),
            visible_clip: body_rect,
            active_scroll_y: 0.0,
        };

        if body_rect.width >= 4.0 && body_rect.height >= 4.0 {
            s.panels.paint_group_body(gf.layout, gf.group, body_rect, &mut panel_ctx);
        }
        self.inventory = panel_inv;
        out.stamp_hit_owners(|target| match target {
            HitTarget::GroupGrip { .. } => ComponentKey::Workspace,
            _ => ComponentKey::Panel(gf.group.active),
        });

        if let Some(footer_grip) = gf.group.footer_grip {
            let local_grip = Rect::new(body_rect.x + footer_grip.x, body_rect.y + footer_grip.y, footer_grip.width, footer_grip.height);
            if !local_grip.is_empty() {
                paint_grip_dots(local_grip, GripDotsStyle { axis: gf.group.axis, color: colors.secondary_text.0, tx, clip: Some(group_clip), effect: gf.effect }, theme, &mut out.list);
                if gf.interactive {
                    out.hits.push(local_grip, true, None, HitTarget::GroupGrip { group: gf.group.id, panel: gf.group.active, transform_id: tx });
                }
            }
        }

        if gf.group.floating && gf.interactive {
            for handle in &gf.group.resize_handles {
                let hr = bounds_to_rect(handle.bounds);
                if !hr.is_empty() {
                    out.hits.push(hr, true, None, HitTarget::FloatingResize { group: gf.group.id, edge: handle.edge });
                }
            }
        }
        out.stamp_owner(ComponentKey::Workspace);

        out.base_rect = gf.rect;
        out.elevated = gf.elevated;
    }

    pub(crate) fn handle_pointer(&mut self, hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
        if event.phase == PointerPhase::Down && matches!(hit, Some(HitTarget::GroupBody { .. })) {
            EventResponse::consumed()
        } else {
            EventResponse::ignored()
        }
    }
}

fn paint_group_tabs(
    ctx: &CapyCtx<'_>,
    gf: &ResolvedGroupFrame<'_>,
    tx: TransformId,
    group_clip: ClipId,
    builder: &mut SubtreeBuilder,
) -> ((Vec<TabHit>, Bounds), Rect, Vec<Rect>) {
    let (colors, theme, group, rect, radii) = (&ctx.frame().tokens.color, &ctx.frame().tokens, gf.group, gf.rect, gf.radii);
    let tab_h = theme.tab_bar_height;
    builder.push_quad(Rect::new(rect.x, rect.y, rect.width, tab_h), Radii::new(radii.0[0], radii.0[1], 0.0, 0.0), ShapeKind::Squircle, colors.surface_strip.0, [0.0; 4], 0.0, tx, Some(group_clip), gf.effect);

    let grip_min_w = theme.tab_grip_width.max(24.0);
    let avail_tabs_w = (rect.width - grip_min_w).max(32.0);
    let tab_count = group.panels.len().max(1);
    let mut tab_widths = Vec::with_capacity(tab_count);
    let mut total_w = 0.0_f32;
    for (idx, panel) in group.panels.iter().enumerate() {
        let show_name = group.tab_presentations.get(idx).is_none_or(|p| p.show_name);
        let natural = if show_name {
            let label = panel.localized_label(&gf.snapshot.settings.localization);
            (label.len() as f32 * theme.tab_char_width + 34.0).clamp(theme.tab_natural_min_width, theme.tab_natural_max_width)
        } else {
            theme.tab_icon_only_width
        };
        tab_widths.push(natural);
        total_w += natural;
    }
    let scale_w = if total_w > avail_tabs_w && total_w > 0.0 { avail_tabs_w / total_w } else { 1.0 };

    let tab_drag = gf.drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group.id);
    let world_origin_x = rect.x + gf.translation[0];
    let tab_clip_bounds = Bounds { x: rect.x, y: rect.y, width: avail_tabs_w, height: tab_h };
    let mut frozen_tabs = Vec::with_capacity(tab_count);
    let mut tab_rects = Vec::with_capacity(tab_count);
    let mut x = rect.x;
    for (idx, panel) in group.panels.iter().enumerate() {
        let w = (tab_widths[idx] * scale_w).max(theme.tab_min_width);
        let base_tab_rect = Rect::new(x, rect.y, w, tab_h);
        frozen_tabs.push(TabHit { group: group.id, index: idx, bounds: rect_to_bounds(base_tab_rect) });
        tab_rects.push(base_tab_rect);

        let preview_dx = tab_drag.and_then(|td| td.preview.offsets.iter().find(|o| o.index == idx)).map_or(0.0, |o| o.x);
        let draw_rect = if let Some(td) = tab_drag.filter(|td| td.panel == *panel) {
            Rect::new(rect.x + (td.preview.bounds.x - world_origin_x), rect.y, td.preview.bounds.width, tab_h)
        } else {
            base_tab_rect.translate(preview_dx, 0.0)
        };

        let active = *panel == group.active;
        let pres = group.tab_presentations.get(idx);
        let show_icon = pres.is_none_or(|p| p.show_icon);
        let show_name = pres.is_none_or(|p| p.show_name) && draw_rect.width >= theme.tab_min_text_width;

        if active {
            let tl = if idx == 0 { radii.0[0] } else { theme.radius.tab };
            builder.push_quad(draw_rect, Radii::new(tl, theme.radius.tab, 0.0, 0.0), ShapeKind::Squircle, colors.surface.0, [0.0; 4], 0.0, tx, Some(group_clip), gf.effect);
        }

        let mut content_x = draw_rect.x + theme.tab_padding_x;
        let fg = if active { colors.text.0 } else { colors.secondary_text.0 };
        if show_icon {
            let icon_sz = theme.icon.sm;
            let ix = if show_name { content_x } else { draw_rect.x + (draw_rect.width - icon_sz) * 0.5 };
            builder.push_icon(Rect::new(ix, draw_rect.y + (draw_rect.height - icon_sz) * 0.5, icon_sz, icon_sz), panel.icon(), fg, tx, Some(group_clip), gf.effect);
            content_x += icon_sz + theme.tab_icon_gap;
        }
        if show_name {
            let text_w = (draw_rect.max_x() - content_x - theme.spacing.md).max(8.0);
            builder.push_text(
                panel.localized_label(&gf.snapshot.settings.localization),
                Rect::new(content_x, draw_rect.y + (draw_rect.height - theme.typography.body.line_height) * 0.5, text_w, theme.typography.body.line_height),
                theme.typography.label.size, fg, if active { theme.typography.title.weight } else { theme.typography.body.weight },
                TextAlign::Start, tx, Some(group_clip), gf.effect,
            );
        }

        if gf.interactive {
            builder.hits.push(base_tab_rect, true, None, HitTarget::PanelTab { group: group.id, panel: *panel, index: idx, tab_clip: tab_clip_bounds, transform_id: tx });
        }
        x += w;
    }

    let grip_x = x.min(rect.max_x() - grip_min_w);
    let grip_rect = Rect::new(grip_x, rect.y, (rect.max_x() - grip_x).max(grip_min_w), tab_h);
    paint_grip_dots(Rect::new(grip_rect.max_x() - 22.0, grip_rect.y, 18.0, grip_rect.height), GripDotsStyle { axis: Axis::Horizontal, color: colors.secondary_text.0, tx, clip: Some(group_clip), effect: gf.effect }, theme, &mut builder.list);
    if gf.interactive {
        builder.hits.push(grip_rect, true, None, HitTarget::GroupGrip { group: group.id, panel: group.active, transform_id: tx });
    }
    ((frozen_tabs, tab_clip_bounds), grip_rect, tab_rects)
}

pub(crate) fn workspace_visible(ctx: &CapyCtx<'_>) -> bool { ctx.frame().resolved.is_some() }

fn has_outside_drawer_backdrop(snapshot: &UiSnapshot) -> bool {
    snapshot.customization.drawer.iter().chain(snapshot.customization.column_drawers.iter())
        .any(|d| d.dismissal == DrawerDismissal::OutsideContact)
}

pub(crate) fn workspace_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let f = ctx.frame();
    let (Some(snapshot), Some(resolved)) = (f.snapshot, f.resolved) else { return 0; };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    snapshot.layout.workspace.zen_mode.hash(&mut h);
    for div in &resolved.dividers {
        if !div.fixed {
            div.id.hash(&mut h);
            div.band.hash(&mut h);
            std::mem::discriminant(&div.axis).hash(&mut h);
            bounds_bits(div.bounds).hash(&mut h);
        }
    }
    let backdrop = has_outside_drawer_backdrop(snapshot);
    backdrop.hash(&mut h);
    if backdrop { f.viewport.map(f32::to_bits).hash(&mut h); }
    h.finish()
}

pub(crate) fn build_workspace(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let f = ctx.frame();
    let (Some(snapshot), Some(resolved)) = (f.snapshot, f.resolved) else { return; };
    let theme = &f.tokens;
    let zen_mode = snapshot.layout.workspace.zen_mode;
    for div in &resolved.dividers {
        if div.fixed { continue; }
        let base = bounds_to_rect(div.bounds);
        let half = theme.divider_hit_thickness * 0.5;
        let hit_rect = if div.axis == Axis::Horizontal {
            Rect::new(base.x + base.width * 0.5 - half, base.y, theme.divider_hit_thickness, base.height.max(theme.divider_hit_min_length))
        } else {
            Rect::new(base.x, base.y + base.height * 0.5 - half, base.width.max(theme.divider_hit_min_length), theme.divider_hit_thickness)
        };
        if !zen_mode && !hit_rect.is_empty() {
            out.hits.push(hit_rect, true, None, HitTarget::Divider { id: div.id, band: div.band, axis: div.axis });
        }
        let a11y_rect = if !zen_mode && !hit_rect.is_empty() { hit_rect } else { base };
        if !a11y_rect.is_empty() {
            out.push_a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), NodeId(a11y::DIVIDER_BASE + u64::from(div.id)), || {
                let mut node = Node::new(Role::Splitter);
                node.set_author_id(format!("divider-{}", div.id));
                node.set_bounds(ak_rect(a11y_rect));
                node.add_action(Action::Focus);
                node
            });
        }
    }
    if has_outside_drawer_backdrop(snapshot) {
        out.hits.push(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), true, None, HitTarget::DrawerBackdrop);
    }
}

fn drop_hint_rect(ctx: &CapyCtx<'_>) -> Option<Rect> {
    let hint = ctx.frame().snapshot?.workspace_update.drag.as_ref()?.drop_hint.as_ref()?;
    let rect = bounds_to_rect(hint.bounds);
    (!rect.is_empty()).then_some(rect)
}

pub(crate) fn drop_hint_visible(ctx: &CapyCtx<'_>) -> bool { drop_hint_rect(ctx).is_some() }

pub(crate) fn drop_hint_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let Some(rect) = drop_hint_rect(ctx) else { return 0; };
    let theme = &ctx.frame().tokens;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rect_bits(rect).hash(&mut h);
    theme.capy_color.drop_hint_body.0.map(f32::to_bits).hash(&mut h);
    theme.capy_color.drop_hint_border.0.map(f32::to_bits).hash(&mut h);
    h.finish()
}

pub(crate) fn build_drop_hint(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let Some(rect) = drop_hint_rect(ctx) else { return; };
    let theme = &ctx.frame().tokens;
    out.push_quad(rect, Radii::uniform(theme.drop_hint_radius.max(theme.radius.md)), ShapeKind::Squircle, theme.capy_color.drop_hint_body.0, theme.capy_color.drop_hint_border.0, theme.drop_hint_border, TransformId::ROOT, None, EffectId::ROOT);
    out.base_rect = rect;
}

#[derive(Clone, Copy, Debug)]
pub struct GripDotsStyle {
    pub axis: Axis,
    pub color: [f32; 4],
    pub tx: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

pub fn paint_grip_dots(rect: Rect, style: GripDotsStyle, theme: &CapyTokens, list: &mut DisplayList) {
    let (cx, cy) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    let dot_color = Color(style.color).with_alpha(theme.grip_dot_alpha).to_array();
    let r = theme.grip_dot_radius;
    for i in -1..=1 {
        let off = i as f32 * theme.grip_dot_spacing;
        let (dx, dy) = if style.axis == Axis::Vertical { (off, 0.0) } else { (0.0, off) };
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(cx + dx - r, cy + dy - r, r * 2.0, r * 2.0),
            radii: Radii::uniform(r), shape: ShapeKind::Circle, fill: dot_color,
            border_color: [0.0; 4], border_width: 0.0, transform: style.tx, clip: style.clip, effect: style.effect,
        });
    }
}
