use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, focusable_node, labeled_tab, labeled_button, labeled_node};
use ctk::glass::{ConcaveFillet, SignedGlass, backdrop_radii};
use ctk::widget::tab_bar::{DockTabAllocation, TAB_FOOT_RADIUS, TAB_GRIP_ICON_SIZE, TabSlideTracker};
use ctk::{Border, ButtonCatalog, DockTabBar, DockTabItem, GripDots, IconButton, Interaction, PaintCtx, SurfaceCatalog, TabBarCatalog, SurfaceTone};
use ctk_scene::{
    ClipId, Color, CursorIcon, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, TextAlign, TransformId,
};
use layer_ui::{CollapsedColumnPlacement, CollapsedGroup, ContentDrawer, DrawerAnchor, DIVIDER_LENGTH, DockLayout, DrawerConnection, DrawerPlacement, Edge, GroupPlacement, Localizer, Panel, PanelBridge, ResolvedLayout, MessageId, TabPresentation, WorkspaceTabPresentation};
use crate::{CapyMetrics, metrics::drawer};

use crate::components::controls::paint_text_styled;
use crate::theme::{CapyButton, CapySurface, CapyTabBar, CapyTheme, bounds_to_rect};

pub const TAB_GRIP_ICON: &str = "layer-grip-symbolic";
pub const TAB_GRIP_ALPHA: f32 = 0.65;

pub fn tab_grip_color(theme: &CapyTheme) -> Color {
    theme.palette.text.with_alpha(TAB_GRIP_ALPHA)
}

pub fn dock_tab_width(theme: &CapyTheme, tone: SurfaceTone, text_width: f32, show_icon: bool, show_name: bool) -> f32 {
    let m = &theme.metrics;
    if show_name {
        let style = theme.tab_bar_measure_style(CapyTabBar::Dock, tone);
        DockTabBar::natural_item_width(text_width, show_icon, m.icon.sm, &style)
            .max(m.tab_natural_min_width)
    } else {
        m.tab_icon_only_width
    }
}

pub fn dock_tab_widths(theme: &CapyTheme, label: &str) -> [f32; 2] {
    let style = theme.tab_bar_measure_style(CapyTabBar::Dock, SurfaceTone::Opaque);
    let width = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(label, style.text.into())).width);
    [dock_tab_width(theme, SurfaceTone::Opaque, width, true, true), theme.metrics.tab_icon_only_width]
}

fn dock_tab_items<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: &DockTabFrame<'_>, slides: &mut TabSlideTracker<Panel>,
) -> Vec<DockTabItem<String>> {
    let DockTabFrame { layout, localizer: loc, panels, active, presentations, drag, now_ns, reduced_motion, translation, .. } = *frame;
    if drag.is_none() { slides.clear(); }
    else { slides.retain(|p| panels.contains(p)); }
    let style = theme.tab_bar_measure_style(CapyTabBar::Dock, ctx.tone);
    panels.iter().enumerate().map(|(idx, &panel)| {
        let (label, icon) = layout.panel_label_icon(panel, loc);
        let presentation = presentations.get(idx);
        let show_icon = presentation.is_none_or(|p| p.show_icon);
        let show_name = presentation.is_none_or(|p| p.show_name);
        let width = if show_name { ctx.measure_text(&label, style.text, None).width } else { 0.0 };
        let mut item = DockTabItem {
            natural_w: dock_tab_width(theme, ctx.tone, width, show_icon, show_name),
            label, icon, active: panel == active, show_icon, show_name,
            hover_bottom: presentation.map_or([0, 0], |p| p.hover_bottom),
            preview_dx: 0.0, dragged_x_w: None,
        };
        if let Some(drag) = drag {
            let target = drag.preview.offsets.x(idx);
            slides.set_target(panel, target, now_ns, reduced_motion);
            item.preview_dx = slides.sample(&panel, target, now_ns);
            if panel == drag.panel {
                item.dragged_x_w = Some((drag.preview.bounds.x - translation[0], drag.preview.bounds.width));
            }
        }
        item
    }).collect()
}

pub fn dock_tab_bar<'a, S>(
    theme: &CapyTheme, rect: Rect, radii: Radii, glass_mode: GlassMode,
    items: &'a [DockTabItem<S>], scroll_offset: f32, dragging: bool,
) -> DockTabBar<'a, CapyTabBar, S> {
    let m = &theme.metrics;
    DockTabBar {
        class: CapyTabBar::Dock,
        rect, radii, top_radius: m.radius.surface, foot_radius: TAB_FOOT_RADIUS,
        icon_size: m.icon.sm, grip_size: [m.tab_grip_width, layer_ui::PANEL_CONTROL_METRICS.tab_grip_height], grip_icon: TAB_GRIP_ICON,
        grip_color: Some(tab_grip_color(theme)), glass_mode: Some(glass_mode),
        dragging, scroll_offset, items,
    }
}

#[derive(Clone, Copy)]
pub struct DockTabFrame<'a> {
    pub rect: Rect,
    pub radii: Radii,
    pub glass: GlassMode,
    pub layout: &'a DockLayout,
    pub localizer: &'a Localizer,
    pub panels: &'a [Panel],
    pub active: Panel,
    pub presentations: &'a [TabPresentation],
    pub drag: Option<&'a WorkspaceTabPresentation>,
    pub translation: [f32; 2],
    pub dragging: bool,
    pub now_ns: u64,
    pub reduced_motion: bool,
}

