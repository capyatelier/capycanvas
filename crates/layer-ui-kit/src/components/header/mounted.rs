use super::*;
use super::ids::*;
use ctk::paint::{ButtonParent, MountedButton};
use accesskit::{HasPopup, Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, labeled_tab, toggle_button, union_non_empty};
use ctk::{LocalHit, MountId, PartTable, WindowControls, WindowControlsCatalog};
use layer_ui::DocumentTabs;
use crate::{CapyWindowControl, bounds_to_rect, metrics::header::*};
use crate::components::surface::{GlassTileStateSpec, glass_surface, header_fallback_surface, header_pill, paint_glass_tile_state};

const POLICY_PREVIEW_BATTERY_PERCENT: u32 = 100;

const WINDOW_CONTROL_NODES: [NodeId; 3] = [WINDOW_MINIMIZE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_CLOSE_NODE_ID];
const MENU_IDS: [&str; 9] = [
    "application-menu-file", "application-menu-edit", "application-menu-image", "application-menu-layer",
    "application-menu-select", "application-menu-filter", "application-menu-view",
    "application-menu-window", "application-primary-menu",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    DragRegion { documents: bool }, WindowControl(WindowControlButton), ZenButton, MenuButton(ApplicationMenu),
    Item { id: u32, item: HeaderItem }, DrawingTab { id: String }, DrawingTabClose { id: String },
    WorkspaceSwitch { id: String }, WorkspaceCompact, WorkspaceOptions, DrawingTabCompact { id: u32 },
    Overflow { zone: usize },
    EditorChip(layer_ui::HeaderDragSource), EditorSize(HeaderSize), EditorCanvasInfo, EditorCancel, EditorDone,
}
impl HeaderPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::DragRegion { documents } => hash_key((1u8, *documents)), Self::WindowControl(b) => hash_key((2u8, *b)),
            Self::ZenButton => hash_key(3u8),
            Self::MenuButton(m) => hash_key((4u8, std::mem::discriminant(m))),
            Self::Item { id, .. } => hash_key((5u8, *id)),
            Self::DrawingTab { id } => hash_key((6u8, id.as_str())),
            Self::WorkspaceSwitch { id } => hash_key((7u8, id.as_str())),
            Self::DrawingTabClose { id } => hash_key((8u8, id.as_str())),
            Self::WorkspaceCompact => hash_key(9u8),
            Self::WorkspaceOptions => hash_key(12u8),
            Self::DrawingTabCompact { id } => hash_key((10u8, *id)),
            Self::Overflow { zone } => hash_key((11u8, *zone)),
            Self::EditorChip(source) => hash_key((13u8, super::editor::chip_key(*source))),
            Self::EditorSize(size) => hash_key((14u8, size.id())),
            Self::EditorCanvasInfo => hash_key(15u8),
            Self::EditorCancel => hash_key(16u8),
            Self::EditorDone => hash_key(17u8),
        }
    }
}

pub(super) trait ChromeControl {
    fn key(&self) -> u64;
    fn focus_node(&self) -> Option<NodeId>;
}
impl ChromeControl for HeaderPart {
    fn key(&self) -> u64 { self.part_key() }
    fn focus_node(&self) -> Option<NodeId> { Some(part_node(self)) }
}

pub(super) struct ChromeMount<O, P> { pub owner: O, pub(super) id: MountId, pub parts: PartTable<P> }
impl<O: Copy, P: ChromeControl> ChromeMount<O, P> {
    pub fn new(owner: O, id: MountId) -> Self { Self { owner, id, parts: PartTable::new() } }
    pub fn hit(&mut self, part: P) -> LocalHit { self.parts.register_hit(self.id, part.key(), part) }
    pub fn tipped_hit(&mut self, part: P, tip: &str) -> LocalHit {
        let key = part.key();
        let hit = self.hit(part);
        self.parts.declare_tip(&key, tip);
        hit
    }
    pub fn button(&mut self, part: P, enabled: bool) -> MountedButton {
        let node = part.focus_node().expect("mounted button must have a focus node");
        MountedButton { node, hit: self.hit(part), enabled }
    }
}

pub fn part_node(part: &HeaderPart) -> NodeId {
    match part {
        HeaderPart::ZenButton => ZEN_NODE_ID,
        HeaderPart::WindowControl(button) => WINDOW_CONTROL_NODES[button.index()],
        HeaderPart::MenuButton(menu) => menu_node_id(*menu),
        HeaderPart::DrawingTab { id } => drawing_tab_node_id(id),
        _ => ctk::a11y::keyed_node(HEADER_MENU_BASE, part.part_key()),
    }
}

