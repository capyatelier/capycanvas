use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

use ctk::{LocalHit, MountId, MountRegistry, PartTable, ScrollAreaKey, ScrollBinding, ScrollHitOffset};
use ctk_scene::{Rect, ScrollId, TransformId};
use layer_ui::{
    ApplicationMenu, ColorAction, DrawerAnchor, HeaderItem, Localizer, MessageId, Panel, UiAction,
};
use layer_ui_kit::metrics::overlay as overlay_metrics;

use crate::SliderId;
use crate::bubbles::BubblePart;
use crate::drawers::DrawerPart;
use crate::header::{HeaderPart, window_control_labels};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::host::HostState;
use crate::overlays::OverlayPart;
use crate::panel_ctx::scroll_keys;
use crate::panels::PanelPart;
use crate::panels::toolbar::toolbar_tile_tooltip;
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes, SliderTransformBinding};
use crate::workspace::WorkspacePart;

#[derive(Clone, Default)]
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

fn map_resolve<K: Eq + Hash, V: Clone>(
    m: &RefCell<HashMap<K, PartTable<V>>>, k: &K, hit: LocalHit,
) -> Option<V> {
    m.borrow().get(k).and_then(|t| t.resolve_hit(hit).cloned())
}

impl ScenePartTables {
    pub fn new() -> Self { Self::default() }

    pub(crate) fn sync_mounts(&mut self, registry: &MountRegistry<ComponentKey>, keys: &[ComponentKey]) {
        self.mounts_by_key.clear();
        self.owners_by_mount.clear();
        for &k in keys {
            if let Some(m) = registry.get(&k) {
                self.mounts_by_key.insert(k, m);
                self.owners_by_mount.insert(m, k);
            }
        }
        let live = |k| self.mounts_by_key.contains_key(&k);
        self.groups.get_mut().retain(|&id, _| live(ComponentKey::Group(id)));
        self.collapsed.get_mut().retain(|&id, _| live(ComponentKey::CollapsedColumn(id)));
        self.drawers.get_mut().retain(|&id, _| live(ComponentKey::Drawer(id)));
        self.bubbles.get_mut().retain(|&id, _| live(ComponentKey::Bubble(id)));
    }

    pub(crate) fn mount_for(&self, key: ComponentKey) -> MountId {
        self.mounts_by_key.get(&key).copied().unwrap_or_else(|| MountRegistry::initial_id(&key))
    }
    pub(crate) fn is_mount_live(&self, mount: MountId) -> bool {
        self.owners_by_mount.contains_key(&mount)
    }
    pub(crate) fn owner_of(&self, mount: MountId) -> Option<ComponentKey> {
        self.owners_by_mount.get(&mount).copied()
    }

    pub(crate) fn resolve_header(&self, hit: LocalHit) -> Option<HeaderPart> {
        (self.owner_of(hit.mount) == Some(ComponentKey::Header))
            .then(|| self.header.borrow().resolve_hit(hit).cloned()).flatten()
    }
    pub(crate) fn resolve_workspace(&self, hit: LocalHit) -> Option<WorkspacePart> {
        match self.owner_of(hit.mount)? {
            ComponentKey::Workspace => self.workspace.borrow().resolve_hit(hit).copied(),
            ComponentKey::Group(id) => map_resolve(&self.groups, &id, hit),
            ComponentKey::CollapsedColumn(id) => map_resolve(&self.collapsed, &id, hit),
            ComponentKey::Drawer(id) => match map_resolve(&self.drawers, &id, hit)? {
                DrawerPart::ColumnGrip { group, panel, transform_id } => {
                    Some(WorkspacePart::GroupGrip { group, panel, transform_id })
                }
                DrawerPart::Body { .. } => None,
            },
            ComponentKey::Panel(p) => match map_resolve(&self.panels, &p, hit)? {
                PanelPart::TileGrip { group, panel, tx } => {
                    Some(WorkspacePart::GroupGrip { group, panel, transform_id: tx })
                }
                _ => None,
            },
            _ => None,
        }
    }
    pub(crate) fn resolve_drawer(&self, hit: LocalHit) -> Option<DrawerPart> {
        let ComponentKey::Drawer(id) = self.owner_of(hit.mount)? else { return None };
        map_resolve(&self.drawers, &id, hit)
    }
    pub(crate) fn resolve_bubble(&self, hit: LocalHit) -> Option<BubblePart> {
        let ComponentKey::Bubble(id) = self.owner_of(hit.mount)? else { return None };
        map_resolve(&self.bubbles, &id, hit)
    }
    pub(crate) fn resolve_canvas(&self, hit: LocalHit) -> Option<OverlayPart> {
        (self.owner_of(hit.mount) == Some(ComponentKey::Canvas))
            .then(|| self.canvas.borrow().resolve_hit(hit).cloned()).flatten()
    }
    pub(crate) fn resolve_popups(&self, hit: LocalHit) -> Option<OverlayPart> {
        (self.owner_of(hit.mount) == Some(ComponentKey::Popups))
            .then(|| self.popups.borrow().resolve_hit(hit).cloned()).flatten()
    }
    pub(crate) fn resolve_panel(&self, hit: LocalHit) -> Option<(Panel, PanelPart)> {
        let ComponentKey::Panel(panel) = self.owner_of(hit.mount)? else { return None };
        Some((panel, map_resolve(&self.panels, &panel, hit)?))
    }