pub struct DockTabNodes<F> {
    pub parent: NodeId,
    pub grip: Option<(NodeId, u32)>,
    pub list: NodeId,
    pub node_for: F,
}

pub fn paint_dock_tabs<T: PartialEq + std::hash::Hash, O>(
    slides: &mut TabSlideTracker<Panel>, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: DockTabFrame<'_>, scroll_offset: f32,
    nodes: Option<DockTabNodes<impl Fn(Panel) -> NodeId>>,
    hits: (impl FnMut(usize) -> T, impl FnMut() -> T),
) -> DockTabAllocation {
    let (tab_hit, grip) = hits;
    let items = dock_tab_items(ctx, theme, &frame, slides);
    let allocation = dock_tab_bar(theme, dock_tab_strip_rect(frame.rect, &theme.metrics), frame.radii, frame.glass, &items,
        scroll_offset, frame.dragging).paint(ctx, theme, tab_hit, grip);
    if let Some(nodes) = nodes && ctx.declares_a11y() && ctx.interactive {
        if let Some((grip, group)) = nodes.grip {
            declare_group_grip(ctx, nodes.parent, grip, group, allocation.grip, frame.localizer);
        }
        if allocation.clip.is_empty() { return allocation; }
        let mut children = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let bounds = allocation.visible_tab(idx).unwrap_or(Rect::ZERO);
            let panel = frame.panels[idx];
            let id = (nodes.node_for)(panel);
            ctx.a11y(None, id, || {
                let mut node = labeled_tab(format!("panel-tab-{}", String::from(panel)), &item.label, ak_rect(bounds));
                if item.active { node.set_state_description(frame.localizer.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
                if allocation.scroll_max > 0.0 { node.add_action(accesskit::Action::ScrollIntoView); }
                node
            });
            children.push(id);
        }
        if !children.is_empty() {
            ctx.a11y(Some(nodes.parent), nodes.list, || container_node(
                Role::TabList, "", format!("{} Tabs", frame.active.localized_label(frame.localizer)),
                ak_rect(allocation.clip), children,
            ));
        }
    }
    allocation
}


pub fn dock_tab_strip_rect(rect: Rect, metrics: &CapyMetrics) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, metrics.tab_bar_height)
}

pub fn group_grip_rects(body: Rect, group: &GroupPlacement, tile_configured: bool) -> (Option<Rect>, Option<Rect>) {
    let in_body = |b: layer_ui::Bounds| bounds_to_rect(b).translate(body.x, body.y);
    let footer = group.footer_grip.map(in_body).filter(|r| !r.is_empty());
    let tile = (tile_configured && body.width >= crate::metrics::panel::MIN_BODY_EXTENT
        && body.height >= crate::metrics::panel::MIN_BODY_EXTENT)
        .then(|| group.tiles.as_ref().and_then(|t| t.grip).map(in_body).filter(|r| !r.is_empty()))
        .flatten();
    (footer, tile.or(footer))
}

pub fn declare_group_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, parent: NodeId, node: NodeId, group: u32, rect: Rect, loc: &Localizer) {
    ctx.a11y(Some(parent), node, || focusable_node(Role::Button, format!("group-grip-{group}"),
        loc.text(MessageId::DOCUMENTS_DELIVERY_MOVE_GROUP).as_ref(), rect));
}

pub fn canvas_view_info_rect(status: Option<layer_ui::Bounds>, viewport: [f32; 2]) -> Rect {
    use crate::metrics::overlay as om;
    let (w, h) = (om::CAMERA_BADGE_WIDTH, om::CAMERA_BADGE_HEIGHT);
    if let Some(s) = status
        && s.width >= om::CAMERA_BADGE_STATUS_MIN_WIDTH
        && s.height >= om::CAMERA_BADGE_STATUS_MIN_HEIGHT
    {
        let (bw, bh) = (w.min(s.width), h.min(s.height));
        return Rect::new(
            (s.x + s.width - bw - om::CAMERA_BADGE_STATUS_INSET_X).max(s.x),
            (s.y + s.height - bh - om::CAMERA_BADGE_STATUS_INSET_Y).max(s.y),
            bw,
            bh,
        );
    }
    let i = om::CAMERA_BADGE_VIEWPORT_INSET;
    Rect::new(
        (viewport[0] - w - i).max(0.0),
        (viewport[1] - h - i).max(0.0),
        w.min(viewport[0]),
        h.min(viewport[1]),
    )
}

const STATUS_PILL_CORNER_RADIUS: f32 = 12.0 * 0.54;
const STATUS_PILL_PAD_X: f32 = 10.0;
const STATUS_PILL_PAD_Y: f32 = 3.0;
const DROP_HINT_LINE_MAX_THICKNESS: f32 = 4.0;
const ROTATED_GRIP_DOT_RADIUS: f32 = 1.0;
const ROTATED_GRIP_OFFSETS_X: [f32; 3] = [-5.0, 0.0, 5.0];
const ROTATED_GRIP_OFFSETS_Y: [f32; 2] = [-3.0, 3.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassState {
    pub mode: GlassMode,
    pub include_in_backdrops: bool,
}

impl GlassState {
    pub const STILL: Self = Self::new(GlassMode::StillContentBlur, true);
    pub const fn new(mode: GlassMode, include_in_backdrops: bool) -> Self {
        Self { mode, include_in_backdrops }
    }
}

pub fn glass_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radii: Radii,
    shape: ShapeKind,
    glass: GlassState,
) {
    let style = theme.surface_style(class, ctx.tone);
    ctx.glass_surface(rect, radii, shape, style, glass.mode, glass.include_in_backdrops);
}