pub fn menu_node_id(menu: ApplicationMenu) -> NodeId { NodeId(HEADER_MENU_BASE + menu_idx(menu) as u64) }
fn menu_idx(menu: ApplicationMenu) -> usize {
    ApplicationMenu::ALL.iter().position(|m| *m == menu).unwrap_or(8)
}
fn push_a11y<O>(out: &mut PaintCtx<'_, LocalHit, O>, ch: &mut Vec<NodeId>, id: NodeId, f: impl FnOnce() -> Node) {
    if out.declares_a11y() && !ch.contains(&id) { out.a11y(None, id, f); ch.push(id); }
}
impl<O: Copy + Eq + std::hash::Hash> ChromeMount<O, HeaderPart> {
    fn bind_header(&mut self, out: &mut PaintCtx<'_, LocalHit, O>, part: HeaderPart, rect: Rect,
        interactive: Option<bool>, children: &mut Vec<NodeId>, make_node: impl FnOnce() -> Node,
    ) -> Interaction {
        let button = self.button(part, interactive.unwrap_or(false));
        if interactive.is_some() { button.bind(out, self.owner, rect, ButtonParent::Children(children), make_node) }
        else { out.interaction_for_owned(&self.owner, &button.hit, Some(button.node)) }
    }
}
fn popup_button(name: impl Into<String>, label: impl Into<String>, rect: Rect) -> Node {
    let mut node = labeled_button(name, label, rect);
    node.set_has_popup(HasPopup::Menu);
    node
}
fn menu_button_node(loc: &Localizer, menu: ApplicationMenu, rect: Rect) -> Node {
    popup_button(MENU_IDS[menu_idx(menu)], menu.localized_label(loc).as_ref(), rect)
}
pub fn window_control_probes(mount: MountId) -> [LocalHit; 3] {
    WindowControlButton::ALL.map(|b| LocalHit::probe(mount, HeaderPart::WindowControl(b).part_key()))
}
#[derive(Clone, Copy, Default)]
pub struct HeaderPaintBounds {
    pub rect: Rect,
    pub tab_strip: Rect,
    pub tab_gap: f32,
    pub workspace_switcher: Option<Rect>,
}

pub struct HeaderPaintFrame {
    pub want_inventory: bool,
    pub theme: crate::CapyTheme,
    pub viewport: [f32; 2],
    pub chrome: WindowChromeState,
    pub window_control_order: ctk::WindowControlOrder,
    pub system_status: SystemStatus,
    pub zen_effect: ctk_scene::EffectId,
}

fn window_control_disc(theme: &CapyTheme, button: WindowControlButton, rect: Rect) -> Rect {
    let class = if button == WindowControlButton::Close { CapyWindowControl::Close } else { CapyWindowControl::Standard };
    theme.window_controls_style(class, button, ctk::WindowControlShape::Disc, ctk::SurfaceTone::Glass, Interaction::NONE).disc(rect)
}

fn disc_shape(theme: &CapyTheme) -> ShapeKind {
    theme.button_style(CapyButton::CircleIcon, ctk::SurfaceTone::Glass, Interaction::NONE).shape
}

fn glass_discs(theme: &CapyTheme, chrome: WindowChromeState) -> bool {
    chrome.control_shape == ctk::WindowControlShape::Disc && theme.palette.header_glass.is_some()
}

pub(super) fn paint_caption_backing<T, O>(
    out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, chrome: WindowChromeState, viewport: [f32; 2],
    size: HeaderSize, buttons: &[(WindowControlButton, Rect)], uniform_corners: bool,
) {
    if chrome.control_shape == ctk::WindowControlShape::Disc {
        if glass_discs(theme, chrome) {
            for &(button, rect) in buttons {
                let disc = window_control_disc(theme, button, rect);
                glass_surface(out, theme, CapySurface::HeaderBar, disc, Radii::capsule(disc), disc_shape(theme), GlassMode::CanvasBlur);
            }
        }
        return;
    }
    let Some(group) = buttons.iter().map(|(_, r)| *r).reduce(Rect::union) else { return };
    let corner = layer_ui::tile_corner_radius(size.tile(), size.tile());
    let radii = if uniform_corners { Radii::uniform(corner.min(group.height * 0.5)) }
        else if group.x <= 0.0 { Radii::new(0.0, 0.0, corner, 0.0) }
        else { Radii::new(0.0, 0.0, 0.0, corner) };
    header_pill(out, theme, CapySurface::HeaderBar, group,
        ctk::concentric_window_radii(group, radii, viewport, chrome.outer_corner_radius));
}