    pub(crate) fn describe_hit(&self, hit: LocalHit) -> String {
        self.resolve_header(hit).map(|p| format!("{p:?}"))
            .or_else(|| self.resolve_workspace(hit).map(|p| format!("{p:?}")))
            .or_else(|| self.resolve_drawer(hit).map(|p| format!("{p:?}")))
            .or_else(|| self.resolve_bubble(hit).map(|p| format!("{p:?}")))
            .or_else(|| self.resolve_canvas(hit).map(|p| format!("{p:?}")))
            .or_else(|| self.resolve_popups(hit).map(|p| format!("{p:?}")))
            .or_else(|| self.resolve_panel(hit).map(|(pan, p)| format!("{pan:?}::{p:?}")))
            .unwrap_or_else(|| format!("{hit:?}"))
    }
}

pub fn hit_test_scroll(
    hits: &SceneHits, parts: &ScenePartTables, pos: [f32; 2],
) -> Option<(ComponentKey, ScrollAreaKey, ScrollId, TransformId, f32, Rect)> {
    let mut found = None;
    for (&rect, scroll_id, &owner, hit) in hits.iter_entries() {
        if rect.contains(pos)
            && let Some(sid) = scroll_id
            && let Some((_, PanelPart::ScrollArea { key, tx, max_scroll_y })) = parts.resolve_panel(*hit)
            && max_scroll_y > ctk::MIN_SCROLLABLE_EXTENT
        {
            found = Some((owner, key, sid, tx, max_scroll_y, rect));
        }
    }
    found
}

pub fn hit_test_layer_row_scrolled(
    hits: &SceneHits, parts: &ScenePartTables, pos: [f32; 2], scroll_offsets: &[ScrollHitOffset],
) -> Option<(u64, Rect)> {
    hits.hit_test_scrolled_with(pos, scroll_offsets, |_, _, hit, rect, _| {
        match parts.resolve_panel(*hit) {
            Some((_, PanelPart::LayerRow { id, .. })) => Some((id, rect)),
            _ => None,
        }
    })
}

pub(crate) fn extract_scene_bindings(
    hits: &SceneHits, parts: &ScenePartTables, nodes: &mut ScenePropertyNodes,
) {
    for (&rect, scroll_id, _, hit) in hits.iter_entries() {
        let Some((panel, part)) = parts.resolve_panel(*hit) else { continue };
        match part {
            PanelPart::ScrollArea { key, tx, max_scroll_y } => if let Some(scroll_id) = scroll_id {
                let b = ScrollBinding { scroll_id, transform_id: tx, viewport_rect: rect, max_scroll_y };
                nodes.insert_scroll(key, b);
            },
            PanelPart::Slider { id, tx, track_offset, vertical, .. } => {
                nodes.insert_slider((panel, id), SliderTransformBinding {
                    transform_id: tx, track: track_offset.translate(rect.x, rect.y), vertical,
                });
            }
            PanelPart::LayerRow { id, tx, .. } => nodes.insert_transform(PropertyTarget::LayerRow(id), tx),
            _ => {}
        }
    }
}