pub fn dock_panel_shell<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, class: CapySurface,
    geometry: (Rect, Radii), glass: GlassState, tabs_visible: bool, cutout: Option<ShadowCutout>,
) -> Rect {
    let (rect, radii) = geometry;
    let style = theme.surface_style(class, ctx.tone);
    if !tabs_visible {
        match cutout {
            Some(c) => ctx.glass_surface_with_cutout(rect, radii, ShapeKind::Squircle, style, glass.mode, glass.include_in_backdrops, c),
            None => ctx.glass_surface(rect, radii, ShapeKind::Squircle, style, glass.mode, glass.include_in_backdrops),
        }
        return rect;
    }
    let tab_bar_height = theme.metrics.tab_bar_height;
    let body_rect = Rect::new(rect.x, rect.y + tab_bar_height, rect.width, (rect.height - tab_bar_height).max(0.));
    ctx.record_damage(rect);
    if glass.include_in_backdrops {
        ctx.push_still_backdrop(rect, backdrop_radii(radii));
    }
    if style.shadow.blur_radius > 0.0 && style.shadow.color.0[3] > 0.0 {
        let mut sh = ctx
            .declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .shadow(style.shadow);
        if let Some(c) = cutout {
            sh = sh.shadow_cutout(c);
        }
        sh.finish();
    }
    if !body_rect.is_empty() {
        ctx.declare(body_rect)
            .radii(Radii::new(0.0, 0.0, radii.0[2], radii.0[3]))
            .shape(ShapeKind::Squircle)
            .glass(style.tint, glass.mode)
            .finish();
    }
    if style.border.width > 0.0 && style.border.color.0[3] > 0.0 {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .border(style.border)
            .finish();
    }
    body_rect
}

pub struct PanelShellNode<'a> { pub parent: NodeId, pub node: NodeId, pub author: String, pub label: &'a str }
pub fn bind_panel_shell<T, O: Clone>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, radii: Radii, hit: Option<T>,
    owner: O, node: Option<PanelShellNode<'_>>,
) {
    if let Some(node) = node {
        ctx.a11y(Some(node.parent), node.node, || labeled_node(Role::Group, node.author, node.label, Some(rect)));
    }
    if let Some(hit) = hit {
        ctx.hit_unconditional_shaped(rect, ShapeKind::Squircle, radii, CursorIcon::Default, hit);
        ctx.stamp_owner(owner);
    }
}

pub fn header_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radius: f32,
    glass: GlassState,
) -> Option<Rect> {
    let style = theme.surface_style(class, ctx.tone);
    if style.tint.0[3] <= 0.0 && style.border.width <= 0.0 && style.shadow.blur_radius <= 0.0 {
        return None;
    }
    ctx.glass_surface(
        rect,
        Radii::uniform(radius),
        ShapeKind::Squircle,
        style,
        glass.mode,
        glass.include_in_backdrops,
    );
    Some(rect)
}

pub fn header_fallback_surface<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let style = theme.surface_style(CapySurface::HeaderBar, ctx.tone);
    if style.tint.0[3] <= 0.0 && style.border.width <= 0.0 {
        return;
    }
    let radii = Radii::uniform(style.radius);
    ctx.declare(rect)
        .radii(radii)
        .glass(style.tint, GlassMode::StillContentBlur)
        .border(style.border)
        .finish();
    ctx.push_still_backdrop(rect, radii);
    ctx.record_damage(rect);
}

