use std::sync::Arc;
use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{TreeBuilder, ak_rect, container_node, index_in_range, labeled_button, toggle_button};
use ctk::{
    DocumentTabBar, FocusEntry, FocusScopeId, Interaction, LocalHit, MenuBar, MountId,
    MountRegistry, PartTable, PillStrip, PointerEvent, PointerPhase, TypeStyle, Update,
    WindowControlA11yIds, WindowControls, click_button_pointer, fit_strip, hash_key,
    strip_natural_width, with_shared_measurer,
};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, WindowControlMetrics,
};
use ctk_scene::{CursorIcon, Radii, Rect, ShapeKind, TextMeasureRequest, TextStyle};
use layer_ui::{
    ApplicationMenu, CommandId, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer,
    MessageId, TitleBarRole, UiAction, UiSnapshot, WorkspaceCommand, ZenIcon,
};
use layer_ui_kit::components::surface::{
    GlassState, header_centered_text, header_fallback_surface, header_icon, header_pill, zen_button,
};
use layer_ui_kit::{
    CAPY_METRICS, CapyButton, CapyMetrics, CapySurface, CapyTabBar, CapyWindowControl, bounds_to_rect,
    metrics::header::*,
};
use crate::a11y::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_update, labeled_tab, maybe_action_update, union_non_empty,
};
use crate::{
    glass::GlassSurfaceId, hit::{ComponentKey, WindowControlButton},
    host::{BuildFrameCtx, CapyCtx, CapyEventCtx}, panels::AppIntent,
    retained::{CHROME_DEP_GLASS, CHROME_DEP_HEADER, CHROME_DEP_THEME, CapyPaintCtx},
};

const WINDOW_CONTROL_A11Y: WindowControlA11yIds = WindowControlA11yIds {
    minimize: WINDOW_MINIMIZE_NODE_ID, maximize: WINDOW_MAXIMIZE_NODE_ID, close: WINDOW_CLOSE_NODE_ID,
};
const MENU_IDS: [&str; 9] = [
    "application-menu-file", "application-menu-edit", "application-menu-image", "application-menu-layer",
    "application-menu-select", "application-menu-filter", "application-menu-view",
    "application-menu-window", "application-primary-menu",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    DragRegion,
    WindowControl(WindowControlButton),
    ZenButton,
    MenuButton(ApplicationMenu),
    Item { id: u32, item: HeaderItem },
    DrawingTab { id: String },
    WorkspaceSwitch { id: String },
}
impl HeaderPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::DragRegion => hash_key(1u8),
            Self::WindowControl(b) => hash_key((2u8, *b)),
            Self::ZenButton => hash_key(3u8),
            Self::MenuButton(m) => hash_key((4u8, std::mem::discriminant(m))),
            Self::Item { id, .. } => hash_key((5u8, *id)),
            Self::DrawingTab { id } => hash_key((6u8, id.as_str())),
            Self::WorkspaceSwitch { id } => hash_key((7u8, id.as_str())),
        }
    }
}

fn reg(parts: &mut PartTable<HeaderPart>, mount: MountId, part: HeaderPart) -> LocalHit {
    parts.register_hit(mount, part.part_key(), part)
}
pub(crate) fn menu_node_id(menu: ApplicationMenu) -> NodeId {
    NodeId(HEADER_MENU_BASE + menu_idx(menu) as u64)
}
fn menu_idx(menu: ApplicationMenu) -> usize {
    ApplicationMenu::ALL.iter().position(|m| *m == menu).unwrap_or(8)
}
fn push_a11y(out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>, id: NodeId, f: impl FnOnce() -> Node) {
    if out.declares_a11y() && !ch.contains(&id) { out.a11y(None, id, f); ch.push(id); }
}
fn push_menu_a11y(
    out: &mut CapyPaintCtx<'_>, mount: MountId, ch: &mut Vec<NodeId>, loc: &Localizer,
    menu: ApplicationMenu, rect: Rect,
) {
    let idx = menu_idx(menu);
    let node = NodeId(HEADER_MENU_BASE + idx as u64);
    out.register_focus(FocusEntry {
        node, mount, part_key: HeaderPart::MenuButton(menu).part_key(),
        scope: FocusScopeId::ROOT, takes_text: false, takes_space: true,
    });
    push_a11y(out, ch, node, || {
        let mut b = labeled_button(MENU_IDS[idx], menu.localized_label(loc).as_ref(), rect);
        b.set_has_popup(HasPopup::Menu);
        b
    });
}

