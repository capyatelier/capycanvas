use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, focusable_node, labeled_tab, labeled_button, labeled_node};
use ctk::glass::SignedGlass;
use ctk::widget::tab_bar::{DockGripIcon, DockTabAllocation, GLASS_SEAM_OVERLAP, TAB_FOOT_RADIUS, TabSlideTracker};
use ctk::paint::MountedFocus;
use ctk::{ButtonCatalog, ContrastFill, DockTabBar, DockTabItem, IconButton, Interaction, LocalHit, PaintCtx, SurfaceCatalog, TabBarCatalog, SurfaceTone};
use ctk_scene::{
    ClipId, Color, CursorIcon, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, TextAlign, TransformId,
};
use layer_ui::{CollapsedGroup, ContentDrawer, DockLayout, DrawerConnection, DrawerPlacement, GroupPlacement, Localizer, Panel, ResolvedLayout, MessageId, TabPresentation, WorkspaceTabPresentation};
use crate::CapyMetrics;

use crate::components::controls::{ColorPair, ControlGlyph, paint_text_styled};
use crate::theme::{CapyButton, CapySurface, CapyTabBar, CapyTheme, bounds_to_rect};

const TAB_GRIP_ICON: DockGripIcon = DockGripIcon { name: "layer-grip-symbolic", size: 16., offset: -2. };
pub const TAB_GRIP_ALPHA: f32 = 0.65;
pub(crate) const DRAWER_DIVIDER_ALPHA: f32 = 0.12;

pub fn tab_grip_color(theme: &CapyTheme) -> Color {
    theme.palette.text.with_alpha(TAB_GRIP_ALPHA)
}

fn dock_tab_width(theme: &CapyTheme, tone: SurfaceTone, text_width: f32, icon_size: f32, show_icon: bool, show_name: bool) -> f32 {
    let m = &theme.metrics;
    if show_name {
        let style = theme.tab_bar_measure_style(CapyTabBar::Dock, tone);
        DockTabBar::natural_item_width(text_width, show_icon, icon_size, &style)
            .max(m.tab_natural_min_width)
    } else {
        m.tab_icon_only_width
    }
}

pub fn dock_tab_widths(theme: &CapyTheme, label: &str) -> [f32; 2] {
    let style = theme.tab_bar_measure_style(CapyTabBar::Dock, SurfaceTone::Opaque);
    let width = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(label, style.text.into())).width);
    layer_ui::PANEL_CONTROL_METRICS.tab_widths(width)
}

fn dock_tab_items<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: &DockTabFrame<'_>, slides: &mut TabSlideTracker<Panel>,
) -> Vec<DockTabItem<String, ControlGlyph>> {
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
        let (icon, icon_size) = ControlGlyph::for_icon_sized(icon, frame.colors, ColorPair::NATURAL_SIZE, theme.metrics.icon.sm);
        let mut item = DockTabItem {
            natural_w: dock_tab_width(theme, ctx.tone, width, icon_size, show_icon, show_name),
            label, icon, icon_size, active: panel == frame.dragged_tab.map_or(active, |(p, _, _)| p), show_icon, show_name,
            hover_bottom: presentation.map_or([0, 0], |p| p.hover_bottom),
            preview_dx: 0.0, dragged_x_w: None,
        };
        if let Some(drag) = drag {
            let target = drag.preview.offsets.x(idx);
            slides.set_target(panel, target, now_ns, reduced_motion, theme.metrics.motion.tab_slide());
            item.preview_dx = slides.sample(&panel, target, now_ns);
            if panel == drag.panel {
                item.dragged_x_w = Some((drag.preview.bounds.x - translation[0], drag.preview.bounds.width));
            }
        }
        if let Some((dragged, x, width)) = frame.dragged_tab && panel == dragged {
            item.dragged_x_w = Some((x - translation[0], width));
        }
        item
    }).collect()
}

fn dock_tab_bar<'a, S, I>(
    theme: &CapyTheme, frame: &DockTabFrame<'_>, items: &'a [DockTabItem<S, I>], scroll_offset: f32, focus_nodes: &'a [NodeId],
    tab_steer: Option<ctk_scene::SteerTarget>,
) -> DockTabBar<'a, CapyTabBar, S, I> {
    let m = &theme.metrics;
    DockTabBar {
        class: CapyTabBar::Dock,
        rect: dock_tab_strip_rect(frame.rect, m), radii: frame.radii, top_radius: m.radius.surface, foot_radius: TAB_FOOT_RADIUS,
        grip_size: [m.tab_grip_width, layer_ui::PANEL_CONTROL_METRICS.tab_grip_height], grip_icon: TAB_GRIP_ICON,
        grip_color: Some(tab_grip_color(theme)), glass_mode: frame.glass,
        dragging: frame.dragging, scroll_offset, items, focus_nodes, tab_steer,
    }
}

#[derive(Clone, Copy)]
pub struct DockTabFrame<'a> {
    pub rect: Rect,
    pub radii: Radii,
    pub glass: GlassMode,
    pub colors: ColorPair,
    pub layout: &'a DockLayout,
    pub localizer: &'a Localizer,
    pub panels: &'a [Panel],
    pub active: Panel,
    pub presentations: &'a [TabPresentation],
    pub drag: Option<&'a WorkspaceTabPresentation>,
    pub dragged_tab: Option<(Panel, f32, f32)>,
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

pub fn paint_dock_tabs<O: Copy + Eq + std::hash::Hash>(
    slides: &mut TabSlideTracker<Panel>, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, frame: DockTabFrame<'_>,
    scroll_and_steer: (f32, Option<ctk_scene::SteerTarget>),
    nodes: Option<DockTabNodes<impl Fn(Panel) -> NodeId>>,
    binding: (O, impl FnMut(usize) -> LocalHit, Option<(LocalHit, LocalHit)>),
) -> DockTabAllocation {
    let (scroll_offset, tab_steer) = scroll_and_steer;
    let (owner, mut tab_hit, grip) = binding;
    let items = dock_tab_items(ctx, theme, &frame, slides);
    let mut tab_hits = Vec::with_capacity(items.len());
    let focus_nodes: Vec<NodeId> = nodes.as_ref().filter(|_| ctx.interactive).map_or_else(Vec::new, |nodes| frame.panels.iter().map(|panel| (nodes.node_for)(*panel)).collect());
    let allocation = dock_tab_bar(theme, &frame, &items, scroll_offset, &focus_nodes, tab_steer).paint_with_icons(ctx, theme, owner, (|index| { let hit = tab_hit(index); tab_hits.push(hit); hit }, grip),
            |ctx, icon, bounds, tint, state| icon.paint_at(ctx, theme, bounds, tint, state));
    if nodes.is_some() && ctx.interactive {
        for (index, hit) in tab_hits.iter().enumerate() {
            if allocation.visible_tab(index).is_some_and(|bounds| !bounds.is_empty()) {
                MountedFocus::Button.register(ctx, owner, *hit, focus_nodes[index]);
            }
        }
    }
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

pub fn canvas_view_info_rect_for(theme: &CapyTheme, area: Rect, text: &str, measure: impl FnOnce(ctk_scene::TextMeasureRequest<'_>) -> ctk_scene::Size) -> Rect {
    let measured = measure(ctk_scene::TextMeasureRequest::new(text, ctk_scene::TextStyle::from(theme.metrics.typography.header).with_tabular_nums(true)));
    let inset = theme.metrics.spacing.sm.min(area.width * 0.5);
    let width = (measured.width.ceil() + 2.0 * STATUS_PILL_PAD_X).min(area.width - inset * 2.0);
    let height = (measured.height.ceil().max(24.0) + 2.0 * STATUS_PILL_PAD_Y).min(area.height);
    Rect::new(area.max_x() - inset - width, area.max_y() - height, width, height)
}
pub fn canvas_view_info_rect<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, area: Rect, text: &str) -> Rect {
    canvas_view_info_rect_for(theme, area, text, |req| ctx.measure_styled_text(req))
}

const STATUS_PILL_PAD_X: f32 = 10.0;
const STATUS_PILL_PAD_Y: f32 = 3.0;

pub fn glass_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radii: Radii,
    shape: ShapeKind,
    mode: GlassMode,
) {
    let style = theme.surface_style(class, ctx.tone);
    ctx.glass_surface(rect, radii, shape, style, mode);
}

pub fn dock_body_rect(rect: Rect, tabs_visible: bool, metrics: &crate::CapyMetrics) -> Rect {
    if tabs_visible {
        Rect::new(rect.x, rect.y + metrics.tab_bar_height, rect.width, (rect.height - metrics.tab_bar_height).max(0.))
    } else {
        rect
    }
}

pub fn dock_panel_shell<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, class: CapySurface,
    geometry: (Rect, Radii), mode: GlassMode, tabs_visible: bool, cutouts: &[ShadowCutout],
) -> Rect {
    dock_panel_shell_with_style(ctx, theme, theme.surface_style(class, ctx.tone), geometry, mode, tabs_visible, cutouts)
}

fn dock_panel_shell_with_style<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, style: ctk::GlassSurfaceStyle,
    geometry: (Rect, Radii), mode: GlassMode, tabs_visible: bool, cutouts: &[ShadowCutout],
) -> Rect {
    let (rect, radii) = geometry;
    if !tabs_visible {
        ctx.glass_surface_with_cutout(rect, radii, ShapeKind::Squircle, style, mode, cutouts);
        return rect;
    }
    let body_rect = dock_body_rect(rect, true, &theme.metrics);
    ctx.record_damage(rect);
    let body_radii = Radii::new(0.0, 0.0, radii.0[2], radii.0[3]);
    if style.shadow.blur_radius > 0.0 && style.shadow.color.0[3] > 0.0 {
        let shadow = ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).shadow(style.shadow);
        cutouts.iter().fold(shadow, |d, c| d.shadow_cutout(*c)).finish();
    }
    if !body_rect.is_empty() {
        ctx.declare(Rect::new(body_rect.x, body_rect.y - GLASS_SEAM_OVERLAP, body_rect.width, body_rect.height + GLASS_SEAM_OVERLAP))
            .radii(body_radii)
            .shape(ShapeKind::Squircle)
            .glass_or_contrast(style.tint, style.contrast, mode)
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

pub fn split_header_body_radii(radii: Radii, tabs_visible: bool) -> (Radii, Radii) {
    if tabs_visible {
        (Radii::new(radii.0[0], radii.0[1], 0.0, 0.0), Radii::new(0.0, 0.0, radii.0[2], radii.0[3]))
    } else {
        (Radii::ZERO, radii)
    }
}

pub struct PanelShellNode<'a> { pub parent: NodeId, pub node: NodeId, pub author: String, pub label: &'a str }
#[allow(clippy::too_many_arguments)]
pub fn bind_panel_shell<T, O: Clone, R>(
    ctx: &mut PaintCtx<'_, T, O>, surface: ctk::SurfaceSlot, rect: Rect, radii: Radii, hit: Option<T>,
    owner: O, node: Option<PanelShellNode<'_>>,
    paint: impl FnOnce(&mut PaintCtx<'_, T, O>, Option<ctk_scene::NodeId>) -> R,
) -> R {
    if let Some(node) = node {
        ctx.a11y(Some(node.parent), node.node, || labeled_node(Role::Group, node.author, node.label, Some(rect)));
    }
    match hit {
        Some(target) => ctx.surface_body(
            surface,
            ctk::SurfaceShape::Shaped { rect, shape: ShapeKind::Squircle, radii },
            target,
            |ctx, id| {
                ctx.stamp_owner(owner);
                paint(ctx, id)
            },
        ),
        None => ctx.in_surface(surface, |ctx| paint(ctx, None)),
    }
}

pub fn header_pill_shaped<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radii: Radii,
    shape: ShapeKind,
) -> Option<Rect> {
    let style = theme.surface_style(class, ctx.tone);
    if style.tint.0[3] <= 0.0 && style.border.width <= 0.0 && style.shadow.blur_radius <= 0.0 {
        return None;
    }
    ctx.glass_surface(rect, radii, shape, style, GlassMode::CanvasBlur);
    Some(rect)
}

pub fn header_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radii: Radii,
) -> Option<Rect> {
    header_pill_shaped(ctx, theme, class, rect, radii, ShapeKind::Squircle)
}

pub struct GlassTileStateSpec {
    pub radii: Radii,
    pub shape: ShapeKind,
    pub base_fill: Color,
    pub fade_rgb: Color,
    pub on_glass: bool,
    pub tint_weights: [f32; 2],
    pub border: ctk::Border,
    pub focus_ring: Option<ctk::FocusRing>,
    pub transition: Option<ctk::Transition>,
}

pub fn paint_glass_tile_state<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    spec: GlassTileStateSpec,
    state: Interaction,
) {
    let uses_glass = spec.on_glass && theme.palette.header_glass.is_some();
    let solid_base = spec.base_fill.0[3] > 0.0;
    let glass_active = uses_glass && !solid_base && !state.is_selected();
    if let Some(glass) = theme.palette.header_glass.filter(|_| spec.on_glass) {
        let (target, transition) = if !glass_active {
            (0.0, None)
        } else if !state.is_disabled() && (state.is_hovered() || state.is_pressed() || state.is_contacted()) {
            (1.0, spec.transition)
        } else {
            (0.0, spec.transition)
        };
        let progress = ctx.transition_control_value("glass hover", target, transition);
        if progress > 0.0 {
            ctx.declare(rect)
                .shape(spec.shape)
                .radii(spec.radii)
                .glass(glass.hover_fallback.with_alpha(progress), GlassMode::CanvasBlur)
                .contrast(Some(glass.hover))
                .finish();
        }
    }
    let [hover_w, press_w] = spec.tint_weights;
    let target_fill = if solid_base {
        if state.is_disabled() {
            spec.base_fill
        } else {
            theme.state_tint(spec.base_fill, state, hover_w, press_w)
        }
    } else if uses_glass {
        spec.fade_rgb.with_alpha(0.0)
    } else {
        let amount = CapyTheme::state_amount(state, hover_w, press_w);
        spec.fade_rgb.with_alpha(amount)
    };
    let fill = ctx.transition_fill(target_fill, spec.transition);
    if fill.0[3] > 0.0 || spec.border.width > 0.0 || spec.focus_ring.is_some() {
        ctx.declare(rect)
            .shape(spec.shape)
            .radii(spec.radii)
            .fill(fill)
            .border(spec.border)
            .focus_ring(spec.focus_ring)
            .finish();
    }
}