pub fn bridge_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    glass: GlassState,
) {
    let style = theme.surface_style(CapySurface::Bridge, ctx.tone);
    SignedGlass {
        rect,
        radii: Radii::ZERO,
        tint: style.tint,
        mode: glass.mode,
        include_in_backdrops: glass.include_in_backdrops,
    }
    .draw(ctx);
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelBridgeGeometry {
    pub column: u32,
    pub bounds: Rect,
    source: Rect,
    base: Rect,
    right: bool,
    top: f32,
    bottom: f32,
    groups: Vec<u32>,
}
impl PanelBridgeGeometry {
    pub fn resolve(column: u32, bridge: &PanelBridge) -> Option<Self> {
        let bw = bridge.width();
        let source = bounds_to_rect(bridge.anchor);
        if bw <= 0.5 || source.height <= 0.0 { return None; }
        let right = match bridge.direction { Edge::Right => true, Edge::Left => false, _ => return None };
        let x = if right { bridge.plane - bw } else { bridge.plane };
        let (mut env_top, mut env_bottom) = (f32::INFINITY, f32::NEG_INFINITY);
        for receiver in &bridge.receivers {
            env_top = env_top.min(receiver.bounds.y);
            env_bottom = env_bottom.max(receiver.bounds.y + receiver.bounds.height);
        }
        if !env_top.is_finite() || !env_bottom.is_finite() {
            (env_top, env_bottom) = (source.y, source.max_y());
        }
        Some(Self {
            column, source, right,
            bounds: Rect::new(x, source.y - bw, bw, source.height + bw * 2.0),
            base: Rect::new(x, source.y, bw, source.height),
            top: bw.min((source.y - env_top).max(0.0)),
            bottom: bw.min((env_bottom - source.max_y()).max(0.0)),
            groups: bridge.receivers.iter().map(|r| r.group).collect(),
        })
    }
}
#[derive(Default)]
pub struct PanelBridgeLayout(Vec<PanelBridgeGeometry>);
impl PanelBridgeLayout {
    pub fn resolve(layout: Option<&ResolvedLayout>) -> Self {
        Self(layout.into_iter().flat_map(ResolvedLayout::panel_bridges)
            .filter_map(|(column, _, bridge)| PanelBridgeGeometry::resolve(column, &bridge)).collect())
    }
    pub fn iter(&self) -> impl Iterator<Item = &PanelBridgeGeometry> { self.0.iter() }
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
    fn cutout(bounds: impl Iterator<Item = Rect>) -> Option<ShadowCutout> {
        let rect = bounds.fold(Rect::ZERO, Rect::union);
        (!rect.is_empty()).then_some(ShadowCutout { rect, radii: Radii::ZERO, shape: ShapeKind::Squircle })
    }
    pub fn group_cutout(&self, group: u32) -> Option<ShadowCutout> {
        Self::cutout(self.iter().filter(|bridge| bridge.groups.contains(&group)).map(|bridge| bridge.bounds.union(bridge.source)))
    }
    pub fn column_cutout(&self, column: u32) -> Option<ShadowCutout> {
        Self::cutout(self.iter().filter(|bridge| bridge.column == column).map(|bridge| bridge.bounds))
    }
}

pub fn panel_bridge_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, bridge: &PanelBridgeGeometry, glass: GlassState,
) {
    let style = theme.surface_style(CapySurface::Bridge, ctx.tone);
    let Rect { x, y, width: bw, height: h } = bridge.base;
    let (right, r_top, r_bot) = (bridge.right, bridge.top, bridge.bottom);
    if r_top >= bw - 0.05 && r_bot >= bw - 0.05 {
        let full = bridge.bounds;
        let radii = if right {
            Radii::new(-bw, 0.0, 0.0, -bw)
        } else {
            Radii::new(0.0, -bw, -bw, 0.0)
        };
        SignedGlass {
            rect: full,
            radii,
            tint: style.tint,
            mode: glass.mode,
            include_in_backdrops: glass.include_in_backdrops,
        }
        .draw(ctx);
        return;
    }

    SignedGlass {
        rect: bridge.base,
        radii: Radii::ZERO,
        tint: style.tint,
        mode: glass.mode,
        include_in_backdrops: glass.include_in_backdrops,
    }
    .draw(ctx);
    if r_top > 0.25 {
        let fx = if right { x + bw - r_top } else { x };
        let fr = Rect::new(fx, y - r_top, r_top, r_top);
        let radii = if right {
            Radii::new(r_top, 0.0, 0.0, 0.0)
        } else {
            Radii::new(0.0, r_top, 0.0, 0.0)
        };
        ctx.record_damage(fr);
        ConcaveFillet { rect: fr, radii, fill: style.tint }.draw(ctx);
    }
    if r_bot > 0.25 {
        let fx = if right { x + bw - r_bot } else { x };
        let fr = Rect::new(fx, y + h, r_bot, r_bot);
        let radii = if right {
            Radii::new(0.0, 0.0, 0.0, r_bot)
        } else {
            Radii::new(0.0, 0.0, r_bot, 0.0)
        };
        ctx.record_damage(fr);
        ConcaveFillet { rect: fr, radii, fill: style.tint }.draw(ctx);
    }
}

pub fn sheet_surface_clipped<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    connector: Option<Rect>,
    radii: Radii,
    glass: GlassState,
    animating: bool,
) -> ClipId {
    let reveal_clip = animating.then(|| {
        let bounds = connector.map_or(rect, |cr| rect.union(cr));
        ctx.push_clip(None, bounds, Radii::ZERO, TransformId::ROOT)
    });
    let style = theme.surface_style(CapySurface::Sheet, ctx.tone);
    ctx.with_clip_id(reveal_clip, |ctx| {
        let clip = ctx.sheet_surface(rect, connector, radii, style, glass.mode, glass.include_in_backdrops);
        let outer = connector.map_or(rect, |cr| rect.union(cr));
        ctx.set_base_rect(outer, false);
        clip
    })
}

pub fn drawer_slide_progress(elapsed_ns: u64, reduced_motion: bool) -> f32 {
    if reduced_motion || elapsed_ns >= crate::DRAWER_ANIM_DURATION_NS { return 1.0; }
    super::dock::DOCK_TRANSITION.curve.sample(elapsed_ns as f32 / crate::DRAWER_ANIM_DURATION_NS as f32)
}

pub struct DrawerSurfaceGeometry {
    pub rect: Rect, pub content: Rect, pub connection: Option<DrawerConnection>, pub radii: Radii,
}
impl DrawerSurfaceGeometry {
    pub fn resolve(placement: &DrawerPlacement, full: layer_ui::Bounds, metrics: &CapyMetrics) -> Option<Self> {
        let rect = bounds_to_rect(placement.bounds);
        if rect.width < 1.0 || rect.height < 1.0 { return None; }
        let connection = placement.connection().filter(|c| !bounds_to_rect(c.bounds).is_empty());
        let r = metrics.radius.surface;
        let radii = connection.map_or(Radii::uniform(r), |c| ctk::connected_radii(r, c.square_corners));
        Some(Self { rect, content: Rect::new(rect.x, rect.y, full.width, full.height), connection, radii })
    }
}

