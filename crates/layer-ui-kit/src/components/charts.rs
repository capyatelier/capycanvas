use ctk::{Border, PaintCtx, Span, place};
use ctk_scene::{Color, Radii, Rect, ShapeKind, TextAlign};
use layer_core::color::hdr::SdrRendition;
use layer_ui::TRANSPARENCY_CHECKER_CELL;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::SDR_READOUT_ICONS;

use crate::color_shaders::{ColorControlKind, color_control_cmd};
use crate::components::controls::paint_text_styled;
use crate::theme::CapyTheme;

const PROOF_ARC_SEGMENTS: usize = 24;

fn circle_rect(cx: f32, cy: f32, radius: f32) -> Rect {
    Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0)
}

fn paint_circle<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, cx: f32, cy: f32, radius: f32, fill: Option<Color>, border: Border,
) {
    let mut el = ctx.declare(circle_rect(cx, cy, radius)).shape(ShapeKind::Circle).radius(radius);
    if let Some(fill) = fill {
        el = el.fill(fill);
    }
    el.border(border).finish();
}

fn push_color_control<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, kind: ColorControlKind, params: [f32; 12],
) {
    ctx.push_cmd(color_control_cmd(rect, kind, params, ctx.transform, ctx.clip, ctx.effect));
}

fn paint_card_frame<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radius: f32) {
    let c = &theme.palette;
    ctx.declare(rect).radius(radius).fill(c.control_fill).border(theme.std_border(c.border)).finish();
}

pub fn paint_hdr_swatch<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, lin: [f32; 4],
    radius: f32, headroom: f32, rendition: SdrRendition,
) {
    let params = [
        lin[0], lin[1], lin[2], lin[3], radius, 1.0, headroom, TRANSPARENCY_CHECKER_CELL,
        rendition.exposure, rendition.headroom, 0.0, 0.0,
    ];
    push_color_control(ctx, rect, ColorControlKind::HdrSwatch, params);
}

pub fn paint_hdr_swatch_ring<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    lin: [f32; 4], headroom: f32, rendition: SdrRendition, active: bool,
) {
    let rad = rect.width.min(rect.height) * 0.5;
    paint_hdr_swatch(ctx, rect, lin, rad, headroom, rendition);
    let (m, c) = (&theme.metrics, &theme.palette);
    let border = if active { Border::new(c.accent, m.border.thumb) } else { theme.std_border(c.border) };
    ctx.declare(rect).shape(ShapeKind::Circle).radius(rad).border(border).finish();
}

pub fn paint_color_marker<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, center: [f32; 2],
    radius: f32, linear_rgba: [f32; 4], headroom: f32, rendition: SdrRendition,
) {
    let fill_r = circle_rect(center[0], center[1], radius);
    paint_hdr_swatch(ctx, fill_r, linear_rgba, radius, headroom, rendition);
    let c = &theme.palette;
    for (outset, color) in [(2.0_f32, c.marker_outer_ring), (1.0, c.marker_inner_ring)] {
        paint_circle(ctx, center[0], center[1], radius + outset, None, Border::new(color, 2.0));
    }
}

pub fn paint_color_wheel_cmd<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, params: [f32; 12]) {
    push_color_control(ctx, rect, ColorControlKind::Wheel, params);
}

pub fn paint_hdr_arc_cmd<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, params: [f32; 12]) {
    push_color_control(ctx, rect, ColorControlKind::HdrArc, params);
}

pub fn paint_hdr_zero_tick<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, cx: f32, cy: f32) {
    let r = Rect::new(cx - 1.0, cy - 2.0, 2.0, 4.0);
    ctx.declare(r).radius(theme.metrics.radius.tiny).fill(theme.palette.text).finish();
}

pub fn paint_curve_plot<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, points: &[[f32; 2]],
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_card_frame(ctx, theme, rect, m.radius.control);
    let pts = if !points.is_empty() { points } else { &[[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]][..] };
    for pt in pts.iter().step_by((pts.len() / 24).max(1)) {
        let px = rect.x + m.spacing.md + pt[0].clamp(0.0, 1.0) * (rect.width - 12.0);
        let py = rect.max_y() - m.spacing.md - pt[1].clamp(0.0, 1.0) * (rect.height - 12.0);
        paint_circle(ctx, px, py, 2.0, Some(c.accent), Border::NONE);
    }
}

pub fn paint_histogram_chart<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, bins: Option<&[u64]>, logarithmic: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_card_frame(ctx, theme, rect, m.radius.control);
    let Some(bins) = bins else { return; };
    let bars = m.histogram_bars;
    let bar_w = ((rect.width - m.spacing.lg) / bars as f32).max(2.0);
    let group = (bins.len() / bars).max(1);
    let mut peaks = [0u64; 32];
    let mut max_peak = 1u64;
    for (i, peak) in peaks.iter_mut().take(bars).enumerate() {
        let sum: u64 = bins[i * group..((i + 1) * group).min(bins.len())].iter().copied().sum();
        *peak = sum;
        max_peak = max_peak.max(sum);
    }
    let bar_color = c.accent.with_alpha(0.65);
    for (i, &peak) in peaks.iter().take(bars).enumerate() {
        let frac = if logarithmic {
            ((peak as f32 + 1.0).ln() / (max_peak as f32 + 1.0).ln()).clamp(0.0, 1.0)
        } else {
            (peak as f32 / max_peak as f32).clamp(0.0, 1.0)
        };
        let bh = (frac * (rect.height - m.spacing.lg)).max(1.0);
        let br = Rect::new(
            rect.x + m.spacing.sm + i as f32 * bar_w,
            rect.max_y() - m.spacing.sm - bh,
            (bar_w - 1.0).max(1.0),
            bh,
        );
        ctx.declare(br).fill(bar_color).finish();
    }
}