pub(crate) fn window_control_probes() -> [LocalHit; 3] {
    let mount = MountRegistry::initial_id(&ComponentKey::Header);
    WindowControlButton::ALL.map(|b| LocalHit::probe(mount, HeaderPart::WindowControl(b).part_key()))
}
pub fn window_control_labels(loc: &Localizer) -> WindowControlLabels<Arc<str>> {
    WindowControlLabels {
        minimize: loc.text(MessageId::COMMON_WINDOW_MINIMIZE),
        maximize: loc.text(MessageId::COMMON_WINDOW_MAXIMIZE),
        restore: loc.text(MessageId::COMMON_WINDOW_RESTORE), close: loc.text(MessageId::COMMON_CLOSE),
    }
}
pub fn window_control_metrics(size: HeaderSize) -> WindowControlMetrics {
    use HeaderSize as S;
    let icon_size = match size {
        S::Small => WINDOW_CONTROL_ICON_SMALL, S::Medium => WINDOW_CONTROL_ICON_MEDIUM,
        S::Large => WINDOW_CONTROL_ICON_LARGE,
    };
    WindowControlMetrics {
        tile: size.tile(), margin: size.item_gap(), icon_size, spacing: WINDOW_CONTROL_SPACING,
    }
}
pub fn window_control_buttons(
    size: HeaderSize, viewport_width: f32, chrome: WindowChromeState,
) -> Vec<(WindowControlButton, Rect)> {
    window_control_metrics(size).buttons(viewport_width, chrome)
}
#[allow(clippy::too_many_arguments)]
fn paint_window_controls(
    out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, mount: MountId, f: &BuildFrameCtx<'_>,
    size: HeaderSize, emit_hits: bool, loc: Option<&Localizer>, ch: &mut Vec<NodeId>,
) -> Rect {
    let metrics = window_control_metrics(size);
    let bounds = WindowControls {
        class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::Close, metrics,
        viewport_width: f.viewport[0], chrome: f.chrome, states: f.window_control_states, emit_hits,
    }.paint(out, &f.theme, |b| reg(parts, mount, HeaderPart::WindowControl(b)));
    if emit_hits && out.declares_a11y() && let Some(loc) = loc {
        let layout = metrics.layout(f.viewport[0], f.chrome);
        WINDOW_CONTROL_A11Y.declare(
            &window_control_labels(loc), f.chrome.maximized,
            |b| layout.as_slice().iter().find(|(btn, _)| *btn == b).map(|(_, r)| *r),
            |id, node| push_a11y(out, ch, id, || node),
        );
    }
    bounds
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HeaderComponent;
impl HeaderComponent {
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let (f, s) = (ctx.frame(), ctx.state());
        s.generations.stamp_with(CHROME_DEP_HEADER | CHROME_DEP_THEME | CHROME_DEP_GLASS, (
            f.snapshot.is_some(), f.viewport[0].to_bits(), f.scale.to_bits(), f.dark,
            f.snapshot.is_some_and(|snap| snap.layout.workspace.zen_mode),
            f.zen_effect, f.chrome, f.window_control_states, f.colors_fp,
        ))
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        let (f, s) = (ctx.frame(), ctx.state());
        let (mount, mut parts, mut ch) =
            (s.parts.mount_for(ComponentKey::Header), s.parts.header.borrow_mut(), Vec::new());
        parts.clear();
        let bounds = if let (Some(snap), Some(geom)) = (f.snapshot, f.header_geometry) {
            paint_header_into(ctx, snap, geom, &mut parts, mount, out, &mut ch)
        } else {
            let (m, sz) = (&f.theme.metrics, HeaderSize::Small);
            let strip = Rect::new(0.0, 0.0, f.viewport[0], sz.height());
            if !strip.is_empty() {
                out.hit_unconditional(strip, reg(&mut parts, mount, HeaderPart::DragRegion));
            }
            let i = m.header_fallback_inset;
            let fb_w = (f.viewport[0] - i * 2.0).max(FALLBACK_MIN_WIDTH);
            let fb = Rect::new(i, i, fb_w, m.header_fallback_height);
            header_fallback_surface(out, &f.theme, fb);
            let loc = out.declares_a11y().then(|| s.localizer());
            let wc = paint_window_controls(out, &mut parts, mount, f, sz, true, loc.as_deref(), &mut ch);
            union_non_empty(fb, wc)
        };
        out.set_base_rect(bounds, false);
        if out.declares_a11y() && !ch.is_empty() {
            let h = f.header_geometry.map_or(A11Y_FALLBACK_HEIGHT, |g| g.size.height());
            let rect = AkRect::new(0.0, 0.0, f64::from(f.viewport[0]), f64::from(h));
            let label = s.localizer().text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
            out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || {
                container_node(Role::Toolbar, "title-bar", label.as_ref(), rect, ch)
            });
        }
    }
    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> Update<AppIntent> {
        use HeaderPart as P;
        let part = hit.and_then(|h| ctx.state().parts.resolve_header(h));
        let (down, hovered) = (event.phase == PointerPhase::Down, interaction.contains(Interaction::HOVER));
        if let Some(intent) = match part.as_ref() {
            Some(P::DrawingTab { id }) => Some(AppIntent::SelectDrawingTab(id.clone())),
            Some(P::WorkspaceSwitch { id }) => Some(AppIntent::Ui(UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch { id: id.clone() },
            })),
            Some(P::ZenButton) => Some(AppIntent::Ui(UiAction::Invoke { command: CommandId::ZenMode })),
            _ => None,
        } { return click_button_pointer(event.phase, hovered, || intent); }
        if down {
            match part.as_ref() {
                Some(P::MenuButton(menu)) => {
                    let mount = ctx.state().parts.mount_for(ComponentKey::Header);
                    let node = Some(NodeId(HEADER_MENU_BASE + menu_idx(*menu) as u64));
                    return Update::intent(AppIntent::OpenAppMenu {
                        menu: *menu, anchor: hit_rect, opener: Some((mount, node)),
                    });
                }
                Some(P::Item { id, item }) => return Update::intent(AppIntent::Ui(match item {
                    HeaderItem::Capy => UiAction::Invoke { command: CommandId::ZenMode },
                    HeaderItem::Settings => UiAction::Invoke { command: CommandId::Settings },
                    _ => UiAction::ActivateHeaderItem { id: *id },
                })),
                _ => {}
            }
        }
        let is_drag = down && matches!(&part, Some(P::DragRegion));
        let control = match part { Some(P::WindowControl(b)) => Some(b), _ => None };
        ctx.state_mut().window_chrome
            .handle_pointer(is_drag, control, event, interaction, AppIntent::Window)
            .unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
    }
}