pub(super) fn paint_caption_controls<T, O>(
    out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, chrome: WindowChromeState, metrics: WindowControlMetrics,
    buttons: &[(WindowControlButton, Rect)],
    mut bind: impl FnMut(&mut PaintCtx<'_, T, O>, WindowControlButton, Rect) -> Interaction,
) -> Rect {
    let controls = WindowControls { class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::Close, metrics, viewport_width: 0.0, chrome };
    let discs = glass_discs(theme, chrome);
    out.with_tone(if discs { ctk::SurfaceTone::Glass } else { out.tone }, |out| {
        buttons.iter().fold(Rect::ZERO, |bounds, &(button, rect)| {
            let state = bind(out, button, rect);
            if button == WindowControlButton::Maximize { out.mark_window_part(rect, ctk_scene::WindowPart::Maximize); }
            if discs {
                let disc = window_control_disc(theme, button, rect);
                let disc_state = state.with(Interaction::PRESSED, state.is_pressed() && state.is_hovered())
                    .with(Interaction::CONTACT, state.is_contacted() && state.is_hovered());
                paint_glass_tile_state(out, theme, disc, GlassTileStateSpec {
                    radii: Radii::capsule(disc),
                    shape: disc_shape(theme),
                    base_fill: Color::TRANSPARENT,
                    fade_rgb: theme.palette.text,
                    on_glass: true,
                    tint_weights: [0.0, 0.0],
                    border: Border::NONE,
                    focus_ring: None,
                    transition: Some(theme.metrics.motion.control_state()),
                }, disc_state);
            }
            controls.paint_button(out, theme, button, rect, state);
            union_non_empty(bounds, rect)
        })
    })
}

fn paint_window_controls<O: Copy + Eq + std::hash::Hash>(
    controls: &mut ChromeMount<O, HeaderPart>, out: &mut PaintCtx<'_, LocalHit, O>, f: &HeaderPaintFrame,
    size: HeaderSize, emit_hits: bool, loc: &Localizer, ch: &mut Vec<NodeId>,
) -> Rect {
    let labels = std::cell::LazyCell::new(|| window_control_labels(loc));
    let metrics = window_control_metrics(size);
    let layout = metrics.layout_ordered(f.viewport[0], f.chrome, f.window_control_order);
    paint_caption_controls(out, &f.theme, f.chrome, metrics, layout.as_slice(), |out, button, rect| {
        controls.bind_header(out, HeaderPart::WindowControl(button), rect, emit_hits.then_some(true), ch,
            || ctk::a11y::action_button(labels.label_for(button, f.chrome.maximized), rect))
    })
}

pub fn header_tool_state(
    item: HeaderItem, view: Option<&layer_ui::HeaderItemView>, fullscreen: bool, settings_open: bool,
    drawer_open: bool, open_menu: Option<ApplicationMenu>,
) -> (&'static str, bool, bool, bool, bool) {
    match item {
        HeaderItem::Menu => ("menu", true, open_menu == Some(ApplicationMenu::Primary), false, false),
        HeaderItem::Settings => ("settings", true, settings_open, drawer_open, false),
        HeaderItem::Fullscreen => {
            (if fullscreen { "fullscreen-exit" } else { "fullscreen-enter" }, true, fullscreen, false, false)
        }
        HeaderItem::Tool { control } => view
            .map_or((control.icon(), false, false, drawer_open, control.has_variants()), |view|
                (view.icon, view.enabled, view.selected, drawer_open, view.has_variants)),
        _ => ("menu", true, false, false, false),
    }
}

pub struct HeaderContent<'a> {
    pub drag: Option<(&'a DocumentTabDragState, u64)>,
    pub edit_drag: Option<&'a super::editor::HeaderEditDrag>,
    pub canvas_info: bool,
    pub model: HeaderModel<'a>,
    pub active_workspace: Option<&'a str>,
    pub workspace_fallback: MessageId,
    pub workspace_ready: bool,
    pub settings_open: bool,
    pub zen_mode: bool,
    pub zen_icon: &'static str,
    pub geometry: &'a HeaderGeometry,
    pub tools: &'a [layer_ui::HeaderItemView],
    pub header_offers: Option<&'a layer_ui::Offers>,
    pub color_pair: Option<ColorPair>,
    pub drawer: Option<(u32, layer_ui::DrawerSource)>,
    pub fixed_settings: bool,
    pub zen_hidden: bool,
    pub open_menu: Option<ApplicationMenu>,
    pub unsaved_mark: Option<layer_ui::UnsavedMark>,
}

pub fn mount_header<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, f: &HeaderPaintFrame,
    content: Option<HeaderContent<'_>>,
) -> (PartTable<HeaderPart>, HeaderPaintBounds) {
    let loc = content.as_ref().map(|c| Arc::clone(c.model.loc))
        .unwrap_or_else(|| Localizer::shared(layer_ui::UiLanguage::English));
    let mut controls = ChromeMount::new(owner, mount);
    let mut ch = Vec::new();
    let size = content.as_ref().map_or(HeaderSize::Small, |c| c.geometry.size);
    let top = header_top_inset(f.chrome);
    let mut painted = HeaderPaintBounds {
        rect: Rect::new(0.0, top, f.viewport[0], size.height()),
        ..Default::default()
    };
    let bounds = if let Some(content) = content.as_ref() {
        paint_header_into(&mut controls, f, content, out, &mut ch, &mut painted)
    } else {
        if !painted.rect.is_empty() { out.window_drag_hit(painted.rect, controls.hit(HeaderPart::DragRegion { documents: false })); }
        let m = &f.theme.metrics;
        let i = m.header_fallback_inset;
        let fb = Rect::new(i, i, (f.viewport[0] - i * 2.0).max(FALLBACK_MIN_WIDTH), m.header_fallback_height);
        header_fallback_surface(out, &f.theme, fb);
        let wc_layout = window_control_metrics(size).layout_ordered(f.viewport[0], f.chrome, f.window_control_order);
        paint_caption_backing(out, &f.theme, f.chrome, f.viewport, size, wc_layout.as_slice(), false);
        let wc = paint_window_controls(&mut controls, out, f, size, true, &loc, &mut ch);
        union_non_empty(fb, wc)
    };
    out.set_base_rect(bounds, false);
    if out.declares_a11y() && !ch.is_empty() {
        let mut rect = ak_rect(painted.rect);
        if content.is_none() { rect.y1 = f64::from(A11Y_FALLBACK_HEIGHT); }
        let label = loc.text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || {
            container_node(Role::Toolbar, "title-bar", label.as_ref(), rect, ch)
        });
    }
    (controls.parts, painted)
}