pub struct HeaderChip {
    pub rect: Rect,
    pub radii: Radii,
    pub content_opacity: f32,
}

pub fn header_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, press_key: impl std::hash::Hash,
    chip: HeaderChip, state: Interaction, content: impl FnOnce(&mut PaintCtx<'_, T, O>),
) {
    let HeaderChip { rect, radii, content_opacity } = chip;
    ctx.press_surface(press_key, rect, state, theme.press(), |ctx, state| {
        let btn = theme.button_style(CapyButton::Header, ctx.tone, state);
        let surface = theme.surface_style(CapySurface::HeaderBar, ctx.tone);
        ctx.declare(rect).shape(btn.shape).radii(radii).glass_or_contrast(surface.tint, surface.contrast, GlassMode::CanvasBlur).border(surface.border).finish();
        ctx.with_opacity(content_opacity, |ctx| {
            paint_glass_tile_state(ctx, theme, rect, GlassTileStateSpec {
                radii,
                shape: btn.shape,
                base_fill: Color::TRANSPARENT,
                fade_rgb: theme.palette.text,
                on_glass: true,
                tint_weights: [crate::theme::HEADER_HOVER_TINT, 0.16],
                border: ctk::Border::NONE,
                focus_ring: btn.focus_ring,
                transition: btn.transition,
            }, state);
            content(ctx);
        });
    });
}

pub fn header_fallback_surface<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let style = theme.surface_style(CapySurface::HeaderBar, ctx.tone);
    if style.contrast.is_none() && style.tint.0[3] <= 0.0 && style.border.width <= 0.0 {
        return;
    }
    let radii = Radii::uniform(style.radius);
    ctx.declare(rect)
        .radii(radii)
        .glass_or_contrast(style.tint, style.contrast, GlassMode::CanvasBlur)
        .border(style.border)
        .finish();
    ctx.record_damage(rect);
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelBridgeGeometry {
    pub column: u32,
    pub group: u32,
    pub bounds: Rect,
    cuts: Vec<Rect>,
    origin: [f32; 2],
    path: std::sync::Arc<ctk_scene::display::PathMask>,
    mesh: std::sync::Arc<[ctk_scene::display::MaskTriangle]>,
}

#[derive(Default)]
pub struct PanelBridgeLayout(Vec<PanelBridgeGeometry>);

impl PanelBridgeLayout {
    pub fn resolve(layout: Option<&ResolvedLayout>) -> Self {
        let Some(layout) = layout else { return Self::default(); };
        let mut shapes = Vec::new();
        let anchors = layout.panel_bridges();
        for vector in &layout.vector_surfaces {
            let Some(group) = layout.groups.iter().find(|g| g.id == vector.group) else { continue };
            let Some(column) = layout.collapsed.iter().find(|c| c.id == vector.column) else { continue };
            let Some((attachment, body)) = vector.attachment_commands() else { continue };
            let origin = [group.bounds.x, group.bounds.y];
            let mut lo = [f32::INFINITY; 2];
            let mut hi = [f32::NEG_INFINITY; 2];
            let mut decode = |commands: &[layer_ui::PackedContourCommand], measure: bool| commands.iter().map(|c| {
                let mut point = |i: usize| {
                    let p = [c[i] as f32 / 1024., c[i+1] as f32 / 1024.];
                    if measure { for a in 0..2 { lo[a] = lo[a].min(p[a]); hi[a] = hi[a].max(p[a]); } }
                    p
                };
                use ctk_scene::display::PathSegment::*;
                match c[0] {
                    0 => Move(point(1)), 1 => Line(point(1)), 2 => Cubic([point(1), point(3), point(5)]), _ => Close,
                }
            }).collect();
            let path = std::sync::Arc::new(ctk_scene::display::PathMask {fill: decode(attachment, true), subtract: decode(body, false)});
            let patch = Rect::new(origin[0]+lo[0], origin[1]+lo[1], hi[0]-lo[0], hi[1]-lo[1]);
            if patch.is_empty() { continue; }
            let rail = bounds_to_rect(column.bounds);
            let receiver = bounds_to_rect(group.bounds);
            let (near, far) = if rail.x >= receiver.max_x() { (receiver.max_x(), rail.max_x()) } else { (rail.x, receiver.x) };
            let cuts: Vec<Rect> = anchors.iter().filter(|(id, _, _)| *id == column.id)
                .map(|(_, _, bridge)| bounds_to_rect(bridge.anchor))
                .filter(|anchor| anchor.y < receiver.max_y() && anchor.max_y() > receiver.y)
                .map(|anchor| Rect::from_min_max(near.min(far), anchor.y, near.max(far), anchor.max_y()))
                .collect();
            let cuts = if cuts.is_empty() { vec![patch.union(Rect::new(rail.x, patch.y, rail.width, patch.height).intersect(rail))] } else { cuts };
            let mesh = vector.triangles.iter().map(|t| ctk_scene::display::MaskTriangle {
                points: std::array::from_fn(|i| t[i] as f32 / 1024.),
                exterior: t[6] as u32,
            }).collect();
            shapes.push(PanelBridgeGeometry { column: column.id, group: group.id, bounds: patch, cuts,
                origin, path, mesh });
        }
        Self(shapes)
    }
    pub fn iter(&self) -> impl Iterator<Item = &PanelBridgeGeometry> { self.0.iter() }
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
    fn cutouts(bounds: impl Iterator<Item = Rect>) -> Vec<ShadowCutout> {
        bounds.filter(|rect| !rect.is_empty()).map(|rect| ShadowCutout { rect, radii: Radii::ZERO, shape: ShapeKind::Squircle }).collect()
    }
    pub fn group_cutouts(&self, group: u32) -> Vec<ShadowCutout> {
        Self::cutouts(self.iter().filter(|g| g.group == group).flat_map(|g| g.cuts.iter().copied()))
    }
    pub fn column_bounds(&self, column: u32) -> Rect {
        self.iter().filter(|g| g.column == column).map(|g| g.bounds).fold(Rect::ZERO, Rect::union)
    }
    pub fn column_cutouts(&self, column: u32) -> Vec<ShadowCutout> {
        Self::cutouts(self.iter().filter(|g| g.column == column).flat_map(|g| g.cuts.iter().copied()))
    }
}

pub fn panel_bridge_surface<T, O: Clone>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    shape: &PanelBridgeGeometry,
    surface: ctk::SurfaceSlot,
    owner: O,
    hit: Option<T>,
) {
    ctx.record_damage(shape.bounds);
    let style = theme.surface_style(CapySurface::Panel, ctx.tone);
    let (tint, contrast) = match ContrastFill::over_canvas(style.contrast, GlassMode::CanvasBlur) {
        Some(fill) => (fill.fallback.0, Some(fill.rule)),
        None => (style.tint.0, None),
    };
    ctx.push_cmd(ctk_scene::DrawCmd::GlassPath {
        rect: shape.bounds,
        origin: shape.origin,
        path: shape.path.clone(),
        backdrop: Some(shape.mesh.clone()),
        tint,
        contrast,
        mode: GlassMode::CanvasBlur,
        clip: ctx.clip,
        effect: ctx.effect,
        transform: ctx.transform,
    });
    if let Some(hit) = hit {
        ctx.in_surface(surface, |ctx| {
            ctx.connector_hit(
                ctk::SurfaceShape::Masked {
                    rect: shape.bounds,
                    mask: ctk_scene::HitMask::Path {
                        origin: [shape.origin[0] - shape.bounds.x, shape.origin[1] - shape.bounds.y],
                        scale: 1.0,
                        path: shape.path.clone(),
                    },
                },
                hit,
            );
            ctx.stamp_owner(owner);
        });
    }
}

pub struct DrawerSurfaceGeometry {
    pub rect: Rect, pub content: Rect, pub connection: Option<DrawerConnection>, pub radii: Radii,
}
impl DrawerSurfaceGeometry {
    pub fn resolve(placement: &DrawerPlacement, full: layer_ui::Bounds, _metrics: &CapyMetrics) -> Option<Self> {
        let rect = bounds_to_rect(placement.bounds);
        if rect.width < 1.0 || rect.height < 1.0 { return None; }
        let connection = placement.connection().filter(|c| !bounds_to_rect(c.bounds).is_empty());
        let r = placement.corner_radius().min(rect.width.min(rect.height) * 0.5);
        let radii = connection.map_or(Radii::uniform(r), |c| ctk::connected_radii(r, c.square_corners));
        Some(Self { rect, content: Rect::new(rect.x, rect.y, full.width, full.height), connection, radii })
    }
}

#[allow(clippy::too_many_arguments)]
pub enum DrawerShellHit<T, O> {
    None,
    Active { connector: T, owner: O },
    Retiring { block: T },
}

#[allow(clippy::too_many_arguments)]
pub fn drawer_surface_clipped<T: Clone, O: Clone>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
    geometry: &DrawerSurfaceGeometry, mode: GlassMode,
    animating: bool, tabs_visible: bool, transform: TransformId,
    surface: ctk::SurfaceSlot, shell_hit: DrawerShellHit<T, O>,
) -> ClipId {
    let style = theme.surface_style(CapySurface::Sheet, ctx.tone);
    drawer_surface_with_style(ctx, theme, geometry, style, Some(mode), animating, tabs_visible, transform, surface, shell_hit)
}

#[allow(clippy::too_many_arguments)]
pub fn drawer_surface_with_style<T: Clone, O: Clone>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
    geometry: &DrawerSurfaceGeometry, style: ctk::GlassSurfaceStyle, mode: Option<GlassMode>,
    animating: bool, tabs_visible: bool, transform: TransformId,
    surface: ctk::SurfaceSlot, shell_hit: DrawerShellHit<T, O>,
) -> ClipId {
    let DrawerSurfaceGeometry { rect, connection, radii, .. } = *geometry;
    let conn_bounds = connection.map(|c| bounds_to_rect(c.bounds));
    let outer = conn_bounds.map_or(rect, |cr| rect.union(cr));
    let reveal_clip = animating.then(|| ctx.push_clip(None, outer, Radii::ZERO, TransformId::ROOT));
    let cutout = conn_bounds.map(|cr| ShadowCutout {
        rect: cr,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
    });
    ctx.with_clip_id(reveal_clip, |ctx| {
        if let Some(conn) = connection {
            ctx.in_surface(surface, |ctx| {
                for (b, sr) in conn.glass() {
                    let piece = Rect::new(b[0], b[1], b[2], b[3]);
                    if let Some(mode) = mode {
                        SignedGlass { rect: piece, radii: Radii(sr), tint: style.tint, mode }.draw(ctx);
                    } else {
                        ctx.record_damage(piece);
                        ctx.declare(piece).radii(Radii(sr)).shape(ShapeKind::Squircle).fill(style.tint).finish();
                    }
                    match &shell_hit {
                        DrawerShellHit::Active { connector, owner } => {
                            ctx.connector_hit(
                                ctk::SurfaceShape::Shaped { rect: piece, shape: ShapeKind::Squircle, radii: Radii(sr) },
                                connector.clone(),
                            );
                            ctx.stamp_owner(owner.clone());
                        }
                        DrawerShellHit::Retiring { block } => {
                            ctx.block_content_shaped(piece, ShapeKind::Squircle, Radii(sr), block.clone());
                        }
                        DrawerShellHit::None => {}
                    }
                }
            });
        }
        match mode {
            Some(mode) => {
                dock_panel_shell_with_style(ctx, theme, style, (rect, radii), mode, tabs_visible, cutout.as_slice());
            }
            None => {
                let decl = ctx.declare(rect).shape(ShapeKind::Squircle).radii(radii).shadow(style.shadow);
                let decl = cutout.into_iter().fold(decl, |d, c| d.shadow_cutout(c));
                decl.fill(style.tint).border(style.border).finish();
            }
        }
        if let DrawerShellHit::Retiring { block } = &shell_hit {
            ctx.block_content_shaped(rect, ShapeKind::Squircle, radii, block.clone());
        }
        ctx.set_base_rect(outer, false);
        ctx.push_clip(reveal_clip, rect, radii, transform)
    })
}

pub type DrawerPanelMeasure<'a> = &'a dyn Fn(Panel, f32, &CapyMetrics) -> (f32, Option<layer_ui::PanelScrollMeasurement>);
pub type DrawerTabWidthMeasure<'a> = &'a dyn Fn(Panel) -> [f32; 2];

#[derive(Clone, Copy, Default)]
pub struct DrawerContentMeasure<'a> {
    pub properties: Option<&'a layer_ui::LayerPropertiesView>,
    pub palette_cells: Option<usize>,
    pub palette_history_expanded: bool,
    pub drawer_picker: Option<&'a layer_ui::DrawerPickerView>,
    pub panel_measure: Option<DrawerPanelMeasure<'a>>,
    pub tab_widths: Option<DrawerTabWidthMeasure<'a>>,
    pub customization: Option<&'a layer_ui::CustomizationState>,
}

fn drawer_body_height(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    panel: Panel,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
    placed_width: Option<f32>,
) -> f32 {
    drawer_body_heights(drawer, layout, panel, metrics, content, placed_width)[1]
}

fn palettes_drawer_fallback_width(drawer: &ContentDrawer, scale: layer_ui::DrawerScale) -> f32 {
    if drawer.columns.iter().flatten().any(|&p| p == Panel::Color) {
        scale.color_drawer_width()
    } else {
        scale.palettes_drawer_width()
    }
}

fn palettes_extra_history_height(col_width: f32, m: &CapyMetrics, history_expanded: bool) -> f32 {
    if history_expanded {
        3.0 * super::charts::PalettePanelRects::grid(col_width, m).pitch as f32
    } else {
        0.0
    }
}

