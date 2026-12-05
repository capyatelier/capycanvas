use std::{cell::RefCell, collections::HashMap, sync::Arc};
use accesskit::NodeId;
use ctk::{LocalHit, MountId, MountRegistry, PartTable, ScrollAreaKey, ScrollBinding, ScrollHitOffset};
use ctk_scene::{Rect, ScrollId, TransformId};
use layer_ui::{
    ApplicationMenu, ColorAction, DrawerAnchor, HeaderItem, Localizer, MessageId, NumericControl,
    Panel, UiAction,
};
use layer_ui_kit::metrics::overlay as overlay_metrics;

use crate::{
    SliderId, bubbles::BubblePart, drawers::DrawerPart, header::{HeaderPart, window_control_labels},
    hit::{ComponentKey, SceneHits, TargetQuery}, host::HostState, overlays::OverlayPart,
    panel_ctx::scroll_keys, panels::{PanelPart, PanelPartKey, toolbar::toolbar_tile_tooltip},
    property_nodes::{PropertyTarget, ScenePropertyNodes, SliderTransformBinding},
    workspace::WorkspacePart,
};

#[derive(Clone)]
enum MountedParts {
    Header(PartTable<HeaderPart>), Workspace(PartTable<WorkspacePart>),
    Drawer(PartTable<DrawerPart>), Bubble(PartTable<BubblePart>),
    Canvas(PartTable<OverlayPart>), Popups(PartTable<OverlayPart>),
    Panel(Panel, PartTable<PanelPart, PanelPartKey>),
}

macro_rules! part_slot {
    ($take:ident, $put:ident, $var:ident, $ty:ty) => {
        pub(crate) fn $take(&self, m: MountId) -> PartTable<$ty> {
            match self.by_mount.borrow_mut().remove(&m).and_then(|arc| Arc::try_unwrap(arc).ok()) {
                Some(MountedParts::$var(mut t)) => { t.clear(); t }
                _ => PartTable::new(),
            }
        }
        pub(crate) fn $put(&self, m: MountId, t: PartTable<$ty>) {
            self.by_mount.borrow_mut().insert(m, Arc::new(MountedParts::$var(t)));
        }
    };
    ($take:ident, $put:ident, $get:ident, $var:ident, $ty:ty, $op:ident) => {
        part_slot!($take, $put, $var, $ty);
        pub(crate) fn $get(&self, hit: LocalHit) -> Option<$ty> {
            match self.by_mount.borrow().get(&hit.mount)?.as_ref() {
                MountedParts::$var(t) => t.resolve_hit(hit).$op(),
                _ => None,
            }
        }
    };
}

#[derive(Clone, Default)]
pub struct ScenePartTables {
    by_mount: RefCell<HashMap<MountId, Arc<MountedParts>>>,
}

impl ScenePartTables {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn retain_live(&self, mounts: &MountRegistry<ComponentKey>) {
        self.by_mount.borrow_mut().retain(|&m, _| mounts.is_live(m));
    }
    #[cfg(test)]
    pub(crate) fn mount_parts_ptr(&self, m: MountId) -> Option<usize> {
        self.by_mount.borrow().get(&m).map(|arc| Arc::as_ptr(arc) as usize)
    }
    #[cfg(test)]
    pub(crate) fn popups_len(&self) -> usize {
        self.by_mount.borrow().values().find_map(|p| match p.as_ref() {
            MountedParts::Popups(t) => Some(t.len()),
            _ => None,
        }).unwrap_or(0)
    }

    part_slot!(take_header, put_header, header, Header, HeaderPart, cloned);
    part_slot!(take_workspace, put_workspace, Workspace, WorkspacePart);
    part_slot!(take_drawer, put_drawer, drawer, Drawer, DrawerPart, copied);
    part_slot!(take_bubble, put_bubble, bubble, Bubble, BubblePart, copied);
    part_slot!(take_canvas, put_canvas, Canvas, OverlayPart);
    part_slot!(take_popups, put_popups, popups, Popups, OverlayPart, cloned);