fn paint_header_into<O: Copy + Eq + std::hash::Hash>(
    controls: &mut ChromeMount<O, HeaderPart>, f: &HeaderPaintFrame, content: &HeaderContent<'_>,
    out: &mut PaintCtx<'_, LocalHit, O>, ch: &mut Vec<NodeId>,
    painted: &mut HeaderPaintBounds,
) -> Rect {
    use {ApplicationMenu as AM, HeaderItem as I, HeaderPart as P};
    let model = &content.model;
    let edit = content.edit_drag.filter(|_| model.editing);
    let geom = edit.map_or(content.geometry, |drag| &drag.preview().geometry);
    let held = edit.filter(|drag| !drag.is_dropped()).map(|drag| (drag.source(), drag.preview()));
    let (theme, m) = (&f.theme, &f.theme.metrics);
    let dim = theme.backdrop_content_opacity(out, "header");
    let (size, zen, loc) = (geom.size, content.zen_hidden, model.loc);
    let (fullscreen, editing) = (f.chrome.fullscreen || model.fullscreen, model.editing);
    let (pill_r, mut union_bounds) = (layer_ui::tile_corner_radius(size.tile(), size.tile()), Rect::ZERO);
    let open_menu = content.open_menu;
    let menu_unsaved = content.unsaved_mark == Some(layer_ui::UnsavedMark::MainMenu);
    let paint_pill = |out: &mut PaintCtx<'_, LocalHit, O>, b: &mut Rect, cls: CapySurface, r: Rect| {
        *b = b.union(r); out.record_damage(r);
        out.with_effect(f.zen_effect, |o| header_pill(o, theme, cls, r,
            ctk::connected_radii(pill_r.min(r.height * 0.5), content.drawer.map_or([false; 4], |(_, s)| s.corners(crate::theme::rect_to_bounds(r))))))
    };
    let paint_zen = |out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, HeaderPart>, b: &mut Rect, ch: &mut Vec<NodeId>, r: Rect, content_opacity: f32| {
        *b = b.union(r); out.record_damage(r);
        let hit = controls.hit(P::ZenButton);
        let st = out.interaction_for_owned(&controls.owner, &hit, Some(ZEN_NODE_ID));
        paint_zen_button(out, theme, r, content.zen_icon, size.capy_icon() as f32, st, content_opacity);
        if editing { return; }
        let shape = theme.button_style(CapyButton::Header, out.tone, st).shape;
        out.shaped_hit(r, shape, tile_radii(r, None), ctk_scene::CursorIcon::Default, hit);
        ctk::paint::MountedFocus::Button.register(out, controls.owner, hit, ZEN_NODE_ID);
        push_a11y(out, ch, ZEN_NODE_ID, || toggle_button("zen-capy", loc.text(MessageId::COMMAND_ZEN_MODE).as_ref(), r, content.zen_mode, true));
    };
    if !zen {
        if !painted.rect.is_empty() { out.window_drag_hit(painted.rect, controls.hit(P::DragRegion { documents: false })); }
        for region in &geom.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() { out.window_drag_hit(r, controls.hit(P::DragRegion { documents: false })); }
        }
    }
    for bar in &geom.bars {
        let r = bounds_to_rect(bar.bounds);
        if r.is_empty() { continue; }
        paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, r);
    }

    let live = !zen && !editing;
    let held_item = held.and_then(|(source, preview)| match source {
        layer_ui::HeaderDragSource::Item(id) => Some((id, bounds_to_rect(preview.held), preview.detached)),
        _ => None,
    });
    let slide = m.motion.tab_slide();
    let neighbours: Vec<_> = geom.items.iter().filter(|p| held_item.is_none_or(|(id, ..)| p.id != id)).map(|p| (p.id, bounds_to_rect(p.bounds)))
        .map(|(id, rect)| (id, if held.is_none() { rect } else { ctk::slide_rect(out, ("header-item", id), rect, Some(slide)) }))
        .collect();
    let placed = neighbours.into_iter().chain(held_item.map(|(id, rect, _)| (id, rect)));
    for (id, rect) in placed {
        let Ok(entry) = model.header.entry(id) else { continue };
        let item = entry.item;
        if rect.is_empty() { continue; }
        let ghost = held_item.filter(|(held, ..)| *held == id)
            .map(|(_, rect, removing)| ctk::PickupGhost { rect, removing }.begin(out, theme));
        if editing && ghost.is_none() {
            out.hit_unconditional_cursor(rect, ctk_scene::CursorIcon::Grab, controls.hit(P::Item { id, item }));
        }
        'item: {
        if item == I::Capy { paint_zen(out, controls, &mut union_bounds, ch, rect, dim); break 'item; }
        if matches!(item, I::Clock | I::Battery) && !fullscreen && !editing { break 'item; }
        if (item == I::Clock && !editing && f.system_status.clock_text.is_none())
            || (item == I::Battery && !editing && f.system_status.battery.is_none()) { break 'item; }
        let grouped = geom.bars.iter().any(|bar| bar.items.contains(&id));
        let compact_ws = item == I::Workspaces && geom.compact.contains(&id);
        let standalone_action = !grouped
            && matches!(item, I::Menu | I::Settings | I::Fullscreen | I::Tool { .. })
            && content.drawer.is_none_or(|(drawer_id, _)| drawer_id != id);
        if item == I::Workspaces && !compact_ws {
            let height = (m.control_height + 2. * m.spacing.pad_compact).min(rect.height);
            let well = Rect::new(rect.x, rect.y + (rect.height - height) * 0.5, rect.width, height);
            let surface = paint_pill(out, &mut union_bounds, CapySurface::HeaderWorkspaces, well);
            if f.want_inventory && !zen { painted.workspace_switcher = surface; }
        } else if item != I::Space && !grouped && !standalone_action && !compact_ws {
            paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect);
        }
        out.with_effect(f.zen_effect, |out| match item {
            I::DocumentTitle => {
                let tabs = model.tabs;
                let drag_snap = content.drag.and_then(|(drag, now_ns)| drag.visual_for(tabs, now_ns));
                painted.tab_strip = rect;
                painted.tab_gap = size.gap();
                if live { out.window_drag_hit(rect, controls.hit(P::DragRegion { documents: true })); }
                let compact = tabs.len() > 1 && DocumentTabs::compact(rect.width, tabs.len());
                let fallback = loc.text(MessageId::DOCUMENTS_UNTITLED);
                let drag = drag_snap.as_ref().map(|(src, dx, offsets)| DocumentTabDragVisual { source_index: *src, dragged_x: *dx, offsets });
                let mut tab_nodes = Vec::new();
                let tone = if theme.palette.header_glass.is_some() { ctk::SurfaceTone::Glass } else { out.tone };
                out.with_tone(tone, |out| paint_document_tabs(out, theme, &DocumentTabsSpec { rect, gap: size.gap(), tabs, compact, fallback_title: fallback.as_ref(), drag, dim },
                    |out, idx, tab_r, close_r| {
                        if compact {
                            let st = controls.bind_header(out, P::DrawingTabCompact { id }, tab_r, live.then_some(true), ch, || {
                                popup_button("drawing-tabs-compact", loc.text(MessageId::NATIVE_HEADER_DRAWINGS).as_ref(), tab_r)
                            });
                            return (st, Interaction::NONE);
                        }
                        let tab = &tabs[idx];
                        let tab_st = controls.bind_header(out, P::DrawingTab { id: tab.id.clone() }, tab_r, live.then_some(true),
                            &mut tab_nodes, || drawing_tab_node(tab, loc, tab_r));
                        let close_st = close_r.map_or(Interaction::NONE, |cr| controls.bind_header(out,
                            P::DrawingTabClose { id: tab.id.clone() }, cr, live.then_some(true), &mut tab_nodes, || labeled_button(
                                format!("drawing-tab-close-{}", tab.id), format!("{} {}", loc.text(MessageId::COMMON_CLOSE), tab.title), cr)));
                        (tab_st, close_st)
                    },
                ));
                if live && let [tab] = tabs {
                    push_a11y(out, &mut tab_nodes, drawing_tab_node_id(&tab.id), || drawing_tab_node(tab, loc, rect));
                }
                if !tab_nodes.is_empty() {
                    push_a11y(out, ch, DRAWING_TABS_NODE_ID, || container_node(
                        Role::TabList, "drawing-tabs", loc.text(MessageId::NATIVE_HEADER_DRAWINGS).as_ref(), ak_rect(rect), tab_nodes));
                }
            }
            I::MenuLabels => out.with_opacity(dim, |out| {
                let compact = geom.compact.contains(&id) || rect.width < m.header_compact_menu_threshold;
                paint_header_menu_bar(out, theme, rect, compact.then(|| (size.icon() as f32, menu_unsaved)), loc, open_menu, |out, menu, label, r| {
                    let trigger = (live && !compact).then(|| ctk::PopupTrigger::new(ctk::PopupGroup::menu_bar("application-menu"), menu_node_id(menu)));
                    out.with_popup_trigger(trigger, |out| controls.bind_header(out, P::MenuButton(menu), r, live.then_some(true), ch,
                        || popup_button(MENU_IDS[menu_idx(menu)], label, r)))
                });
            }),
            I::Workspaces => {
                let sw = model.workspaces;
                let fallback = loc.text(content.workspace_fallback);
                let active_ws = content.active_workspace;
                let active_idx = active_ws.and_then(|aid| sw.iter().position(|c| c.id == aid));
                let ready = content.workspace_ready;
                let spec = WorkspaceSwitcherSpec {
                    rect, compact: compact_ws, choices: sw,
                    active_idx, ready, fallback_title: fallback.as_ref(), has_options: model.has_options, inherited_ink: None,
                };
                let bind_choice = |out: &mut PaintCtx<'_, LocalHit, O>, target: WorkspaceSwitcherTarget, pr: Rect| {
                    let idx = match target {
                        WorkspaceSwitcherTarget::Choice(idx) => idx,
                        target => {
                            let (part, name, label) = match target {
                                WorkspaceSwitcherTarget::Options => (P::WorkspaceOptions, "workspace-switcher-options", MessageId::WORKSPACE_SWITCHER_OPTIONS),
                                _ => (P::WorkspaceCompact, "workspace-switcher-compact", MessageId::WORKSPACE_WORKSPACES),
                            };
                            return controls.bind_header(out, part, pr, live.then_some(ready), ch, || popup_button(name, loc.text(label).as_ref(), pr));
                        }
                    };
                    let c = &sw[idx];
                    controls.bind_header(out, P::WorkspaceSwitch { id: c.id.clone() }, pr, live.then_some(ready), ch, || toggle_button(
                        format!("workspace-switch-{}", c.id), c.name.as_str(), pr, active_ws == Some(c.id.as_str()), ready))
                };
                if compact_ws {
                    let standalone = !grouped;
                    paint_workspace_switcher_with_backing(
                        out, theme, &spec, dim,
                        standalone.then_some(|out: &mut PaintCtx<'_, LocalHit, O>| {
                            let _ = paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect);
                        }),
                        bind_choice,
                    );
                } else {
                    out.with_opacity(dim, |out| paint_workspace_switcher(out, theme, &spec, bind_choice));
                }
            }
            I::Clock => out.with_opacity(dim, |out| if let Some(t) = f.system_status.clock_text.as_deref().or(editing.then_some("12:00")) {
                paint_header_clock(out, theme, rect, t);
                if live { push_a11y(out, ch, part_node(&P::Item { id, item }), || {
                    ctk::a11y::label_node("system-clock", t, rect)
                }); }
            }),
            I::Battery => out.with_opacity(dim, |out| if let Some(b) = f.system_status.battery.or_else(|| editing.then_some(Battery {
                percent: POLICY_PREVIEW_BATTERY_PERCENT, charging: false, low: false,
            })) {
                paint_battery_glyph(out, theme, rect, b, size.icon() as f32);
                if live { push_a11y(out, ch, part_node(&P::Item { id, item }), || {
                    ctk::a11y::label_node("system-battery", format!("{} {}%", item.localized_label(loc), b.percent), rect)
                }); }
            }),
            I::Menu | I::Settings | I::Fullscreen | I::Tool { .. } => {
                let view = content.tools.iter().find(|view| view.id == id);
                let (icon, enabled, selected, drawer_open, has_variants) = header_tool_state(item, view,
                    model.fullscreen, content.settings_open, content.drawer.is_some_and(|(item, _)| item == id), open_menu);
                let part = if item == I::Menu { P::MenuButton(AM::Primary) } else { P::Item { id, item } };
                let offered = !matches!(item, I::Tool { .. }) || view.is_some_and(|v| v.menu)
                    || content.header_offers.is_some_and(|o| o.offers_header_item(id));
                let steer = match item {
                    I::Tool { control } if !editing => Some(ctk_scene::SteerTarget::yield_to_popup(
                        if !view.is_some_and(|v| v.menu) && control.switches_drawer_in(content.fixed_settings) { layer_ui::steer_header_switch() } else { layer_ui::steer_header_tool(id) }
                    )),
                    _ => None,
                };
                let st = out.with_steer(steer, |out| controls.bind_header(out, part, rect, live.then_some(offered && (enabled || has_variants)), ch, || {
                    if item == I::Menu { return menu_button_node(loc, AM::Primary, rect); }
                    let mut node = toggle_button(format!("header-item-{id}"),
                        view.map_or_else(|| item.localized_label(loc), |v| v.label.clone()), rect, selected, enabled || has_variants);
                    if view.is_some_and(|v| v.menu) { node.set_has_popup(HasPopup::Menu); }
                    node
                })).with(Interaction::SELECTED, selected).with(Interaction::DISABLED, !enabled);
                let glyph = match view.and_then(|v| v.resolved_control) {
                    Some(layer_ui::ToolbarControl::Color) => content.color_pair.map_or(ControlGlyph::static_symbol(icon), ControlGlyph::Colors),
                    Some(layer_ui::ToolbarControl::Divider) => ControlGlyph::Divider,
                    _ => ControlGlyph::static_symbol(icon),
                };
                let tile = TileButton {
                    variant_marker: has_variants.then(|| if grouped { rect } else { rect.inset(ctk_scene::Edges::all(m.spacing.sm)) }),
                    drawer_source: content.drawer.filter(|_| drawer_open).map(|(_, source)| source),
                    unsaved: item == I::Menu && menu_unsaved,
                    ..TileButton::new(rect, glyph, size.icon() as f32, st, TileSurface::Glass { on_title_bar: true })
                };
                tile.pressed(out, theme, ("header-item", id), |out, tile| {
                    if standalone_action {
                        let _ = paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect);
                    }
                    out.with_opacity(dim, |out| { tile.paint(out, theme); });
                });
            }
            I::Space | I::Capy => {}
        });
        }
        if let Some(scope) = ghost { scope.end(out); }
    }
    for (zone, overflow) in geom.overflow.iter().enumerate() {
        let Some(ob) = overflow else { continue };
        let rect = bounds_to_rect(*ob);
        if rect.is_empty() { continue; }
        let standalone = !geom.bars.iter().any(|b| b.overflow == Some(zone));
        let st = controls.bind_header(out, P::Overflow { zone }, rect, (!zen).then_some(true), ch, || popup_button(
            format!("header-overflow-{zone}"), layer_ui::HeaderZone::ALL[zone].overflow_label(loc).as_ref(), rect));
        let mut tile = TileButton::new(rect, ControlGlyph::static_symbol(HEADER_OVERFLOW_ICON), size.icon() as f32, st, TileSurface::Glass { on_title_bar: true });
        tile.unsaved = content.unsaved_mark == Some(layer_ui::UnsavedMark::Overflow(layer_ui::HeaderZone::ALL[zone]));
        out.with_effect(f.zen_effect, |out| tile.pressed(out, theme, ("header-overflow", zone), |out, tile| {
            if standalone {
                let _ = paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect);
            }
            tile.paint(out, theme);
        }));
    }
    if let Some(bounds) = geom.recovery {
        let rect = bounds_to_rect(bounds);
        if !rect.is_empty() {
            let (icon, _, selected, ..) = header_tool_state(I::Menu, None, fullscreen, content.settings_open, false, open_menu);
            let st = controls.bind_header(out, P::MenuButton(AM::Primary), rect, (!zen).then_some(true), ch, || popup_button(
                MENU_IDS[menu_idx(AM::Primary)], loc.text(MessageId::NATIVE_HEADER_RECOVERY_HELP).as_ref(), rect))
                .with(Interaction::SELECTED, selected);
            let mut tile = TileButton::new(rect, ControlGlyph::static_symbol(icon), size.icon() as f32, st, TileSurface::Glass { on_title_bar: true });
            tile.unsaved = menu_unsaved;
            out.with_effect(f.zen_effect, |out| tile.pressed(out, theme, "header-recovery", |out, tile| {
                let _ = paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect);
                tile.paint(out, theme);
            }));
        }
    }
    if geom.capy_item.is_none() {
        let zr = bounds_to_rect(geom.zen_button);
        if !zr.is_empty() { paint_zen(out, controls, &mut union_bounds, ch, zr, 1.0); }
    }
    if editing {
        let target = held.and_then(|(_, preview)| preview.target).map(|(zone, _)| zone.index());
        for (index, zone) in geom.zones.iter().enumerate() {
            let zone = bounds_to_rect(*zone);
            let color = theme.palette.header_zone.with_alpha(theme.metrics.header_zone_alpha[usize::from(target != Some(index))]);
            for y in [zone.y, zone.max_y() - 1.0] { out.declare(Rect::new(zone.x, y, zone.width, 1.0)).fill(color).finish(); }
        }
    }
    if let Some(editor) = model.editor_layout(f.viewport[0], header_top_inset(f.chrome), m) {
        let capacity = model.header.entries().count() < 128;
        let paint = super::editor::HeaderEditorPaint { layout: &editor, size, canvas_info: content.canvas_info, capacity };
        union_bounds = union_bounds.union(super::editor::paint_header_editor(out, controls, theme, &paint, loc, ch));
    }
    if let Some((source, preview)) = held.filter(|(source, _)| !matches!(source, layer_ui::HeaderDragSource::Item(_))) {
        ctk::PickupGhost { rect: bounds_to_rect(preview.held), removing: false }
            .paint(out, theme, |out, rect| super::editor::paint_chip(out, theme, source, rect, loc, Interaction::NONE));
    }
    let wc_layout = window_control_metrics(size).layout_ordered(f.viewport[0], f.chrome, f.window_control_order);
    out.with_effect(f.zen_effect, |o| paint_caption_backing(o, &f.theme, f.chrome, f.viewport, size, wc_layout.as_slice(), false));
    let wc = out.with_effect(f.zen_effect, |o| o.with_opacity(dim, |o| paint_window_controls(controls, o, f, size, !zen, loc, ch)));
    union_non_empty(union_bounds, wc)
}

fn drawing_tab_node(tab: &layer_ui::DocumentTab, loc: &Localizer, rect: Rect) -> Node {
    let name = if tab.modified { format!("• {}", tab.title) } else { tab.title.clone() };
    let mut node = labeled_tab(format!("drawing-tab-{}", tab.id), name, ak_rect(rect));
    if tab.active { node.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
    node
}
