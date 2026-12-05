use ctk::glass::{ConcaveFillet, SignedGlass, backdrop_radii};
use ctk::widget::tab_bar::{TAB_FOOT_RADIUS, TAB_GRIP_ICON_SIZE, TabSlideTracker};
use ctk::{Border, ButtonCatalog, DockTabBar, DockTabItem, GripDots, IconButton, Interaction, PaintCtx, SurfaceCatalog, TabBarCatalog, SurfaceTone};
use ctk_scene::{
    ClipId, Color, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, TextAlign, TransformId,
};
use layer_ui::{ContentDrawer, DIVIDER_LENGTH, DockLayout, DrawerConnection, DrawerPlacement, Edge, Localizer, Panel, PanelBridge, TabPresentation, WorkspaceTabPresentation};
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

#[allow(clippy::too_many_arguments)]
pub fn dock_tab_items<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, layout: &DockLayout, loc: &Localizer,
    panels: &[Panel], active: Panel, presentations: &[TabPresentation],
    drag: Option<&WorkspaceTabPresentation>, slides: &mut TabSlideTracker<Panel>,
    now_ns: u64, reduced_motion: bool, translation_x: f32,
) -> Vec<DockTabItem<String>> {
    if drag.is_none() { slides.clear(); }
    else { slides.retain(|p| panels.contains(p)); }
    let style = theme.tab_bar_measure_style(CapyTabBar::Dock, ctx.tone);
    panels.iter().enumerate().map(|(idx, &panel)| {
        let (label, icon) = layout.panel(panel).map_or_else(
            |_| (panel.localized_label(loc).to_string(), panel.icon()),
            |config| (config.title_localized(loc), config.icon()),
        );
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
                item.dragged_x_w = Some((drag.preview.bounds.x - translation_x, drag.preview.bounds.width));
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

#[allow(clippy::too_many_arguments)]
pub fn glass_surface_with_cutout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radii: Radii,
    shape: ShapeKind,
    glass: GlassState,
    cutout: Option<ShadowCutout>,
) {
    let style = theme.surface_style(class, ctx.tone);
    match cutout {
        Some(c) => ctx.glass_surface_with_cutout(
            rect,
            radii,
            shape,
            style,
            glass.mode,
            glass.include_in_backdrops,
            c,
        ),
        None => ctx.glass_surface(rect, radii, shape, style, glass.mode, glass.include_in_backdrops),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn tabbed_glass_shell<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    body_rect: Rect,
    radii: Radii,
    glass: GlassState,
    cutout: Option<ShadowCutout>,
) {
    let style = theme.surface_style(class, ctx.tone);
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
}

pub fn header_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapySurface,
    rect: Rect,
    radius: f32,
    glass: GlassState,
) {
    let style = theme.surface_style(class, ctx.tone);
    if style.tint.0[3] <= 0.0 && style.border.width <= 0.0 && style.shadow.blur_radius <= 0.0 {
        return;
    }
    ctx.glass_surface(
        rect,
        Radii::uniform(radius),
        ShapeKind::Squircle,
        style,
        glass.mode,
        glass.include_in_backdrops,
    );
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

pub fn panel_bridge_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bridge: &PanelBridge,
    env_top: f32,
    env_bot: f32,
    glass: GlassState,
) {
    let bw = bridge.width();
    let h = bridge.anchor.height;
    if bw <= 0.0 || h <= 0.0 {
        return;
    }
    let style = theme.surface_style(CapySurface::Bridge, ctx.tone);
    let x = if bridge.direction == Edge::Right { bridge.plane - bw } else { bridge.plane };
    let y = bridge.anchor.y;
    let r_top = bw.min((y - env_top).max(0.0));
    let r_bot = bw.min((env_bot - (y + h)).max(0.0));
    let right = bridge.direction == Edge::Right;

    if r_top >= bw - 0.05 && r_bot >= bw - 0.05 {
        let full = Rect::new(x, y - bw, bw, h + bw * 2.0);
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
        rect: Rect::new(x, y, bw, h),
        radii: Radii::ZERO,
        tint: style.tint,
        mode: glass.mode,
        include_in_backdrops: glass.include_in_backdrops,
    }
    .draw(ctx);
    if r_top > 0.25 {
        let fx = if right { bridge.plane - r_top } else { bridge.plane };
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
        let fx = if right { bridge.plane - r_bot } else { bridge.plane };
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

#[allow(clippy::too_many_arguments)]
pub fn drawer_surface_clipped<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    connection: Option<DrawerConnection>,
    radii: Radii,
    glass: GlassState,
    animating: bool,
    tab_bar_height: f32,
    transform: TransformId,
) -> ClipId {
    let conn_bounds = connection.map(|c| bounds_to_rect(c.bounds)).filter(|r| !r.is_empty());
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
        if tab_bar_height > 0.0 {
            let body_rect = Rect::new(
                rect.x,
                rect.y + tab_bar_height,
                rect.width,
                (rect.height - tab_bar_height).max(0.0),
            );
            tabbed_glass_shell(ctx, theme, CapySurface::Sheet, rect, body_rect, radii, glass, cutout);
        } else {
            glass_surface_with_cutout(
                ctx,
                theme,
                CapySurface::Sheet,
                rect,
                radii,
                ShapeKind::Squircle,
                glass,
                cutout,
            );
        }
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
    placement: &DrawerPlacement, rect: Rect, content_rect: Rect,
    mut paint: impl FnMut(&mut PaintCtx<'_, T, O>, Panel, Rect),
) {
    let m = &theme.metrics;
    let tab_h = if drawer.tabs.is_some() { m.tab_bar_height } else { 0.0 };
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
        fn fingerprint(&self, _: &()) -> u64 { 1 }
        fn build(&mut self, _: &(), out: &mut PaintCtx<'_, (), u8>) {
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
        let bridge = PanelBridge {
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
            panel_bridge_surface(ctx, &theme, &bridge, 80.0, 380.0, glass);
        });
        assert!(full_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::GlassPanel { rect, radii, .. }
                if (rect.width - 6.0).abs() < 0.01
                    && (rect.height - 48.0).abs() < 0.01
                    && radii.0 == [-6.0, 0.0, 0.0, -6.0]
        )));

        let (_, partial_cmds) = capture([400.0, 400.0], |ctx| {
            panel_bridge_surface(ctx, &theme, &bridge, 120.0, 380.0, glass);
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
        let conn = placement.connection().expect("drawer connection");
        let (_, cmds) = capture([600.0, 600.0], |ctx| {
            drawer_surface_clipped(
                ctx,
                &theme,
                bounds_to_rect(placement.bounds),
                Some(conn),
                Radii::uniform(18.0),
                glass,
                false,
                36.0,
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