pub fn drawer_surface_clipped<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
    geometry: &DrawerSurfaceGeometry, glass: GlassState,
    animating: bool, tabs_visible: bool, transform: TransformId,
) -> ClipId {
    let DrawerSurfaceGeometry { rect, connection, radii, .. } = *geometry;
    let conn_bounds = connection.map(|c| bounds_to_rect(c.bounds));
    let outer = conn_bounds.map_or(rect, |cr| rect.union(cr));
    let reveal_clip = animating.then(|| ctx.push_clip(None, outer, Radii::ZERO, TransformId::ROOT));
    let style = theme.surface_style(CapySurface::Sheet, ctx.tone);
    let cutout = conn_bounds.map(|cr| ShadowCutout {
        rect: cr,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
    });
    ctx.with_clip_id(reveal_clip, |ctx| {
        if let Some(conn) = connection {
            for (b, sr) in conn.glass() {
                let piece = Rect::new(b[0], b[1], b[2], b[3]);
                SignedGlass {
                    rect: piece,
                    radii: Radii(sr),
                    tint: style.tint,
                    mode: glass.mode,
                    include_in_backdrops: glass.include_in_backdrops,
                }
                .draw(ctx);
            }
        }
        dock_panel_shell(ctx, theme, CapySurface::Sheet, (rect, radii), glass, tabs_visible, cutout);
        ctx.set_base_rect(outer, false);
        ctx.push_clip(reveal_clip, rect, radii, transform)
    })
}

fn drawer_body_height(drawer: &ContentDrawer, layout: &DockLayout, panel: Panel, metrics: &CapyMetrics) -> f32 {
    let measured = layout.measurements.iter().find(|m| m.panel == panel)
        .map_or(metrics.drawer_min_body_height, |m| m.content_height);
    measured.max(drawer.body_minimum_height(panel))
}

pub fn resolve_drawer_placement(
    drawer: &ContentDrawer, layout: &DockLayout, viewport: [f32; 2], metrics: &CapyMetrics,
) -> Option<DrawerPlacement> {
    let max_h = (viewport[1] - drawer::VIEWPORT_RESERVE_HEIGHT).max(drawer::MIN_MAX_HEIGHT);
    let tab_h = if drawer.tabs.is_some() { metrics.tab_bar_height } else { 0.0 };
    let heights: Vec<_> = drawer.columns.iter().map(|col| {
        (col.iter().map(|p| drawer_body_height(drawer, layout, *p, metrics)).sum::<f32>()
            + metrics.spacing.sm * col.len().saturating_sub(1) as f32 + tab_h).min(max_h)
    }).collect();
    drawer.placement(layout, viewport, &heights)
}

pub fn paint_drawer_columns<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, drawer: &ContentDrawer, layout: &DockLayout,
    placement: &DrawerPlacement, geometry: &DrawerSurfaceGeometry,
    mut paint: impl FnMut(&mut PaintCtx<'_, T, O>, Panel, Rect),
) {
    let m = &theme.metrics;
    let tab_h = if drawer.tabs.is_some() { m.tab_bar_height } else { 0.0 };
    let (rect, content_rect) = (geometry.rect, geometry.content);
    let default_y = rect.y + tab_h;
    for (idx, panels) in drawer.columns.iter().enumerate() {
        let col = placement.columns.get(idx).map_or_else(
            || Rect::new(content_rect.x, default_y, content_rect.width, (content_rect.max_y() - default_y).max(0.0)),
            |c| {
                let y = c.y.max(tab_h);
                Rect::new(rect.x + c.x, rect.y + y, c.width, (c.y + c.height - y).max(0.0))
            },
        );
        if idx > 0 { drawer_column_divider(ctx, theme, col.x, col.y, col.height); }
        if panels.is_empty() || col.width < 1.0 || col.height < 1.0 { continue; }
        let total = panels.iter().map(|&p| drawer_body_height(drawer, layout, p, m)).sum::<f32>().max(1.0);
        let available = (col.height - m.spacing.sm * panels.len().saturating_sub(1) as f32).max(0.0);
        let mut y = col.y;
        for &panel in panels {
            let height = available * drawer_body_height(drawer, layout, panel, m) / total;
            if height >= 1.0 { paint(ctx, panel, Rect::new(col.x, y, col.width, height)); }
            y += height + m.spacing.sm;
        }
    }
}

pub fn drawer_column_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, x: f32, y: f32, height: f32) {
    if height <= 0.0 {
        return;
    }
    ctx.declare(Rect::new(x, y, 1.0, height)).fill(theme.palette.divider).finish();
}

#[allow(clippy::too_many_arguments)]
pub fn zen_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    preferred_icon_size: f32,
    zen_mode: bool,
    state: Interaction,
    glass: GlassState,
) {
    let radius = rect.width.min(rect.height) * 0.5;
    if zen_mode {
        header_pill(ctx, theme, CapySurface::ZenButtonActive, rect, radius, glass);
    }
    let btn_class = if zen_mode { CapyButton::Accent } else { CapyButton::Header };
    let effective = state.with(Interaction::SELECTED, zen_mode);
    let style = theme.button_style(btn_class, ctx.tone, effective);
    let fill = ctx.transition_fill(style.fill, style.transition);
    if !zen_mode && (fill.0[3] > 0.0 || style.border.width > 0.0 || style.focus_ring.is_some()) {
        ctx.declare(rect)
            .shape(ShapeKind::Circle)
            .radius(radius)
            .fill(fill)
            .border(style.border)
            .focus_ring(style.focus_ring)
            .finish();
    } else if let Some(ring) = style.focus_ring {
        ctx.declare(rect)
            .shape(ShapeKind::Circle)
            .radius(radius)
            .focus_ring(Some(ring))
            .finish();
    }
    let sz = preferred_icon_size
        .min(rect.width - theme.metrics.spacing.md)
        .max(theme.metrics.icon.sm);
    ctx.declare(rect).icon(icon, style.icon_color, Some(sz)).finish();
}

