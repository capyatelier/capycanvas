use ctk::{Border, ButtonCatalog, GripDots, IconButton, Interaction, PaintCtx, SurfaceCatalog};
use ctk_scene::{ClipId, Color, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};

use crate::components::controls::paint_text_styled;
use crate::theme::{CapyButton, CapySurface, CapyTheme};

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
    ctx.record_damage(rect);
    if glass.include_in_backdrops {
        ctx.push_still_backdrop(rect, Radii::ZERO);
    }
    ctx.declare(rect).radii(Radii::ZERO).glass(style.tint, glass.mode).finish();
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
        ctx.sheet_surface(rect, connector, radii, style, glass.mode, glass.include_in_backdrops)
    })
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
            .fill(fill)
            .border(theme.high_contrast_border())
            .focus_ring(state.contains(Interaction::FOCUS_VISIBLE).then_some(ctk::FocusRing {
                color: c.accent,
                width: m.border.thumb,
                offset: 2.0,
            }))
            .finish();
    }
    let sz = m.icon.md.min(rect.width - m.spacing.md).max(m.icon.xs);
    ctx.declare(rect).icon(icon, if open { c.accent } else { c.text }, Some(sz)).finish();
}

pub fn grip_dots<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, horizontal: bool) {
    let m = &theme.metrics;
    let color = theme.palette.secondary_text.with_alpha(m.grip_dot_alpha);
    GripDots::new(rect, horizontal, color, m.grip_dot_radius, m.grip_dot_spacing).paint(ctx);
}

pub fn drop_hint_overlay<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    ctx.declare(rect)
        .radius(m.drop_hint_radius.max(m.radius.md))
        .fill(c.drop_hint_body)
        .border(Border::new(c.drop_hint_border, m.drop_hint_border))
        .finish();
}