fn palettes_full_height(col_width: f32, m: &CapyMetrics, content: DrawerContentMeasure<'_>) -> f32 {
    let grid = super::charts::PalettePanelRects::grid(col_width, m);
    let cells = content.palette_cells.unwrap_or(1).max(1);
    let rows = grid.rows_for_cells(cells).max(layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS);
    let (base, _) = super::charts::PalettePanelRects::measured_height_for_rows(grid, rows, m);
    let extra_history = palettes_extra_history_height(col_width, m, content.palette_history_expanded);
    (base + extra_history).max(palettes_min_usable_height(col_width, m, content.palette_history_expanded))
}

fn palettes_min_usable_height(col_width: f32, m: &CapyMetrics, history_expanded: bool) -> f32 {
    let footer = super::charts::PaletteInfoRects::height(m);
    let grid = super::charts::PalettePanelRects::grid(col_width, m);
    let hist_rows = if history_expanded { 4 } else { 1 };
    let saved_one_row = m.spacing.panel_inset * 2.0
        + grid.height_for_rows(hist_rows) as f32
        + grid.height_for_rows(1) as f32
        + 4.0 * m.spacing.md
        + 2.0 * m.spacing.separator
        + footer;
    let browser_rows = m.spacing.panel_inset * 2.0
        + m.control_height
        + 3.0 * m.spacing.md
        + m.spacing.separator
        + footer
        + super::charts::palette_choice_rows(2, m).height();
    saved_one_row.max(browser_rows)
}

fn palettes_drawer_width(drawer: &ContentDrawer, metrics: &CapyMetrics, placed_width: Option<f32>) -> f32 {
    placed_width.unwrap_or_else(|| {
        metrics.drawer.tile_scale.map_or_else(
            || layer_ui::DrawerScale::ONE.color_drawer_width(),
            |scale| palettes_drawer_fallback_width(drawer, scale),
        )
    })
}

fn drawer_body_heights(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    panel: Panel,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
    placed_width: Option<f32>,
) -> [f32; 2] {
    let page = drawer.page_panel(panel);
    if page.kind() == layer_ui::PanelKind::Tiles {
        let width = placed_width.unwrap_or(174.0);
        let h = layout.quick_menu_toolbar_height(page, width);
        return [h, h];
    }
    let floor = drawer.body_minimum_height_for(panel, metrics.drawer.tile_scale);
    let extra_history = if page == Panel::Palettes {
        palettes_extra_history_height(
            palettes_drawer_width(drawer, metrics, placed_width),
            metrics,
            content.palette_history_expanded,
        )
    } else {
        0.0
    };
    if page != Panel::Color
        && let Some(measure) = content.panel_measure
        && (metrics.drawer.tile_scale.is_some() || drawer.quick_menu.is_some())
    {
        let width = placed_width.unwrap_or_else(|| match (page, metrics.drawer.tile_scale) {
            (Panel::Layers, Some(scale)) => scale.layers_drawer_width(),
            (Panel::Palettes, Some(scale)) => palettes_drawer_fallback_width(drawer, scale),
            (_, Some(scale)) => (page.default_width(1280.0) * scale.factor()).round(),
            (_, None) => page.default_width(1280.0),
        });
        let inner = (width - metrics.spacing.panel_inset * 2.0).max(crate::metrics::panel::DEFAULT_MEASURE_INNER_MIN);
        let (natural, scroll) = measure(page, inner, metrics);
        if natural > 0.0 {
            let least = if page == Panel::Palettes {
                let grid = super::charts::PalettePanelRects::grid(width, metrics);
                scroll.map_or(natural, |s| {
                    (s.fixed_height + grid.height_for_rows(layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS) as f32).min(natural)
                })
            } else {
                scroll
                    .filter(|s| s.unit_height > 0.0)
                    .map_or(natural, |s| (s.fixed_height + s.unit_height).min(natural))
            };
            return [(least + extra_history).min(natural + extra_history).max(floor), (natural + extra_history).max(floor)];
        }
    }
    let [least, natural] = if page == Panel::Properties
        && let (Some(scale), Some(props)) = (metrics.drawer.tile_scale, content.properties)
    {
        let width = placed_width.unwrap_or_else(|| scale.layers_drawer_width());
        let inner = (width - metrics.spacing.panel_inset * 2.0).max(crate::metrics::panel::DEFAULT_MEASURE_INNER_MIN);
        let h = super::charts::PropertyPanelLayout::measured_height(props, inner, metrics);
        [h, h]
    } else if page == Panel::Palettes
        && let Some(cells) = content.palette_cells
    {
        let width = palettes_drawer_width(drawer, metrics, placed_width);
        let grid = super::charts::PalettePanelRects::grid(width, metrics);
        let (scaled_natural, scaled_scroll) = super::charts::PalettePanelRects::measured_height(grid, cells, metrics);
        let scaled_least = (scaled_scroll.fixed_height
            + grid.height_for_rows(layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS) as f32)
            .min(scaled_natural);
        [scaled_least, scaled_natural]
    } else {
        layout.measurements.iter().find(|m| m.panel == page && m.content_height > 0.0)
            .map_or_else(|| {
                if page == Panel::Palettes {
                    let width = palettes_drawer_width(drawer, metrics, placed_width);
                    let grid = super::charts::PalettePanelRects::grid(width, metrics);
                    let (least, _) = super::charts::PalettePanelRects::measured_height_for_rows(
                        grid,
                        layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS,
                        metrics,
                    );
                    let (natural, _) = super::charts::PalettePanelRects::measured_height_for_rows(
                        grid,
                        if metrics.drawer.tile_scale.is_some() {
                            layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS
                        } else {
                            layer_ui::PaletteGridLayout::VIEWPORT_MAX_ROWS
                        },
                        metrics,
                    );
                    return [least, natural];
                }
                [metrics.drawer_min_body_height; 2]
            }, |m| {
                if page == Panel::Layers && metrics.drawer.tile_scale.is_some()
                    && let Some(scroll) = m.scroll.filter(|s| s.unit_height > 0.0)
                {
                    let rows = ((m.content_height - scroll.fixed_height) / scroll.unit_height).round().max(0.0) as usize;
                    let (scaled_natural, scaled_scroll) = super::panel_layout::LayerPanelLayout::measure(rows, false, metrics);
                    let scaled_least = (scaled_scroll.fixed_height + scaled_scroll.unit_height).min(scaled_natural);
                    return [scaled_least, scaled_natural];
                }
                if page == Panel::Palettes && let Some(scale) = metrics.drawer.tile_scale
                    && let Some(scroll) = m.scroll.filter(|s| s.unit_height > 0.0)
                {
                    let rows = ((m.content_height - scroll.fixed_height + layer_ui::PaletteGridLayout::GAP as f32) / scroll.unit_height)
                        .round()
                        .clamp(
                            layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS as f32,
                            layer_ui::PaletteGridLayout::VIEWPORT_MAX_ROWS as f32,
                        ) as usize;
                    let width = placed_width.unwrap_or_else(|| palettes_drawer_fallback_width(drawer, scale));
                    let grid = super::charts::PalettePanelRects::grid(width, metrics);
                    let (scaled_natural, scaled_scroll) = super::charts::PalettePanelRects::measured_height_for_rows(grid, rows, metrics);
                    let scaled_least = (scaled_scroll.fixed_height
                        + grid.height_for_rows(layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS) as f32)
                        .min(scaled_natural);
                    return [scaled_least, scaled_natural];
                }
                [metrics.drawer_scaled(m.minimum_content_height()), metrics.drawer_scaled(m.content_height)]
            })
    };
    [(least + extra_history).min(natural + extra_history).max(floor), (natural + extra_history).max(floor)]
}

fn drawer_disclosure_footer_height(
    drawer: &ContentDrawer,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
    width: Option<f32>,
) -> f32 {
    let Some(properties_open) = drawer.layer_properties else {
        return 0.0;
    };
    match (content.properties, width) {
        (Some(props), Some(width)) => super::layer_row::BubbleCardLayout::disclosure_footer_height(
            width,
            true,
            properties_open,
            &props.disclosure,
            metrics,
        ),
        _ => drawer.footer_height_for(metrics.drawer.tile_scale),
    }
}

fn phone_panel_natural_height(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    panel: Panel,
    col_width: f32,
    hdr: bool,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
) -> f32 {
    let page = drawer.page_panel(panel);
    if page == Panel::Color {
        let inset = 2.0 * metrics.spacing.panel_inset;
        return layer_ui::ColorPanelLayout::height_for_width((col_width - inset).max(0.0), hdr).natural + inset;
    }
    if page == Panel::Palettes {
        return palettes_full_height(col_width, metrics, content);
    }
    if let Some(measure) = content.panel_measure {
        let inner = (col_width - metrics.spacing.panel_inset * 2.0)
            .max(crate::metrics::panel::DEFAULT_MEASURE_INNER_MIN);
        let (height, _) = measure(page, inner, metrics);
        if height > 0.0 {
            return height;
        }
    }
    drawer_body_height(drawer, layout, panel, metrics, content, Some(col_width))
}

#[allow(clippy::too_many_arguments)]
pub fn phone_drawer_natural_height(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    sheet_width: f32,
    content_padding: [f32; 4],
    footer_height: f32,
    hdr: bool,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
) -> Option<layer_ui::SheetFit> {
    let [pad_l, pad_t, pad_r, pad_b] = content_padding.map(|v| v.max(0.0));
    let sheet_inner_w = (sheet_width - pad_l - pad_r).max(1.0);
    if let Some(picker) = drawer.picker {
        if picker.is_single_column()
            && let Some(view) = content.drawer_picker.filter(|v| v.picker == picker)
        {
            let height = super::brush_library::picker_drawer_height(&view.rows, metrics);
            return Some(layer_ui::SheetFit::natural((height + pad_t + pad_b + footer_height.max(0.0)).ceil()));
        }
        if picker == layer_ui::DrawerPicker::FillAndShape
            && let Some(view) = content.drawer_picker.filter(|v| v.picker == picker)
        {
            let height = super::brush_library::fill_and_shape_sheet_height(view, sheet_inner_w, metrics);
            return Some(layer_ui::SheetFit::open_to_full((height + pad_t + pad_b + footer_height.max(0.0)).ceil()));
        }
        return None;
    }
    let outer_inset = if drawer.phone_scale().drawer_scale().is_some() {
        0.0
    } else {
        (metrics.drawer.padding - metrics.spacing.panel_inset).max(0.0)
    };
    let col_w = (sheet_inner_w - 2.0 * outer_inset).max(1.0);
    let stack_height = |panels: &[Panel], width: f32| {
        let sum: f32 = panels
            .iter()
            .map(|&p| phone_panel_natural_height(drawer, layout, p, width, hdr, metrics, content))
            .sum();
        sum + metrics.spacing.sm * panels.len().saturating_sub(1) as f32
    };
    let (body_h, leading) = if let Some([sets_w, tools_w]) = drawer.phone_sets_split_widths(col_w) {
        (stack_height(&drawer.columns[0], sets_w).max(stack_height(&drawer.columns[1], tools_w)), None)
    } else {
        let all_panels: Vec<Panel> = drawer.columns.iter().flatten().copied().collect();
        if all_panels.is_empty() {
            return None;
        }
        (stack_height(&all_panels, col_w), all_panels.first().map(|&p| drawer.page_panel(p)))
    };
    let disclosure_h = drawer_disclosure_footer_height(drawer, metrics, content, Some(col_w));
    let chrome_h = 2.0 * outer_inset + pad_t + pad_b + footer_height.max(0.0);
    let stage_open = (leading == Some(Panel::Color))
        .then(|| super::panel_layout::ColorPanelStage::natural_height(col_w, hdr, metrics))
        .flatten()
        .map(|stage| (stage + chrome_h).ceil());
    Some(layer_ui::SheetFit { natural: (body_h + disclosure_h + chrome_h).ceil(), open: stage_open })
}