pub fn header_icon<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    preferred_icon_size: f32,
    state: Interaction,
) {
    IconButton {
        class: CapyButton::Header,
        rect,
        icon,
        preferred_size: preferred_icon_size,
        inset: theme.metrics.spacing.lg,
        min_size: theme.metrics.icon.chevron,
        state,
    }
    .paint(ctx, theme);
}

pub fn header_centered_text<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    pad_x: f32,
    text: &str,
    size: f32,
    secondary: bool,
) {
    let lh = theme.metrics.typography.label.line_height;
    let style = theme.body_type(size, lh);
    let color = if secondary { theme.palette.secondary_text } else { theme.palette.text };
    let tr = Rect::new(
        rect.x + pad_x,
        rect.y + (rect.height - lh) * 0.5,
        (rect.width - pad_x * 2.0).max(8.0),
        lh,
    );
    paint_text_styled(ctx, tr, text, style, color, TextAlign::Center, Some(1));
}

fn square_origin_corners(mut radii: Radii, direction: Edge) -> Radii {
    let indices = match direction {
        Edge::Top => [0, 1], Edge::Right => [1, 2], Edge::Bottom => [2, 3], Edge::Left => [0, 3],
    };
    for i in indices { radii.0[i] = 0.; }
    radii
}

pub fn collapsed_drawer_corners(
    column: &CollapsedColumnPlacement, drawers: &[ContentDrawer], layout: Option<&DockLayout>,
    viewport: [f32; 2], metrics: &CapyMetrics, radii: &mut Radii,
) -> Option<(u32, Panel, Edge)> {
    let layout = layout?;
    for drawer in drawers {
        if let DrawerAnchor::Column { column: c, group, origin } = drawer.anchor && c == column.id
            && let Some(placed) = resolve_drawer_placement(drawer, layout, viewport, metrics)
        {
            for (r, square) in radii.0.iter_mut().zip(placed.source_corners(column.bounds)) {
                if square { *r = 0.; }
            }
            return Some((group, origin, placed.direction));
        }
    }
    None
}

pub struct CollapsedRailFrame<'a> {
    pub rect: Rect,
    pub radii: Radii,
    pub content: Rect,
    pub grip: Rect,
    pub groups: &'a [CollapsedGroup],
    pub open: bool,
    pub open_drawer: Option<(u32, Panel, Edge)>,
    pub glass: GlassState,
    pub cutout: Option<ShadowCutout>,
    pub interactive: bool,
}
pub struct RailIconBinding<T> {
    pub hit: T, pub node: NodeId, pub label: String, pub icon: &'static str,
}
pub fn paint_collapsed_rail<T: PartialEq + std::hash::Hash, O: Clone + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: CollapsedRailFrame<'_>,
    owner: O, parent: NodeId, hits: (Option<T>, Option<T>),
    mut bind_icon: impl FnMut(u32, Panel) -> RailIconBinding<T>,
) {
    let (body_hit, grip_hit) = hits;
    dock_panel_shell(ctx, theme, CapySurface::CollapsedColumn, (frame.rect, frame.radii), frame.glass, false, frame.cutout);
    bind_panel_shell(ctx, frame.rect, frame.radii, body_hit, owner.clone(), None);
    ctx.with_clip(frame.content, frame.radii, |ctx| {
        for group in frame.groups {
            let divider = bounds_to_rect(group.divider);
            if !divider.is_empty() { collapsed_column_divider(ctx, theme, divider); }
            for icon in &group.icons {
                let rect = bounds_to_rect(icon.bounds);
                let visible = rect.intersect(frame.content);
                if visible.is_empty() { continue; }
                let drawer = frame.open_drawer.filter(|&(g, panel, _)| g == group.group && panel == icon.panel);
                let open = (frame.open && group.active == icon.panel) || drawer.is_some();
                let radii = drawer.map_or(Radii(icon.corner_radii), |(_, _, edge)| square_origin_corners(Radii(icon.corner_radii), edge));
                let binding = bind_icon(group.group, icon.panel);
                let state = ctx.interaction_for_owned(&owner, &binding.hit, Some(binding.node));
                collapsed_column_icon(ctx, theme, rect, radii, binding.icon, open, state);
                if frame.interactive {
                    ctx.hit_unconditional_cursor(visible, CursorIcon::Pointer, binding.hit);
                    ctx.a11y(Some(parent), binding.node, || labeled_button(
                        format!("column-icon-{}", String::from(icon.panel)), &binding.label, visible,
                    ));
                }
            }
        }
    });
    ctx.stamp_owner(owner.clone());
    if !frame.grip.is_empty() {
        panel_grip(ctx, theme, frame.grip, true);
        if let Some(hit) = grip_hit {
            ctx.hit_unconditional_cursor(frame.grip, CursorIcon::Grab, hit);
            ctx.stamp_owner(owner);
        }
    }
}

