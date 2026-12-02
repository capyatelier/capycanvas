use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use layer_ui::{
    Axis, Bounds, CollapsedColumnPlacement, ContactPhase, CustomizationAction, DockItem,
    DockLayout, Edge, GroupPlacement, Panel, ResizeEdge, ResolvedLayout, TabHit, UiAction,
    UiSnapshot, WorkspaceDragPresentation,
};
use ctk_scene::{
    ClipId, ClipNode, Color, DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind,
    TextAlign, TransformId,
};
use ctk::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, EventResponse, GlassOwnership,
    GlassSurfaceId, PointerEvent, PointerPhase, ResolvedColors, StillBackdropRect,
};

use crate::inventory::PanelInventory;
use crate::hit::{ComponentKey, HitTarget};
use crate::host::DirectGestureBinding;
use crate::panel_ctx::{PanelContentContext, PanelRenderInput};
use crate::panels::{AppMsg, PanelRegistry};
use crate::property_nodes::{PropertyNodeAllocator, PropertyTarget, ScenePropertyNodes};
use crate::retained::{
    RetainedSubtree, StateGenerations, SubtreeBuilder, SubtreeCache, SubtreeDamageTracker,
    SubtreeKey, SubtreeSpliceTarget, bounds_bits, rect_bits,
};
use crate::theme::{UiTheme, bounds_to_rect, rect_to_bounds};
pub use ctk::concentric_window_radii;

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

    fn is_released(&self) -> bool {
        self.release_pending_seq().is_some()
    }

    fn optimistic_floating_bounds(&self, group_id: u32) -> Option<Bounds> {
        let Self::FloatingResize { group, edge, origin, current, start_bounds, .. } = self else {
            return None;
        };
        if *group != group_id {
            return None;
        }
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

#[derive(Clone, Debug, PartialEq)]
struct BridgeSpec {
    rect_bits: [u32; 4],
    mode: GlassMode,
    include_in_backdrops: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct BridgesCacheKey {
    specs: Vec<BridgeSpec>,
    zen_effect: EffectId,
    colors: ResolvedColors,
}

#[derive(Clone, Debug, PartialEq)]
struct CollapsedCacheKey {
    bounds_bits: [u32; 4],
    content_bits: [u32; 4],
    grip_bits: [u32; 4],
    radii_bits: [u32; 4],
    groups_fp: u64,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    zen_mode: bool,
    zen_effect: EffectId,
    colors: ResolvedColors,
}

#[derive(Clone, Debug, PartialEq)]
struct TilesCacheKey {
    corner_radius_bits: u32,
    icon_size: u32,
    grip_bits: Option<[u32; 4]>,
    tiles: Vec<(u32, layer_ui::ToolbarControl, [u32; 4])>,
}

#[derive(Clone, Debug, PartialEq)]
struct GroupCacheKey {
    base_rect_bits: [u32; 4],
    radii_bits: [u32; 4],
    active: Panel,
    panels: Vec<Panel>,
    tabs_visible: bool,
    tab_presentations: Vec<(bool, bool)>,
    axis: Axis,
    floating: bool,
    elevated: bool,
    zen_kept: bool,
    interactive: bool,
    footer_grip_bits: Option<[u32; 4]>,
    resize_handles: Vec<(ResizeEdge, [u32; 4])>,
    tiles_key: Option<TilesCacheKey>,
    deps_fp: u64,
    panel_state_rev: u64,
    color_sdr_bits: Option<[u32; 2]>,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    effect: EffectId,
    tab_drag_fp: Option<u64>,
    scale_bits: u32,
    colors: ResolvedColors,
}

#[derive(Clone, Debug, PartialEq)]
struct DropHintCacheKey {
    rect_bits: [u32; 4],
    body: [f32; 4],
    border: [f32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceController {
    bridges: SubtreeCache<BridgesCacheKey>,
    collapsed: HashMap<u32, SubtreeCache<CollapsedCacheKey>>,
    groups: HashMap<u32, SubtreeCache<GroupCacheKey>>,
    drop_hint: SubtreeCache<DropHintCacheKey>,
    drag: Option<WorkspaceChromeDrag>,
    last_click: Option<WorkspaceClickMemory>,
}

impl WorkspaceController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn optimistic_layout(&self) -> Option<&DockLayout> {
        match &self.drag {
            Some(WorkspaceChromeDrag::Divider { optimistic_layout, .. }) => Some(optimistic_layout),
            _ => None,
        }
    }

    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some()
    }

    pub fn active_direct_gesture(
        &self,
        resolved: Option<&ResolvedLayout>,
        property_nodes: &ScenePropertyNodes,
    ) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref()?;
        if drag.is_released() {
            return None;
        }
        match drag {
            WorkspaceChromeDrag::WorkspaceItem {
                transform_id: Some(tx),
                origin,
                ..
            } => Some(DirectGestureBinding::Translate {
                transforms: vec![*tx],
                origin: *origin,
                base_offset: [0.0, 0.0],
                axis_mask: [1.0, 1.0],
                clamp_min: [-1.0e6, -1.0e6],
                clamp_max: [1.0e6, 1.0e6],
            }),
            WorkspaceChromeDrag::Divider { id, current, .. } => {
                let resolved = resolved?;
                let div = resolved.dividers.iter().find(|d| d.id == *id)?;
                let mut transforms = Vec::new();
                let axis_mask = if div.axis == Axis::Horizontal {
                    let right_x = div.bounds.x + div.bounds.width;
                    for g in &resolved.groups {
                        let overlaps_y = g.bounds.y < div.bounds.y + div.bounds.height + 16.0
                            && g.bounds.y + g.bounds.height > div.bounds.y - 16.0;
                        if overlaps_y && (g.bounds.x - right_x).abs() <= 20.0 {
                            if let Some(tx) = property_nodes.group_transform(g.id) {
                                transforms.push(tx);
                            }
                        }
                    }
                    if transforms.is_empty() {
                        for g in &resolved.groups {
                            let overlaps_y = g.bounds.y < div.bounds.y + div.bounds.height + 16.0
                                && g.bounds.y + g.bounds.height > div.bounds.y - 16.0;
                            if overlaps_y
                                && ((g.bounds.x + g.bounds.width) - div.bounds.x).abs() <= 20.0
                            {
                                if let Some(tx) = property_nodes.group_transform(g.id) {
                                    transforms.push(tx);
                                }
                            }
                        }
                    }
                    [1.0, 0.0]
                } else {
                    let bottom_y = div.bounds.y + div.bounds.height;
                    for g in &resolved.groups {
                        let overlaps_x = g.bounds.x < div.bounds.x + div.bounds.width + 16.0
                            && g.bounds.x + g.bounds.width > div.bounds.x - 16.0;
                        if overlaps_x && (g.bounds.y - bottom_y).abs() <= 20.0 {
                            if let Some(tx) = property_nodes.group_transform(g.id) {
                                transforms.push(tx);
                            }
                        }
                    }
                    [0.0, 1.0]
                };
                if transforms.is_empty() {
                    return None;
                }
                Some(DirectGestureBinding::Translate {
                    transforms,
                    origin: *current,
                    base_offset: [0.0, 0.0],
                    axis_mask,
                    clamp_min: [-120.0, -120.0],
                    clamp_max: [120.0, 120.0],
                })
            }
            WorkspaceChromeDrag::FloatingResize {
                group,
                edge,
                current,
                ..
            } => {
                let tx = property_nodes.group_transform(*group)?;
                let axis_mask = match edge {
                    ResizeEdge::Left => [1.0, 0.0],
                    ResizeEdge::Top => [0.0, 1.0],
                    ResizeEdge::TopLeft => [1.0, 1.0],
                    ResizeEdge::BottomLeft => [1.0, 0.0],
                    ResizeEdge::TopRight => [0.0, 1.0],
                    ResizeEdge::Right | ResizeEdge::Bottom | ResizeEdge::BottomRight => {
                        return None;
                    }
                };
                Some(DirectGestureBinding::Translate {
                    transforms: vec![tx],
                    origin: *current,
                    base_offset: [0.0, 0.0],
                    axis_mask,
                    clamp_min: [-120.0, -120.0],
                    clamp_max: [120.0, 120.0],
                })
            }
            _ => None,
        }
    }

    pub fn group_revision(&self, group_id: u32) -> Option<u64> {
        self.groups.get(&group_id).map(|g| g.subtree.revision)
    }

    pub fn group_revisions(&self) -> HashMap<u32, u64> {
        self.groups.iter().map(|(&id, c)| (id, c.subtree.revision)).collect()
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

    #[allow(clippy::too_many_arguments)]
    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        snapshot: Option<&UiSnapshot>,
        resolved: Option<&ResolvedLayout>,
        group_tabs: &HashMap<u32, (Vec<TabHit>, Bounds)>,
        property_nodes: &ScenePropertyNodes,
        glass: &mut GlassOwnership,
        next_action_seq: &mut u64,
    ) -> EventResponse<AppMsg> {
        let all_tabs = || -> Vec<TabHit> {
            group_tabs.values().flat_map(|(tabs, _)| tabs.iter().cloned()).collect()
        };

        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::Divider { id, .. }) => {
                    if self.is_double_click(WorkspaceClickTarget::Divider(*id), event.pos, event.now_ns) {
                        return EventResponse::action(AppMsg::Ui(UiAction::ResetColumnWidth { id: *id, viewport: event.viewport }));
                    }
                    let Some(mut optimistic_layout) = snapshot.map(|s| s.layout.workspace.layout.clone()) else {
                        return EventResponse::consumed();
                    };
                    let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                    if let Some(res) = resolved {
                        for g in &res.groups {
                            glass.mark_moving(GlassSurfaceId::Group(g.id));
                        }
                    }
                    self.drag = Some(WorkspaceChromeDrag::Divider {
                        id: *id,
                        current: event.pos,
                        optimistic_layout,
                        release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                        id: *id,
                        phase: ContactPhase::Down,
                        position: event.pos,
                        viewport: event.viewport,
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::GroupGrip { group, transform_id, .. }) => {
                    if self.is_double_click(WorkspaceClickTarget::Group(*group), event.pos, event.now_ns) {
                        return EventResponse::action(AppMsg::Ui(UiAction::DoubleClickPanelHandle { group: *group, viewport: event.viewport }));
                    }
                    let tx = property_nodes.group_transform(*group).or(Some(*transform_id));
                    let (frozen_tabs, tab_clip) = group_tabs.get(group).cloned().map(|(t, c)| (t, Some(c))).unwrap_or_default();
                    let item = DockItem::Group { group: *group };
                    glass.mark_moving(GlassSurfaceId::Group(*group));
                    self.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item,
                        group_id: Some(*group),
                        transform_id: tx,
                        origin: event.pos,
                        current: event.pos,
                        frozen_tabs,
                        tab_clip,
                        started_tab_drag: false,
                        release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                        item,
                        phase: ContactPhase::Down,
                        position: event.pos,
                        viewport: event.viewport,
                        tabs: all_tabs(),
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::PanelTab { group, panel, tab_clip, transform_id, .. }) => {
                    let tx = property_nodes.group_transform(*group).or(Some(*transform_id));
                    let frozen_tabs = group_tabs.get(group).map_or_else(Vec::new, |(t, _)| t.clone());
                    let item = DockItem::Panel { panel: *panel };
                    glass.mark_moving(GlassSurfaceId::Group(*group));
                    self.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item,
                        group_id: Some(*group),
                        transform_id: tx,
                        origin: event.pos,
                        current: event.pos,
                        frozen_tabs,
                        tab_clip: Some(*tab_clip),
                        started_tab_drag: false,
                        release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::SelectPanelTab { group: *group, panel: *panel }))
                        .with_msg(AppMsg::Ui(UiAction::DragWorkspace {
                            item,
                            phase: ContactPhase::Down,
                            position: event.pos,
                            viewport: event.viewport,
                            tabs: all_tabs(),
                        }))
                        .with_capture()
                        .with_glass_changed()
                }
                Some(HitTarget::FloatingResize { group, edge }) => {
                    let start_bounds = resolved
                        .and_then(|r| r.groups.iter().find(|g| g.id == *group))
                        .map_or_default(|g| g.bounds);
                    glass.mark_moving(GlassSurfaceId::Group(*group));
                    self.drag = Some(WorkspaceChromeDrag::FloatingResize {
                        group: *group,
                        edge: *edge,
                        origin: event.pos,
                        current: event.pos,
                        start_bounds,
                        release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                        group: *group,
                        edge: *edge,
                        phase: ContactPhase::Down,
                        position: event.pos,
                        viewport: event.viewport,
                    }))
                    .with_capture()
                    .with_glass_changed()
                }
                Some(HitTarget::CollapsedColumnGrip { column, transform_id }) => {
                    let tx = property_nodes.collapsed_column_transform(*column).or(Some(*transform_id));
                    let item = DockItem::Column { column: *column };
                    glass.mark_moving(GlassSurfaceId::CollapsedColumn(*column));
                    self.drag = Some(WorkspaceChromeDrag::WorkspaceItem {
                        item,
                        group_id: None,
                        transform_id: tx,
                        origin: event.pos,
                        current: event.pos,
                        frozen_tabs: Vec::new(),
                        tab_clip: None,
                        started_tab_drag: false,
                        release_pending_seq: None,
                    });
                    EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                        item,
                        phase: ContactPhase::Down,
                        position: event.pos,
                        viewport: event.viewport,
                        tabs: Vec::new(),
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
                let Some(drag) = self.drag.as_mut().filter(|d| !d.is_released()) else {
                    return EventResponse::default();
                };
                match drag {
                    WorkspaceChromeDrag::Divider { id, current, optimistic_layout, .. } => {
                        *current = event.pos;
                        let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                        EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                            id: *id,
                            phase: ContactPhase::Move,
                            position: event.pos,
                            viewport: event.viewport,
                        }))
                    }
                    WorkspaceChromeDrag::WorkspaceItem {
                        item,
                        transform_id,
                        origin,
                        current,
                        frozen_tabs,
                        tab_clip,
                        started_tab_drag,
                        ..
                    } => {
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
                            item: *item,
                            phase: ContactPhase::Move,
                            position: event.pos,
                            viewport: event.viewport,
                            tabs: all_tabs(),
                        }));
                        resp.compositor_override = transform_id.map(|tx| (tx, delta));
                        resp
                    }
                    WorkspaceChromeDrag::FloatingResize { group, edge, current, .. } => {
                        *current = event.pos;
                        EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                            group: *group,
                            edge: *edge,
                            phase: ContactPhase::Move,
                            position: event.pos,
                            viewport: event.viewport,
                        }))
                    }
                }
            }
            PointerPhase::Up => {
                let Some(drag) = self.drag.as_mut().filter(|d| !d.is_released()) else {
                    return EventResponse::default();
                };
                let seq = *next_action_seq;
                *next_action_seq += 1;
                match drag {
                    WorkspaceChromeDrag::Divider { id, current, optimistic_layout, release_pending_seq } => {
                        *current = event.pos;
                        let _ = optimistic_layout.resize_workspace(*id, event.pos, event.viewport);
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                            id: *id,
                            phase: ContactPhase::Up,
                            position: event.pos,
                            viewport: event.viewport,
                        }))
                        .with_release()
                        .with_glass_changed()
                    }
                    WorkspaceChromeDrag::WorkspaceItem { item, transform_id, current, release_pending_seq, .. } => {
                        *current = event.pos;
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                            item: *item,
                            phase: ContactPhase::Up,
                            position: event.pos,
                            viewport: event.viewport,
                            tabs: all_tabs(),
                        }))
                        .with_release()
                        .with_clear_override_opt(*transform_id)
                        .with_glass_changed()
                    }
                    WorkspaceChromeDrag::FloatingResize { group, edge, current, release_pending_seq, .. } => {
                        *current = event.pos;
                        *release_pending_seq = Some(seq);
                        EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                            group: *group,
                            edge: *edge,
                            phase: ContactPhase::Up,
                            position: event.pos,
                            viewport: event.viewport,
                        }))
                        .with_release()
                        .with_glass_changed()
                    }
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(event),
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> EventResponse<AppMsg> {
        let Some(drag) = self.drag.take() else { return EventResponse::default(); };
        match drag {
            WorkspaceChromeDrag::Divider { id, .. } => EventResponse::action(AppMsg::Ui(UiAction::DragDivider {
                id,
                phase: ContactPhase::Cancel,
                position: event.pos,
                viewport: event.viewport,
            }))
            .with_release()
            .with_glass_changed(),
            WorkspaceChromeDrag::WorkspaceItem { item, transform_id, frozen_tabs, .. } => {
                EventResponse::action(AppMsg::Ui(UiAction::DragWorkspace {
                    item,
                    phase: ContactPhase::Cancel,
                    position: event.pos,
                    viewport: event.viewport,
                    tabs: frozen_tabs,
                }))
                .with_release()
                .with_clear_override_opt(transform_id)
                .with_glass_changed()
            }
            WorkspaceChromeDrag::FloatingResize { group, edge, .. } => {
                EventResponse::action(AppMsg::Ui(UiAction::ResizeFloating {
                    group,
                    edge,
                    phase: ContactPhase::Cancel,
                    position: event.pos,
                    viewport: event.viewport,
                }))
                .with_release()
                .with_glass_changed()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn assemble(
        &mut self,
        snapshot: &UiSnapshot,
        layout: &DockLayout,
        resolved: &ResolvedLayout,
        colors: &ResolvedColors,
        theme: &UiTheme,
        glass: &GlassOwnership,
        generations: &StateGenerations,
        zen_effect: EffectId,
        panel_input: PanelRenderInput,
        panels: &mut PanelRegistry,
        viewport: [f32; 2],
        window_corner_radius: f32,
        scale: f32,
        want_inventory: bool,
        allocator: &mut PropertyNodeAllocator,
        splice: &mut SubtreeSpliceTarget<'_>,
        damage: &mut SubtreeDamageTracker,
    ) {
        let zen_mode = snapshot.layout.workspace.zen_mode;
        let drag_pres = snapshot.workspace_update.drag.as_ref();

        assemble_panel_bridges(resolved, colors, theme, glass, zen_effect, viewport, scale, &mut self.bridges, splice, damage);

        let active_col_ids: Vec<u32> = resolved.collapsed.iter().map(|c| c.id).collect();
        self.collapsed.retain(|id, _| active_col_ids.contains(id));

        for column in &resolved.collapsed {
            let rect = bounds_to_rect(column.bounds);
            if rect.is_empty() {
                continue;
            }
            let tx = allocator.id_for(PropertyTarget::CollapsedColumn(column.id));
            splice.property_nodes.collapsed_columns.insert(column.id, tx);

            let surface_id = GlassSurfaceId::CollapsedColumn(column.id);
            let glass_mode = if zen_mode { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
            let include_in_backdrops = !zen_mode && glass.include_in_canvas_backdrops(surface_id);
            let radii = concentric_window_radii(
                rect,
                Radii(column.corner_radii),
                viewport,
                window_corner_radius,
            );
            let key = CollapsedCacheKey {
                bounds_bits: bounds_bits(column.bounds),
                content_bits: bounds_bits(column.content),
                grip_bits: bounds_bits(column.grip),
                radii_bits: radii.0.map(f32::to_bits),
                groups_fp: collapsed_column_fingerprint(snapshot, column),
                glass_mode,
                include_in_backdrops,
                zen_mode,
                zen_effect,
                colors: *colors,
            };

            let subtree = self.collapsed.entry(column.id).or_default().ensure_built(key, false, |rev| {
                build_collapsed_column_subtree(snapshot, column, radii, tx, glass_mode, include_in_backdrops, zen_mode, zen_effect, colors, theme, viewport, scale, rev)
            });
            splice.splice_subtree(subtree, [0.0, 0.0], None, None);
            damage.record_subtree(SubtreeKey::CollapsedColumn(column.id), subtree, [0.0, 0.0], theme);
        }

        let active_group_ids: Vec<u32> = resolved.groups.iter().map(|g| g.id).collect();
        self.groups.retain(|id, _| active_group_ids.contains(id));

        let (mut docked, mut floating, mut dragging) = (Vec::new(), Vec::new(), Vec::new());
        for (idx, group) in resolved.groups.iter().enumerate() {
            if is_group_dragged(group.id, drag_pres, self.drag.as_ref()) {
                dragging.push(idx);
            } else if group.floating {
                floating.push(idx);
            } else {
                docked.push(idx);
            }
        }

        for idx in docked.into_iter().chain(floating).chain(dragging) {
            assemble_group(
                snapshot,
                layout,
                &resolved.groups[idx],
                colors,
                theme,
                glass,
                generations,
                zen_effect,
                zen_mode,
                drag_pres,
                self.drag.as_ref(),
                panel_input,
                panels,
                viewport,
                window_corner_radius,
                scale,
                want_inventory,
                allocator,
                &mut self.groups,
                splice,
                damage,
            );
        }

        if let Some(WorkspaceChromeDrag::WorkspaceItem { group_id: Some(gid), transform_id, .. }) = self.drag.as_mut() {
            *transform_id = splice.property_nodes.group_transform(*gid);
        }

        if !zen_mode {
            for div in &resolved.dividers {
                if div.fixed {
                    continue;
                }
                let base = bounds_to_rect(div.bounds);
                let half = theme.divider_hit_thickness * 0.5;
                let hit_rect = if div.axis == Axis::Horizontal {
                    Rect::new(base.x + base.width * 0.5 - half, base.y, theme.divider_hit_thickness, base.height.max(theme.divider_hit_min_length))
                } else {
                    Rect::new(base.x, base.y + base.height * 0.5 - half, base.width.max(theme.divider_hit_min_length), theme.divider_hit_thickness)
                };
                if !hit_rect.is_empty() {
                    splice.hits.push(hit_rect, true, None, ComponentKey::Workspace, HitTarget::Divider { id: div.id, band: div.band, axis: div.axis });
                }
            }
        }

        if let Some(hint) = drag_pres.and_then(|d| d.drop_hint.as_ref()) {
            let rect = bounds_to_rect(hint.bounds);
            if !rect.is_empty() {
                let key = DropHintCacheKey { rect_bits: rect_bits(rect), body: colors.drop_hint_body, border: colors.drop_hint_border };
                let subtree = self.drop_hint.ensure_built(key, false, |rev| {
                    let mut builder = SubtreeBuilder::new(viewport, scale);
                    builder.push_quad(
                        rect,
                        Radii::uniform(theme.drop_hint_radius.max(theme.radius_md)),
                        ShapeKind::Squircle,
                        colors.drop_hint_body,
                        colors.drop_hint_border,
                        theme.drop_hint_border,
                        TransformId(0),
                        None,
                        EffectId(0),
                    );
                    builder.finish(rev, None, rect, false, |t| t.default_owner(None))
                });
                splice.splice_subtree(subtree, [0.0, 0.0], None, None);
                damage.record_subtree(SubtreeKey::DropHint, subtree, [0.0, 0.0], theme);
            }
        }
    }
}

fn is_group_dragged(
    group_id: u32,
    drag_pres: Option<&WorkspaceDragPresentation>,
    active_drag: Option<&WorkspaceChromeDrag>,
) -> bool {
    if let Some(drag_group) = drag_pres.and_then(|d| d.group.as_ref()) {
        return drag_group.id == group_id;
    }
    matches!(
        active_drag,
        Some(WorkspaceChromeDrag::WorkspaceItem { item: DockItem::Group { .. }, group_id: Some(gid), .. }) if *gid == group_id
    )
}

#[allow(clippy::too_many_arguments)]
fn assemble_panel_bridges(
    resolved: &ResolvedLayout,
    colors: &ResolvedColors,
    theme: &UiTheme,
    glass: &GlassOwnership,
    zen_effect: EffectId,
    viewport: [f32; 2],
    scale: f32,
    cache: &mut SubtreeCache<BridgesCacheKey>,
    splice: &mut SubtreeSpliceTarget<'_>,
    damage: &mut SubtreeDamageTracker,
) {
    let mut specs = Vec::new();
    let mut bridge_rects = Vec::new();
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
        let surface_id = GlassSurfaceId::CollapsedColumn(col_id);
        let mode = glass.mode_for(surface_id);
        let include_in_backdrops = glass.include_in_canvas_backdrops(surface_id);
        specs.push(BridgeSpec { rect_bits: rect_bits(rect), mode, include_in_backdrops });
        bridge_rects.push((rect, mode, include_in_backdrops));
    }
    if specs.is_empty() {
        return;
    }

    let key = BridgesCacheKey { specs, zen_effect, colors: *colors };
    let subtree = cache.ensure_built(key, false, |rev| {
        let mut builder = SubtreeBuilder::new(viewport, scale);
        let mut union_bounds = Rect::ZERO;
        for (rect, mode, include_in_backdrops) in bridge_rects {
            union_bounds = union_bounds.union(rect);
            builder.content_damage_base.push(rect);
            if include_in_backdrops {
                builder.still_backdrops.push(StillBackdropRect { rect, radii: Radii::ZERO });
            }
            builder.list.push(DrawCmd::GlassPanel {
                rect,
                radii: Radii::ZERO,
                tint: colors.panel_glass,
                border_color: [0.0; 4],
                border_width: 0.0,
                mode,
                transform: TransformId(0),
                clip: None,
                effect: zen_effect,
            });
        }
        builder.finish(rev, None, union_bounds, false, |t| t.default_owner(None))
    });
    splice.splice_subtree(subtree, [0.0, 0.0], None, None);
    damage.record_subtree(SubtreeKey::Bridges, subtree, [0.0, 0.0], theme);
}

fn collapsed_column_fingerprint(snapshot: &UiSnapshot, column: &CollapsedColumnPlacement) -> u64 {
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

#[allow(clippy::too_many_arguments)]
fn build_collapsed_column_subtree(
    snapshot: &UiSnapshot,
    column: &CollapsedColumnPlacement,
    radii: Radii,
    tx: TransformId,
    mode: GlassMode,
    include_in_backdrops: bool,
    zen_mode: bool,
    zen_effect: EffectId,
    colors: &ResolvedColors,
    theme: &UiTheme,
    viewport: [f32; 2],
    scale: f32,
    revision: u64,
) -> RetainedSubtree {
    let rect = bounds_to_rect(column.bounds);
    let mut builder = SubtreeBuilder::new(viewport, scale);
    builder.push_root_transform(tx);
    builder.push_glass_surface(rect, radii, ShapeKind::Squircle, colors.source_glass, colors.border, theme.border_standard, false, mode, include_in_backdrops, colors, theme, tx, zen_effect);

    if !zen_mode {
        builder.hits.push(rect, true, None, HitTarget::CollapsedColumnBody { column: column.id, transform_id: tx });
    }
    let clip = builder.clips.push(ClipNode { parent: None, rect: bounds_to_rect(column.content), radii, transform: tx });

    for group in &column.groups {
        let div = bounds_to_rect(group.divider);
        if !div.is_empty() {
            builder.push_quad(div, Radii::ZERO, ShapeKind::Squircle, colors.divider_line, [0.0; 4], 0.0, tx, Some(clip), zen_effect);
        }
        for icon in &group.icons {
            let ir = bounds_to_rect(icon.bounds);
            if ir.is_empty() {
                continue;
            }
            let open = snapshot.customization.column_drawers.iter().any(|d| {
                matches!(d.anchor, layer_ui::DrawerAnchor::Column { column: c, group: g, origin } if c == column.id && g == group.group && origin == icon.panel)
            });
            if open {
                builder.push_quad(ir, Radii(icon.corner_radii), ShapeKind::Squircle, colors.selection_glass, colors.accent, theme.border_standard, tx, Some(clip), zen_effect);
            }
            let glyph_sz = theme.icon_md.min(ir.width - theme.gap_md).max(theme.icon_xs);
            builder.push_icon(
                Rect::new(ir.x + (ir.width - glyph_sz) * 0.5, ir.y + (ir.height - glyph_sz) * 0.5, glyph_sz, glyph_sz),
                icon.panel.icon(),
                if open { colors.accent } else { colors.text },
                tx,
                Some(clip),
                zen_effect,
            );
            if !zen_mode {
                builder.hits.push(ir, true, None, HitTarget::CollapsedColumnIcon { column: column.id, group: group.group, panel: icon.panel });
            }
        }
    }

    let grip_rect = bounds_to_rect(column.grip);
    if !grip_rect.is_empty() {
        paint_grip_dots(grip_rect, Axis::Horizontal, colors.secondary_text, theme, tx, None, zen_effect, &mut builder.list);
        if !zen_mode {
            builder.hits.push(grip_rect, true, None, HitTarget::CollapsedColumnGrip { column: column.id, transform_id: tx });
        }
    }

    builder.finish(revision, Some(tx), rect, false, |t| t.default_owner(None))
}

fn group_tiles_key(layout: &DockLayout, group: &GroupPlacement) -> Option<TilesCacheKey> {
    let tile_layout = group.tiles.as_ref()?;
    let config = layout.panel(group.active).ok()?;
    Some(TilesCacheKey {
        corner_radius_bits: tile_layout.presentation.tile_corner_radius.to_bits(),
        icon_size: tile_layout.presentation.tile_icon_size,
        grip_bits: tile_layout.grip.map(bounds_bits),
        tiles: config.tiles().iter().zip(tile_layout.tiles.iter()).map(|(t, tb)| (t.id, t.control, bounds_bits(*tb))).collect(),
    })
}

fn tab_drag_fingerprint(group_id: u32, translation: [f32; 2], drag_pres: Option<&WorkspaceDragPresentation>) -> Option<u64> {
    let td = drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group_id)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    td.panel.hash(&mut h);
    bounds_bits(td.preview.bounds).hash(&mut h);
    translation[0].to_bits().hash(&mut h);
    translation[1].to_bits().hash(&mut h);
    for o in &td.preview.offsets {
        o.index.hash(&mut h);
        o.x.to_bits().hash(&mut h);
    }
    Some(h.finish())
}

#[allow(clippy::too_many_arguments)]
fn assemble_group(
    snapshot: &UiSnapshot,
    layout: &DockLayout,
    group: &GroupPlacement,
    colors: &ResolvedColors,
    theme: &UiTheme,
    glass: &GlassOwnership,
    generations: &StateGenerations,
    zen_effect: EffectId,
    zen_mode: bool,
    drag_pres: Option<&WorkspaceDragPresentation>,
    active_drag: Option<&WorkspaceChromeDrag>,
    panel_input: PanelRenderInput,
    panels: &mut PanelRegistry,
    viewport: [f32; 2],
    window_corner_radius: f32,
    scale: f32,
    want_inventory: bool,
    allocator: &mut PropertyNodeAllocator,
    caches: &mut HashMap<u32, SubtreeCache<GroupCacheKey>>,
    splice: &mut SubtreeSpliceTarget<'_>,
    damage: &mut SubtreeDamageTracker,
) {
    let effect = if group.zen_kept { EffectId(0) } else { zen_effect };
    let interactive = !zen_mode || group.zen_kept;

    let mut base_bounds = group.bounds;
    let mut translation = [0.0_f32, 0.0_f32];
    let mut elevated = group.floating;

    if let Some(opt_bounds) = active_drag.and_then(|d| d.optimistic_floating_bounds(group.id)) {
        base_bounds = opt_bounds;
        elevated = true;
    } else if let Some(WorkspaceChromeDrag::WorkspaceItem {
        item: DockItem::Group { .. },
        group_id: Some(gid),
        origin,
        current,
        ..
    }) = active_drag
        && *gid == group.id
    {
        translation = [current[0] - origin[0], current[1] - origin[1]];
        if let Some(pos) = drag_pres
            .and_then(|d| d.group.as_ref())
            .filter(|p| p.id == group.id)
        {
            base_bounds.width = pos.bounds.width;
            base_bounds.height = pos.bounds.height;
        }
        elevated = true;
    } else if let Some(pos) = drag_pres.and_then(|d| d.group.as_ref()) {
        if pos.id == group.id {
            translation = [pos.bounds.x - base_bounds.x, pos.bounds.y - base_bounds.y];
            base_bounds.width = pos.bounds.width;
            base_bounds.height = pos.bounds.height;
            elevated = true;
        }
    }

    let rect = bounds_to_rect(base_bounds);
    if rect.is_empty() {
        return;
    }

    let tx = allocator.id_for(PropertyTarget::Group(group.id));
    splice.property_nodes.groups.insert(group.id, tx);

    let surface_id = GlassSurfaceId::Group(group.id);
    let moving_now = (elevated && (translation[0].abs() > 0.1 || translation[1].abs() > 0.1))
        || matches!(active_drag, Some(WorkspaceChromeDrag::Divider { .. }))
        || (zen_mode && !group.zen_kept);
    let glass_mode = if moving_now { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
    let include_in_backdrops = !moving_now && glass.include_in_canvas_backdrops(surface_id);

    let active_panel = group.active;
    let world_rect = rect.translate(translation[0], translation[1]);
    let radii = concentric_window_radii(
        world_rect,
        Radii(group.corner_radii),
        viewport,
        window_corner_radius,
    );
    let key = GroupCacheKey {
        base_rect_bits: rect_bits(rect),
        radii_bits: radii.0.map(f32::to_bits),
        active: active_panel,
        panels: group.panels.clone(),
        tabs_visible: group.tabs_visible,
        tab_presentations: group.tab_presentations.iter().map(|p| (p.show_icon, p.show_name)).collect(),
        axis: group.axis,
        floating: group.floating,
        elevated,
        zen_kept: group.zen_kept,
        interactive,
        footer_grip_bits: group.footer_grip.map(bounds_bits),
        resize_handles: group.resize_handles.iter().map(|h| (h.edge, bounds_bits(h.bounds))).collect(),
        tiles_key: group_tiles_key(layout, group),
        deps_fp: generations.deps_fingerprint(panels.deps(active_panel)),
        panel_state_rev: panels.state_revision(active_panel),
        color_sdr_bits: (active_panel == Panel::Color)
            .then_some(panel_input.optimistic_sdr)
            .flatten()
            .map(|r| [r.exposure.to_bits(), r.headroom.to_bits()]),
        glass_mode,
        include_in_backdrops,
        effect,
        tab_drag_fp: tab_drag_fingerprint(group.id, translation, drag_pres),
        scale_bits: scale.to_bits(),
        colors: *colors,
    };

    let entry = caches.entry(group.id).or_default();
    let needs_inventory = want_inventory && entry.subtree.extra.inventory.is_none();
    let subtree = entry.ensure_built(key, needs_inventory, |rev| {
        build_group_subtree(
            snapshot,
            layout,
            group,
            rect,
            radii,
            translation,
            tx,
            elevated,
            glass_mode,
            include_in_backdrops,
            effect,
            interactive,
            drag_pres,
            colors,
            theme,
            panel_input,
            panels,
            viewport,
            scale,
            want_inventory,
            allocator,
            rev,
        )
    });

    splice.splice_subtree(subtree, translation, Some(group.id), Some(active_panel));
    damage.record_subtree(SubtreeKey::Group(group.id), subtree, translation, theme);
}

#[allow(clippy::too_many_arguments)]
fn build_group_subtree(
    snapshot: &UiSnapshot,
    layout: &DockLayout,
    group: &GroupPlacement,
    rect: Rect,
    radii: Radii,
    translation: [f32; 2],
    tx: TransformId,
    elevated: bool,
    mode: GlassMode,
    include_in_backdrops: bool,
    effect: EffectId,
    interactive: bool,
    drag_pres: Option<&WorkspaceDragPresentation>,
    colors: &ResolvedColors,
    theme: &UiTheme,
    panel_input: PanelRenderInput,
    panels: &mut PanelRegistry,
    viewport: [f32; 2],
    scale: f32,
    want_inventory: bool,
    allocator: &mut PropertyNodeAllocator,
    revision: u64,
) -> RetainedSubtree {
    let mut builder = SubtreeBuilder::new(viewport, scale);
    builder.push_root_transform(tx);
    builder.push_glass_surface(rect, radii, ShapeKind::Squircle, colors.panel_glass, colors.border, theme.border_standard, elevated, mode, include_in_backdrops, colors, theme, tx, effect);

    let group_clip = builder.clips.push(ClipNode { parent: None, rect, radii, transform: tx });
    if interactive {
        builder.hits.push(rect, true, None, HitTarget::GroupBody { group: group.id, panel: group.active, transform_id: tx });
    }
    if group.tabs_visible {
        builder.extra.group_tabs = Some(paint_group_tabs(snapshot, group, rect, translation, radii, colors, theme, drag_pres, tx, group_clip, effect, interactive, &mut builder));
    }
    builder.stamp_hit_owners(|t| t.default_owner(None));

    let tab_h = if group.tabs_visible { theme.tab_bar_height } else { 0.0 };
    let body_rect = Rect::new(rect.x, rect.y + tab_h, rect.width, (rect.height - tab_h).max(0.0));
    let mut panel_inv = want_inventory.then(|| PanelInventory::new(format!("{:?}", group.active), rect));
    let mut panel_ctx = PanelContentContext {
        panel: group.active,
        snapshot,
        colors,
        theme,
        tx,
        clip: group_clip,
        effect,
        translation: [0.0, 0.0],
        interactive,
        optimistic_sdr: panel_input.optimistic_sdr,
        panel_scroll_offset: 0.0,
        slider_overrides: Vec::new(),
        allocator,
        subtree_transforms: &mut builder.transforms,
        clips: &mut builder.clips,
        scrolls: &mut builder.scrolls,
        list: &mut builder.list,
        hits: &mut builder.hits,
        scroll_bindings: &mut builder.extra.panel_output.scroll_bindings,
        slider_bindings: &mut builder.extra.panel_output.slider_bindings,
        requested_thumbnails: &mut builder.extra.panel_output.requested_thumbnails,
        layer_row_transforms: &mut builder.extra.panel_output.layer_row_transforms,
        navigator_overviews: &mut builder.extra.panel_output.navigator_overviews,
        inline_rename_rect: &mut builder.extra.panel_output.inline_rename_rect,
        inventory: panel_inv.as_mut(),
        visible_clip: body_rect,
        active_scroll_y: 0.0,
    };

    if body_rect.width >= 4.0 && body_rect.height >= 4.0 {
        panels.paint_group_body(layout, group, body_rect, &mut panel_ctx);
    }
    builder.extra.inventory = panel_inv;
    builder.stamp_hit_owners(|t| t.default_owner(Some(group.active)));

    if let Some(footer_grip) = group.footer_grip {
        let local_grip = Rect::new(body_rect.x + footer_grip.x, body_rect.y + footer_grip.y, footer_grip.width, footer_grip.height);
        if !local_grip.is_empty() {
            paint_grip_dots(local_grip, group.axis, colors.secondary_text, theme, tx, Some(group_clip), effect, &mut builder.list);
            if interactive {
                builder.hits.push(local_grip, true, None, HitTarget::GroupGrip { group: group.id, panel: group.active, transform_id: tx });
            }
        }
    }

    if group.floating && interactive {
        for handle in &group.resize_handles {
            let hr = bounds_to_rect(handle.bounds);
            if !hr.is_empty() {
                builder.hits.push(hr, true, None, HitTarget::FloatingResize { group: group.id, edge: handle.edge });
            }
        }
    }

    builder.finish(revision, Some(tx), rect, elevated, |t| t.default_owner(None))
}

#[allow(clippy::too_many_arguments)]
fn paint_group_tabs(
    snapshot: &UiSnapshot,
    group: &GroupPlacement,
    rect: Rect,
    translation: [f32; 2],
    radii: Radii,
    colors: &ResolvedColors,
    theme: &UiTheme,
    drag_pres: Option<&WorkspaceDragPresentation>,
    tx: TransformId,
    group_clip: ClipId,
    effect: EffectId,
    interactive: bool,
    builder: &mut SubtreeBuilder,
) -> (Vec<TabHit>, Bounds) {
    let tab_h = theme.tab_bar_height;
    builder.push_quad(Rect::new(rect.x, rect.y, rect.width, tab_h), Radii::new(radii.0[0], radii.0[1], 0.0, 0.0), ShapeKind::Squircle, colors.strip_glass, [0.0; 4], 0.0, tx, Some(group_clip), effect);

    let grip_min_w = theme.tab_grip_width.max(24.0);
    let avail_tabs_w = (rect.width - grip_min_w).max(32.0);
    let tab_count = group.panels.len().max(1);
    let mut tab_widths = Vec::with_capacity(tab_count);
    let mut total_w = 0.0_f32;
    for (idx, panel) in group.panels.iter().enumerate() {
        let show_name = group.tab_presentations.get(idx).is_none_or(|p| p.show_name);
        let natural = if show_name {
            let label = panel.localized_label(&snapshot.settings.localization);
            (label.len() as f32 * theme.tab_char_width + 34.0).clamp(theme.tab_natural_min_width, theme.tab_natural_max_width)
        } else {
            theme.tab_icon_only_width
        };
        tab_widths.push(natural);
        total_w += natural;
    }
    let scale_w = if total_w > avail_tabs_w && total_w > 0.0 { avail_tabs_w / total_w } else { 1.0 };

    let tab_drag = drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == group.id);
    let world_origin_x = rect.x + translation[0];
    let tab_clip_bounds = Bounds { x: rect.x, y: rect.y, width: avail_tabs_w, height: tab_h };
    let mut frozen_tabs = Vec::with_capacity(tab_count);
    let mut x = rect.x;
    for (idx, panel) in group.panels.iter().enumerate() {
        let w = (tab_widths[idx] * scale_w).max(theme.tab_min_width);
        let base_tab_rect = Rect::new(x, rect.y, w, tab_h);
        frozen_tabs.push(TabHit { group: group.id, index: idx, bounds: rect_to_bounds(base_tab_rect) });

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
            let tl = if idx == 0 { radii.0[0] } else { theme.radius_tab };
            builder.push_quad(draw_rect, Radii::new(tl, theme.radius_tab, 0.0, 0.0), ShapeKind::Squircle, colors.panel_glass, [0.0; 4], 0.0, tx, Some(group_clip), effect);
        }

        let mut content_x = draw_rect.x + theme.tab_padding_x;
        let fg = if active { colors.text } else { colors.secondary_text };
        if show_icon {
            let icon_sz = theme.icon_sm;
            let ix = if show_name { content_x } else { draw_rect.x + (draw_rect.width - icon_sz) * 0.5 };
            builder.push_icon(Rect::new(ix, draw_rect.y + (draw_rect.height - icon_sz) * 0.5, icon_sz, icon_sz), panel.icon(), fg, tx, Some(group_clip), effect);
            content_x += icon_sz + theme.tab_icon_gap;
        }
        if show_name {
            let text_w = (draw_rect.max_x() - content_x - theme.gap_md).max(8.0);
            builder.push_text(
                panel.localized_label(&snapshot.settings.localization),
                Rect::new(content_x, draw_rect.y + (draw_rect.height - theme.line_height_md) * 0.5, text_w, theme.line_height_md),
                theme.font_label,
                fg,
                if active { theme.weight_semibold } else { theme.weight_regular },
                TextAlign::Start,
                tx,
                Some(group_clip),
                effect,
            );
        }

        if interactive {
            builder.hits.push(base_tab_rect, true, None, HitTarget::PanelTab { group: group.id, panel: *panel, index: idx, tab_clip: tab_clip_bounds, transform_id: tx });
        }
        x += w;
    }

    let grip_x = x.min(rect.max_x() - grip_min_w);
    let grip_rect = Rect::new(grip_x, rect.y, (rect.max_x() - grip_x).max(grip_min_w), tab_h);
    paint_grip_dots(Rect::new(grip_rect.max_x() - 22.0, grip_rect.y, 18.0, grip_rect.height), Axis::Horizontal, colors.secondary_text, theme, tx, Some(group_clip), effect, &mut builder.list);
    if interactive {
        builder.hits.push(grip_rect, true, None, HitTarget::GroupGrip { group: group.id, panel: group.active, transform_id: tx });
    }
    (frozen_tabs, tab_clip_bounds)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_grip_dots(
    rect: Rect,
    axis: Axis,
    color: [f32; 4],
    theme: &UiTheme,
    tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
    list: &mut DisplayList,
) {
    let (cx, cy) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    let dot_color = Color(color).with_alpha(theme.grip_dot_alpha).to_array();
    let r = theme.grip_dot_radius;
    for i in -1..=1 {
        let off = i as f32 * theme.grip_dot_spacing;
        let (dx, dy) = if axis == Axis::Vertical { (off, 0.0) } else { (0.0, off) };
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(cx + dx - r, cy + dy - r, r * 2.0, r * 2.0),
            radii: Radii::uniform(r),
            shape: ShapeKind::Circle,
            fill: dot_color,
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: tx,
            clip,
            effect,
        });
    }
}
