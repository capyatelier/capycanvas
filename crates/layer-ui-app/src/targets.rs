use std::cell::RefCell;
use std::collections::HashMap;

use ctk::{
    LocalHit, MountId, MountRegistry, PartTable, ScrollAreaKey, ScrollBinding, ScrollHitOffset,
};
use ctk_scene::{Rect, ScrollId, TransformId};
use layer_ui::{
    ApplicationMenu, ColorAction, DrawerAnchor, HeaderItem, Localizer, MessageId, Panel, UiAction,
};
use layer_ui_kit::metrics::overlay as overlay_metrics;

use crate::SliderId;
use crate::a11y::toolbars::toolbar_tile_tooltip;
use crate::bubbles::BubblePart;
use crate::drawers::DrawerPart;
use crate::header::{HeaderPart, window_control_labels};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::host::HostState;
use crate::overlays::OverlayPart;
use crate::panel_ctx::scroll_keys;
use crate::panels::PanelPart;
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes, SliderTransformBinding};
use crate::workspace::WorkspacePart;

#[derive(Default)]
pub struct ScenePartTables {
    pub(crate) header: RefCell<PartTable<HeaderPart>>,
    pub(crate) workspace: RefCell<PartTable<WorkspacePart>>,
    pub(crate) groups: RefCell<HashMap<u32, PartTable<WorkspacePart>>>,
    pub(crate) collapsed: RefCell<HashMap<u32, PartTable<WorkspacePart>>>,
    pub(crate) drawers: RefCell<HashMap<DrawerId, PartTable<DrawerPart>>>,
    pub(crate) bubbles: RefCell<HashMap<u32, PartTable<BubblePart>>>,
    pub(crate) canvas: RefCell<PartTable<OverlayPart>>,
    pub(crate) popups: RefCell<PartTable<OverlayPart>>,
    pub(crate) panels: RefCell<HashMap<Panel, PartTable<PanelPart>>>,
    mounts_by_key: HashMap<ComponentKey, MountId>,
    owners_by_mount: HashMap<MountId, ComponentKey>,
}

impl ScenePartTables {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn sync_mounts(&mut self, registry: &MountRegistry<ComponentKey>, keys: &[ComponentKey]) {
        self.mounts_by_key.clear();
        self.owners_by_mount.clear();
        for key in keys {
            if let Some(mount) = registry.get(key) {
                self.mounts_by_key.insert(*key, mount);
                self.owners_by_mount.insert(mount, *key);
            }
        }
        self.groups
            .get_mut()
            .retain(|&id, _| self.mounts_by_key.contains_key(&ComponentKey::Group(id)));
        self.collapsed
            .get_mut()
            .retain(|&id, _| self.mounts_by_key.contains_key(&ComponentKey::CollapsedColumn(id)));
        self.drawers
            .get_mut()
            .retain(|&id, _| self.mounts_by_key.contains_key(&ComponentKey::Drawer(id)));
        self.bubbles
            .get_mut()
            .retain(|&id, _| self.mounts_by_key.contains_key(&ComponentKey::Bubble(id)));
    }

    pub(crate) fn mount_for(&self, key: ComponentKey) -> MountId {
        self.mounts_by_key
            .get(&key)
            .copied()
            .unwrap_or_else(|| MountRegistry::initial_id(&key))
    }

    pub(crate) fn is_mount_live(&self, mount: MountId) -> bool {
        self.owners_by_mount.contains_key(&mount)
    }

    pub(crate) fn owner_of(&self, mount: MountId) -> Option<ComponentKey> {
        self.owners_by_mount.get(&mount).copied()
    }

    pub(crate) fn resolve_header(&self, hit: LocalHit) -> Option<HeaderPart> {
        if self.owner_of(hit.mount) != Some(ComponentKey::Header) {
            return None;
        }
        self.header.borrow().resolve_hit(hit).cloned()
    }