pub fn collapsed_column_icon<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radii: Radii,
    icon: &'static str,
    open: bool,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let base = if open { c.selection } else { Color::TRANSPARENT };
    let fill = theme.state_tint(base, state, 0.08, 0.16);
    if fill.0[3] > 0.0 || state.contains(Interaction::FOCUS_VISIBLE) {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .fill(fill)
            .border(theme.high_contrast_border())
            .focus_ring(state.contains(Interaction::FOCUS_VISIBLE).then_some(ctk::FocusRing {
                color: c.accent,
                width: m.border.thumb,
                offset: 2.0,
            }))
            .finish();
    }
    let sz = m.icon.xl.min(rect.width - m.spacing.sm).max(m.icon.sm);
    ctx.declare(rect).icon(icon, c.text, Some(sz)).finish();
}

pub fn collapsed_column_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect) {
    let w = DIVIDER_LENGTH.min(slot.width);
    if w <= 0.0 || slot.height <= 0.0 {
        return;
    }
    let rect = Rect::new(slot.x + (slot.width - w) * 0.5, slot.y + (slot.height - 1.0) * 0.5, w, 1.0);
    ctx.declare(rect).fill(theme.palette.divider).finish();
}

pub fn panel_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, rotated: bool) {
    if rect.is_empty() {
        return;
    }
    let tint = theme.palette.text.with_alpha(TAB_GRIP_ALPHA);
    if !rotated {
        let sz = TAB_GRIP_ICON_SIZE.min(rect.width).min(rect.height);
        let ir = Rect::new(rect.x + (rect.width - sz) * 0.5, rect.y + (rect.height - sz) * 0.5, sz, sz);
        ctx.declare(ir).icon(TAB_GRIP_ICON, tint, Some(sz)).finish();
        return;
    }
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let d = ROTATED_GRIP_DOT_RADIUS * 2.0;
    for dx in ROTATED_GRIP_OFFSETS_X {
        for dy in ROTATED_GRIP_OFFSETS_Y {
            let dot = Rect::new(cx + dx - ROTATED_GRIP_DOT_RADIUS, cy + dy - ROTATED_GRIP_DOT_RADIUS, d, d);
            ctx.declare(dot).shape(ShapeKind::Circle).radius(ROTATED_GRIP_DOT_RADIUS).fill(tint).finish();
        }
    }
}

pub fn grip_dots<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, horizontal: bool) {
    let m = &theme.metrics;
    let color = theme.palette.secondary_text.with_alpha(m.grip_dot_alpha);
    GripDots::new(rect, horizontal, color, m.grip_dot_radius, m.grip_dot_spacing).paint(ctx);
}

pub fn drop_hint_overlay<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let is_line = rect.width <= DROP_HINT_LINE_MAX_THICKNESS
        || rect.height <= DROP_HINT_LINE_MAX_THICKNESS;
    if is_line {
        ctx.declare(rect).radii(Radii::ZERO).fill(c.drop_hint_border).finish();
    } else {
        ctx.declare(rect)
            .radii(Radii::uniform(m.drop_hint_radius))
            .fill(c.drop_hint_body)
            .border(Border::new(c.drop_hint_border, m.drop_hint_border))
            .finish();
    }
}