fn measure_header_text(text: &str, style: TypeStyle) -> f32 {
    with_shared_measurer(|m| {
        let ts = TextStyle::new(style.size).with_weight(style.weight)
            .with_line_height(Some(style.line_height / style.size.max(1.0)));
        m.measure(TextMeasureRequest::new(text, ts)).width
    })
}
fn active_document_title(snap: &UiSnapshot) -> String {
    let Some(t) = snap.document.tabs.iter().find(|t| t.active) else {
        return snap.settings.localization.text(MessageId::DOCUMENTS_UNTITLED).to_string();
    };
    if t.width > 0 && t.height > 0 { format!("{} · {} × {}", t.title, t.width, t.height) }
    else { t.title.clone() }
}
fn workspace_item_width(name: &str, m: &CapyMetrics) -> f32 {
    (measure_header_text(name, m.typography.label) + WORKSPACE_ITEM_PAD)
        .clamp(WORKSPACE_ITEM_MIN_WIDTH, WORKSPACE_ITEM_MAX_WIDTH)
}
fn menu_item_width(s: &str, m: &CapyMetrics) -> f32 {
    (measure_header_text(s, m.typography.body) + m.header_menu_item_pad).max(m.header_menu_item_min_width)
}
pub fn resolve_header_geometry(snapshot: &UiSnapshot, viewport_width: f32) -> HeaderGeometry {
    resolve_header_geometry_with_metrics(snapshot, viewport_width, &CAPY_METRICS)
}
pub fn resolve_header_geometry_with_metrics(
    snapshot: &UiSnapshot, viewport_width: f32, metrics: &CapyMetrics,
) -> HeaderGeometry {
    let chrome = WindowChromeState::from_flags(
        false, snapshot.layout.fullscreen, TiledEdges::default(), WindowCapabilities::default(),
    );
    resolve_header_geometry_with_chrome(snapshot, viewport_width, chrome, metrics)
}
pub fn resolve_header_geometry_with_chrome(
    snapshot: &UiSnapshot, viewport_width: f32, chrome: WindowChromeState, m: &CapyMetrics,
) -> HeaderGeometry {
    use HeaderItem as I;
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let (size, loc) = (projected.size, &snapshot.settings.localization);
    let title = active_document_title(snapshot);
    let menus_w = strip_natural_width(
        m.header_menu_bar_pad, m.header_menu_bar_gap, m.header_menu_bar_min_width,
        ApplicationMenu::ALL.iter().map(|am| menu_item_width(am.localized_label(loc).as_ref(), m)),
    );
    let sw = &snapshot.layout.workspace_switcher;
    let ws_w = if sw.is_empty() { m.header_workspaces_width } else {
        strip_natural_width(
            m.header_menu_bar_pad, m.spacing.sm, m.header_workspaces_width,
            sw.iter().map(|c| workspace_item_width(&c.name, m)),
        )
    };
    let item_metrics: Vec<HeaderMetric> = projected.entries().map(|entry| HeaderMetric {
        id: entry.id,
        width: match entry.item {
            I::MenuLabels => menus_w,
            I::Workspaces => ws_w,
            I::DocumentTitle => (measure_header_text(&title, m.typography.body) + m.header_title_pad)
                .clamp(m.header_title_min_width, m.header_title_max_width),
            I::Clock => m.header_clock_width,
            I::Battery => m.header_battery_width,
            _ => size.tile(),
        },
    }).collect();
    let right_inset = layout.titlebar_insets[1].max(window_control_metrics(size).right_inset(chrome));
    projected.resolve_documents(
        viewport_width, [layout.titlebar_insets[0], right_inset], &item_metrics,
        snapshot.customization.header_editing, snapshot.document.tabs.len().max(1),
    )
}