    pub(crate) fn resolve_workspace(&self, hit: LocalHit) -> Option<WorkspacePart> {
        match self.owner_of(hit.mount)? {
            ComponentKey::Workspace => self.workspace.borrow().resolve_hit(hit).copied(),
            ComponentKey::Group(id) => {
                self.groups.borrow().get(&id).and_then(|t| t.resolve_hit(hit).copied())
            }
            ComponentKey::CollapsedColumn(id) => {
                self.collapsed.borrow().get(&id).and_then(|t| t.resolve_hit(hit).copied())
            }
            ComponentKey::Drawer(id) => match self.drawers.borrow().get(&id)?.resolve_hit(hit)? {
                DrawerPart::ColumnGrip { group, panel, transform_id } => Some(WorkspacePart::GroupGrip {
                    group: *group,
                    panel: *panel,
                    transform_id: *transform_id,
                }),
                DrawerPart::Body { .. } => None,
            },
            ComponentKey::Panel(panel) => match self.panels.borrow().get(&panel)?.resolve_hit(hit)? {
                PanelPart::TileGrip { group, panel, tx } => Some(WorkspacePart::GroupGrip {
                    group: *group,
                    panel: *panel,
                    transform_id: *tx,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn resolve_drawer(&self, hit: LocalHit) -> Option<DrawerPart> {
        let ComponentKey::Drawer(id) = self.owner_of(hit.mount)? else { return None };
        self.drawers.borrow().get(&id).and_then(|t| t.resolve_hit(hit).copied())
    }

    pub(crate) fn resolve_bubble(&self, hit: LocalHit) -> Option<BubblePart> {
        let ComponentKey::Bubble(id) = self.owner_of(hit.mount)? else { return None };
        self.bubbles.borrow().get(&id).and_then(|t| t.resolve_hit(hit).copied())
    }

    pub(crate) fn resolve_canvas(&self, hit: LocalHit) -> Option<OverlayPart> {
        if self.owner_of(hit.mount) != Some(ComponentKey::Canvas) {
            return None;
        }
        self.canvas.borrow().resolve_hit(hit).cloned()
    }

    pub(crate) fn resolve_popups(&self, hit: LocalHit) -> Option<OverlayPart> {
        if self.owner_of(hit.mount) != Some(ComponentKey::Popups) {
            return None;
        }
        self.popups.borrow().resolve_hit(hit).cloned()
    }

    pub(crate) fn resolve_panel(&self, hit: LocalHit) -> Option<(Panel, PanelPart)> {
        let ComponentKey::Panel(panel) = self.owner_of(hit.mount)? else { return None };
        let part = self.panels.borrow().get(&panel)?.resolve_hit(hit)?.clone();
        Some((panel, part))
    }

    pub(crate) fn describe_hit(&self, hit: LocalHit) -> String {
        if let Some(p) = self.resolve_header(hit) {
            return format!("{p:?}");
        }
        if let Some(p) = self.resolve_workspace(hit) {
            return format!("{p:?}");
        }
        if let Some(p) = self.resolve_drawer(hit) {
            return format!("{p:?}");
        }
        if let Some(p) = self.resolve_bubble(hit) {
            return format!("{p:?}");
        }
        if let Some(p) = self.resolve_canvas(hit) {
            return format!("{p:?}");
        }
        if let Some(p) = self.resolve_popups(hit) {
            return format!("{p:?}");
        }
        if let Some((panel, p)) = self.resolve_panel(hit) {
            return format!("{panel:?}::{p:?}");
        }
        format!("{hit:?}")
    }
}

pub fn hit_test_scroll(
    hits: &SceneHits,
    parts: &ScenePartTables,
    pos: [f32; 2],
) -> Option<(ComponentKey, ScrollAreaKey, ScrollId, TransformId, f32, Rect)> {
    let mut found = None;
    for (&rect, scroll_id, &owner, hit) in hits.iter_entries() {
        if rect.contains(pos)
            && let Some(scroll_id) = scroll_id
            && let Some((_, PanelPart::ScrollArea { key, tx, max_scroll_y })) =
                parts.resolve_panel(*hit)
            && max_scroll_y > ctk::MIN_SCROLLABLE_EXTENT
        {
            found = Some((owner, key, scroll_id, tx, max_scroll_y, rect));
        }
    }
    found
}

pub fn hit_test_layer_row_scrolled(
    hits: &SceneHits,
    parts: &ScenePartTables,
    pos: [f32; 2],
    scroll_offsets: &[ScrollHitOffset],
) -> Option<(u64, Rect)> {
    hits.hit_test_scrolled_with(pos, scroll_offsets, |_, _, hit, rect, _| {
        match parts.resolve_panel(*hit) {
            Some((_, PanelPart::LayerRow { id, .. })) => Some((id, rect)),
            _ => None,
        }
    })
}

pub(crate) fn extract_scene_bindings(
    hits: &SceneHits,
    parts: &ScenePartTables,
    property_nodes: &mut ScenePropertyNodes,
) {
    for (&rect, scroll_id, _owner, hit) in hits.iter_entries() {
        let Some((panel, part)) = parts.resolve_panel(*hit) else { continue };
        match part {
            PanelPart::ScrollArea { key, tx, max_scroll_y } => {
                if let Some(scroll_id) = scroll_id {
                    property_nodes.insert_scroll(
                        key,
                        ScrollBinding {
                            scroll_id,
                            transform_id: tx,
                            viewport_rect: rect,
                            max_scroll_y,
                        },
                    );
                }
            }
            PanelPart::Slider { id, tx, track_offset, vertical, .. } => {
                property_nodes.insert_slider(
                    (panel, id),
                    SliderTransformBinding {
                        transform_id: tx,
                        track: track_offset.translate(rect.x, rect.y),
                        vertical,
                    },
                );
            }
            PanelPart::LayerRow { id, tx, .. } => {
                property_nodes.insert_transform(PropertyTarget::LayerRow(id), tx);
            }
            _ => {}
        }
    }
}

pub(crate) fn tooltip_for(
    parts: &ScenePartTables,
    snapshot: Option<&layer_ui::UiSnapshot>,
    hit: LocalHit,
    loc: &Localizer,
    maximized: bool,
) -> Option<String> {
    if let Some(hp) = parts.resolve_header(hit) {
        let control_labels = window_control_labels(loc);
        return match hp {
            HeaderPart::WindowControl(button) => Some(control_labels.label_for(button, maximized).to_owned()),
            HeaderPart::ZenButton => Some(loc.text(MessageId::COMMAND_ZEN_MODE).to_string()),
            HeaderPart::Item { item: HeaderItem::Settings, .. } => {
                Some(loc.text(MessageId::WORKSPACE_HEADER_SETTINGS).to_string())
            }
            HeaderPart::Item { item: HeaderItem::Fullscreen, .. } => {
                Some(loc.text(MessageId::WORKSPACE_HEADER_FULLSCREEN).to_string())
            }
            HeaderPart::Item { item: HeaderItem::Workspaces, .. } => {
                Some(loc.text(MessageId::WORKSPACE_WORKSPACES).to_string())
            }
            _ => None,
        };
    }
    if let Some((_, PanelPart::ToolbarTile { control, .. })) = parts.resolve_panel(hit)
        && let Some(snap) = snapshot
    {
        return Some(toolbar_tile_tooltip(control, snap, loc));
    }
    None
}

pub(crate) fn find_blend_button(state: &HostState) -> Option<(u64, MountId, Rect)> {
    state.hits.iter().find_map(|(rect, hit)| match state.parts.resolve_panel(*hit) {
        Some((_, PanelPart::LayerBlendButton { layer_id, container_mount })) => {
            Some((layer_id, container_mount, *rect))
        }
        _ => None,
    })
}

pub(crate) fn target_rect(state: &HostState, target: TargetQuery) -> Option<Rect> {
    use TargetQuery as Q;
    let h = &state.hits;
    let p = &state.parts;
    let vp_rect = Rect::new(0.0, 0.0, state.last_viewport[0], state.last_viewport[1]);
    let find_header = |pred: &dyn Fn(&HeaderPart) -> bool| {
        h.iter().find_map(|(r, hit)| p.resolve_header(*hit).filter(pred).map(|_| *r))
    };
    let find_ws = |pred: &dyn Fn(&WorkspacePart) -> bool| {
        h.iter().find_map(|(r, hit)| p.resolve_workspace(*hit).filter(pred).map(|_| *r))
    };
    let find_panel = |pred: &dyn Fn(Panel, &PanelPart) -> bool| {
        h.iter().find_map(|(r, hit)| p.resolve_panel(*hit).filter(|(pan, pt)| pred(*pan, pt)).map(|_| *r))
    };
    let find_popup = |pred: &dyn Fn(&OverlayPart) -> bool| {
        h.iter().find_map(|(r, hit)| p.resolve_popups(*hit).filter(pred).map(|_| *r))
    };
    let group_grip = |panel: Panel| {
        let gid = state.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&panel))?.id;
        find_ws(&|w| matches!(w, WorkspacePart::GroupGrip { group, .. } if *group == gid))
    };
    let menu_hit = |m| find_header(&|hp| matches!(hp, HeaderPart::MenuButton(menu) if *menu == m));
    match target {
        Q::WindowControl(b) => find_header(&|hp| matches!(hp, HeaderPart::WindowControl(btn) if *btn == b)),
        Q::HeaderDrag => find_header(&|hp| matches!(hp, HeaderPart::DragRegion)),
        Q::CloseConfirm(d) => {
            find_popup(&|op| matches!(op, OverlayPart::CloseConfirmAction { decision, .. } if *decision == d))
        }
        Q::WorkspaceClose { discard: d } => find_popup(&|op| {
            matches!(op, OverlayPart::WorkspaceCloseRecoveryAction { discard } if *discard == d)
        }),
        Q::CommandSearch => find_popup(&|op| matches!(op, OverlayPart::CommandSearchInput)),
        Q::CanvasViewInfo => Some(state.canvas_view_info_rect()),
        Q::Zen => find_header(&|hp| matches!(hp, HeaderPart::ZenButton)),
        Q::MainMenu => menu_hit(ApplicationMenu::Primary).or_else(|| menu_hit(ApplicationMenu::File)),
        Q::Menu(m) => menu_hit(m),
        Q::PopupMenu => state.popups.top_menu().map(|pm| pm.placed_rect(vp_rect)),
        Q::PopupTooltip => state.popups.tooltip().map(|pm| pm.placed_rect(vp_rect)),
        Q::LayerBlend => find_panel(&|_, pt| matches!(pt, PanelPart::LayerBlendButton { .. })),
        Q::LayerRenameInput => find_panel(&|_, pt| matches!(pt, PanelPart::LayerRenameInput { .. }))
            .or_else(|| state.panels.inline_rename_editor().map(|(_, e)| e.box_rect)),
        Q::SizeSlider => find_panel(&|_, pt| {
            matches!(
                pt,
                PanelPart::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"), .. }
            )
        }),
        Q::OpacitySlider => find_panel(&|_, pt| {
            matches!(
                pt,
                PanelPart::Slider {
                    id: SliderId::ToolbarStrength(_)
                        | SliderId::ToolSetting("opacity" | "flow" | "strength"),
                    ..
                }
            )
        }),
        Q::LayerOpacitySlider => find_panel(&|_, pt| {
            matches!(pt, PanelPart::Slider { id: SliderId::LayerOpacity(_), .. })
        }),
        Q::BrushesList => find_panel(&|_, pt| {
            matches!(pt, PanelPart::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)
        }),
        Q::LayersList => find_panel(&|_, pt| {
            matches!(pt, PanelPart::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)
        }),
        Q::ProofDial => find_panel(&|_, pt| matches!(pt, PanelPart::ProofDial { .. })),
        Q::ColorWheel => h.iter().find_map(|(rect, hit)| match p.resolve_panel(*hit) {
            Some((_, PanelPart::ColorWheelStage { wheel_offset, wheel_size, .. })) => Some(Rect::new(
                rect.x + wheel_offset[0],
                rect.y + wheel_offset[1],
                wheel_size,
                wheel_size,
            )),
            _ => None,
        }),
        Q::ColorHdrArc => find_panel(&|_, pt| {
            matches!(pt, PanelPart::ColorWheelStage { hdr_range: Some(_), .. })
        }),
        Q::ColorSlot(slot) => find_panel(&|_, pt| {
            matches!(
                pt,
                PanelPart::CircleAction(UiAction::Color { action: ColorAction::Select { slot: s } })
                    if *s == slot
            )
        }),
        Q::ColorSwap => find_panel(&|_, pt| {
            matches!(pt, PanelPart::CircleAction(UiAction::Color { action: ColorAction::Swap }))
        }),
        Q::NavigatorOverview => find_panel(&|_, pt| matches!(pt, PanelPart::NavigatorOverview)),
        Q::LayerRow(id) => find_panel(&|_, pt| matches!(pt, PanelPart::LayerRow { id: r, .. } if *r == id)),
        Q::RightColumnEdge => {
            let resolved = state.resolved.as_ref()?;
            let middle = resolved.work_area.x + resolved.work_area.width * 0.5;
            let d = resolved
                .dividers
                .iter()
                .filter(|d| {
                    d.band && !d.fixed && d.bounds.height > d.bounds.width && d.bounds.x > middle
                })
                .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x))?;
            Some(Rect::new(
                d.bounds.x,
                d.bounds.y,
                d.bounds.width.max(overlay_metrics::DIVIDER_TARGET_MIN_WIDTH),
                d.bounds.height,
            ))
        }
        Q::Drawer => h
            .iter()
            .find_map(|(r, hit)| matches!(p.resolve_drawer(*hit), Some(DrawerPart::Body { .. })).then_some(*r)),
        Q::DrawerGrip(panel) => {
            let snap = state.snapshot.as_deref()?;
            find_ws(&|w| {
                matches!(
                    w,
                    WorkspacePart::GroupGrip { group, panel: pan, .. }
                        if *pan == panel
                            && snap.customization.column_drawers.iter().any(|d| matches!(
                                d.anchor,
                                DrawerAnchor::Column { group: g, .. } if g == *group
                            ))
                )
            })
        }
        Q::GroupGrip(panel) => group_grip(panel),
        Q::Grip(pan) => find_ws(&|w| matches!(w, WorkspacePart::PanelTab { panel, .. } if *panel == pan))
            .or_else(|| group_grip(pan)),
        Q::Tab(pan) => find_ws(&|w| matches!(w, WorkspacePart::PanelTab { panel, .. } if *panel == pan)),
        Q::Collapsed(pan) => {
            find_ws(&|w| matches!(w, WorkspacePart::CollapsedColumnIcon { panel, .. } if *panel == pan))
        }
        Q::Bubble(id) => h.iter().find_map(|(r, hit)| {
            matches!(p.resolve_bubble(*hit), Some(BubblePart::Face { id: b, .. }) if b == id).then_some(*r)
        }),
    }
}

pub(crate) fn hit_probe(
    state: &HostState,
    points: &[[f32; 2]],
    scrolls: &[ScrollHitOffset],
) -> Vec<Option<String>> {
    points
        .iter()
        .map(|&pos| {
            state.hits.hit_test_owned_scrolled(pos, scrolls).map(|(_, owner, hit, rect)| {
                format!("{owner:?} {} {:?}", state.parts.describe_hit(*hit), rect.to_array())
            })
        })
        .collect()
}