pub(crate) fn tooltip_for(
    parts: &ScenePartTables, snap: Option<&layer_ui::UiSnapshot>, hit: LocalHit,
    loc: &Localizer, max: bool,
) -> Option<String> {
    if let Some(hp) = parts.resolve_header(hit) {
        let msg = match hp {
            HeaderPart::WindowControl(b) => {
                return Some(window_control_labels(loc).label_for(b, max).to_owned());
            }
            HeaderPart::ZenButton => MessageId::COMMAND_ZEN_MODE,
            HeaderPart::Item { item: HeaderItem::Settings, .. } => MessageId::WORKSPACE_HEADER_SETTINGS,
            HeaderPart::Item { item: HeaderItem::Fullscreen, .. } => MessageId::WORKSPACE_HEADER_FULLSCREEN,
            HeaderPart::Item { item: HeaderItem::Workspaces, .. } => MessageId::WORKSPACE_WORKSPACES,
            _ => return None,
        };
        return Some(loc.text(msg).to_string());
    }
    if let Some((_, PanelPart::ToolbarTile { control, .. })) = parts.resolve_panel(hit)
        && let Some(s) = snap
    {
        return Some(toolbar_tile_tooltip(control, s, loc));
    }
    None
}

pub(crate) fn find_blend_button(state: &HostState) -> Option<(u64, MountId, Rect)> {
    state.hits.iter().find_map(|(r, h)| match state.parts.resolve_panel(*h) {
        Some((_, PanelPart::LayerBlendButton { layer_id, container_mount })) => {
            Some((layer_id, container_mount, *r))
        }
        _ => None,
    })
}