fn paint_header_into(
    ctx: &CapyCtx<'_>, snap: &UiSnapshot, geom: &HeaderGeometry,
    parts: &mut PartTable<HeaderPart>, mount: MountId, out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>,
) -> Rect {
    use {ApplicationMenu as AM, HeaderItem as I, HeaderPart as P};
    let (f, hk) = (ctx.frame(), ComponentKey::Header);
    let (theme, glass, m) = (&f.theme, &ctx.state().glass, &f.theme.metrics);
    let layout = &snap.layout.workspace.layout;
    let projected = layout.header.projected_for(snap.settings.platform);
    let (size, zen, loc) = (geom.size, snap.layout.workspace.zen_mode, &snap.settings.localization);
    let (docs, pill_r, mut union_bounds) = (snap.document.tabs.len().max(1), size.tile() * 0.5, Rect::ZERO);
    let hct = |out: &mut CapyPaintCtx<'_>, r, pad, txt: &str, sz, sec| {
        header_centered_text(out, theme, r, pad, txt, sz, sec)
    };
    let paint_pill = |out: &mut CapyPaintCtx<'_>, b: &mut Rect, cls: CapySurface, r: Rect, sid: u32| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(sid), zen);
        out.with_effect(f.zen_effect, |o| header_pill(o, theme, cls, r, pill_r, GlassState::new(mode, bd)));
    };
    let paint_zen = |out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>,
                     b: &mut Rect, ch: &mut Vec<NodeId>, r: Rect| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX), false);
        let hit = reg(parts, mount, P::ZenButton);
        let st = out.interaction_for_owned(&hk, &hit, Some(ZEN_NODE_ID));
        let gs = GlassState::new(mode, bd);
        zen_button(out, theme, r, ZenIcon::LookingUp.icon(), size.icon() as f32, zen, st, gs);
        let rad = r.width.min(r.height) * 0.5;
        out.shaped_hit(r, ShapeKind::Circle, Radii::uniform(rad), CursorIcon::Pointer, hit);
        push_a11y(out, ch, ZEN_NODE_ID, || {
            toggle_button("zen-capy", loc.text(MessageId::COMMAND_ZEN_MODE).as_ref(), r, zen, true)
        });
    };
    if !zen {
        let strip = Rect::new(0.0, 0.0, f.viewport[0], size.height());
        if !strip.is_empty() { out.hit_unconditional(strip, reg(parts, mount, P::DragRegion)); }
        for region in &geom.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() { out.hit_unconditional(r, reg(parts, mount, P::DragRegion)); }
        }
    }
    for (i, bar) in geom.bars.iter().enumerate() {
        let r = bounds_to_rect(bar.bounds);
        if !r.is_empty() { paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, r, i as u32); }
    }
    let active_title = active_document_title(snap);
    for placed in &geom.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let (id, item, rect) = (entry.id, entry.item, bounds_to_rect(placed.bounds));
        if rect.is_empty() { continue; }
        if item == I::Capy { paint_zen(out, parts, &mut union_bounds, ch, rect); continue; }
        if !matches!(item, I::Space) && !geom.bars.iter().any(|b| b.items.contains(&id)) {
            let cls = match item {
                I::DocumentTitle => CapySurface::HeaderDocumentTab,
                I::Workspaces => CapySurface::HeaderWorkspaces,
                _ => CapySurface::HeaderBar,
            };
            paint_pill(out, &mut union_bounds, cls, rect, 100 + id);
        }
        let item_hit = match item {
            I::Menu => Some(reg(parts, mount, P::MenuButton(AM::Primary))),
            I::Settings | I::Fullscreen | I::Tool { .. } => Some(reg(parts, mount, P::Item { id, item })),
            _ => None,
        };
        out.with_effect(f.zen_effect, |out| match item {
            I::DocumentTitle => {
                let tabs = &snap.document.tabs;
                DocumentTabBar {
                    class: CapyTabBar::Document, rect, title: active_title.as_str(),
                    tab_count: tabs.len(), pad_x: m.spacing.xl, emit_hits: !zen,
                }.paint(out, theme, |i| reg(parts, mount, P::DrawingTab { id: tabs[i].id.clone() }));
                if !zen && !tabs.is_empty() && out.declares_a11y() && !ch.contains(&DRAWING_TABS_NODE_ID) {
                    ch.push(DRAWING_TABS_NODE_ID);
                }
            }
            I::MenuLabels => {
                let compact = geom.compact.contains(&id) || rect.width < m.header_compact_menu_threshold;
                let labels = AM::ALL.map(|menu| menu.localized_label(loc));
                let raw_w = labels.each_ref().map(|l| menu_item_width(l.as_ref(), m));
                let c_hit = reg(parts, mount, P::MenuButton(AM::Primary));
                MenuBar {
                    class: CapyButton::Header, rect, compact, compact_icon: m.icons.menu,
                    compact_icon_size: size.icon() as f32, compact_inset: m.spacing.lg,
                    compact_min_size: m.icon.chevron, pad: m.header_menu_bar_pad,
                    gap: m.header_menu_bar_gap, min_item_width: MENU_BAR_MIN_ITEM_WIDTH,
                    labels: &labels, raw_widths: &raw_w, emit_hits: !zen,
                }.paint(out, theme, || c_hit, |i| reg(parts, mount, P::MenuButton(AM::ALL[i])));
                if !zen {
                    if compact { push_menu_a11y(out, mount, ch, loc, AM::Primary, rect); } else {
                        fit_strip(rect, m.header_menu_bar_pad, m.header_menu_bar_gap,
                            MENU_BAR_MIN_ITEM_WIDTH, raw_w.iter().copied(),
                            |i, r| push_menu_a11y(out, mount, ch, loc, AM::ALL[i], r));
                    }
                }
            }
            I::Workspaces => {
                let sw = &snap.layout.workspace_switcher;
                if sw.is_empty() {
                    let msg = if layout.panel_group(layer_ui::Panel::Histogram).is_some() {
                        MessageId::WORKSPACE_BUILTIN_PHOTOGRAPHER
                    } else if layout.panel_group(layer_ui::Panel::Navigator).is_some() {
                        MessageId::WORKSPACE_BUILTIN_ILLUSTRATOR
                    } else { MessageId::WORKSPACE_BUILTIN_PAINTER };
                    let lbl = loc.text(msg);
                    hct(out, rect, WORKSPACE_TITLE_INSET, lbl.as_ref(), m.typography.label.size, false);
                } else {
                    let widths: Vec<f32> = sw.iter().map(|c| workspace_item_width(&c.name, m)).collect();
                    let active_ws = snap.layout.workspace_id.as_deref();
                    let active_idx = active_ws.and_then(|id| sw.iter().position(|c| c.id == id));
                    let (sp, ready) = (m.spacing.sm, snap.layout.workspace_ready);
                    PillStrip {
                        class: CapyButton::Pill, rect, pad: sp, gap: sp, vertical_inset: m.spacing.md,
                        min_pill_height: PILL_MIN_HEIGHT, min_item_width: PILL_MIN_ITEM_WIDTH,
                        min_avail_width: PILL_MIN_AVAIL_WIDTH, text_pad_x: sp,
                        min_text_width: PILL_MIN_TEXT_WIDTH, count: sw.len(), active_idx, emit_hits: !zen,
                    }.paint(out, theme, |i| widths[i], |i| sw[i].name.as_str(), |i| {
                        reg(parts, mount, P::WorkspaceSwitch { id: sw[i].id.clone() })
                    });
                    if !zen && out.declares_a11y() {
                        let ph = (rect.height - m.spacing.md).max(PILL_MIN_HEIGHT);
                        let strip = Rect::new(rect.x, rect.y + (rect.height - ph) * 0.5, rect.width, ph);
                        fit_strip(strip, sp, sp, PILL_MIN_ITEM_WIDTH, widths.iter().copied(), |i, r| {
                            if i < 100 {
                                let (c, nid) = (&sw[i], NodeId(WORKSPACE_SWITCH_BASE + i as u64));
                                push_a11y(out, ch, nid, || toggle_button(
                                    format!("workspace-switch-{}", c.id), c.name.as_str(), r,
                                    active_ws == Some(c.id.as_str()), ready,
                                ));
                            }
                        });
                    }
                }
            }
            I::Clock => hct(out, rect, m.spacing.md, "12:00", m.typography.body.size, true),
            I::Battery => hct(out, rect, m.spacing.sm, "100%", m.typography.caption.size, true),
            I::Menu | I::Settings | I::Fullscreen | I::Tool { .. } => {
                let icon = match item {
                    I::Settings => "settings", I::Fullscreen => "fullscreen-enter",
                    I::Tool { control } => control.icon(), _ => "menu",
                };
                let st = item_hit.map_or(Interaction::NONE, |h| out.interaction_for_owned(&hk, &h, None));
                header_icon(out, theme, rect, icon, size.icon() as f32, st);
            }
            I::Space | I::Capy => {}
        });
        let skip_hit = matches!(item, I::Space | I::MenuLabels | I::DocumentTitle)
            || (item == I::Workspaces && !snap.layout.workspace_switcher.is_empty());
        if !zen && !skip_hit && item.title_bar_role(docs) != TitleBarRole::TitleBar {
            let hit = item_hit.unwrap_or_else(|| reg(parts, mount, P::Item { id, item }));
            out.hit_unconditional_cursor(rect, CursorIcon::Pointer, hit);
            if item == I::Menu { push_menu_a11y(out, mount, ch, loc, AM::Primary, rect); }
        }
    }
    if geom.capy_item.is_none() {
        let zr = bounds_to_rect(geom.zen_button);
        if !zr.is_empty() { paint_zen(out, parts, &mut union_bounds, ch, zr); }
    }
    let wc = out.with_effect(f.zen_effect, |o| {
        paint_window_controls(o, parts, mount, f, size, !zen, Some(loc), ch)
    });
    union_non_empty(union_bounds, wc)
}