pub fn resolve_drawer_placement(
    drawer: &ContentDrawer,
    input: &layer_ui::LayoutResolveInput<'_>,
    viewport: [f32; 2],
    hdr: bool,
    metrics: &CapyMetrics,
    content: DrawerContentMeasure<'_>,
) -> Option<DrawerPlacement> {
    let mut measure = match content.customization {
        Some(customization) => customization.drawer_measure(drawer, input, viewport),
        None => drawer.measure_in(input, viewport),
    }?;
    if let Some(picker) = drawer.picker {
        if picker.is_single_column()
            && let Some(view) = content.drawer_picker.filter(|v| v.picker == picker)
        {
            let layout: &DockLayout = input;
            let scale = drawer.tile_scale(layout, viewport);
            let scaled = metrics.for_drawer_opt(scale);
            let height = super::brush_library::picker_drawer_height(&view.rows, &scaled);
            return measure.placement(&[height]);
        }
        return measure.placement(&[]);
    }
    let base_metrics = metrics;
    let layout: &DockLayout = input;
    let scale = drawer.tile_scale(layout, viewport);
    let scaled = metrics.for_drawer_opt(scale);
    let metrics = &scaled;
    let tab_h = if drawer.tabs.is_some() { metrics.tab_bar_height } else { 0.0 };
    let placed_widths = Some(measure.column_widths());
    let footer_h = drawer_disclosure_footer_height(
        drawer,
        metrics,
        content,
        placed_widths.as_ref().and_then(|w| w.first().copied()),
    );
    let mut heights: Vec<_> = drawer.columns.iter().enumerate().map(|(col_idx, col)| {
        let placed_width = placed_widths.as_ref().and_then(|w| w.get(col_idx).copied());
        col.iter().map(|p| drawer_body_height(drawer, layout, *p, metrics, content, placed_width)).sum::<f32>()
            + metrics.spacing.sm * col.len().saturating_sub(1) as f32 + tab_h + footer_h
    }).collect();
    let placed_width = |col_idx: usize| placed_widths.as_ref().and_then(|w| w.get(col_idx).copied());
    let mut placement = if let Some(col_idx) = drawer.paired_color_column().filter(|_| input.phone_presentation(viewport).is_none()) {
        let others: Vec<_> = drawer.columns[col_idx].iter().copied().filter(|&p| p != Panel::Color && p != Panel::Palettes).collect();
        let others_h = others.iter().map(|&p| drawer_body_height(drawer, layout, p, metrics, content, placed_width(col_idx))).sum::<f32>()
            + metrics.spacing.sm * others.len() as f32;
        measure.fit_color_drawer(&mut heights, col_idx, &layer_ui::DrawerColorBudget {
            hdr,
            palette_cells: content.palette_cells.unwrap_or(1).max(1),
            palette_history_expanded: content.palette_history_expanded,
            extra_fixed_height: tab_h + footer_h + others_h,
            metrics: layer_ui::DrawerColorMetrics {
                panel_inset: base_metrics.spacing.panel_inset,
                spacing_sm: base_metrics.spacing.sm,
                spacing_md: base_metrics.spacing.md,
                separator: base_metrics.spacing.separator,
                control_height: base_metrics.control_height,
                body_line_height: base_metrics.typography.body.line_height,
                caption_height: (base_metrics.typography.caption.size * 1.4).ceil(),
                palette_tile_inset: base_metrics.drawer.palette_tile_inset,
            },
        });
        measure.placement(&heights)
    } else {
        if let Some((col_idx, fixed_height)) = drawer.columns.iter().zip(&heights).enumerate().find(|(_, (col, _))| col.contains(&Panel::Color)).map(|(col_idx, (_, height))| {
            (
                col_idx,
                height - drawer_body_height(drawer, layout, Panel::Color, metrics, content, placed_width(col_idx)) + 2. * metrics.spacing.panel_inset,
            )
        }) {
            measure.fit_color(&mut heights, col_idx, fixed_height, hdr);
        }
        measure.placement(&heights)
    }?;
    fit_palettes_scale(drawer, &mut placement, base_metrics, content.palette_history_expanded);
    if drawer.quick_menu.is_some()
        && let (Some(tabs), Some(tab_widths)) = (&drawer.tabs, content.tab_widths)
    {
        let active_index = tabs.panels.iter().position(|p| *p == tabs.active).unwrap_or(0);
        let widths: Vec<[f32; 2]> = tabs.panels.iter().map(|&p| tab_widths(p)).collect();
        placement.tab_presentations =
            layer_ui::quick_menu_tab_presentations(placement.bounds.width, &widths, active_index);
    }
    Some(placement)
}

fn fit_palettes_scale(drawer: &ContentDrawer, placement: &mut DrawerPlacement, base: &CapyMetrics, history_expanded: bool) {
    let Some(scale) = placement.scale().filter(|s| s.factor() > 1.0) else { return };
    let tab_h = if drawer.tabs.is_some() { base.for_drawer(scale).tab_bar_height } else { 0.0 };
    let columns: Vec<_> = drawer.columns.iter().zip(&placement.columns)
        .filter(|(panels, _)| panels.contains(&Panel::Palettes) && !panels.contains(&Panel::Color))
        .map(|(_, c)| (c.width, (c.y + c.height - c.y.max(tab_h)).max(0.0)))
        .collect();
    if columns.is_empty() {
        return;
    }
    let fitted = (layer_ui::TILE_SIZE as u32..=scale.tile_height().round() as u32)
        .rev()
        .map(|th| layer_ui::DrawerScale::from_tile_height(th as f32))
        .map(|s| if s.factor() > scale.factor() { scale } else { s })
        .find(|&s| {
            let m = base.for_drawer(s);
            columns.iter().all(|&(width, height)| palettes_min_usable_height(width, &m, history_expanded) <= height)
        })
        .unwrap_or(layer_ui::DrawerScale::ONE);
    placement.tile_scale = Some(fitted.factor());
}

pub fn drawer_panel_bodies(
    m: &crate::CapyMetrics,
    drawer: &ContentDrawer,
    layout: &DockLayout,
    placement: &DrawerPlacement,
    geometry: &DrawerSurfaceGeometry,
    hdr: bool,
    content: DrawerContentMeasure<'_>,
) -> (Vec<Rect>, Vec<(Panel, Rect)>) {
    let fitted = m.with_palette_swatch_span(m.drawer.palette_swatch_span.or_else(|| placement.color.map(|c| c.wheel_width)));
    let m = &fitted;
    let tab_h = if drawer.tabs.is_some() { m.tab_bar_height } else { 0.0 };
    let (rect, content_rect) = (geometry.rect, geometry.content);
    let default_y = rect.y + tab_h;
    let (mut columns, mut bodies) = (Vec::new(), Vec::new());
    for (idx, panels) in drawer.columns.iter().enumerate() {
        let col = placement.columns.get(idx).map_or_else(
            || Rect::new(content_rect.x, default_y, content_rect.width, (content_rect.max_y() - default_y).max(0.0)),
            |c| {
                let y = c.y.max(tab_h);
                Rect::new(rect.x + c.x, rect.y + y, c.width, (c.y + c.height - y).max(0.0))
            },
        );
        columns.push(col);
        let solved_color_h = panels.contains(&Panel::Color).then(|| placement.color.map(|c| c.body_height)).flatten();
        stack_column_bodies(m, drawer, layout, col, panels, hdr, solved_color_h, content, ColumnStackMode::Fixed, &mut bodies);
    }
    (columns, bodies)
}

const PHONE_COLOR_MIN_PALETTES_WIDTH: f32 = 180.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneDrawerRects {
    pub visible: Rect,
    pub open: Rect,
    pub expanded: Rect,
    pub end_inset: f32,
}

impl PhoneDrawerRects {
    pub fn same(rect: Rect) -> Self {
        Self { visible: rect, open: rect, expanded: rect, end_inset: 0.0 }
    }