pub struct ProofDialPaintOut {
    pub reset_rect: Rect,
    pub reset_icon_rect: Rect,
    pub readouts: [(Rect, Rect, String); 4],
}

pub struct ProofDialSpec {
    pub dial_rect: Rect,
    pub texture_id: u64,
    pub texture_ready: bool,
    pub pad_fractions: [f32; 2],
    pub arc_fractions: [f32; 2],
    pub percentages: [f32; 4],
}

pub fn paint_proof_dial<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, geom: &ParameterDialGeometry, spec: &ProofDialSpec,
) -> ProofDialPaintOut {
    let (m, c) = (&theme.metrics, &theme.palette);
    let (dial_x, dial_y, dial_size) = (spec.dial_rect.x, spec.dial_rect.y, spec.dial_rect.width);
    let (disc_cx, disc_cy) = (dial_x + geom.field.center[0], dial_y + geom.field.center[1]);
    let disc_r = geom.field.disc_radius();
    if spec.texture_ready {
        ctx.declare(circle_rect(disc_cx, disc_cy, disc_r))
            .radii(Radii::uniform(disc_r))
            .image(spec.texture_id, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
            .finish();
    } else {
        let border = Border::new(c.border, m.border.emphasis);
        paint_circle(ctx, disc_cx, disc_cy, disc_r, Some(c.control_fill), border);
    }
    paint_circle(ctx, disc_cx, disc_cy, disc_r, None, Border::new(c.border, m.border.selected));

    let track_color = c.control_fill.with_alpha(0.75);
    for (arc_idx, (arc, frac)) in geom.arcs.iter().zip(spec.arc_fractions).enumerate() {
        let dot_r = arc.width.max(6.0) * 0.5;
        let active_color = if arc_idx == 0 { c.accent } else { c.proof_secondary_arc };
        for seg in 0..=PROOF_ARC_SEGMENTS {
            let t = seg as f32 / PROOF_ARC_SEGMENTS as f32;
            let p = arc.point(t);
            let fill = if t <= frac { active_color } else { track_color };
            paint_circle(ctx, dial_x + p[0], dial_y + p[1], dot_r, Some(fill), Border::NONE);
        }
        let h = arc.point(frac);
        let mr = arc.marker_radius.max(6.0);
        let border = Border::new(active_color, m.border.thumb);
        paint_circle(ctx, dial_x + h[0], dial_y + h[1], mr, Some(c.accent_fg), border);
    }

    let mk = geom.field.disc_marker(spec.pad_fractions);
    let mr = geom.field.marker_radius().max(6.0);
    let mk_border = Border::new(c.accent, m.border.thumb);
    paint_circle(ctx, dial_x + mk[0], dial_y + mk[1], mr, Some(c.accent_fg), mk_border);

    let reset_rect =
        Rect::new(dial_x + geom.reset[0], dial_y + geom.reset[1], geom.reset[2], geom.reset[3]);
    let reset_r = reset_rect.width.min(reset_rect.height) * 0.5;
    ctx.declare(reset_rect)
        .shape(ShapeKind::Circle).radius(reset_r)
        .fill(c.control_fill).border(theme.std_border(c.border)).finish();
    let r_icon = (reset_rect.width - m.spacing.lg).clamp(m.icon.xs, m.icon.md);
    let reset_icon_rect = place(reset_rect, Span::Center { size: r_icon }, Span::Center { size: r_icon });
    ctx.declare(reset_icon_rect).icon("edit-undo-symbolic", c.text, None).finish();

    let font_sz = ParameterDialGeometry::text_size(dial_size);
    let style = theme.body_type(font_sz, font_sz + 3.0);
    let geom_readouts = geom.readouts(dial_size);
    let readouts = std::array::from_fn(|idx| {
        let ro = &geom_readouts[idx];
        let icon_r = Rect::new(dial_x + ro.icon[0], dial_y + ro.icon[1], ro.icon[2], ro.icon[3]);
        ctx.declare(icon_r).icon(SDR_READOUT_ICONS[idx], c.secondary_text, None).finish();
        let text = format!("{}%", spec.percentages[idx].round() as i32);
        let text_r = Rect::new(
            dial_x + ro.text[0] - 21.0, dial_y + ro.text[1] - font_sz, 42.0, font_sz + 3.0,
        );
        paint_text_styled(ctx, text_r, &text, style, c.secondary_text, TextAlign::Center, Some(1));
        (icon_r, text_r, text)
    });
    ProofDialPaintOut { reset_rect, reset_icon_rect, readouts }
}

pub fn paint_stats_plot_card<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    paint_card_frame(ctx, theme, rect, theme.metrics.radius.md);
}

pub fn paint_stats_memory_bar<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    ctx.declare(rect).radius(theme.metrics.radius.md).fill(theme.palette.control_fill).finish();
}

pub fn paint_navigator_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    overview_rect: Rect,
    hole_rect: Option<Rect>,
) {
    paint_card_frame(ctx, theme, overview_rect, theme.metrics.radius.control);
    if let Some(img_r) = hole_rect {
        ctx.punch_hole(img_r);
    }
}