pub(crate) fn emit_drawing_tabs(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let s = ctx.state();
    let Some(snap) = s.snapshot.as_deref() else { return };
    let (mut ids, mut bounds) = (Vec::new(), Rect::ZERO);
    for (idx, t) in snap.document.tabs.iter().take(96).enumerate() {
        let Some(r) = s.find_header_rect(|p| matches!(p, HeaderPart::DrawingTab { id } if *id == t.id))
        else { continue };
        let tid = NodeId(DRAWING_TAB_BASE + idx as u64);
        let name = if t.active && snap.document.document_file.modified { format!("• {}", t.title) }
            else { t.title.clone() };
        if tree.push_node(tid, labeled_tab(format!("drawing-tab-{}", t.id), name, ak_rect(r))) {
            ids.push(tid); bounds = union_non_empty(bounds, r);
        }
    }
    if !ids.is_empty() {
        let label = snap.settings.localization.text(MessageId::NATIVE_HEADER_DRAWINGS);
        let node = container_node(Role::TabList, "drawing-tabs", label.as_ref(), ak_rect(bounds), ids);
        tree.push_node(DRAWING_TABS_NODE_ID, node);
    }
}
pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else { return app.to_string() };
    snap.document.tabs.iter().find(|t| t.active).or_else(|| snap.document.tabs.first())
        .map_or_else(|| app.to_string(), |t| {
            let mark = if snap.document.document_file.modified { "• " } else { "" };
            format!("{mark}{} · {app}", t.title)
        })
}
pub(crate) fn accessibility_action(
    ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    use {ApplicationMenu as AM, HeaderPart as P};
    if req.action != Action::Click { return None; }
    let (s, node) = (ctx.state(), req.target_node);
    if node == ZEN_NODE_ID { return Some(action_update(UiAction::Invoke { command: CommandId::ZenMode })); }
    if let Some(resp) = WINDOW_CONTROL_A11Y.accessibility_action(
        req, |b| s.find_header_rect(|p| matches!(p, P::WindowControl(x) if *x == b)).is_some(),
        AppIntent::Window,
    ) { return Some(resp); }
    if let Some(idx) = index_in_range(node, HEADER_MENU_BASE, 16) {
        let menu = AM::ALL.get(idx).copied().or((idx == 8).then_some(AM::Primary));
        if let Some(menu) = menu
            && let Some(anchor) = s.find_header_rect(|p| matches!(p, P::MenuButton(m) if *m == menu))
        {
            return Some(Update::intent(AppIntent::OpenAppMenu {
                menu, anchor, opener: Some((s.parts.mount_for(ComponentKey::Header), Some(node))),
            }));
        }
        return Some(Update::ignored());
    }
    if let Some(idx) = index_in_range(node, DRAWING_TAB_BASE, 100) {
        let mut r = Update::consumed();
        if let Some(t) = s.snapshot.as_deref().and_then(|sn| sn.document.tabs.get(idx)) {
            r.push_intent(AppIntent::SelectDrawingTab(t.id.clone()));
        }
        return Some(r);
    }
    if let Some(idx) = index_in_range(node, WORKSPACE_SWITCH_BASE, 100) {
        let action = s.snapshot.as_deref().and_then(|sn| sn.layout.workspace_switcher.get(idx))
            .map(|c| UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: c.id.clone() } });
        return Some(maybe_action_update(action));
    }
    None
}