    pub fn from_sheet(sample: &super::phone_sheet::EdgeSheetSample, outer_inset: f32) -> Self {
        let inset = |r: Rect| {
            if outer_inset > 0.0 {
                r.inset(ctk_scene::Edges::all(outer_inset))
            } else {
                r
            }
        };
        Self {
            visible: inset(sample.content_rect),
            open: inset(sample.open_content_rect),
            expanded: inset(sample.layout_content_rect),
            end_inset: sample.end_inset(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PhoneDrawerScrollMode {
    #[default]
    None,
    WholeColumn { viewport: Rect, content_height: f32 },
    SideColumn { column_index: usize, viewport: Rect, content_height: f32 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhoneDrawerBodies {
    pub columns: Vec<Rect>,
    pub bodies: Vec<(Panel, Rect)>,
    pub content_height: f32,
    pub scroll: PhoneDrawerScrollMode,
    pub clip_to_visible: bool,
}

impl PhoneDrawerBodies {
    pub fn needs_scroll(&self, content: Rect) -> bool {
        match self.scroll {
            PhoneDrawerScrollMode::None => self.content_height > content.height + 0.5,
            PhoneDrawerScrollMode::WholeColumn { viewport, content_height }
            | PhoneDrawerScrollMode::SideColumn { viewport, content_height, .. } => {
                content_height > viewport.height + 0.5
            }
        }
    }

    pub fn into_parts(self) -> (Vec<Rect>, Vec<(Panel, Rect)>) {
        (self.columns, self.bodies)
    }
}

#[derive(Clone, Copy)]
enum ColumnStackMode {
    Fixed,
    PhoneScrollable { end_inset: f32 },
}

#[allow(clippy::too_many_arguments)]
fn stack_column_bodies(
    m: &crate::CapyMetrics,
    drawer: &ContentDrawer,
    layout: &DockLayout,
    col: Rect,
    panels: &[Panel],
    hdr: bool,
    solved_color_h: Option<f32>,
    content: DrawerContentMeasure<'_>,
    mode: ColumnStackMode,
    bodies: &mut Vec<(Panel, Rect)>,
) -> f32 {
    if panels.is_empty() || col.width < 1.0 || col.height < 1.0 {
        return col.height;
    }
    let gap = m.spacing.sm;
    if let (ColumnStackMode::PhoneScrollable { end_inset }, [panel]) = (mode, panels) {
        let page = drawer.page_panel(*panel);
        let h = if page == Panel::Palettes {
            let min_h = palettes_min_usable_height(col.width, m, content.palette_history_expanded);
            if col.height < min_h {
                palettes_full_height(col.width, m, content) + end_inset
            } else {
                col.height
            }
        } else {
            col.height
        };
        bodies.push((page, Rect::new(col.x, col.y, col.width, h)));
        return h;
    }
    let gaps = gap * panels.len().saturating_sub(1) as f32;
    let available = (col.height - gaps).max(0.0);
    let body = |panel| drawer_body_height(drawer, layout, panel, m, content, Some(col.width));
    if panels.contains(&Panel::Color) {
        let sibling_pref = |p| {
            let pref = body(p);
            if solved_color_h.is_some() && drawer.page_panel(p) == Panel::Palettes {
                pref.max(palettes_min_usable_height(col.width, m, content.palette_history_expanded))
            } else {
                pref
            }
        };
        let mut least = 0.0_f32;
        let mut beside = 0.0_f32;
        for &p in panels.iter().filter(|&&p| p != Panel::Color) {
            let h = drawer_body_heights(drawer, layout, p, m, content, Some(col.width));
            least += h[0];
            beside += sibling_pref(p);
        }
        let inset = 2.0 * m.spacing.panel_inset;
        let (color_h, overflow) = match mode {
            ColumnStackMode::Fixed => {
                if let Some(solved) = solved_color_h {
                    (solved.min(available), None)
                } else {
                    let wheel_128 = layer_ui::ColorPanelLayout::fit_wheel_scaled(0.0, 0.0, 0.0, hdr, 128.0, m.drawer.tile_scale)
                        .map_or(0.0, |fit| fit.height.ceil() + inset);
                    let drawable = layer_ui::ColorPanelLayout::height_for_width(0.0, hdr).minimum + inset;
                    ((available - beside).max(wheel_128.min(available - least)).max(drawable).min(available), None)
                }
            }
            ColumnStackMode::PhoneScrollable { end_inset } => {
                let inner_w = (col.width - inset).max(0.0);
                (layer_ui::ColorPanelLayout::height_for_width(inner_w, hdr).natural + inset, Some(end_inset))
            }
        };
        let remaining = (available - color_h).max(0.0);
        let mut y = col.y;
        for &panel in panels {
            let height = if panel == Panel::Color {
                color_h
            } else if overflow.is_some() {
                if drawer.page_panel(panel) == Panel::Palettes {
                    palettes_full_height(col.width, m, content)
                } else {
                    drawer_body_heights(drawer, layout, panel, m, content, Some(col.width))[0]
                }
            } else {
                sibling_pref(panel) * (remaining / beside.max(1.0)).min(1.0)
            };
            if height >= 1.0 {
                bodies.push((drawer.page_panel(panel), Rect::new(col.x, y, col.width, height)));
            }
            y += height + gap;
        }
        return overflow.map_or(col.height, |end_inset| (y - gap - col.y + end_inset).max(col.height));
    }
    let total = panels.iter().map(|&p| body(p)).sum::<f32>().max(1.0);
    let mut y = col.y;
    for &panel in panels {
        let height = available * body(panel) / total;
        if height >= 1.0 {
            bodies.push((drawer.page_panel(panel), Rect::new(col.x, y, col.width, height)));
        }
        y += height + gap;
    }
    col.height
}

pub fn phone_drawer_panel_bodies(
    m: &crate::CapyMetrics,
    drawer: &ContentDrawer,
    layout: &DockLayout,
    rects: PhoneDrawerRects,
    landscape: bool,
    hdr: bool,
    measure: DrawerContentMeasure<'_>,
) -> PhoneDrawerBodies {
    let content = rects.visible;
    if content.width < 1.0 || content.height < 1.0 {
        return PhoneDrawerBodies::default();
    }
    let scrollable = ColumnStackMode::PhoneScrollable { end_inset: rects.end_inset };
    if let Some([sets_w, tools_w]) = drawer.phone_sets_split_widths(content.width) {
        let left = Rect::new(content.x, content.y, sets_w, content.height);
        let right = Rect::new(content.x + sets_w + 1.0, content.y, tools_w, content.height);
        let mut bodies = Vec::with_capacity(drawer.columns[0].len() + drawer.columns[1].len());
        let h_left = stack_column_bodies(m, drawer, layout, left, &drawer.columns[0], hdr, None, measure, scrollable, &mut bodies);
        let h_right = stack_column_bodies(m, drawer, layout, right, &drawer.columns[1], hdr, None, measure, scrollable, &mut bodies);
        let content_height = h_left.max(h_right).max(content.height);
        let scroll = if content_height > content.height + 0.5 {
            PhoneDrawerScrollMode::WholeColumn { viewport: content, content_height }
        } else {
            PhoneDrawerScrollMode::None
        };
        return PhoneDrawerBodies {
            columns: vec![Rect { height: content_height, ..left }, Rect { height: content_height, ..right }],
            bodies,
            content_height,
            scroll,
            clip_to_visible: false,
        };
    }

    let all_panels: Vec<Panel> = drawer.columns.iter().flatten().copied().collect();
    if all_panels.is_empty() {
        return PhoneDrawerBodies::default();
    }
    if all_panels.contains(&Panel::Color) {
        let others: Vec<Panel> = all_panels.iter().copied().filter(|&p| p != Panel::Color).collect();
        if !others.is_empty() {
            let layout_w = rects.expanded.width.max(rects.open.width).max(1.0);
            let layout_h = rects.expanded.height.max(1.0);
            if landscape {
                let open_w = rects.open.width.max(1.0);
                let min_pal_w = PHONE_COLOR_MIN_PALETTES_WIDTH.min((layout_w - 1.0) * 0.5);
                let color_w = open_w
                    .min((layout_w - 1.0 - min_pal_w).max(1.0))
                    .floor()
                    .max(1.0);
                let pal_w = (layout_w - 1.0 - color_w).max(1.0);
                let left = Rect::new(content.x, content.y, color_w, layout_h);
                let right = Rect::new(content.x + color_w + 1.0, content.y, pal_w, layout_h);
                let mut bodies = Vec::with_capacity(all_panels.len());
                bodies.push((drawer.page_panel(Panel::Color), left));
                let h_right = stack_column_bodies(m, drawer, layout, right, &others, hdr, None, measure, scrollable, &mut bodies);
                let content_height = h_right.max(layout_h);
                let scroll = if h_right > layout_h + 0.5 {
                    PhoneDrawerScrollMode::SideColumn {
                        column_index: 1,
                        viewport: Rect::new(right.x, right.y, right.width, layout_h),
                        content_height: h_right,
                    }
                } else {
                    PhoneDrawerScrollMode::None
                };
                return PhoneDrawerBodies {
                    columns: vec![left, Rect { height: layout_h, ..right }],
                    bodies,
                    content_height,
                    scroll,
                    clip_to_visible: true,
                };
            }
            let col = Rect::new(content.x, content.y, layout_w, content.height);
            let mut bodies = Vec::with_capacity(all_panels.len());
            let content_height = stack_column_bodies(m, drawer, layout, col, &all_panels, hdr, None, measure, scrollable, &mut bodies)
                .max(content.height);
            return PhoneDrawerBodies {
                columns: vec![Rect { height: content_height, ..col }],
                bodies,
                content_height,
                scroll: PhoneDrawerScrollMode::WholeColumn { viewport: content, content_height },
                clip_to_visible: false,
            };
        }
    }

    let mut bodies = Vec::with_capacity(all_panels.len());
    let content_height = stack_column_bodies(m, drawer, layout, content, &all_panels, hdr, None, measure, scrollable, &mut bodies)
        .max(content.height);
    let scroll = if content_height > content.height + 0.5 {
        PhoneDrawerScrollMode::WholeColumn { viewport: content, content_height }
    } else {
        PhoneDrawerScrollMode::None
    };
    PhoneDrawerBodies {
        columns: vec![Rect { height: content_height, ..content }],
        bodies,
        content_height,
        scroll,
        clip_to_visible: false,
    }
}

pub fn paint_drawer_columns<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, (columns, bodies): (Vec<Rect>, Vec<(Panel, Rect)>),
    mut paint: impl FnMut(&mut PaintCtx<'_, T, O>, Panel, Rect),
) {
    for col in columns.iter().skip(1) { drawer_column_divider(ctx, theme, col.x, col.y, col.height); }
    for (panel, body) in bodies { paint(ctx, panel, body); }
}

pub fn drawer_column_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, x: f32, y: f32, height: f32) {
    if height <= 0.0 {
        return;
    }
    let ink = theme.palette.text;
    ctx.declare(Rect::new(x, y, 1.0, height)).fill(ink.with_alpha(ink.0[3] * DRAWER_DIVIDER_ALPHA)).finish();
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

pub struct CollapsedRailFrame<'a> {
    pub rect: Rect,
    pub radii: Radii,
    pub content: Rect,
    pub grip: Rect,
    pub groups: &'a [CollapsedGroup],
    pub open: bool,
    pub open_drawer: Option<(u32, Panel, layer_ui::DrawerSource)>,
    pub cutouts: &'a [ShadowCutout],
    pub interactive: bool,
    pub elevated: bool,
}
pub struct RailIconBinding<T> {
    pub hit: T, pub node: NodeId, pub label: String, pub icon: &'static str,
}
#[allow(clippy::too_many_arguments)]
pub fn paint_collapsed_rail<T: PartialEq + std::hash::Hash, O: Clone + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, frame: CollapsedRailFrame<'_>,
    surface: ctk::SurfaceSlot,
    (owner, parent): (O, NodeId), hits: (Option<T>, Option<T>),
    mut bind_icon: impl FnMut(u32, Panel) -> RailIconBinding<T>,
    mut record_divider: impl FnMut(Rect),
) {
    let (body_hit, grip_hit) = hits;
    let (class, glass) = if frame.elevated { (CapySurface::PanelElevated, GlassMode::ElevatedBlur) } else { (CapySurface::CollapsedColumn, GlassMode::CanvasBlur) };
    dock_panel_shell(ctx, theme, class, (frame.rect, frame.radii), glass, false, frame.cutouts);
    bind_panel_shell(ctx, surface, frame.rect, frame.radii, body_hit, owner.clone(), None, |ctx, _| {
        ctx.with_clip(frame.content, frame.radii, |ctx| {
            for group in frame.groups {
                let divider = bounds_to_rect(group.divider);
                if !divider.is_empty() {
                    let size = [divider.width.min(layer_ui::DIVIDER_LENGTH), divider.height];
                    let line = super::controls::paint_centered_divider(ctx, theme, divider, size).intersect(frame.content);
                    if !line.is_empty() { record_divider(line); }
                }
                for icon in &group.icons {
                    let rect = bounds_to_rect(icon.bounds);
                    let visible = rect.intersect(frame.content);
                    if visible.is_empty() { continue; }
                    let drawer = frame.open_drawer.filter(|&(g, panel, _)| g == group.group && panel == icon.panel);
                    let open = (frame.open && group.active == icon.panel) || drawer.is_some();
                    let radii = drawer.map_or(Radii(icon.corner_radii), |(_, _, source)| Radii(icon.corner_radii).squared(source.corners(icon.bounds)));
                    let binding = bind_icon(group.group, icon.panel);
                    let state = ctx.interaction_for_owned(&owner, &binding.hit, Some(binding.node));
                    collapsed_column_icon(ctx, theme, rect, radii, binding.icon, open, state);
                    if frame.interactive {
                        ctx.hit_unconditional(visible, binding.hit);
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
    });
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

pub fn panel_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, rotated: bool) {
    TAB_GRIP_ICON.paint(ctx, rect, tab_grip_color(theme), rotated);
}

pub fn status_bubble_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
    state: Interaction,
) {
    if rect.is_empty() { return; }
    let (m, c) = (&theme.metrics, &theme.palette);
    ctx.record_damage(rect);
    header_chip(ctx, theme, "status-bubble", HeaderChip {
        rect,
        radii: Radii::uniform(m.status_radius),
        content_opacity: 1.0,
    }, state, |ctx| {
        let font = m.typography.header;
        let text_rect = Rect::new(rect.x, rect.y + (rect.height - font.line_height) * 0.5, rect.width, font.line_height);
        ctx.declare(text_rect).text(text, font, c.text, TextAlign::Center).text_tabular_nums(true).max_lines(Some(1)).finish();
    });
}

#[cfg(any(test, feature = "test-support"))]
#[path = "painted_shells_test.rs"]
pub mod painted_shells;

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};
    use layer_ui::{Bounds, DrawerAnchor, DrawerPlacement, Edge, Panel};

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
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    #[test]
    fn drawer_surface_uses_normal_shadow_cutout_and_concave_connector() {
        let theme = CapyTheme::dark_default();
        let placement = DrawerPlacement {
            bounds: Bounds { x: 50.0, y: 60.0, width: 260.0, height: 320.0 },
            anchor: Bounds { x: 8.0, y: 100.0, width: 36.0, height: 36.0 },
            direction: Edge::Right,
            columns: vec![Bounds { x: 0.0, y: 36.0, width: 260.0, height: 284.0 }],
            tab_presentations: Vec::new(),
            tile_scale: None,
            corner_radius: None,
            color: None,
        };
        let geometry = DrawerSurfaceGeometry::resolve(&placement, placement.bounds, &theme.metrics).unwrap();
        assert!(geometry.connection.is_some());
        let (_, cmds) = capture([600.0, 600.0], |ctx| {
            drawer_surface_clipped(
                ctx,
                &theme,
                &geometry,
                GlassMode::ElevatedBlur,
                false,
                true,
                TransformId::ROOT,
                ctk::SurfaceSlot(0),
                DrawerShellHit::None,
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
    fn a_drawer_column_gives_the_wheel_what_palettes_leave_down_to_its_minimum() {
        let m = &CapyTheme::dark_default().metrics;
        let mut layout = layer_ui::DockLayout::default();
        let scroll = layer_ui::PanelScrollMeasurement { fixed_height: 100.0, unit_height: 38.0 };
        layout.measurements = [(Panel::Color, 240.0, None), (Panel::Palettes, 260.0, Some(scroll))].map(|(panel, content_height, scroll)| layer_ui::PanelMeasurement {
            panel, tab_widths: [0.0; 2], content_height, minimum_height: None, scroll,
        }).to_vec();
        let least = layout.measurements[1].minimum_content_height();
        assert_eq!(least, 176.0);
        let drawer = ContentDrawer {
            layer_properties: None, tool_set: None, sets_column: false, picker: None, anchor: DrawerAnchor::Header { id: 1 },
            columns: vec![vec![Panel::Color, Panel::Palettes]], dismissal: layer_ui::DrawerDismissal::OutsideContact, tabs: None, compact: false, quick_menu: None, opener: None,
        };
        for hdr in [false, true] {
            let wheel = layer_ui::ColorPanelLayout::fit_wheel(0.0, 0.0, 0.0, hdr, 128.0).unwrap();
            assert!(wheel.layout.wheel[2] >= 128.0);
            let wheel = wheel.height.ceil() + 2.0 * m.spacing.panel_inset;
            let drawable = layer_ui::ColorPanelLayout::height_for_width(0.0, hdr).minimum + 2.0 * m.spacing.panel_inset;
            for height in [600.0, wheel + 224.0, wheel + 104.0, drawable + least - 20.0, 120.0] {
                let placement = DrawerPlacement {
                    bounds: Bounds { x: 400.0, y: 54.0, width: 364.0, height },
                    anchor: Bounds { x: 400.0, y: 6.0, width: 36.0, height: 36.0 },
                    direction: Edge::Bottom,
                    columns: vec![Bounds { x: 0.0, y: 0.0, width: 364.0, height }],
                    tab_presentations: Vec::new(),
                    tile_scale: None,
                    corner_radius: None,
                    color: None,
                };
                let geometry = DrawerSurfaceGeometry::resolve(&placement, placement.bounds, m).unwrap();
                let (_, bodies) = drawer_panel_bodies(m, &drawer, &layout, &placement, &geometry, hdr, DrawerContentMeasure::default());
                let body = |panel| bodies.iter().find(|(p, _)| *p == panel).map(|(_, body)| *body);
                let color = body(Panel::Color).expect("the wheel always keeps a drawable body");
                let palettes = body(Panel::Palettes).map_or(0.0, |body| body.height);
                let available = height - m.spacing.sm;
                assert!(color.height >= drawable.min(available), "{hdr}/{height}: {bodies:?}");
                assert!((color.height + palettes - available).abs() < 0.001 || palettes == 0.0 && color.height >= available, "{hdr}/{height}: {bodies:?}");
                assert!(body(Panel::Palettes).is_none_or(|p| p.y >= color.max_y() + m.spacing.sm - 0.001), "{hdr}/{height}: {bodies:?}");
                assert!(palettes <= 260.0 + 0.001, "{hdr}/{height}: {bodies:?}");
                if available >= wheel + least { assert!(color.height >= wheel && palettes >= least - 0.001, "{hdr}/{height}: {bodies:?}"); }
                if available >= wheel + 260.0 { assert_eq!(palettes, 260.0, "{hdr}/{height}"); }
                if available >= drawable + least { assert!(palettes >= least - 0.001, "{hdr}/{height}: {bodies:?}"); }
            }
        }
    }

    #[test]
    fn collapsed_column_open_tile_divider_grip_drop_hint_and_status_pill_match_spec() {
        let theme = CapyTheme::dark_default();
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
            super::super::controls::paint_toolbar_divider(ctx, &theme, Rect::new(0.0, 40.0, 36.0, 8.0), true);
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
        assert!(tile_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, rotation, .. }
            if icon.as_str() == TAB_GRIP_ICON.name && *rect == Rect::new(10., 50., 16., 16.)
                && *rotation == ctk_scene::Rotation::degrees(90.))));

        let (_, hint_cmds) = capture([200.0, 200.0], |ctx| {
            ctk::DropIndicator { rect: Rect::new(10.0, 10.0, 120.0, 80.0) }.paint(ctx, &theme);
            ctk::DropIndicator { rect: Rect::new(10.0, 100.0, 120.0, 3.0) }.paint(ctx, &theme);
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
            status_bubble_pill(ctx, &theme, Rect::new(10.0, 10.0, 110.0, 26.0), "100% · 0°", Interaction::HOVER);
        });
        assert!(pill_cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { radii, shape: ShapeKind::Squircle, .. }
            if radii == Radii::uniform(12.0))));
        assert!(pill_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.font_weight == 700.0 && run.tabular_nums && run.text.as_ref() == "100% · 0°")));
    }

    #[test]
    fn camera_readout_pill_keeps_its_width_while_zoom_and_rotation_digits_change() {
        let theme = CapyTheme::dark_default();
        let area = Rect::new(0.0, 0.0, 1600.0, 1000.0);
        let (by_rotation, _) = capture([1600.0, 1000.0], |ctx| {
            [0, 45].map(|degrees| (10..100)
                .map(|zoom| canvas_view_info_rect(ctx, &theme, area, &format!("{zoom}% · {degrees}°")))
                .collect::<Vec<_>>())
        });
        for rects in by_rotation {
            assert!(rects.iter().all(|rect| *rect == rects[0]), "two-digit zoom readouts share one pill: {:?}", rects[0]);
        }
    }

    #[test]
    fn tab_only_measurement_keeps_drawer_min_body_height() {
        let m = &CapyTheme::dark_default().metrics;
        let mut layout = layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk);
        let select_id = layout.header.entries().find(|entry| matches!(
            entry.item,
            layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Select } }
        )).expect("Sketch select header tool").id;
        layout.header_presentation = layer_ui::HeaderPresentation {
            height: 44.0,
            items: vec![layer_ui::HeaderItemBounds {
                id: select_id,
                bounds: Bounds { x: 240.0, y: 4.0, width: 36.0, height: 36.0 },
            }], menu: None,
        };
        layout.measurements = vec![
            layer_ui::PanelMeasurement {
                panel: Panel::Tools,
                tab_widths: [96.0, 36.0],
                content_height: 0.0,
                minimum_height: None,
                scroll: None,
            },
            layer_ui::PanelMeasurement {
                panel: Panel::ToolSettings,
                tab_widths: [110.0, 36.0],
                content_height: 0.0,
                minimum_height: None,
                scroll: None,
            },
        ];
        let drawer = ContentDrawer {
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            picker: None,
            anchor: DrawerAnchor::Header { id: select_id },
            columns: vec![vec![Panel::Tools], vec![Panel::ToolSettings]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let input = layer_ui::LayoutResolveInput::from(layout);
        let placement = resolve_drawer_placement(&drawer, &input, [1440.0, 900.0], false, m, DrawerContentMeasure::default())
            .expect("header drawer placement");
        assert!(
            placement.bounds.height >= m.drawer_min_body_height,
            "tab-only zero-height measurements collapsed drawer to {} instead of >= {}",
            placement.bounds.height,
            m.drawer_min_body_height,
        );
    }

    #[test]
    fn scaled_color_drawer_measures_palette_rows_for_scaled_columns_not_unscaled_width() {
        use crate::components::charts::PalettePanelRects;
        let mut layout = DockLayout::default();
        let bar = layout.add_toolbar(None, "Colors", &[layer_ui::ToolbarControl::Color]).unwrap();
        layout.move_panel([1600.0, 1200.0], bar, layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }).unwrap();
        layout.set_tile_style(bar, layer_ui::TileStyle::Large, [1600.0, 1200.0]).unwrap();
        let tile = layout.panel(bar).unwrap().tiles()[0].id;
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Tile { panel: bar, tile },
            columns: vec![vec![Panel::Color, Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let unscaled_grid = PalettePanelRects::grid(540.0, &crate::CAPY_METRICS);
        let (unscaled_h, unscaled_scroll) = PalettePanelRects::measured_height(unscaled_grid, 18, &crate::CAPY_METRICS);
        layout.measurements = vec![layer_ui::PanelMeasurement {
            panel: Panel::Palettes,
            content_height: unscaled_h,
            minimum_height: None,
            scroll: Some(unscaled_scroll),
            tab_widths: Default::default(),
        }];
        let input = layer_ui::LayoutResolveInput::from(layout);
        let content = DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() };
        let placement = resolve_drawer_placement(&drawer, &input, [1600.0, 1200.0], false, &crate::CAPY_METRICS, content)
            .expect("Large Color drawer placement");
        let scale = layer_ui::DrawerScale::from_tile_height(72.0);
        let scaled_m = crate::CAPY_METRICS.for_drawer(scale).with_palette_swatch_span(placement.color.map(|c| c.wheel_width));
        let expected_grid = PalettePanelRects::grid(540.0, &scaled_m);
        let (expected_palettes_h, _) = PalettePanelRects::measured_height(expected_grid, 18, &scaled_m);
        let geometry = DrawerSurfaceGeometry::resolve(&placement, placement.bounds, &scaled_m).unwrap();
        let (_, bodies) = drawer_panel_bodies(&scaled_m, &drawer, &input, &placement, &geometry, false, content);
        let palettes_body = bodies.iter().find(|(p, _)| *p == Panel::Palettes).unwrap().1;
        assert!(
            (palettes_body.height - expected_palettes_h).abs() < 1.0,
            "Large Color drawer must give Palettes all 3 scaled rows ({expected_palettes_h}), got {}",
            palettes_body.height
        );
    }

    #[test]
    fn tight_large_color_drawer_keeps_saved_colors_and_palette_chooser_visible() {
        use crate::components::charts::{PalettePanelRects, palette_choice_rows};
        let mut layout = DockLayout::default();
        let bar = layout.add_toolbar(None, "Colors", &[layer_ui::ToolbarControl::Color]).unwrap();
        layout.move_panel([1600.0, 1200.0], bar, layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }).unwrap();
        layout.set_tile_style(bar, layer_ui::TileStyle::Large, [1600.0, 1200.0]).unwrap();
        let tile = layout.panel(bar).unwrap().tiles()[0].id;
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Tile { panel: bar, tile },
            columns: vec![vec![Panel::Color, Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let content = DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() };
        let input = layer_ui::LayoutResolveInput::from(layout);
        for vp_h in [420.0_f32, 460.0, 520.0, 620.0] {
            let placement = resolve_drawer_placement(&drawer, &input, [1024.0, vp_h], false, &crate::CAPY_METRICS, content)
                .expect("tight Large Color drawer placement");
            let fitted_scale = placement.scale().expect("scaled drawer");
            let fitted_m = crate::CAPY_METRICS.for_drawer(fitted_scale).with_palette_swatch_span(placement.color.map(|c| c.wheel_width));
            let geometry = DrawerSurfaceGeometry::resolve(&placement, placement.bounds, &fitted_m).unwrap();
            let (_, bodies) = drawer_panel_bodies(&fitted_m, &drawer, &input, &placement, &geometry, false, content);
            let color = bodies.iter().find(|(p, _)| *p == Panel::Color).unwrap().1;
            let palettes = bodies.iter().find(|(p, _)| *p == Panel::Palettes).unwrap().1;
            let stage = super::super::panel_layout::ColorPanelStage::fit(color, false, &fitted_m)
                .expect("wheel must remain drawable");
            let wheel_w = stage.layout.wheel[2];
            assert!(placement.bounds.width < layer_ui::DrawerScale::from_tile_height(72.0).color_drawer_width(),
                "vp_h={vp_h}: short screen must narrow the 540 px Large Color drawer, got {}", placement.bounds.width);
            let grid = PalettePanelRects::grid(palettes.width, &fitted_m);
            let rects = PalettePanelRects::compute(palettes, 1, grid, 18, [120.0, 120.0], &fitted_m);
            let painted_swatch_span = rects.scroll_vp.width - 2.0 * fitted_m.drawer.palette_tile_inset;
            assert!(
                (painted_swatch_span - wheel_w).abs() <= 1.0,
                "vp_h={vp_h}: painted swatch span ({painted_swatch_span}) must align literally with painted wheel ({wheel_w})",
            );
            let browser = rects.browser(&fitted_m);
            let row_h = palette_choice_rows(1, &fitted_m).height();
            assert!(
                rects.scroll_vp.height >= grid.height_for_rows(1) as f32 - 0.5,
                "vp_h={vp_h}: saved swatch viewport {} must show at least one row ({})",
                rects.scroll_vp.height,
                grid.height_for_rows(1)
            );
            assert!(
                browser.viewport.height >= row_h - 0.5,
                "vp_h={vp_h}: chooser list viewport {} must show at least one row ({row_h})",
                browser.viewport.height
            );
        }
    }

    #[test]
    fn short_standalone_large_palettes_drawer_keeps_its_width_and_fits_its_scale() {
        use crate::components::charts::{PalettePanelRects, palette_choice_rows};
        let roomy = [1600.0_f32, 1200.0];
        let mut layout = DockLayout::default();
        let bar = layout.add_toolbar(None, "Palettes", &[layer_ui::ToolbarControl::Panel { panel: Panel::Palettes }]).unwrap();
        layout.move_panel(roomy, bar, layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }).unwrap();
        layout.set_tile_style(bar, layer_ui::TileStyle::Large, roomy).unwrap();
        let tile = layout.panel(bar).unwrap().tiles()[0].id;
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Tile { panel: bar, tile },
            columns: vec![vec![Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let input = layer_ui::LayoutResolveInput::from(layout);
        let content = DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() };
        let natural = resolve_drawer_placement(&drawer, &input, roomy, false, &crate::CAPY_METRICS, content).unwrap();
        assert_eq!(natural.scale(), Some(layer_ui::DrawerScale::from_tile_height(72.0)));
        let mut fitted_scales = Vec::new();
        for vp_h in [300.0_f32, 340.0, 400.0, 1200.0] {
            let p = resolve_drawer_placement(&drawer, &input, [1600.0, vp_h], false, &crate::CAPY_METRICS, content).unwrap();
            assert_eq!(p.bounds.width, natural.bounds.width, "vp_h={vp_h}: standalone Palettes keeps its natural width");
            let m = crate::CAPY_METRICS.for_drawer_opt(p.scale());
            let geom = DrawerSurfaceGeometry::resolve(&p, p.bounds, &m).unwrap();
            let (_, bodies) = drawer_panel_bodies(&m, &drawer, &input, &p, &geom, false, content);
            let palettes = bodies.iter().find(|(k, _)| *k == Panel::Palettes).unwrap().1;
            let grid = PalettePanelRects::grid(palettes.width, &m);
            let rects = PalettePanelRects::compute(palettes, 1, grid, 18, [120.0, 120.0], &m);
            assert!(rects.scroll_vp.height >= grid.height_for_rows(1) as f32 - 0.5, "vp_h={vp_h}: {} saved swatch height", rects.scroll_vp.height);
            assert!(rects.browser(&m).viewport.height >= palette_choice_rows(1, &m).height() - 0.5, "vp_h={vp_h}: chooser row");
            fitted_scales.push(p.scale().unwrap().factor());
        }
        assert!(fitted_scales[0] < 2.0 && fitted_scales[3] == 2.0, "{fitted_scales:?}");
    }

    #[test]
    fn only_wheel_paired_palette_grids_relax_their_minimum_columns() {
        use crate::components::charts::PalettePanelRects;
        for (scale, width, base_columns, paired_columns) in [(layer_ui::DrawerScale::ONE, 180, 6, 5), (layer_ui::DrawerScale::from_factor(2.0), 200, 4, 3)] {
            let m = crate::CAPY_METRICS.for_drawer(scale);
            let (tile, gap) = (m.drawer.palette_tile, m.drawer.palette_gap);
            assert_eq!(layer_ui::PaletteGridLayout::new_scaled(width, tile, gap).columns, base_columns);
            assert_eq!(layer_ui::PaletteGridLayout::paired(width, tile, gap).columns, paired_columns);
            for metrics in [m, crate::CAPY_METRICS, crate::CAPY_METRICS.for_phone_sheet()] {
                for body in (120..=640).step_by(4) {
                    let (_, grid_w) = PalettePanelRects::grid_span(body as f32, &metrics);
                    assert_eq!(
                        PalettePanelRects::grid(body as f32, &metrics),
                        layer_ui::PaletteGridLayout::new_scaled(grid_w.round() as i32, metrics.drawer.palette_tile, metrics.drawer.palette_gap),
                        "unpaired grids keep their column counts at {body}"
                    );
                }
            }
            let paired = m.with_palette_swatch_span(Some(width as f32 - 2.0 * m.drawer.palette_tile_inset));
            let body = width as f32 + 2.0 * paired.spacing.panel_inset;
            assert_eq!(PalettePanelRects::grid(body, &paired).columns, paired_columns);
        }
    }

    #[test]
    fn color_drawer_solver_respects_grid_boundaries_hdr_safe_area_tall_controls_and_snapping() {
        use crate::components::charts::{PalettePanelRects, palette_choice_rows};
        use crate::components::panel_layout::ColorPanelStage;

        let mut layout = DockLayout::default();
        let bar = layout.add_toolbar(None, "Colors", &[layer_ui::ToolbarControl::Color]).unwrap();
        layout.move_panel([1280.0, 800.0], bar, layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }).unwrap();
        layout.set_tile_style(bar, layer_ui::TileStyle::Small, [1280.0, 800.0]).unwrap();
        let tile = layout.panel(bar).unwrap().tiles()[0].id;
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Tile { panel: bar, tile },
            columns: vec![vec![Panel::Color, Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let input = layer_ui::LayoutResolveInput::from(layout.clone());

        let m_one = crate::CAPY_METRICS.for_drawer(layer_ui::DrawerScale::ONE);
        let pad = m_one.spacing.panel_inset;
        let tile_inset = m_one.drawer.palette_tile_inset;
        let grid_at = |stage: f32| layer_ui::PaletteGridLayout::paired(
            (layer_ui::ColorPanelLayout::wheel_diameter(stage) + 2.0 * tile_inset).round() as i32,
            m_one.drawer.palette_tile,
            m_one.drawer.palette_gap,
        );
        assert_eq!((grid_at(264.0).columns, grid_at(264.0).rows_for_cells(13)), (6, 3));
        assert_eq!((grid_at(265.0).columns, grid_at(265.0).rows_for_cells(13)), (7, 2));
        let c13 = DrawerContentMeasure { properties: None, palette_cells: Some(13), ..Default::default() };
        let stage_265_w = 265.0 + 2.0 * pad;
        let narrow_vp = (300..1280)
            .map(|w| [w as f32, 800.0])
            .find(|&vp| drawer.placed_column_widths(&input, vp).is_some_and(|w| w[0] == stage_265_w))
            .expect("viewport whose opener room is exactly a 265 px stage");
        let p_265 = resolve_drawer_placement(&drawer, &input, narrow_vp, false, &crate::CAPY_METRICS, c13).unwrap();
        assert_eq!(p_265.bounds.width, stage_265_w);
        let overhead = 800.0 - layout.free_area([1280.0, 800.0]).height;
        let budget_vp = [1280.0, p_265.bounds.height + overhead];
        assert_eq!(layout.free_area(budget_vp).height, p_265.bounds.height);
        let p13 = resolve_drawer_placement(&drawer, &input, budget_vp, false, &crate::CAPY_METRICS, c13).unwrap();
        assert_eq!(p13.bounds.width, stage_265_w, "265 budget must select the 7-column 265 stage over 264 and 266");
        assert_eq!(p13.color.unwrap().wheel_width, layer_ui::ColorPanelLayout::wheel_diameter(265.0));
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let snapped = p13.clone().snapped(scale);
            let m = crate::CAPY_METRICS.for_drawer_opt(snapped.scale()).with_palette_swatch_span(snapped.color.map(|c| c.wheel_width));
            let geom = DrawerSurfaceGeometry::resolve(&snapped, snapped.bounds, &m).unwrap();
            let (_, bodies) = drawer_panel_bodies(&m, &drawer, &input, &snapped, &geom, false, c13);
            let color = bodies.iter().find(|(k, _)| *k == Panel::Color).unwrap().1;
            let palettes = bodies.iter().find(|(k, _)| *k == Panel::Palettes).unwrap().1;
            let stage = ColorPanelStage::fit(color, false, &m).unwrap();
            let wheel = stage.part(stage.layout.wheel);
            let grid = PalettePanelRects::grid(palettes.width, &m);
            assert_eq!(grid.columns, 7, "scale={scale}");
            let rects = PalettePanelRects::compute(palettes, 1, grid, 13, [120.0, 120.0], &m);
            let swatch_left = rects.scroll_vp.x + tile_inset;
            let swatch_right = rects.scroll_vp.max_x() - tile_inset;
            assert!((wheel.x - swatch_left).abs() <= 0.5 && (wheel.max_x() - swatch_right).abs() <= 0.5,
                "scale={scale}: wheel {wheel:?} edges must meet swatch edges {swatch_left}..{swatch_right}");
        }

        let min_stage_128 = layer_ui::ColorPanelLayout::stage_for_wheel(128.0).unwrap().ceil();
        for hdr in [false, true] {
            for vp in [[1024.0_f32, 600.0], [1200.0, 680.0], [1280.0, 560.0]] {
                let mut large_layout = DockLayout::default();
                let large_bar = large_layout.add_toolbar(None, "Colors", &[layer_ui::ToolbarControl::Color]).unwrap();
                large_layout.set_tile_style(large_bar, layer_ui::TileStyle::Large, vp).unwrap();
                let large_tile = large_layout.panel(large_bar).unwrap().tiles()[0].id;
                let large_drawer = ContentDrawer {
                    anchor: DrawerAnchor::Tile { panel: large_bar, tile: large_tile },
                    ..drawer.clone()
                };
                let large_input = layer_ui::LayoutResolveInput::from(large_layout);
                let content = DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() };
                let p = resolve_drawer_placement(&large_drawer, &large_input, vp, hdr, &crate::CAPY_METRICS, content).unwrap();
                let p_repeat = resolve_drawer_placement(&large_drawer, &large_input, vp, hdr, &crate::CAPY_METRICS, content).unwrap();
                assert_eq!(p.bounds, p_repeat.bounds, "hdr={hdr} vp={vp:?}: repeated placement must not oscillate");
                assert!(
                    p.bounds.width < layer_ui::DrawerScale::from_tile_height(72.0).color_drawer_width(),
                    "hdr={hdr} vp={vp:?}: tight screen must narrow drawer width, got {}",
                    p.bounds.width
                );
                assert!(
                    p.bounds.width >= min_stage_128 + 2.0 * pad - 0.5,
                    "hdr={hdr} vp={vp:?}: 128px wheel needs stage_for_wheel(128)+2*pad ({}), got {}",
                    min_stage_128 + 2.0 * pad,
                    p.bounds.width
                );
                for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
                    let snapped = p.clone().snapped(scale);
                    let fitted_m = crate::CAPY_METRICS.for_drawer_opt(snapped.scale());
                    let geom = DrawerSurfaceGeometry::resolve(&snapped, snapped.bounds, &fitted_m).unwrap();
                    let (_, bodies) = drawer_panel_bodies(&fitted_m, &large_drawer, &large_input, &snapped, &geom, hdr, content);
                    let color = bodies.iter().find(|(k, _)| *k == Panel::Color).unwrap().1;
                    let palettes = bodies.iter().find(|(k, _)| *k == Panel::Palettes).unwrap().1;
                    let stage = ColorPanelStage::fit(color, hdr, &fitted_m).expect("snapped wheel drawable");
                    assert!(
                        stage.layout.wheel[2] >= 126.5,
                        "hdr={hdr} vp={vp:?} scale={scale}: wheel {} dropped below 128px floor",
                        stage.layout.wheel[2]
                    );
                    assert!(
                        palettes.max_y() <= snapped.bounds.y + snapped.bounds.height + 1.0,
                        "hdr={hdr} vp={vp:?} scale={scale}: palettes overflows drawer"
                    );
                }
            }
        }

        let safe_area = [24.0_f32, 36.0, 24.0, 48.0];
        let mut phone_state = layer_ui::PhoneState::default();
        phone_state.safe_area = safe_area;
        let safe_input = layer_ui::LayoutResolveInput::from(layout).with_phone(phone_state);
        let safe_vp = [1024.0, 560.0];
        let safe_p = resolve_drawer_placement(&drawer, &safe_input, safe_vp, false, &crate::CAPY_METRICS, DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() }).unwrap();
        assert!(
            safe_p.bounds.x >= safe_area[0] - 0.5
                && safe_p.bounds.y >= safe_area[1] - 0.5
                && safe_p.bounds.x + safe_p.bounds.width <= safe_vp[0] - safe_area[2] + 0.5
                && safe_p.bounds.y + safe_p.bounds.height <= safe_vp[1] - safe_area[3] + 0.5,
            "Color drawer {:?} must stay inside safe_area {safe_area:?}",
            safe_p.bounds
        );