pub(crate) fn target_rect(state: &HostState, target: TargetQuery) -> Option<Rect> {
    use TargetQuery as Q;
    use PanelPart as PP;
    use WorkspacePart as WP;
    use HeaderPart as HP;
    use OverlayPart as OP;
    let (h, p) = (&state.hits, &state.parts);
    let vp = Rect::new(0.0, 0.0, state.last_viewport[0], state.last_viewport[1]);
    let fh = |f: &dyn Fn(&HP) -> bool| {
        h.iter().find_map(|(r, x)| p.resolve_header(*x).filter(f).map(|_| *r))
    };
    let fw = |f: &dyn Fn(&WP) -> bool| {
        h.iter().find_map(|(r, x)| p.resolve_workspace(*x).filter(f).map(|_| *r))
    };
    let fp = |f: &dyn Fn(&PP) -> bool| {
        h.iter().find_map(|(r, x)| p.resolve_panel(*x).filter(|(_, b)| f(b)).map(|_| *r))
    };
    let fo = |f: &dyn Fn(&OP) -> bool| {
        h.iter().find_map(|(r, x)| p.resolve_popups(*x).filter(f).map(|_| *r))
    };
    let grip = |pan: Panel| {
        let gid = state.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&pan))?.id;
        fw(&|w| matches!(w, WP::GroupGrip { group, .. } if *group == gid))
    };
    let menu = |m| fh(&|hp| matches!(hp, HP::MenuButton(x) if *x == m));
    match target {
        Q::WindowControl(b) => fh(&|hp| matches!(hp, HP::WindowControl(x) if *x == b)),
        Q::HeaderDrag => fh(&|hp| matches!(hp, HP::DragRegion)),
        Q::CloseConfirm(d) => {
            fo(&|op| matches!(op, OP::CloseConfirmAction { decision, .. } if *decision == d))
        }
        Q::WorkspaceClose { discard: d } => {
            fo(&|op| matches!(op, OP::WorkspaceCloseRecoveryAction { discard } if *discard == d))
        }
        Q::CommandSearch => fo(&|op| matches!(op, OP::CommandSearchInput)),
        Q::CanvasViewInfo => Some(state.canvas_view_info_rect()),
        Q::Zen => fh(&|hp| matches!(hp, HP::ZenButton)),
        Q::MainMenu => menu(ApplicationMenu::Primary).or_else(|| menu(ApplicationMenu::File)),
        Q::Menu(m) => menu(m),
        Q::PopupMenu => state.popups.top_menu().map(|pm| pm.placed_rect(vp)),
        Q::PopupTooltip => state.popups.tooltip().map(|pm| pm.placed_rect(vp)),
        Q::LayerBlend => fp(&|pt| matches!(pt, PP::LayerBlendButton { .. })),
        Q::LayerRenameInput => fp(&|pt| matches!(pt, PP::LayerRenameInput { .. }))
            .or_else(|| state.panels.inline_rename_editor().map(|(_, e)| e.box_rect)),
        Q::SizeSlider => fp(&|pt| matches!(
            pt, PP::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"), .. }
        )),
        Q::OpacitySlider => fp(&|pt| matches!(
            pt,
            PP::Slider {
                id: SliderId::ToolbarStrength(_) | SliderId::ToolSetting("opacity" | "flow" | "strength"),
                ..
            }
        )),
        Q::LayerOpacitySlider => fp(&|pt| matches!(pt, PP::Slider { id: SliderId::LayerOpacity(_), .. })),
        Q::BrushesList => fp(&|pt| {
            matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)
        }),
        Q::LayersList => fp(&|pt| matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)),
        Q::ProofDial => fp(&|pt| matches!(pt, PP::ProofDial { .. })),
        Q::ColorWheel => h.iter().find_map(|(r, x)| match p.resolve_panel(*x) {
            Some((_, PP::ColorWheelStage { wheel_offset: o, wheel_size: s, .. })) => {
                Some(Rect::new(r.x + o[0], r.y + o[1], s, s))
            }
            _ => None,
        }),
        Q::ColorHdrArc => fp(&|pt| matches!(pt, PP::ColorWheelStage { hdr_range: Some(_), .. })),
        Q::ColorSlot(slot) => fp(&|pt| matches!(
            pt, PP::CircleAction(UiAction::Color { action: ColorAction::Select { slot: s } }) if *s == slot
        )),
        Q::ColorSwap => fp(&|pt| matches!(
            pt, PP::CircleAction(UiAction::Color { action: ColorAction::Swap })
        )),
        Q::NavigatorOverview => fp(&|pt| matches!(pt, PP::NavigatorOverview)),
        Q::LayerRow(id) => fp(&|pt| matches!(pt, PP::LayerRow { id: r, .. } if *r == id)),
        Q::RightColumnEdge => {
            let res = state.resolved.as_ref()?;
            let mid = res.work_area.x + res.work_area.width * 0.5;
            let d = res.dividers.iter()
                .filter(|d| d.band && !d.fixed && d.bounds.height > d.bounds.width && d.bounds.x > mid)
                .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x))?;
            let min_w = overlay_metrics::DIVIDER_TARGET_MIN_WIDTH;
            Some(Rect::new(d.bounds.x, d.bounds.y, d.bounds.width.max(min_w), d.bounds.height))
        }
        Q::Drawer => h.iter().find_map(|(r, x)| {
            matches!(p.resolve_drawer(*x), Some(DrawerPart::Body { .. })).then_some(*r)
        }),
        Q::DrawerGrip(pan) => {
            let drawers = &state.snapshot.as_deref()?.customization.column_drawers;
            fw(&|w| matches!(
                w,
                WP::GroupGrip { group, panel, .. } if *panel == pan && drawers.iter().any(|d| matches!(
                    d.anchor, DrawerAnchor::Column { group: g, .. } if g == *group
                ))
            ))
        }
        Q::GroupGrip(pan) => grip(pan),
        Q::Grip(pan) => {
            fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)).or_else(|| grip(pan))
        }
        Q::Tab(pan) => fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)),
        Q::Collapsed(pan) => fw(&|w| matches!(w, WP::CollapsedColumnIcon { panel, .. } if *panel == pan)),
        Q::Bubble(id) => h.iter().find_map(|(r, x)| {
            matches!(p.resolve_bubble(*x), Some(BubblePart::Face { id: b, .. }) if b == id).then_some(*r)
        }),
    }
}

pub(crate) fn hit_probe(
    state: &HostState, points: &[[f32; 2]], scrolls: &[ScrollHitOffset],
) -> Vec<Option<String>> {
    points.iter().map(|&pos| {
        state.hits.hit_test_owned_scrolled(pos, scrolls).map(|(_, owner, hit, r)| {
            format!("{owner:?} {} {:?}", state.parts.describe_hit(*hit), r.to_array())
        })
    }).collect()
}