pub fn status_bubble_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
    state: Interaction,
    glass: GlassState,
) {
    if rect.is_empty() {
        return;
    }
    let (m, c) = (&theme.metrics, &theme.palette);
    let radii = Radii::uniform(STATUS_PILL_CORNER_RADIUS);
    let fill = theme.state_tint(c.surface_subtle, state, 0.10, 0.16);
    ctx.record_damage(rect);
    if glass.include_in_backdrops {
        ctx.push_still_backdrop(rect, radii);
    }
    ctx.declare(rect)
        .radii(radii)
        .shape(ShapeKind::Squircle)
        .glass(fill, glass.mode)
        .border(theme.high_contrast_border())
        .finish();
    let lh = m.typography.body.line_height;
    let pad_x = STATUS_PILL_PAD_X.min(rect.width * 0.25);
    let pad_y = STATUS_PILL_PAD_Y.min(rect.height * 0.25);
    let inner_h = (rect.height - pad_y * 2.0).max(lh);
    let tr = Rect::new(
        rect.x + pad_x,
        rect.y + pad_y + (inner_h - lh) * 0.5,
        (rect.width - pad_x * 2.0).max(8.0),
        lh,
    );
    ctx.declare(tr)
        .text(text, m.typography.body, c.text, TextAlign::Center)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};
    use layer_ui::{Bounds, DrawerAnchor, DrawerPlacement, Panel, PanelBridgeReceiver};

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new();
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    #[test]
    fn panel_bridge_emits_concave_signed_radii_and_partial_shoulder_fillets() {
        let theme = CapyTheme::dark_default();
        let glass = GlassState::new(GlassMode::StillContentBlur, true);
        let mut bridge = PanelBridge {
            anchor: Bounds { x: 8.0, y: 120.0, width: 36.0, height: 36.0 },
            plane: 50.0,
            direction: Edge::Right,
            receivers: vec![PanelBridgeReceiver {
                group: 1,
                bounds: Bounds { x: 50.0, y: 80.0, width: 260.0, height: 300.0 },
                radii: [18.0; 4],
            }],
        };
        let (_, full_cmds) = capture([400.0, 400.0], |ctx| {
            panel_bridge_surface(ctx, &theme, &PanelBridgeGeometry::resolve(1, &bridge).unwrap(), glass);
        });
        assert!(full_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::GlassPanel { rect, radii, .. }
                if (rect.width - 6.0).abs() < 0.01
                    && (rect.height - 48.0).abs() < 0.01
                    && radii.0 == [-6.0, 0.0, 0.0, -6.0]
        )));

        bridge.receivers[0].bounds.y = 120.0;
        bridge.receivers[0].bounds.height = 260.0;
        let (_, partial_cmds) = capture([400.0, 400.0], |ctx| {
            panel_bridge_surface(ctx, &theme, &PanelBridgeGeometry::resolve(1, &bridge).unwrap(), glass);
        });
        assert!(partial_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::ConcaveFillet { rect, radii, .. }
                if (rect.width - 6.0).abs() < 0.01 && radii.0 == [0.0, 0.0, 0.0, 6.0]
        )));
    }

    #[test]
    fn drawer_surface_uses_normal_shadow_cutout_and_concave_connector() {
        let theme = CapyTheme::dark_default();
        let glass = GlassState::new(GlassMode::StillContentBlur, true);
        let placement = DrawerPlacement {
            bounds: Bounds { x: 50.0, y: 60.0, width: 260.0, height: 320.0 },
            anchor: Bounds { x: 8.0, y: 100.0, width: 36.0, height: 36.0 },
            direction: Edge::Right,
            columns: vec![Bounds { x: 0.0, y: 36.0, width: 260.0, height: 284.0 }],
            tab_presentations: Vec::new(),
        };
        let geometry = DrawerSurfaceGeometry::resolve(&placement, placement.bounds, &theme.metrics).unwrap();
        assert!(geometry.connection.is_some());
        let (_, cmds) = capture([600.0, 600.0], |ctx| {
            drawer_surface_clipped(
                ctx,
                &theme,
                &geometry,
                glass,
                false,
                true,
                TransformId::ROOT,
            );
        });
        let shadow = cmds.iter().find_map(|c| match *c {
            DrawCmd::ShadowSdf { offset, blur_radius, color, cutout, .. } => {
                Some((offset, blur_radius, color, cutout))
            }
            _ => None,
        });
        let (off, blur, col, cutout) = shadow.expect("drawer shadow");
        assert_eq!(off, [0.0, 2.0]);
        assert_eq!(blur, 8.0);
        assert!((col[3] - 0.16).abs() < 0.01);
        assert!(cutout.is_some());
        assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { radii, .. } if radii.has_negative())));
        let _ = (DrawerAnchor::Column { column: 0, group: 0, origin: Panel::Layers },);
    }

    #[test]
    fn collapsed_column_open_tile_divider_grip_drop_hint_and_status_pill_match_spec() {
        let theme = CapyTheme::dark_default();
        let glass = GlassState::new(GlassMode::StillContentBlur, true);
        let idle = Interaction::default();
        let (_, tile_cmds) = capture([100.0, 100.0], |ctx| {
            collapsed_column_icon(
                ctx,
                &theme,
                Rect::new(0.0, 0.0, 36.0, 36.0),
                Radii::uniform(18.0),
                "layers-symbolic",
                true,
                idle,
            );
            collapsed_column_divider(ctx, &theme, Rect::new(0.0, 40.0, 36.0, 8.0));
            panel_grip(ctx, &theme, Rect::new(0.0, 50.0, 36.0, 20.0), true);
        });
        let icon = tile_cmds.iter().find_map(|c| match *c {
            DrawCmd::Icon { rect, tint, .. } => Some((rect, tint)),
            _ => None,
        });
        let (ir, itint) = icon.expect("collapsed tile icon");
        assert_eq!(ir.width, 20.0);
        assert_eq!(ir.height, 20.0);
        assert_eq!(itint, theme.palette.text.0);
        assert!(tile_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::QuadSdf { rect, fill, border_width, .. }
                if (rect.width - 36.0).abs() < 0.01 && fill == theme.palette.selection.0 && border_width == 0.0
        )));
        assert!(tile_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::QuadSdf { rect, .. }
                if (rect.width - 18.0).abs() < 0.01 && (rect.height - 1.0).abs() < 0.01
        )));
        let dot_count = tile_cmds
            .iter()
            .filter(|c| matches!(**c, DrawCmd::QuadSdf { shape: ShapeKind::Circle, rect, .. } if (rect.width - 2.0).abs() < 0.01))
            .count();
        assert_eq!(dot_count, 6);

        let (_, hint_cmds) = capture([200.0, 200.0], |ctx| {
            drop_hint_overlay(ctx, &theme, Rect::new(10.0, 10.0, 120.0, 80.0));
            drop_hint_overlay(ctx, &theme, Rect::new(10.0, 100.0, 120.0, 3.0));
        });
        assert!(matches!(
            hint_cmds[0],
            DrawCmd::QuadSdf { radii, fill, border_width, border_color, .. }
                if radii == Radii::ZERO
                    && (fill[3] - 0.25).abs() < 0.01
                    && (border_width - 2.0).abs() < 0.01
                    && (border_color[3] - 0.95).abs() < 0.01
        ));
        assert!(matches!(
            hint_cmds[1],
            DrawCmd::QuadSdf { radii, fill, border_width, .. }
                if radii == Radii::ZERO && (fill[3] - 0.95).abs() < 0.01 && border_width == 0.0
        ));

        let (_, pill_cmds) = capture([200.0, 60.0], |ctx| {
            status_bubble_pill(ctx, &theme, Rect::new(10.0, 10.0, 110.0, 26.0), "100% · 0°", Interaction::HOVER, glass);
        });
        assert!(pill_cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { .. })));
        assert!(pill_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.tabular_nums && run.text.as_ref() == "100% · 0°")));
    }
}