        let mut tall_m = crate::CAPY_METRICS;
        tall_m.control_height = 54.0;
        let mut collapsed_layout = layer_ui::WorkspacePreset::Illustrator.layout(layer_ui::Platform::Gtk);
        let group = collapsed_layout.panel_group(Panel::Color).unwrap();
        let col_id = collapsed_layout.group_band(group).unwrap().root.id();
        collapsed_layout.collapsed.push(layer_ui::CollapsedColumn { root: col_id, expanded_width: 280.0 });
        let col_drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Column { column: col_id, group, origin: Panel::Color },
            columns: vec![vec![Panel::Color, Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let col_input = layer_ui::LayoutResolveInput::from(collapsed_layout);
        let tall_content = DrawerContentMeasure { properties: None, palette_cells: Some(18), ..Default::default() };
        let tall_p = resolve_drawer_placement(&col_drawer, &col_input, [1024.0, 520.0], false, &tall_m, tall_content).unwrap();
        let tall_geom = DrawerSurfaceGeometry::resolve(&tall_p, tall_p.bounds, &tall_m).unwrap();
        let (_, tall_bodies) = drawer_panel_bodies(&tall_m, &col_drawer, &col_input, &tall_p, &tall_geom, false, tall_content);
        let tall_palettes = tall_bodies.iter().find(|(k, _)| *k == Panel::Palettes).unwrap().1;
        let tall_grid = PalettePanelRects::grid(tall_palettes.width, &tall_m);
        let tall_rects = PalettePanelRects::compute(tall_palettes, 1, tall_grid, 18, [120.0, 120.0], &tall_m);
        let tall_browser = tall_rects.browser(&tall_m);
        let tall_row_h = palette_choice_rows(1, &tall_m).height();
        assert!(
            tall_rects.scroll_vp.height >= tall_grid.height_for_rows(1) as f32 - 0.5,
            "tall controls must preserve saved swatch row: {}",
            tall_rects.scroll_vp.height
        );
        assert!(
            tall_browser.viewport.height >= tall_row_h - 0.5,
            "tall controls must preserve chooser row ({tall_row_h}): {}",
            tall_browser.viewport.height
        );
    }

    #[test]
    fn single_column_select_drawer_fits_content_and_scales_with_tile() {
        use crate::components::brush_library::{SingleColumnPickerLayout, picker_drawer_height};
        let row = |command: layer_ui::CommandId, section: u8| layer_ui::DrawerPickerRow {
            key: layer_ui::DrawerPickerRowKey::Tool { variant: layer_ui::ToolVariant::Command { command } },
            location: None,
            favorite: None,
            section,
            item: layer_ui::ToolSetItem {
                enabled: true,
                disabled_reason: None,
                tooltip: None,
                label: "Tool".into(),
                icon: "lasso",
                action: layer_ui::UiAction::Invoke { command },
                tap_action: None,
                selected: false,
                preview: None,
                changed: false,
            },
        };
        let paint_rows = vec![
            row(layer_ui::CommandId::Lasso, 0),
            row(layer_ui::CommandId::RectangleSelect, 0),
            row(layer_ui::CommandId::EllipseSelect, 0),
            row(layer_ui::CommandId::PolygonSelect, 0),
            row(layer_ui::CommandId::AutoSelect, 1),
            row(layer_ui::CommandId::ColorSelect, 1),
            row(layer_ui::CommandId::TonalSelect, 1),
            row(layer_ui::CommandId::SelectionBrush, 2),
            row(layer_ui::CommandId::Move, 3),
            row(layer_ui::CommandId::Crop, 3),
        ];
        let picker_view = layer_ui::DrawerPickerView {
            note: None,
            sample: 0,
            picker: layer_ui::DrawerPicker::Select,
            title: "Select".into(),
            source: layer_ui::DrawerPickerSource::List,
            set_title: "Select".into(),
            sets: Vec::new(),
            rows: paint_rows.clone(),
            search_query: String::new(),
        };

        let small_layout = SingleColumnPickerLayout::compute(&paint_rows, &crate::CAPY_METRICS);
        assert_eq!(small_layout.row_y.len(), 10);
        let section_gap = (small_layout.row_height * 0.5).round();
        assert!((small_layout.row_y[4] - (small_layout.row_y[3] + small_layout.row_height) - section_gap).abs() < 0.01);
        assert!((small_layout.row_y[7] - (small_layout.row_y[6] + small_layout.row_height) - section_gap).abs() < 0.01);
        assert!((small_layout.row_y[8] - (small_layout.row_y[7] + small_layout.row_height) - section_gap).abs() < 0.01);

        let mut layout = layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk);
        let select_id = layout
            .header
            .entries()
            .find(|e| {
                e.item
                    == layer_ui::HeaderItem::Tool {
                        control: layer_ui::ToolbarControl::Command {
                            command: layer_ui::CommandId::Select,
                        },
                    }
            })
            .unwrap()
            .id;
        layout.header_presentation = layer_ui::HeaderPresentation {
            height: 60.0,
            items: vec![layer_ui::HeaderItemBounds {
                id: select_id,
                bounds: Bounds { x: 400.0, y: 6.0, width: 48.0, height: 48.0 },
            }], menu: None,
        };
        let drawer = ContentDrawer {
            picker: Some(layer_ui::DrawerPicker::Select),
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Header { id: select_id },
            columns: Vec::new(),
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let content = DrawerContentMeasure {
            drawer_picker: Some(&picker_view),
            ..Default::default()
        };
        let input = layer_ui::LayoutResolveInput::from(layout.clone());
        let medium = resolve_drawer_placement(&drawer, &input, [1440.0, 900.0], false, &crate::CAPY_METRICS, content)
            .expect("Sketch Medium Select placement");
        let scale = layer_ui::DrawerScale::from_tile_height(48.0);
        let scaled_m = crate::CAPY_METRICS.for_drawer(scale);
        let expected_h = picker_drawer_height(&paint_rows, &scaled_m);
        assert!((medium.bounds.width - scale.select_drawer_width()).abs() < 0.5);
        assert!((medium.bounds.height - expected_h).abs() < 0.5);
        assert!(medium.bounds.height < 800.0);

        let short = resolve_drawer_placement(&drawer, &input, [1440.0, 360.0], false, &crate::CAPY_METRICS, content)
            .expect("short viewport clamps Select drawer");
        assert!(short.bounds.height < expected_h);

        let mut small_hdr = layout.clone();
        small_hdr.header.size = layer_ui::HeaderSize::Small;
        small_hdr.header_presentation = layer_ui::HeaderPresentation {
            height: 48.0,
            items: vec![layer_ui::HeaderItemBounds {
                id: select_id,
                bounds: Bounds { x: 400.0, y: 6.0, width: 36.0, height: 36.0 },
            }], menu: None,
        };
        let small_input = layer_ui::LayoutResolveInput::from(small_hdr);
        let small = resolve_drawer_placement(&drawer, &small_input, [1440.0, 900.0], false, &crate::CAPY_METRICS, content)
            .expect("Small Select placement");
        assert!((small.bounds.width - layer_ui::SELECT_DRAWER_WIDTH).abs() < 0.5);
        assert!((small.bounds.height - picker_drawer_height(&paint_rows, &crate::CAPY_METRICS.for_drawer(layer_ui::DrawerScale::ONE))).abs() < 0.5);
    }

    #[test]
    fn phone_color_drawer_stacks_full_width_in_portrait_and_keeps_side_palettes_in_landscape() {
        use crate::components::charts::PalettePanelRects;
        use crate::components::panel_layout::ColorPanelStage;
        use crate::components::phone_sheet::EdgeSheetSample;
        use layer_ui::{PhoneDrawerAnchor, PhoneLayout, PhoneSheetKind, WorkspacePreset};

        let theme = CapyTheme::light_default().for_phone_sheet_scale(layer_ui::PhoneSheetScale::Plain);
        let m = &theme.metrics;
        let dock = DockLayout::default();
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(1) },
            columns: vec![vec![Panel::Color], vec![Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let measure = DrawerContentMeasure {
            palette_cells: Some(21),
            ..Default::default()
        };
        let outer_inset = (m.drawer.padding - m.spacing.panel_inset).max(0.0);

        for viewport in [[412.0, 891.0], [390.0, 844.0], [844.0, 390.0]] {
            let phone = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Painter,
                viewport,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                false,
                false,
            )
            .expect("phone layout");
            let policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Tool(1)), None, false);
            let open_ext = policy.stops[1];
            let expanded_ext = *policy.stops.last().expect("expanded stop");
            let travels = [
                ("0.25", open_ext * 0.25),
                ("0.50", open_ext * 0.50),
                ("0.75", open_ext * 0.75),
                ("open", open_ext),
                ("mid", (open_ext + expanded_ext) * 0.5),
                ("expanded", expanded_ext),
                ("overshoot", expanded_ext + 60.0),
            ];

            let mut baseline: Option<(Rect, Rect)> = None;
            for (label, travel) in travels {
                let sample = EdgeSheetSample::from_policy(viewport, &policy, travel, 0.0, &theme);
                let surf = sample.surface_rect();
                let rects = PhoneDrawerRects::from_sheet(&sample, outer_inset);
                let layout_bodies = phone_drawer_panel_bodies(m, &drawer, &dock, rects, phone.landscape, false, measure);
                let (columns, bodies) = layout_bodies.into_parts();
                assert_eq!(bodies.len(), 2, "{viewport:?} {label}");
                let color_r = bodies.iter().find(|(p, _)| *p == Panel::Color).expect("color rect").1;
                let pal_r = bodies.iter().find(|(p, _)| *p == Panel::Palettes).expect("palettes rect").1;
                let color_local = color_r.translate(-surf.x, -surf.y);
                let pal_local = pal_r.translate(-surf.x, -surf.y);

                assert!(color_r.intersect(pal_r).is_empty(), "{viewport:?} {label}: overlap color={color_r:?} pal={pal_r:?}");
                if let Some((base_color, base_pal)) = baseline {
                    assert_eq!(color_local, base_color, "{viewport:?} {label}: color rect shifted");
                    assert_eq!(pal_local, base_pal, "{viewport:?} {label}: palettes rect shifted");
                } else {
                    baseline = Some((color_local, pal_local));
                }

                let stage = ColorPanelStage::fit(color_r, false, m).expect("color stage fits");
                let wheel = stage.part(stage.layout.wheel);
                let wheel_center = [wheel.x + wheel.width * 0.5, wheel.y + wheel.height * 0.5];
                assert!(color_r.contains(wheel_center), "{viewport:?} {label}: wheel center outside color");
                assert!(!pal_r.contains(wheel_center), "{viewport:?} {label}: wheel center overlapped by palettes");

                if phone.landscape {
                    assert_eq!(columns.len(), 2, "{viewport:?} {label}: landscape always keeps two columns");
                    assert!(pal_r.x > wheel.max_x(), "{viewport:?} {label}: palettes must start right of wheel");
                    assert!(color_r.max_x() < pal_r.x);
                } else {
                    assert_eq!(columns.len(), 1, "{viewport:?} {label}: portrait stacks vertically");
                    assert!(color_r.max_y() < pal_r.y);
                    let content_w = policy.layout.open.width - 2.0 * m.drawer.padding;
                    let ring_margin = content_w - layer_ui::ColorPanelLayout::new(content_w).unwrap().wheel[2];
                    assert!(
                        wheel.width >= content_w - ring_margin - 0.5,
                        "{viewport:?} {label}: portrait wheel {} < {} - {}",
                        wheel.width,
                        content_w,
                        ring_margin,
                    );
                }

                let grid = PalettePanelRects::grid(pal_r.width, m);
                for hist_rows in [1usize, 4] {
                    let prects = PalettePanelRects::compute_in(pal_r, hist_rows, grid, 21, [120.0, 96.0], m, !phone.landscape);
                    for (part_name, part) in [
                        ("history", prects.history),
                        ("scroll_vp", prects.scroll_vp),
                        ("selector", prects.sel_r),
                        ("info_name", prects.info.name),
                    ] {
                        assert!(part.intersect(color_r).is_empty(), "{viewport:?} {label} hist={hist_rows} {part_name} overlaps color");
                        assert!(part.y >= pal_r.y - 0.5 && part.max_y() <= pal_r.max_y() + 0.5, "{viewport:?} {label} hist={hist_rows} {part_name} leaves palettes: {part:?} vs {pal_r:?}");
                    }
                    assert!(prects.history.max_y() <= prects.scroll_divider.y + 0.5);
                }
            }
        }
    }

    #[test]
    fn short_phone_color_drawer_scrolls_with_positive_palette_viewport_at_both_stops() {
        use crate::components::charts::PalettePanelRects;
        use crate::components::panel_layout::ColorPanelStage;
        use crate::components::phone_sheet::EdgeSheetSample;
        use layer_ui::{PhoneDrawerAnchor, PhoneLayout, PhoneSheetKind, WorkspacePreset};

        let theme = CapyTheme::dark_default();
        let m = &theme.metrics;
        let dock = DockLayout::default();
        let drawer = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(1) },
            columns: vec![vec![Panel::Color], vec![Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let measure = DrawerContentMeasure {
            palette_cells: Some(21),
            ..Default::default()
        };

        for (viewport, cells) in [([320.0, 568.0], 21usize), ([568.0, 320.0], 21), ([640.0, 360.0], 63)] {
            let measure = DrawerContentMeasure {
                palette_cells: Some(cells),
                ..Default::default()
            };
            let phone = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Painter,
                viewport,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                false,
                false,
            )
            .expect("short phone layout");
            let policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Tool(1)), None, false);
            let open_ext = policy.stops[1];
            let expanded_ext = *policy.stops.last().expect("expanded stop");
            let open_sample = EdgeSheetSample::from_policy(viewport, &policy, open_ext, 0.0, &theme);
            let expanded_sample = EdgeSheetSample::from_policy(viewport, &policy, expanded_ext, 0.0, &theme);

            for (label, sample) in [("open", open_sample), ("expanded", expanded_sample)] {
                let rects = PhoneDrawerRects::from_sheet(&sample, 0.0);
                let content = rects.visible;
                let res = phone_drawer_panel_bodies(m, &drawer, &dock, rects, phone.landscape, false, measure);
                assert_eq!(res.bodies.len(), 2, "{viewport:?} {label}: both Color and Palettes must be laid out");
                let color_r = res.bodies.iter().find(|(p, _)| *p == Panel::Color).expect("color rect").1;
                let pal_r = res.bodies.iter().find(|(p, _)| *p == Panel::Palettes).expect("palettes rect").1;

                assert!(color_r.intersect(pal_r).is_empty(), "{viewport:?} {label}: overlap color={color_r:?} pal={pal_r:?}");
                assert!(color_r.height > 0.0 && pal_r.height > 0.0, "{viewport:?} {label}: zero body height");
                assert!(ColorPanelStage::fit(color_r, false, m).is_some(), "{viewport:?} {label}: wheel must fit");

                let grid = PalettePanelRects::grid(pal_r.width, m);
                let unbounded = !matches!(res.scroll, PhoneDrawerScrollMode::None);
                let prects = PalettePanelRects::compute_in(pal_r, 1, grid, cells, [120.0, 96.0], m, unbounded);
                let min_h = if unbounded {
                    grid.height_for_rows(grid.rows_for_cells(cells).max(1)) as f32
                } else {
                    grid.height_for_rows(1) as f32
                };
                assert!(
                    prects.scroll_vp.height >= min_h - 0.5,
                    "{viewport:?} {label}: swatch viewport must expose all rows when outer-scrolled: vp={:?} min_h={min_h} pal={pal_r:?}",
                    prects.scroll_vp,
                );
                assert!(prects.scroll_vp.intersect(color_r).is_empty());
                assert!(res.content_height >= pal_r.max_y() - content.y - 0.5);
                if pal_r.max_y() > content.max_y() + 0.5 {
                    assert!(res.needs_scroll(content), "{viewport:?} {label}: overflow must signal scroll");
                }
                for cell_idx in [0usize, cells - 1] {
                    let cell = crate::theme::bounds_to_rect(grid.cell(cell_idx));
                    assert!(cell.width > 0.0 && cell.height > 0.0);
                }
            }
        }

        let brush_drawer = ContentDrawer {
            columns: vec![vec![Panel::BrushSets], vec![Panel::Tools]],
            ..drawer.clone()
        };
        let split_content = Rect::new(0.0, 0.0, 320.0, 260.0);
        let expected_widths = brush_drawer.phone_sets_split_widths(split_content.width).expect("sets split");
        let split_res = phone_drawer_panel_bodies(m, &brush_drawer, &dock, PhoneDrawerRects::same(split_content), false, false, measure);
        assert_eq!(split_res.columns.len(), 2);
        assert_eq!(split_res.columns[0].width, expected_widths[0]);
        assert_eq!(split_res.columns[1].width, expected_widths[1]);

        let expanded_measure = DrawerContentMeasure {
            palette_cells: Some(18),
            palette_history_expanded: true,
            ..Default::default()
        };
        for viewport in [[411.0, 868.0], [868.0, 411.0]] {
            let phone = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Illustrator,
                viewport,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                false,
                false,
            )
            .expect("Note 10 phone layout");
            let policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Tool(1)), None, false);
            let open_sample = EdgeSheetSample::from_policy(viewport, &policy, policy.stops[1], 0.0, &theme);
            let expanded_sample = EdgeSheetSample::from_policy(viewport, &policy, *policy.stops.last().unwrap(), 0.0, &theme);
            for (label, sample) in [("open", open_sample), ("expanded", expanded_sample)] {
                let rects = PhoneDrawerRects::from_sheet(&sample, 0.0);
                let res = phone_drawer_panel_bodies(m, &drawer, &dock, rects, phone.landscape, false, expanded_measure);
                let color_r = res.bodies.iter().find(|(p, _)| *p == Panel::Color).expect("color rect").1;
                let pal_r = res.bodies.iter().find(|(p, _)| *p == Panel::Palettes).expect("palettes rect").1;
                assert!(color_r.intersect(pal_r).is_empty(), "{viewport:?} {label}: overlap");
                let grid = PalettePanelRects::grid(pal_r.width, m);
                let unbounded = !matches!(res.scroll, PhoneDrawerScrollMode::None);
                let prects = PalettePanelRects::compute_in(pal_r, 4, grid, 18, [120.0, 96.0], m, unbounded);
                assert!(
                    prects.scroll_vp.height >= grid.height_for_rows(1) as f32 - 0.5,
                    "{viewport:?} {label}: expanded history must keep >= 1 saved row (vp={:?}, pal={pal_r:?}, scroll={unbounded})",
                    prects.scroll_vp,
                );
                if label == "open" && !phone.landscape {
                    assert!(res.needs_scroll(rects.visible), "{viewport:?} {label}: overflowing portrait expanded history must scroll stack");
                }
            }
        }
    }

    #[test]
    fn single_panel_phone_drawers_match_full_content_rect_without_scroll() {
        use crate::components::charts::PalettePanelRects;
        use crate::components::phone_sheet::EdgeSheetSample;
        use layer_ui::{PhoneDrawerAnchor, PhoneLayout, PhoneSheetKind, WorkspacePreset};

        let theme = CapyTheme::dark_default();
        let m = &theme.metrics;
        let dock = DockLayout::default();
        let all_panels = [
            Panel::Toolbar,
            Panel::Commands,
            Panel::Brushes,
            Panel::BrushSets,
            Panel::FilterTypes,
            Panel::SculptSets,
            Panel::Tools,
            Panel::ToolSettings,
            Panel::Color,
            Panel::Palettes,
            Panel::Sizes,
            Panel::Layers,
            Panel::Adjustments,
            Panel::Properties,
            Panel::Stats,
            Panel::Navigator,
            Panel::Proof,
            Panel::Histogram,
            Panel::Waveform,
            Panel::CustomToolbar(1),
        ];

        for viewport in [[411.0, 868.0], [868.0, 411.0]] {
            let phone = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Illustrator,
                viewport,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                false,
                false,
            )
            .expect("Note 10 phone layout");
            let policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Tool(1)), None, false);
            let open_content = EdgeSheetSample::from_policy(viewport, &policy, policy.stops[1], 0.0, &theme).content_rect;
            let expanded_content = EdgeSheetSample::from_policy(viewport, &policy, *policy.stops.last().unwrap(), 0.0, &theme).content_rect;

            for (label, content) in [("open", open_content), ("expanded", expanded_content)] {
                for &panel in &all_panels {
                    let drawer = ContentDrawer {
                        picker: None,
                        layer_properties: None,
                        tool_set: None,
                        sets_column: false,
                        anchor: DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(1) },
                        columns: vec![vec![panel]],
                        dismissal: layer_ui::DrawerDismissal::OutsideContact,
                        tabs: None,
                        compact: false,
                        quick_menu: None,
                        opener: None,
                    };
                    for history_expanded in [false, true] {
                        let measure = DrawerContentMeasure {
                            palette_cells: Some(18),
                            palette_history_expanded: history_expanded,
                            ..Default::default()
                        };
                        let res = phone_drawer_panel_bodies(m, &drawer, &dock, PhoneDrawerRects::same(content), phone.landscape, false, measure);
                        assert_eq!(res.columns, vec![content], "{viewport:?} {label} {panel:?} exp={history_expanded}: single column");
                        assert_eq!(res.bodies, vec![(panel, content)], "{viewport:?} {label} {panel:?} exp={history_expanded}: body == content");
                        assert!(!res.needs_scroll(content), "{viewport:?} {label} {panel:?} exp={history_expanded}: no outer scroll");
                    }
                }
            }
        }

        let palettes_only = ContentDrawer {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(1) },
            columns: vec![vec![Panel::Palettes]],
            dismissal: layer_ui::DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            quick_menu: None,
            opener: None,
        };
        let tight = Rect::new(0.0, 0.0, 320.0, 220.0);
        let expanded_measure = DrawerContentMeasure {
            palette_cells: Some(18),
            palette_history_expanded: true,
            ..Default::default()
        };
        let overflow = phone_drawer_panel_bodies(m, &palettes_only, &dock, PhoneDrawerRects::same(tight), false, false, expanded_measure);
        assert_eq!(overflow.columns.len(), 1);
        assert!(overflow.needs_scroll(tight));
        let pal_r = overflow.bodies[0].1;
        let grid = PalettePanelRects::grid(pal_r.width, m);
        let prects = PalettePanelRects::compute_in(pal_r, 4, grid, 18, [120.0, 96.0], m, true);
        assert!(prects.scroll_vp.height >= grid.height_for_rows(1) as f32 - 0.5);
    }
}