    pub(crate) fn take_panel(&self, m: MountId) -> PartTable<PanelPart, PanelPartKey> {
        match self.by_mount.borrow_mut().remove(&m).and_then(|arc| Arc::try_unwrap(arc).ok()) {
            Some(MountedParts::Panel(_, mut t)) => { t.clear(); t }
            _ => PartTable::new(),
        }
    }
    pub(crate) fn put_panel(&self, m: MountId, p: Panel, t: PartTable<PanelPart, PanelPartKey>) {
        self.by_mount.borrow_mut().insert(m, Arc::new(MountedParts::Panel(p, t)));
    }
    pub(crate) fn workspace(&self, hit: LocalHit) -> Option<WorkspacePart> {
        match self.by_mount.borrow().get(&hit.mount)?.as_ref() {
            MountedParts::Workspace(t) => t.resolve_hit(hit).copied(),
            MountedParts::Drawer(t) => match t.resolve_hit(hit)? {
                DrawerPart::ColumnGrip { group, panel, transform_id } => {
                    Some(WorkspacePart::GroupGrip { group: *group, panel: *panel, transform_id: *transform_id })
                }
                DrawerPart::Body { .. } => None,
            },
            MountedParts::Panel(_, t) => match t.resolve_hit(hit)? {
                PanelPart::TileGrip { group, panel, tx } => {
                    Some(WorkspacePart::GroupGrip { group: *group, panel: *panel, transform_id: *tx })
                }
                _ => None,
            },
            _ => None,
        }
    }
    pub(crate) fn with_header<R>(&self, hit: LocalHit, f: impl FnOnce(&HeaderPart) -> R) -> Option<R> {
        let map = self.by_mount.borrow();
        match map.get(&hit.mount)?.as_ref() {
            MountedParts::Header(t) => Some(f(t.resolve_hit(hit)?)),
            _ => None,
        }
    }
    pub(crate) fn with_canvas<R>(&self, hit: LocalHit, f: impl FnOnce(&OverlayPart) -> R) -> Option<R> {
        match self.by_mount.borrow().get(&hit.mount)?.as_ref() {
            MountedParts::Canvas(t) => Some(f(t.resolve_hit(hit)?)),
            _ => None,
        }
    }
    pub(crate) fn with_popups<R>(&self, hit: LocalHit, f: impl FnOnce(&OverlayPart) -> R) -> Option<R> {
        let map = self.by_mount.borrow();
        match map.get(&hit.mount)?.as_ref() {
            MountedParts::Popups(t) => Some(f(t.resolve_hit(hit)?)),
            _ => None,
        }
    }
    pub(crate) fn with_panel<R>(&self, hit: LocalHit, f: impl FnOnce(Panel, &PanelPart) -> R) -> Option<R> {
        let map = self.by_mount.borrow();
        match map.get(&hit.mount)?.as_ref() {
            MountedParts::Panel(p, t) => Some(f(*p, t.resolve_hit(hit)?)),
            _ => None,
        }
    }
    pub(crate) fn panel(&self, hit: LocalHit) -> Option<(Panel, PanelPart)> {
        self.with_panel(hit, |p, part| (p, part.clone()))
    }
    pub(crate) fn panel_for_mount(&self, mount: MountId, hit: LocalHit) -> Option<PanelPart> {
        (hit.mount == mount).then(|| self.panel(hit).map(|(_, p)| p)).flatten()
    }
    pub(crate) fn describe_hit(&self, hit: LocalHit) -> String {
        let map = self.by_mount.borrow();
        let desc = match map.get(&hit.mount).map(Arc::as_ref) {
            Some(MountedParts::Header(t)) => t.resolve_hit(hit).map(|p| format!("{p:?}")),
            Some(MountedParts::Workspace(t)) => t.resolve_hit(hit).map(|p| format!("{p:?}")),
            Some(MountedParts::Drawer(t)) => t.resolve_hit(hit).map(|p| format!("{p:?}")),
            Some(MountedParts::Bubble(t)) => t.resolve_hit(hit).map(|p| format!("{p:?}")),
            Some(MountedParts::Canvas(t) | MountedParts::Popups(t)) => t.resolve_hit(hit).map(|p| format!("{p:?}")),
            Some(MountedParts::Panel(pan, t)) => t.resolve_hit(hit).map(|p| format!("{pan:?}::{p:?}")),
            None => None,
        };
        desc.unwrap_or_else(|| format!("{hit:?}"))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LayerA11yKind { Row, Visibility, Selection, Name, RenameInput }

#[derive(Clone, Debug)]
pub(crate) enum A11yBinding {
    Action(UiAction),
    LayerBlend { layer_id: u64, anchor: Rect, document_id: Option<Arc<str>> },
    Layer { kind: LayerA11yKind, document_id: Option<Arc<str>>, layer_id: u64 },
    Slider { id: SliderId, numeric: NumericControl, value: f32 },
    SliderInput { id: SliderId, numeric: NumericControl, value: f32 },
    ToolbarTile { panel: Panel, tile_id: u32 },
    CollapsedColumnIcon { group: u32, panel: Panel },
}

#[derive(Clone, Default)]
pub(crate) struct SceneA11yBindings {
    by_mount: RefCell<HashMap<MountId, HashMap<NodeId, A11yBinding>>>,
}

impl SceneA11yBindings {
    pub(crate) fn retain_live(&self, mounts: &MountRegistry<ComponentKey>) {
        self.by_mount.borrow_mut().retain(|&m, _| mounts.is_live(m));
    }
    #[cfg(test)]
    pub(crate) fn mount_len(&self, m: MountId) -> usize {
        self.by_mount.borrow().get(&m).map_or(0, HashMap::len)
    }
    pub(crate) fn take(&self, m: MountId) -> HashMap<NodeId, A11yBinding> {
        let mut map = self.by_mount.borrow_mut().remove(&m).unwrap_or_default();
        map.clear(); map
    }
    pub(crate) fn put(&self, m: MountId, map: HashMap<NodeId, A11yBinding>) {
        self.by_mount.borrow_mut().insert(m, map);
    }
    pub(crate) fn get(&self, m: MountId, node: NodeId) -> Option<A11yBinding> {
        self.by_mount.borrow().get(&m)?.get(&node).cloned()
    }
    pub(crate) fn find_collapsed_icon(&self, node: NodeId) -> Option<(u32, Panel)> {
        self.by_mount.borrow().values().find_map(|m| match m.get(&node) {
            Some(A11yBinding::CollapsedColumnIcon { group, panel }) => Some((*group, *panel)),
            _ => None,
        })
    }
}

pub fn hit_test_scroll(
    hits: &SceneHits, parts: &ScenePartTables, pos: [f32; 2],
) -> Option<(ComponentKey, LocalHit, ScrollAreaKey, ScrollId, TransformId, f32, Rect)> {
    hits.iter_entries().filter_map(|(&rect, scroll_id, &owner, &hit)| {
        let sid = rect.contains(pos).then_some(scroll_id).flatten()?;
        parts.with_panel(hit, |_, part| match part {
            PanelPart::ScrollArea { key, tx, max_scroll_y } if *max_scroll_y > ctk::MIN_SCROLLABLE_EXTENT => {
                Some((owner, hit, *key, sid, *tx, *max_scroll_y, rect))
            }
            _ => None,
        }).flatten()
    }).last()
}

pub fn hit_test_layer_row_scrolled(
    hits: &SceneHits, parts: &ScenePartTables, mount: MountId, pos: [f32; 2],
    scroll_offsets: &[ScrollHitOffset],
) -> Option<(u64, Rect)> {
    hits.hit_test_scrolled_with(pos, scroll_offsets, |_, _, hit, rect, _| {
        (hit.mount == mount).then(|| {
            parts.with_panel(*hit, |_, part| match part {
                PanelPart::LayerRow { id, .. } => Some((*id, rect)),
                _ => None,
            }).flatten()
        }).flatten()
    })
}

pub(crate) fn extract_scene_bindings(
    hits: &SceneHits, parts: &ScenePartTables, nodes: &mut ScenePropertyNodes,
) {
    for (&rect, scroll_id, _, &hit) in hits.iter_entries() {
        let _ = parts.with_panel(hit, |panel, part| match part {
            PanelPart::ScrollArea { key, tx, max_scroll_y } => if let Some(scroll_id) = scroll_id {
                nodes.insert_scroll(*key, ScrollBinding {
                    scroll_id, transform_id: *tx, viewport_rect: rect, max_scroll_y: *max_scroll_y,
                });
            },
            PanelPart::Slider { id, tx, track_offset, vertical, .. } => {
                nodes.insert_slider((panel, id.clone()), SliderTransformBinding {
                    transform_id: *tx, track: track_offset.translate(rect.x, rect.y), vertical: *vertical,
                });
            }
            PanelPart::LayerRow { id, tx, .. } => {
                nodes.insert_transform(PropertyTarget::LayerRow(hit.mount, *id), *tx);
            }
            _ => {}
        });
    }
}

pub(crate) fn tooltip_for(
    parts: &ScenePartTables, snap: Option<&layer_ui::UiSnapshot>, hit: LocalHit,
    loc: &Localizer, max: bool,
) -> Option<String> {
    if let Some(tip) = parts.with_header(hit, |hp| match hp {
        HeaderPart::WindowControl(b) => Some(window_control_labels(loc).label_for(*b, max).to_owned()),
        HeaderPart::ZenButton => snap.and_then(|s| s.commands.iter().find(|c| c.id == layer_ui::CommandId::ZenMode)).map(|c| c.tooltip.clone()).or_else(|| Some(loc.text(MessageId::COMMAND_ZEN_MODE).to_string())),
        HeaderPart::Item { item: HeaderItem::Settings, .. } => Some(loc.text(MessageId::WORKSPACE_HEADER_SETTINGS).to_string()),
        HeaderPart::Item { item: HeaderItem::Fullscreen, .. } => Some(loc.text(MessageId::WORKSPACE_HEADER_FULLSCREEN).to_string()),
        HeaderPart::Item { item: HeaderItem::Workspaces, .. } => Some(loc.text(MessageId::WORKSPACE_WORKSPACES).to_string()),
        HeaderPart::Item { id, item: HeaderItem::Tool { control } } => {
            snap.map(|s| s.header_items.iter().find(|view| view.id == *id)
                .map_or_else(|| toolbar_tile_tooltip(*control, s, loc), |view| view.disabled_reason.as_deref().unwrap_or(&view.label).to_owned()))
        }
        HeaderPart::DrawingTab { id } => snap
            .and_then(|s| s.document.tabs.iter().find(|t| t.id == *id))
            .map(|t| t.title.clone()),
        HeaderPart::DrawingTabClose { id } => snap
            .and_then(|s| s.document.tabs.iter().find(|t| t.id == *id))
            .map(|t| format!("{} {}", loc.text(MessageId::COMMON_CLOSE), t.title)),
        _ => None,
    }).flatten() {
        return Some(tip);
    }
    if let Some(WorkspacePart::Divider { .. }) = parts.workspace(hit) {
        return Some(loc.text(MessageId::DOCUMENTS_DELIVERY_RESIZE_DOCK).to_string());
    }
    let s = snap?;
    if let Some(tip) = parts.with_canvas(hit, |part| match part {
        OverlayPart::CanvasBarAction { action, context, .. } =>
            s.canvas_bar_action(*context, action).map(|state| state.tooltip.to_owned()),
        OverlayPart::CanvasBarMenu { id: layer_ui::CanvasBarMenuId::More, .. } => Some(loc.text(MessageId::COMMON_MORE).to_string()),
        OverlayPart::CanvasBarMenu { id, context, .. } => {
            let bar = s.canvas_bar.as_ref().as_ref().filter(|bar| bar.context == *context)?;
            bar.items.iter().chain(&bar.completion).filter_map(|item| item.dropdown())
                .find(|dropdown| dropdown.menu == *id).map(|dropdown| dropdown.tooltip.to_owned())
        }
        OverlayPart::NoticeAction { notice_id, action_id, .. } => s.host.notice.as_ref().filter(|n| n.id == *notice_id)?
            .actions.iter().find(|action| action.id == *action_id)?.reason.clone(),
        _ => None,
    }) { return tip; }
    parts.with_panel(hit, |_, part| match part {
        PanelPart::ToolbarTile { control, .. } => Some(toolbar_tile_tooltip(*control, s, loc)),
        _ => None,
    }).flatten()
}

pub(crate) fn target_rect(state: &HostState, target: TargetQuery) -> Option<Rect> {
    use {HeaderPart as HP, OverlayPart as OP, PanelPart as PP, TargetQuery as Q, WorkspacePart as WP};
    let (h, p) = (&state.hits, &state.parts);
    let vp = Rect::new(0.0, 0.0, state.last_viewport[0], state.last_viewport[1]);
    let fh = |f: &dyn Fn(&HP) -> bool| h.iter().find_map(|(r, x)| p.with_header(*x, f).filter(|&ok| ok).map(|_| *r));
    let fw = |f: &dyn Fn(&WP) -> bool| h.iter().find_map(|(r, x)| p.workspace(*x).filter(f).map(|_| *r));
    let fp = |f: &dyn Fn(&PP) -> bool| h.iter().find_map(|(r, x)| p.with_panel(*x, |_, b| f(b)).filter(|&ok| ok).map(|_| *r));
    let fo = |f: &dyn Fn(&OP) -> bool| h.iter().find_map(|(r, x)| p.with_popups(*x, f).filter(|&ok| ok).map(|_| *r));
    let grip = |pan: Panel| {
        let gid = state.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&pan))?.id;
        fw(&|w| matches!(w, WP::GroupGrip { group, .. } if *group == gid))
    };
    let menu = |m| fh(&|hp| matches!(hp, HP::MenuButton(x) if *x == m));
    match target {
        Q::WindowControl(b) => fh(&|hp| matches!(hp, HP::WindowControl(x) if *x == b)),
        Q::HeaderDrag => fh(&|hp| matches!(hp, HP::DragRegion)),
        Q::CloseConfirm(d) => fo(&|op| matches!(op, OP::CloseConfirmAction { decision, .. } if *decision == d)),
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
        Q::OpacitySlider => fp(&|pt| matches!(pt, PP::Slider {
            id: SliderId::ToolbarStrength(_) | SliderId::ToolSetting("opacity" | "flow" | "strength"), ..
        })),
        Q::LayerOpacitySlider => fp(&|pt| matches!(pt, PP::Slider { id: SliderId::LayerOpacity(_), .. })),
        Q::BrushesList => fp(&|pt| matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)),
        Q::LayersList => fp(&|pt| matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)),
        Q::ProofDial => fp(&|pt| matches!(pt, PP::ProofDial { .. })),
        Q::ColorWheel => h.iter().find_map(|(r, x)| match p.panel(*x) {
            Some((_, PP::ColorWheelStage { wheel_offset: o, wheel_size: s, .. })) => {
                Some(Rect::new(r.x + o[0], r.y + o[1], s, s))
            }
            _ => None,
        }),
        Q::ColorHdrArc => fp(&|pt| matches!(pt, PP::ColorWheelStage { hdr_range: Some(_), .. })),
        Q::ColorSlot(slot) => fp(&|pt| matches!(
            pt, PP::CircleAction { action: UiAction::Color { action: ColorAction::Select { slot: s } }, .. } if *s == slot
        )),
        Q::ColorSwap => fp(&|pt| matches!(
            pt, PP::CircleAction { action: UiAction::Color { action: ColorAction::Swap }, .. }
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
        Q::Drawer => h.iter().find_map(|(r, x)| matches!(p.drawer(*x), Some(DrawerPart::Body { .. })).then_some(*r)),
        Q::DrawerGrip(pan) => {
            let drawers = &state.snapshot.as_deref()?.customization.column_drawers;
            fw(&|w| matches!(w, WP::GroupGrip { group, panel, .. } if *panel == pan && drawers.iter()
                .any(|d| matches!(d.anchor, DrawerAnchor::Column { group: g, .. } if g == *group))))
        }
        Q::GroupGrip(pan) => grip(pan),
        Q::Grip(pan) => fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)).or_else(|| grip(pan)),
        Q::Tab(pan) => fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)),
        Q::Collapsed(pan) => fw(&|w| matches!(w, WP::CollapsedColumnIcon { panel, .. } if *panel == pan)),
        Q::Bubble(id) => h.iter().find_map(|(r, x)| {
            matches!(p.bubble(*x), Some(BubblePart::Face { id: b, .. }) if b == id).then_some(*r)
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
