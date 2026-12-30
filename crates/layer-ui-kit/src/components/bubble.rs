mod contact;
mod motion;
pub use contact::{BubbleBinding, BubbleDown, BubbleDropHooks, BubbleFeedback, BubbleInteraction, bubble_glide_spec};
pub use motion::BubbleMotionFrame;

use accesskit::{NodeId, Role};
use ctk::{Update, Border, ContrastFill, GlassArcSpec, GlassSurfaceStyle, Interaction, PaintCtx, RingArcSpec, Shadow, SurfaceCatalog, TypeStyle, hash_key};
use ctk::a11y::{labeled_button, labeled_node};
use ctk_scene::{
    Color, CursorIcon, GlassMode, HitArc, Radii, Rect, ShadowCutout, ShapeKind, StrokeAlign, TextAlign,
};
use layer_ui::{Bead, BubbleHit, BubbleKind, BubblePresentation, ChooserKind, ColorBubbleLayout, RING_TRACK, bubble_shadow};
use layer_core::color::hdr::SdrRendition;
use super::charts::{ColorWheelHold, paint_color_wheel, paint_color_marker, paint_hdr_arc_cmd, paint_hdr_zero_tick_segment};
use super::surface::dock_panel_shell;

use crate::theme::{CapySurface, CapyTheme};

pub const BUBBLE_HOMING_ALPHA: f32 = 0.55;
pub const BUBBLE_HOMING_SCALE: f32 = 0.82;
pub const BUBBLE_LIFTED_SCALE: f32 = 1.04;
pub const BUBBLE_DISABLED_ALPHA: f32 = 0.45;
use layer_ui::BUBBLE_RING_DISABLED_ALPHA;
pub fn bubble_lift_transition() -> ctk::Transition {
    ctk::Transition { prop: ctk::AnimProp::Scale, ..crate::CAPY_METRICS.motion.control_state() }
}
pub fn bubble_fade_transition(returning: bool) -> ctk::Transition {
    let fade = ctk::Transition::new(ctk::AnimProp::Opacity, ctk::Curve::Smoothstep, std::time::Duration::from_millis(140));
    ctk::Transition { delay: std::time::Duration::from_millis(if returning { 180 } else { 0 }), ..fade }
}

const BEAD_SHADOW_SPREAD: f32 = 3.0;
const BEAD_SHADOW_DROP: f32 = 1.0;
const BEAD_SHADOW_ALPHA: f32 = 0.13;
const BEAD_HALO_STANDARD: f32 = 1.0;
const BEAD_HALO_SELECTED: f32 = 3.0;
const RING_TRACK_ALPHA: f32 = 0.18;
const RING_FILL_ALPHA: f32 = 0.50;
const RING_FILL_EPSILON: f32 = 0.004;
const RING_THUMB_RADIUS: f32 = 7.0;
const BRUSH_NAME_ALPHA: f32 = 0.8;
const BRUSH_NAME_BOTTOM: f32 = 5.0;
const RING_THUMB_ACTIVE_RADIUS: f32 = 7.5;
const RING_THUMB_BORDER_ALPHA: f32 = 0.60;
const VARIANT_DOT_RADIUS: f32 = 1.75;
const VARIANT_DOT_ACTIVE_ALPHA: f32 = 0.90;
const VARIANT_DOT_IDLE_ALPHA: f32 = 0.30;
const READOUT_PAD_X: f32 = 7.0;
const READOUT_PAD_Y: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
pub struct BubbleVisualState {
    pub face: Interaction,
    pub history_halves: [Interaction; 2],
    pub lifted: bool,
    pub homing: bool,
    pub lift_scale: f32,
    pub diameter: Option<f32>,
    pub opacity: f32,
    pub targetable: bool,
}

impl BubbleVisualState {
    pub fn scale(&self) -> f32 {
        if self.homing {
            BUBBLE_HOMING_SCALE
        } else { self.lift_scale }
    }

    pub fn alpha(&self, enabled: bool) -> f32 {
        let base = self.opacity * if enabled { 1.0 } else { BUBBLE_DISABLED_ALPHA };
        if self.homing { base * BUBBLE_HOMING_ALPHA } else { base }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum BubblePart {
    Face { id: u32 },
    HistoryHalf { id: u32, index: usize },
    Ring { id: u32, ring_index: usize },
    Bead { id: u32, bead_index: usize },
    Wheel { id: u32 },
    Intensity { id: u32 },
    Choose { id: u32, index: usize },
    PaletteStep { id: u32, step: i32 },
    PaletteMenu { id: u32 },
    SurfaceBody { id: u32 },
}
impl BubblePart {
    pub fn id(self) -> u32 {
        match self {
            Self::Face { id, .. } | Self::HistoryHalf { id, .. } | Self::Ring { id, .. } | Self::Bead { id, .. }
            | Self::Wheel { id } | Self::Intensity { id } | Self::Choose { id, .. } | Self::PaletteStep { id, .. } | Self::PaletteMenu { id } | Self::SurfaceBody { id } => id,
        }
    }
    pub fn hit(self) -> BubbleHit {
        match self {
            Self::Face { .. } | Self::SurfaceBody { .. } => BubbleHit::Face,
            Self::HistoryHalf { index, .. } => BubbleHit::Half(index),
            Self::Ring { .. } => BubbleHit::Ring,
            Self::Bead { .. } => BubbleHit::Bead,
            Self::Wheel { .. } => BubbleHit::Wheel,
            Self::Intensity { .. } => BubbleHit::Intensity,
            Self::Choose { index, .. } => BubbleHit::Item(index),
            Self::PaletteStep { .. } | Self::PaletteMenu { .. } => BubbleHit::Pill,
        }
    }
    pub fn part_key(&self) -> u64 { hash_key(self) }
}

#[derive(Clone, Copy)]
pub struct BubbleA11y {
    pub parent: NodeId,
    pub root: NodeId,
    pub card: NodeId,
}
impl BubbleA11y {
    pub fn new(parent: NodeId, id: u32, base: u64) -> Self {
        Self { parent, root: NodeId(base + u64::from(id) * 4), card: NodeId(hash_key(("bubble-card", id))) }
    }
    pub fn tap<I: BubbleBinding>(self, bubble: &BubblePresentation, req: &accesskit::ActionRequest) -> Option<Update<I>> {
        if req.action != accesskit::Action::Click { return None; }
        let sub = req.target_node.0.checked_sub(self.root.0)?;
        let (hit, position) = match sub {
            0 => (BubbleHit::Face, [0., 0.]),
            1 | 2 => {
                let idx = (sub - 1) as usize;
                (BubbleHit::Half(idx), *bubble.history.get(idx)?)
            }
            _ => return None,
        };
        Some(if bubble.view.face_enabled(hit) { Update::intent(I::tap(bubble.view.id, position)) } else { Update::consumed() })
    }
    pub fn half(self, index: usize) -> NodeId { NodeId(self.root.0 + 1 + index as u64) }
}

fn bubble_pose(face: Rect, bubble: &BubblePresentation) -> ([f32; 2], f32) {
    let scale = if bubble.view.card.is_none() { face.width / bubble.view.face[0].max(1.0) } else { 1.0 };
    ([face.x + face.width * 0.5, face.y + face.height * 0.5], if scale.is_finite() && scale > 0.0 { scale } else { 1.0 })
}

pub struct BubblePaintResult {
    pub bounds: Rect,
    pub face_rect: Rect,
    pub clip: (Rect, Radii),
}

fn square_at(center: [f32; 2], size: f32) -> Rect {
    Rect::new(center[0] - size * 0.5, center[1] - size * 0.5, size, size)
}

fn mul_alpha(color: Color, factor: f32) -> Color {
    color.with_alpha(color.0[3] * factor)
}

fn faded(style: GlassSurfaceStyle, alpha: f32) -> (Color, Option<ContrastFill>) {
    (mul_alpha(style.tint, alpha), style.contrast.map(|fill| ContrastFill { fallback: mul_alpha(fill.fallback, alpha), ..fill }))
}

fn bubble_glass<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, shape: ShapeKind, radii: Radii, style: GlassSurfaceStyle, overlay: Color, alpha: f32,
) {
    let (tint, contrast) = faded(style, alpha);
    let overlay = mul_alpha(overlay, alpha);
    if overlay.0[3] > 0.0 {
        ctx.declare(rect).shape(shape).radii(radii).glass_or_contrast(tint, contrast, GlassMode::CanvasBlur).finish();
        ctx.declare(rect).shape(shape).radii(radii).fill(overlay).border(style.border).finish();
    } else {
        ctx.declare(rect).shape(shape).radii(radii).glass_or_contrast(tint, contrast, GlassMode::CanvasBlur).border(style.border).finish();
    }
}

pub fn bubble_face(bubble: &BubblePresentation, theme: &CapyTheme) -> (Rect, Radii, ShapeKind) {
    let [fw, fh] = bubble.view.face;
    let (radius, shape) = match bubble.view.kind {
        BubbleKind::Layers => (theme.metrics.bubble_layers_radius, ShapeKind::Squircle),
        _ => (fw.min(fh) * 0.5, ShapeKind::Circle),
    };
    (Rect::new(-fw * 0.5, -fh * 0.5, fw, fh), Radii::uniform(radius), shape)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BubbleSurfaceSlots {
    pub chooser: ctk::SurfaceSlot,
    pub pill: ctk::SurfaceSlot,
    pub card: ctk::SurfaceSlot,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_bubble<T: PartialEq + Clone, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bubble: &BubblePresentation,
    textures: BubbleTextures,
    brush_swatch: impl Fn(u32) -> Option<super::controls::BrushSwatchTexture>,
    wheel_display: (f32, SdrRendition),
    state: BubbleVisualState,
    motion: &BubbleMotionFrame<'_>,
    a11y: Option<BubbleA11y>,
    surfaces: BubbleSurfaceSlots,
    hit: impl FnMut(BubblePart) -> T,
) -> BubblePaintResult {
    ctx.with_interactive(ctx.interactive && state.targetable, |ctx| {
        ctx.with_steer(Some(ctk_scene::SteerTarget::keep(layer_ui::steer_bubble(bubble.view.id))), |ctx| {
            paint_bubble_parts(ctx, theme, bubble, textures, brush_swatch, wheel_display, state, motion, a11y, surfaces, hit)
        })
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BubbleTextures { pub stamp: Option<(u64, f32, bool)>, pub layer: Option<u64> }

const LAYER_THUMBNAIL: f32 = 46.0;
const LAYER_THUMBNAIL_RADIUS: f32 = 13.0;
const COUNT_BADGE_HEIGHT: f32 = 22.0;

#[allow(clippy::too_many_arguments)]
fn paint_bubble_parts<T: PartialEq + Clone, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bubble: &BubblePresentation,
    textures: BubbleTextures,
    brush_swatch: impl Fn(u32) -> Option<super::controls::BrushSwatchTexture>,
    wheel_display: (f32, SdrRendition),
    state: BubbleVisualState,
    motion: &BubbleMotionFrame<'_>,
    a11y: Option<BubbleA11y>,
    surfaces: BubbleSurfaceSlots,
    mut hit: impl FnMut(BubblePart) -> T,
) -> BubblePaintResult {
    let mode = GlassMode::CanvasBlur;
    let id = bubble.view.id;
    let face = BubblePart::Face { id };
    let idle_cursor = ctk::HoverCursors {
        mouse: if bubble.view.stamp.is_some() { CursorIcon::Hidden } else { CursorIcon::Default },
        pen: CursorIcon::Hidden,
    };
    let face_cursor = if state.lifted { CursorIcon::Grabbing.into() } else { idle_cursor };
    if let Some(card) = &bubble.view.card {
        let [w, h] = card.size;
        let rect = Rect::new(-w * 0.5, -h * 0.5, w, h);
        let radii = Radii::uniform(theme.metrics.radius.surface);
        let unfold = 0.6 + 0.4 * motion.card;
        let (shell, shell_radii) = (rect.scale(unfold), radii.scale(unfold));
        dock_panel_shell(ctx, theme, if state.lifted { CapySurface::PanelElevated } else { CapySurface::Overlay }, (shell, shell_radii),
            mode, false, &[ShadowCutout { rect: shell, radii: shell_radii, shape: ShapeKind::Squircle }]);
        ctx.surface_body(surfaces.card, ctk::SurfaceShape::Shaped { rect: shell, shape: ShapeKind::Squircle, radii: shell_radii }, hit(face), |_, _| {});
        if let Some(a11y) = a11y {
            ctx.a11y(Some(a11y.parent), a11y.root, || labeled_node(Role::Group, format!("bubble-{id}"), &bubble.view.label, Some(rect)));
            ctx.a11y(Some(a11y.root), a11y.card, || labeled_node(Role::Group, "bubble-card", &bubble.view.label, Some(rect)));
        }
        return BubblePaintResult { bounds: rect, face_rect: rect, clip: (shell, shell_radii) };
    }
    let m = &theme.metrics;
    let c = &theme.palette;
    let scale = state.scale();
    let alpha = state.alpha(bubble.view.enabled);
    let sp = |pt: [f32; 2]| [pt[0] * scale, pt[1] * scale];
    let target = state.diameter.filter(|&d| (d - bubble.view.diameter).abs() > 1e-4);
    let pinch_ratio = target.map_or(1., |d| d / bubble.view.diameter.max(1.));
    let color = bubble.view.color.map(|layout| match target {
        Some(diameter) => ColorBubbleLayout::new(diameter, layout.intensity.is_some()),
        None => layout,
    });
    let outward = |p: [f32; 2]| match (bubble.view.color, color) {
        (Some(from), Some(to)) if target.is_some() => {
            let grow = 1. + (to.radius_at(p, 0.) - from.radius_at(p, 0.)) / p[0].hypot(p[1]).max(f32::EPSILON);
            p.map(|v| v * grow)
        }
        _ => p,
    };
    let fw = bubble.view.face[0] * scale;
    let (base_face_rect, base_radii, shape) = bubble_face(bubble, theme);
    let face_rect = base_face_rect.scale(scale * pinch_ratio);
    let radii = base_radii.scale(scale * pinch_ratio);
    let mut bounds = face_rect;
    let halo_style = theme.surface_style(CapySurface::BubbleHalo, ctx.tone);
    let face_target = hit(face);
    let bubble_parts = ctx.begin_hit_container(face_target.clone());
    ctx.shaped_hit(face_rect, shape, radii, face_cursor, face_target);

    let halo_scale = scale * (0.85 + 0.15 * motion.halo);
    for (ring_idx, &(ring, geom)) in motion.rings.iter().enumerate() {
        let (scale, alpha) = (halo_scale, alpha * motion.halo);
        let sp = |pt: [f32; 2]| [pt[0] * scale, pt[1] * scale];
        let ring_alpha = alpha * if ring.enabled { 1.0 } else { BUBBLE_RING_DISABLED_ALPHA };
        let arc = ring.arc;
        let [ix, iy] = arc.icon_point();
        let band_start_deg = iy.atan2(ix).to_degrees();
        let lead = (band_start_deg - arc.start + 540.0).rem_euclid(360.0) - 180.0;
        let band_sweep_deg = arc.sweep - lead;
        let r_scaled = arc.radius * scale;
        let band_scaled = arc.band * scale;
        let outer = r_scaled + band_scaled * 0.5;
        bounds = bounds.union(Rect::new(-outer, -outer, outer * 2.0, outer * 2.0));

        let (tint, contrast) = faded(halo_style, ring_alpha);
        ctx.glass_arc(GlassArcSpec {
            center: [0.0, 0.0],
            radius: r_scaled,
            start_angle: band_start_deg.to_radians(),
            sweep_angle: band_sweep_deg.to_radians(),
            thickness: band_scaled,
            tint,
            contrast,
            mode,
            round_caps: true,
            align: StrokeAlign::Center,
        });
        let start_rad = arc.start.to_radians();
        let sweep_rad = arc.sweep.to_radians();
        ctx.ring_arc(RingArcSpec {
            center: [0.0, 0.0],
            radius: r_scaled,
            start_angle: start_rad,
            sweep_angle: sweep_rad,
            thickness: RING_TRACK * scale,
            color: c.text.with_alpha(RING_TRACK_ALPHA * ring_alpha),
            round_caps: true,
            align: StrokeAlign::Center,
        });
        if ring.fill > RING_FILL_EPSILON {
            let active_sweep = sweep_rad * ring.fill.clamp(0.0, 1.0);
            ctx.ring_arc(RingArcSpec {
                center: [0.0, 0.0],
                radius: r_scaled,
                start_angle: start_rad,
                sweep_angle: active_sweep,
                thickness: RING_TRACK * scale,
                color: c.text.with_alpha(RING_FILL_ALPHA * ring_alpha),
                round_caps: true,
                align: StrokeAlign::Center,
            });
        }
        let icon_rect = square_at(sp(geom.icon), m.icon.md * scale);
        ctx.declare(icon_rect)
            .icon(ring.icon, c.text.with_alpha(ring_alpha), Some(m.icon.md * scale))
            .finish();
        let thumb_r = (if ring.active { RING_THUMB_ACTIVE_RADIUS } else { RING_THUMB_RADIUS }) * scale;
        let thumb_rect = square_at(sp(geom.thumb), thumb_r * 2.0);
        ctx.declare(thumb_rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(thumb_r))
            .fill(c.thumb.with_alpha(ring_alpha))
            .border(Border::new(c.text.with_alpha(RING_THUMB_BORDER_ALPHA * ring_alpha), 1.0))
            .finish();
        bounds = bounds.union(icon_rect).union(thumb_rect);
        if ring.enabled && motion.rings_live {
            ctx.arc_hit(
                Rect::new(-outer, -outer, outer * 2.0, outer * 2.0),
                HitArc { radius: r_scaled, start: band_start_deg.to_radians(), sweep: band_sweep_deg.to_radians(), thickness: band_scaled },
                idle_cursor,
                hit(BubblePart::Ring { id, ring_index: ring_idx }),
            );
        }
    }

    let selected = bubble.view.selected_face();
    let face_class = match bubble.view.kind {
        BubbleKind::Layers => CapySurface::LayersBubbleFace,
        _ if selected => CapySurface::BubbleFaceSelected,
        _ => CapySurface::BubbleFace,
    };
    let face_style = theme.surface_style(face_class, ctx.tone);
    let face_state = if bubble.view.highlights(BubbleHit::Face) { state.face } else { state.face.with(Interaction::HOVER, false).with(Interaction::PRESSED, false) };
    if let Some(layout) = color && let Some(arc) = layout.intensity {
        let angle = arc.end_angle();
        let (tint, contrast) = faded(face_style, alpha);
        ctx.glass_arc(GlassArcSpec {
            center: [0.; 2], radius: arc.radius * scale, start_angle: angle,
            sweep_angle: std::f32::consts::PI - angle * 2., thickness: (arc.width + layout.margin() * 2.) * scale,
            tint, contrast, mode, round_caps: true, align: StrokeAlign::Center,
        });
    }
    let [spread, drop_y, shadow_alpha] = bubble_shadow(state.lifted);
    let face_shadow = Shadow {
        color: c.shadow.with_alpha(shadow_alpha * alpha),
        offset: [0.0, drop_y * scale],
        blur_radius: spread * scale,
    };
    ctx.declare(face_rect).shape(shape).radii(radii).shadow(face_shadow).shadow_cutout(ShadowCutout { rect: face_rect, radii, shape }).finish();
    bubble_glass(ctx, face_rect, shape, radii, face_style, theme.bubble_state_fill(selected, face_state), alpha);

    let history = bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2;
    if !history && let Some(a11y) = a11y {
        ctx.a11y(Some(a11y.parent), a11y.root, || {
            let mut n = labeled_button(format!("bubble-{id}"), &bubble.view.label, face_rect);
            if !bubble.view.enabled { n.set_disabled(); }
            n
        });
    }
    if history {
        if let Some(a11y) = a11y {
            ctx.a11y(Some(a11y.parent), a11y.root, || labeled_node(Role::Group, format!("bubble-{id}"), &bubble.view.label, Some(face_rect)));
        }
        let btn_sz = m.bubble_history_btn_size * scale;
        let icon_sz = m.icon.xl * scale;
        for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
            let hc = sp(bubble.history[idx]);
            let hr = square_at(hc, btn_sz);
            let hr_radii = Radii::capsule(hr);
            if btn.enabled {
                let half_fill = mul_alpha(theme.bubble_state_fill(false, state.history_halves[idx]), alpha);
                if half_fill.0[3] > 0.0 {
                    ctx.declare(hr)
                        .radii(hr_radii)
                        .fill(half_fill)
                        .finish();
                }
            }
            let tint = c.text.with_alpha(if btn.enabled { alpha } else { BUBBLE_DISABLED_ALPHA * alpha });
            ctx.declare(square_at(hc, icon_sz))
                .icon(btn.icon, tint, Some(icon_sz))
                .finish();
            ctx.shaped_hit(
                hr,
                ShapeKind::Squircle,
                hr_radii,
                face_cursor,
                hit(BubblePart::HistoryHalf { id, index: idx }),
            );
            if let Some(a11y) = a11y {
                let suffix = if idx == 0 { "undo" } else { "redo" };
                ctx.a11y(Some(a11y.root), a11y.half(idx), || {
                    let mut n = labeled_button(format!("bubble-{id}-{suffix}"), &btn.label, hr);
                    if !btn.enabled { n.set_disabled(); }
                    n
                });
            }
        }
    } else if let (Some(layout), Some(colors)) = (color, &bubble.wheel) {
        let (headroom, rendition) = wheel_display;
        let wheel_size = layout.wheel_size() * scale;
        let wheel = square_at([0.; 2], wheel_size);
        let hold = ColorWheelHold { key: ctk::hash_key(("bubble-wheel", id)), hold: bubble.hold.as_ref() };
        let intensity_thumb = paint_color_wheel(ctx, theme, wheel, colors, headroom, rendition, hold);
        ctx.shaped_hit(wheel, ShapeKind::Circle, Radii::uniform(wheel_size * 0.5), idle_cursor, hit(BubblePart::Wheel { id }));
        if let (Some(color), Some(arc)) = (&bubble.color, layout.intensity) {
            let intensity = &color.intensity;
            let zero = if target.is_none() { intensity.zero } else { arc.zero_tick(intensity.range) };
            let marker = if target.is_none() { intensity.point } else { arc.point(intensity.geometry.fraction(intensity.point)) };
            let extent = (arc.radius + arc.width * 0.5 + 3.) * scale;
            let rect = square_at([0.; 2], extent * 2.);
            let angle = arc.end_angle();
            let base = colors.picker_base();
            let base = base.linear_in(layer_core::color::RgbSpace::Srgb).unwrap_or(base.rgba);
            let shift = if headroom > 0. && headroom <= 1. { rendition.exposure } else { 0. };
            paint_hdr_arc_cmd(ctx, rect, [base[0], base[1], base[2], intensity.range[0] + shift, intensity.range[1] + shift,
                arc.radius * scale, arc.width * scale, angle, extent, extent, headroom, rendition.headroom]);
            paint_hdr_zero_tick_segment(ctx, theme, sp(zero[0]), sp(zero[1]));
            let gain = intensity.stops.exp2();
            paint_color_marker(ctx, theme, sp(marker), arc.marker_radius * scale * intensity_thumb,
                [base[0] * gain, base[1] * gain, base[2] * gain, 1.], headroom, rendition);
            let b = layout.bounds();
            bounds = bounds.union(Rect::new(b.x, b.y, b.width, b.height).scale(scale));
            if intensity.enabled {
                ctx.arc_hit(rect, HitArc { radius: arc.radius * scale, start: angle,
                    sweep: std::f32::consts::PI - angle * 2., thickness: (arc.width + 6.) * scale }, idle_cursor, hit(BubblePart::Intensity { id }));
            }
        }
    } else if bubble.view.kind == BubbleKind::Layers {
        let thumb = square_at([0.0; 2], LAYER_THUMBNAIL * scale);
        let thumb_radii = Radii::uniform(LAYER_THUMBNAIL_RADIUS * scale);
        let tile = ctx.declare(thumb).shape(shape).radii(thumb_radii).fill(Color::WHITE.with_alpha(alpha))
            .border(Border::new(theme.palette.thumbnail_ring.with_alpha(theme.palette.thumbnail_ring.0[3] * alpha), 1.0));
        match textures.layer {
            Some(texture) => { tile.image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE.with_alpha(alpha)).finish(); }
            None => { tile.finish(); }
        }
        let label = bubble.view.layers.to_string();
        let text = TypeStyle { weight: 600.0, ..m.typography.body };
        let (at, size) = layer_ui::count_badge([ctx.measure_text(&label, text, None).width.ceil(), COUNT_BADGE_HEIGHT]);
        let badge = Rect::new((at[0] - size[0] * 0.5) * scale, (at[1] - size[1] * 0.5) * scale, size[0] * scale, size[1] * scale);
        let badge_radii = Radii::capsule(badge);
        bubble_glass(ctx, badge, ShapeKind::Circle, badge_radii, face_style, Color::TRANSPARENT, alpha);
        ctx.declare(badge).text(label, text, c.text.with_alpha(alpha), TextAlign::Center).max_lines(Some(1)).finish();
        bounds = bounds.union(badge);
    } else if !bubble.view.icon.is_empty() {
        let icon_sz = (m.icon.xl * scale).min(fw - 10.0 * scale).max(m.icon.chevron);
        let icon_center = if bubble.view.preview.is_some() { [0.0, -6.0 * scale] } else { [0.0, 0.0] };
        ctx.declare(square_at(icon_center, icon_sz))
            .icon(bubble.view.icon, c.text.with_alpha(alpha), Some(icon_sz))
            .finish();
        if let Some(swatch) = bubble.view.preview.and_then(&brush_swatch) {
            let preview = super::controls::fit_swatch_rect(Rect::new(-16.0 * scale, 7.0 * scale, 32.0 * scale, 8.0 * scale));
            swatch.paint(ctx, theme, preview, 0.78 * alpha);
        }
    }

    for (&current, &dot_c) in bubble.view.dots.iter().zip(bubble.dots.iter()) {
        let dot_a = if current { VARIANT_DOT_ACTIVE_ALPHA } else { VARIANT_DOT_IDLE_ALPHA } * alpha;
        let dot_r = VARIANT_DOT_RADIUS * scale;
        ctx.declare(square_at(sp(dot_c), dot_r * 2.0))
            .shape(ShapeKind::Circle)
            .radius(dot_r)
            .fill(c.text.with_alpha(dot_a))
            .finish();
    }

    for (bead_idx, &(bead, p, rgba)) in motion.beads.iter().enumerate() {
        if p.alpha <= 0.01 {
            continue;
        }
        let bead_alpha = p.alpha * alpha;
        let bead_rect = square_at(sp(outward(p.center)), p.size * scale);
        let halo_w = (if bead.selected || p.bead == Bead::Foreground {
            BEAD_HALO_SELECTED
        } else {
            BEAD_HALO_STANDARD
        }) * scale;
        let halo_rect = bead_rect.expand(halo_w);
        let halo_radii = Radii::capsule(halo_rect);
        let bead_shadow = Shadow {
            color: c.shadow.with_alpha(BEAD_SHADOW_ALPHA * bead_alpha),
            offset: [0.0, BEAD_SHADOW_DROP * scale],
            blur_radius: BEAD_SHADOW_SPREAD * scale,
        };
        ctx.declare(halo_rect)
            .shape(ShapeKind::Circle)
            .radii(halo_radii)
            .shadow(bead_shadow)
            .shadow_cutout(ShadowCutout {
                rect: halo_rect,
                radii: halo_radii,
                shape: ShapeKind::Circle,
            })
            .fill(c.panel_opaque.with_alpha(bead_alpha))
            .finish();

        let fill = rgba.map_or(
            c.control_fill.with_alpha(bead_alpha),
            |v| Color::rgba(v[0], v[1], v[2], v[3] * bead_alpha),
        );
        let bead_radii = Radii::capsule(bead_rect);
        ctx.declare(bead_rect)
            .shape(ShapeKind::Circle)
            .radii(bead_radii)
            .fill(fill)
            .finish();
        bounds = bounds.union(halo_rect);
        if bead_idx < bubble.view.beads.len() {
            ctx.shaped_hit(bead_rect, ShapeKind::Circle, bead_radii, idle_cursor, hit(BubblePart::Bead { id, bead_index: bead_idx }));
        }
    }

    fn paint_glass_surface<T: Clone, O>(
        ctx: &mut PaintCtx<'_, T, O>,
        slot: ctk::SurfaceSlot,
        rect: Rect,
        radii: Radii,
        style: GlassSurfaceStyle,
        overlay: Color,
        alpha: f32,
        body: T,
    ) {
        bubble_glass(ctx, rect, ShapeKind::Circle, radii, style, overlay, alpha);
        ctx.surface_body(slot, ctk::SurfaceShape::Shaped { rect, shape: ShapeKind::Circle, radii }, body, |_, _| {});
    }

    for (index, &(item, shown)) in motion.items.iter().enumerate() {
        if shown <= 0. { continue; }
        let grow = 0.6 + 0.4 * shown;
        let [w, h] = item.size().map(|v| v * scale * grow);
        let [x, y] = sp(item.center);
        let r = Rect::new(x - w * 0.5, y - h * 0.5, w, h);
        let radii = Radii::uniform(h * 0.5);
        let style = theme.surface_style(if item.selected { CapySurface::BubbleFaceSelected } else { CapySurface::BubbleFace }, ctx.tone);
        let item_alpha = alpha * shown * if item.enabled { 1. } else { BUBBLE_DISABLED_ALPHA };
        let item_overlay = if item.selected { c.switcher_selection_glass } else { Color::TRANSPARENT };
        paint_glass_surface(ctx, surfaces.chooser, r, radii, style, item_overlay, item_alpha, hit(BubblePart::SurfaceBody { id }));
        if item.kind == ChooserKind::Brush {
            if let Some(swatch) = item.preview.and_then(&brush_swatch) {
                let preview = super::controls::fit_swatch_rect(Rect::new(x - w * 0.38, r.y + 3. * scale, w * 0.76, 22. * scale));
                swatch.paint(ctx, theme, preview, item_alpha);
            } else if item.preview.is_none() {
                ctx.declare(square_at([x, r.y + 13. * scale], 18. * scale)).icon(item.icon, c.text.with_alpha(item_alpha), Some(18. * scale)).finish();
            }
            let name = m.typography.body;
            ctx.declare(Rect::new(r.x + 8. * scale, r.max_y() - (BRUSH_NAME_BOTTOM + name.line_height) * scale, r.width - 16. * scale, name.line_height * scale))
                .text(item.label.as_str(), name, c.text.with_alpha(BRUSH_NAME_ALPHA * item_alpha), TextAlign::Center).max_lines(Some(1)).finish();
        } else {
            ctx.declare(square_at([x, y], 18. * scale)).icon(item.icon, c.text.with_alpha(item_alpha), Some(18. * scale)).finish();
            if item.shown && shown >= 1. {
                let tag = item.tag;
                let tag = Rect::new(tag.x, tag.y, tag.width, tag.height).scale(scale);
                paint_glass_surface(ctx, surfaces.chooser, tag, Radii::uniform(m.bubble_tag_radius * scale), style, item_overlay, item_alpha, hit(BubblePart::SurfaceBody { id }));
                ctx.declare(tag).text(item.label.as_str(), m.typography.body, c.text.with_alpha(item_alpha), TextAlign::Center).max_lines(Some(1)).finish();
                bounds = bounds.union(tag);
            }
        }
        if item.enabled && motion.items_live {
            ctx.in_surface(surfaces.chooser, |ctx| {
                ctx.shaped_hit(r, ShapeKind::Circle, radii, idle_cursor, hit(BubblePart::Choose { id, index }));
            });
        }
        bounds = bounds.union(r);
    }

    if let Some(name) = &bubble.view.pill {
        let b = bubble.pill;
        let [x, y] = outward([b.x + b.width * 0.5, b.y + b.height * 0.5]);
        let pill = Rect::new(x - b.width * 0.5, y - b.height * 0.5, b.width, b.height).scale(scale);
        let style = theme.surface_style(CapySurface::BubbleReadout, ctx.tone);
        let ink = c.text.with_alpha(alpha);
        paint_glass_surface(ctx, surfaces.pill, pill, Radii::capsule(pill), style, Color::TRANSPARENT, alpha, hit(BubblePart::SurfaceBody { id }));
        ctx.in_surface(surfaces.pill, |ctx| {
            let side = pill.height;
            for (step, x, icon) in [(-1, pill.x, "go-previous-symbolic"), (1, pill.max_x() - side, "go-next-symbolic")] {
                let button = Rect::new(x, pill.y, side, side);
                ctx.declare(square_at([x + side * 0.5, pill.y + side * 0.5], m.icon.md * scale)).icon(icon, ink, Some(m.icon.md * scale)).finish();
                ctx.shaped_hit(button, ShapeKind::Circle, Radii::uniform(side * 0.5), idle_cursor, hit(BubblePart::PaletteStep { id, step }));
            }
            let label = Rect::new(pill.x + side, pill.y, pill.width - side * 2.0, pill.height);
            ctx.declare(label).text(name.as_str(), m.typography.body, ink, TextAlign::Center).max_lines(Some(1)).finish();
            ctx.shaped_hit(label, ShapeKind::Squircle, Radii::ZERO, idle_cursor, hit(BubblePart::PaletteMenu { id }));
        });
        bounds = bounds.union(pill);
    }

    if let Some(readout) = &bubble.view.readout {
        let rc = sp(bubble.readout);
        let text_width = ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(
            readout, ctk_scene::TextStyle::from(m.typography.body).with_tabular_nums(true))).width.ceil();
        let ph = (m.typography.body.line_height + READOUT_PAD_Y * 2.0) * scale;
        let pw = (text_width + READOUT_PAD_X * 2.0).max(ph) * scale;
        let pill = Rect::new(rc[0] - pw * 0.5, rc[1] - ph * 0.5, pw, ph);
        let pill_style = theme.surface_style(CapySurface::BubbleReadout, ctx.tone);
        bubble_glass(ctx, pill, ShapeKind::Circle, Radii::uniform(ph * 0.5), pill_style, Color::TRANSPARENT, alpha);
        let pad_x = READOUT_PAD_X * scale;
        let lh = m.typography.body.line_height;
        let text_rect = Rect::new(
            pill.x + pad_x,
            pill.y + (pill.height - lh) * 0.5,
            (pill.width - pad_x * 2.0).max(8.0),
            lh,
        );
        ctx.declare(text_rect)
            .text(readout.as_str(), m.typography.body, c.text.with_alpha(alpha), TextAlign::Center)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
        bounds = bounds.union(pill);
    }

    if let (Some(stamp), Some((texture_id, extent, untinted))) = (bubble.view.stamp, textures.stamp) {
        let [sw, sh] = stamp.size.map(|side| side * extent * scale);
        let [scx, scy] = sp(stamp.center);
        let stamp_rect = Rect::new(scx - sw * 0.5, scy - sh * 0.5, sw, sh);
        let tint = if untinted {
            Color::WHITE.with_alpha(alpha)
        } else {
            bubble.stamp_color.map_or(c.text.with_alpha(alpha), |v| {
                Color::rgba(v[0], v[1], v[2], v[3] * alpha)
            })
        };
        ctx.declare(stamp_rect).image(texture_id, [0.0, 0.0, 1.0, 1.0], tint).finish();
        bounds = bounds.union(stamp_rect);
    }
    ctx.end_hit_container(bubble_parts);
    BubblePaintResult { bounds, face_rect, clip: (face_rect, radii) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};
    use layer_ui::{
        BeadPlacement, BubbleBead, BubbleOptions, BubbleRing, BubbleRingGeometry, BubbleSource,
        BubbleView, PairBeads, RingArc,
    };

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, u32, u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = u32;
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u32, u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, u32, u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, u32, u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    fn sample_bubble() -> BubblePresentation {
        let arc = RingArc { radius: 48.0, band: 28.0, start: -150.0, sweep: 120.0 };
        let ring = BubbleRing {
            arc,
            setting: "size",
            label: std::sync::Arc::from("Size"),
            icon: "brush-size-symbolic",
            fill: 0.5,
            text: "24 px".to_owned(),
            active: false,
            enabled: true,
        };
        let geom = BubbleRingGeometry {
            start: arc.point(0.0),
            end: arc.point(1.0),
            thumb: arc.point(0.5),
            icon: arc.icon_point(),
        };
        let bead = BubbleBead {
            placement: BeadPlacement {
                bead: Bead::Foreground,
                center: [40.0, 0.0],
                size: 18.0,
                alpha: 1.0,
            },
            color: None,
            label: "Primary".to_owned(),
            selected: true,
        };
        BubblePresentation {
            color: None,
            wheel: None,
            hold: None,
            view: BubbleView {
                id: 1,
                source: BubbleSource::Control { control: layer_ui::ToolbarControl::ColorPicker },
                kind: BubbleKind::Brush,
                diameter: 56.0,
                face: [56.0, 56.0],
                pair: PairBeads { foreground: 30.0, background: 24.0, gap: 10.0 },
                color: None,
                label: "Brush".to_owned(),
                icon: "brush-symbolic",
                preview: None,
                variants: false,
                dots: vec![true, false],
                selected: false,
                enabled: true,
                open: true,
                halo: Some(124.0),
                rings: vec![ring],
                readout: Some("24 px".to_owned()),
                stamp: None,
                buttons: Vec::new(),
                hints: Vec::new(),
                beads: vec![bead],
                pill: None,
                chooser: Vec::new(),
                card: None,
                layer: None,
                layers: 0,
                options: BubbleOptions::default(),
            },
            reach: 80.0,
            readout: [0.0, 74.0],
            pill: layer_ui::Bounds::default(),
            history: [[-24.0, 0.0], [24.0, 0.0]],
            dots: vec![[-4.0, 18.0], [4.0, 18.0]],
            bead_colors: vec![Some([1.0, 0.2, 0.2, 1.0])],
            stamp_color: None,
            rings: vec![geom],
        }
    }

    const TEST_SLOTS: BubbleSurfaceSlots = BubbleSurfaceSlots {
        chooser: ctk::SurfaceSlot(0),
        pill: ctk::SurfaceSlot(1),
        card: ctk::SurfaceSlot(2),
    };

    fn test_hit(part: BubblePart) -> u32 {
        match part {
            BubblePart::Face { .. } => 1,
            BubblePart::HistoryHalf { index: i, .. } => 10 + i as u32,
            BubblePart::Ring { ring_index: i, .. } => 20 + i as u32,
            BubblePart::Bead { bead_index: i, .. } => 30 + i as u32,
            BubblePart::Wheel { .. } => 40,
            BubblePart::Intensity { .. } => 41,
            BubblePart::Choose { index: i, .. } => 50 + i as u32,
            BubblePart::PaletteStep { step, .. } => if step < 0 { 60 } else { 62 },
            BubblePart::PaletteMenu { .. } => 61,
            BubblePart::SurfaceBody { .. } => 63,
        }
    }

    #[test]
    fn a_bubble_readout_keeps_its_percent_sign_and_its_width_at_every_value() {
        let theme = CapyTheme::dark_default();
        let state = BubbleVisualState {
            face: Interaction::default(), history_halves: [Interaction::default(); 2], lifted: false, homing: false,
            lift_scale: 1.0, diameter: None, opacity: 1.0, targetable: true,
        };
        let mut widths = std::collections::HashMap::new();
        for value in 0..=100 {
            let mut bubble = sample_bubble();
            let text = format!("Paint charge · {value} %");
            bubble.view.readout = Some(text.clone());
            let (_, cmds) = capture([240.0, 240.0], |ctx| {
                paint_bubble(ctx, &theme, &bubble, BubbleTextures::default(), |_| None, (0., SdrRendition::default()), state,
                    &BubbleMotionFrame::still(&bubble), None, TEST_SLOTS, test_hit)
            });
            let width = crate::components::fitted_text_width(&cmds, &text);
            assert_eq!(*widths.entry(value.to_string().len()).or_insert(width), width, "the pill holds its width at {value} %");
        }
    }

    #[test]
    fn bubble_paints_curved_ring_arc_halo_cutout_shadow_beads_and_tnum_readout() {
        let theme = CapyTheme::dark_default();
        let bubble = sample_bubble();
        let state = BubbleVisualState {
            face: Interaction::default(),
            history_halves: [Interaction::default(); 2],
            lifted: false,
            homing: false,
            lift_scale: 1.0,
            diameter: None,
            opacity: 1.0,
            targetable: true,
        };
        let (res, cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                BubbleTextures::default(),
                |_| None,
                (0., SdrRendition::default()),
                state,
                &BubbleMotionFrame::still(&bubble),
                None,
                TEST_SLOTS,
                test_hit,
            )
        });
        assert_eq!(res.face_rect, Rect::new(-28.0, -28.0, 56.0, 56.0));
        assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::GlassArc { thickness, .. } if (thickness - 28.0).abs() < 0.01)));
        let ring_arcs: Vec<_> = cmds
            .iter()
            .filter_map(|c| match *c {
                DrawCmd::RingArc { thickness, color, .. } => Some((thickness, color[3])),
                _ => None,
            })
            .collect();
        assert_eq!(ring_arcs.len(), 2);
        assert!((ring_arcs[0].0 - 4.0).abs() < 0.01);
        assert!((ring_arcs[0].1 - 0.18).abs() < 0.01);
        assert!((ring_arcs[1].1 - 0.50).abs() < 0.01);
        assert!(cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::ShadowSdf { offset, blur_radius, color, cutout: Some(_), .. }
                if offset == [0.0, 2.0] && (blur_radius - 8.0).abs() < 0.01 && (color[3] - 0.08).abs() < 0.01
        )));
        assert!(cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::QuadSdf { shape: ShapeKind::Circle, rect, fill, .. }
                if (rect.width - 24.0).abs() < 0.01 && fill == theme.palette.panel_opaque.0
        )));
        assert!(cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::Icon { rect, icon, .. } if icon.as_str() == "brush-symbolic" && (rect.width - 20.0).abs() < 0.01
        )));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.tabular_nums && run.text.as_ref() == "24 px")));
    }

    #[test]
    fn bubble_faces_tags_and_brush_names_follow_the_gtk_stylesheet() {
        let theme = CapyTheme::dark_default();
        let mut bubble = sample_bubble();
        for (kind, radius, shape) in [(BubbleKind::Brush, 28., ShapeKind::Circle), (BubbleKind::History, 28., ShapeKind::Circle),
            (BubbleKind::Layers, 20., ShapeKind::Squircle)] {
            bubble.view.kind = kind;
            let (_, radii, face_shape) = bubble_face(&bubble, &theme);
            assert_eq!((radii, face_shape), (Radii::uniform(radius), shape), "{kind:?}");
        }
        bubble.view.chooser = vec![layer_ui::ChooserItem { kind: ChooserKind::Tool, center: [0., -60.], label: "Pen".into(), icon: "brush-symbolic",
            preview: None, selected: false, shown: true, enabled: true, tag: layer_ui::Bounds { x: -30., y: -100., width: 60., height: 26. } },
            layer_ui::ChooserItem { kind: ChooserKind::Brush, center: [0., 60.], label: "Ink".into(), icon: "brush-symbolic",
            preview: None, selected: false, shown: false, enabled: true, tag: layer_ui::Bounds::default() }];
        let state = BubbleVisualState { face: Interaction::default(), history_halves: [Interaction::default(); 2], lifted: false,
            homing: false, lift_scale: 1.0, diameter: None, opacity: 1.0, targetable: true };
        let (_, cmds) = capture([240.0, 240.0], |ctx| paint_bubble(ctx, &theme, &bubble, BubbleTextures::default(), |_| None, (0., SdrRendition::default()),
            state, &BubbleMotionFrame::still(&bubble), None, TEST_SLOTS, test_hit));
        let tag = Rect::new(-30., -100., 60., 26.);
        assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { rect, radii, shape: ShapeKind::Circle, .. }
            if rect == tag && radii == Radii::uniform(9.))));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Pen"
            && run.font_size == theme.metrics.typography.body.size)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Ink"
            && run.font_size == theme.metrics.typography.body.size && run.color[3] == 0.8)), "brush names use GTK's UI size at 0.8 opacity");
    }

    #[test]
    fn bubble_homing_and_lifted_apply_exact_scale_alpha_and_shadow() {
        let theme = CapyTheme::dark_default();
        let bubble = sample_bubble();
        let homing_state = BubbleVisualState {
            face: Interaction::default(),
            history_halves: [Interaction::default(); 2],
            lifted: false,
            homing: true,
            lift_scale: 1.0,
            diameter: None,
            opacity: 1.0,
            targetable: true,
        };
        let (homing_res, homing_cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                BubbleTextures::default(),
                |_| None,
                (0., SdrRendition::default()),
                homing_state,
                &BubbleMotionFrame::still(&bubble),
                None,
                TEST_SLOTS,
                test_hit,
            )
        });
        assert!((homing_res.face_rect.width - 56.0 * BUBBLE_HOMING_SCALE).abs() < 0.05);
        assert!(homing_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "brush-symbolic" && (tint[3] - BUBBLE_HOMING_ALPHA).abs() < 0.01
        )));

        let lifted_state = BubbleVisualState {
            face: Interaction::PRESSED,
            history_halves: [Interaction::default(); 2],
            lifted: true,
            homing: false,
            lift_scale: BUBBLE_LIFTED_SCALE,
            diameter: None,
            opacity: 1.0,
            targetable: true,
        };
        let (lifted_res, lifted_cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                BubbleTextures::default(),
                |_| None,
                (0., SdrRendition::default()),
                lifted_state,
                &BubbleMotionFrame::still(&bubble),
                None,
                TEST_SLOTS,
                test_hit,
            )
        });
        assert!((lifted_res.face_rect.width - 56.0 * BUBBLE_LIFTED_SCALE).abs() < 0.05);
        assert!(lifted_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::ShadowSdf { blur_radius, color, .. }
                if (blur_radius - bubble_shadow(true)[0] * BUBBLE_LIFTED_SCALE).abs() < 0.05
                    && (color[3] - bubble_shadow(true)[2]).abs() < 0.01
        )));
    }

    fn color_bubble(size: f32, hdr: bool) -> BubblePresentation {
        let layout = layer_ui::ColorBubbleLayout::new(size, hdr);
        let mut bubble = sample_bubble();
        bubble.view = BubbleView { kind: BubbleKind::Color, diameter: size, face: [size; 2], color: Some(layout), pill: Some("Palette".into()),
            rings: Vec::new(), readout: None, dots: Vec::new(), beads: Vec::new(), ..bubble.view };
        (bubble.rings, bubble.dots, bubble.pill, bubble.wheel) = (Vec::new(), Vec::new(), layout.palette_bounds(), Some(layer_ui::ColorState::default()));
        bubble.color = layout.intensity.map(|geometry| layer_ui::BubbleColorPresentation {
            bounds: layout.bounds(), outline: Vec::new(), glass: [0.; 4],
            intensity: layer_ui::BubbleIntensityPresentation { geometry, path: Vec::new(), point: geometry.point(0.4), zero: geometry.zero_tick([-2., 6.]),
                range: [-2., 6.], stops: 1.2, ramp: Vec::new(), marker: [1.; 4], label: String::new(), text: String::new(), enabled: true },
        });
        bubble
    }

    fn drawn_geometry(bubble: &BubblePresentation, diameter: Option<f32>) -> Vec<(u8, Vec<f32>)> {
        let theme = CapyTheme::dark_default();
        let state = BubbleVisualState { face: Interaction::default(), history_halves: [Interaction::default(); 2], lifted: true,
            homing: false, lift_scale: BUBBLE_LIFTED_SCALE, diameter, opacity: 1.0, targetable: true };
        let (_, cmds) = capture([800.0, 800.0], |ctx| paint_bubble(ctx, &theme, bubble, BubbleTextures::default(), |_| None,
            (1., SdrRendition::default()), state, &BubbleMotionFrame::still(bubble), None, TEST_SLOTS, test_hit));
        cmds.iter().map(|c| match c {
            DrawCmd::QuadSdf { rect, .. } => (0, rect.to_array().to_vec()),
            DrawCmd::ShadowSdf { rect, offset, blur_radius, .. } => (1, [&rect.to_array()[..], offset, &[*blur_radius]].concat()),
            DrawCmd::GlassPanel { rect, .. } => (2, rect.to_array().to_vec()),
            DrawCmd::GlassArc { radius, thickness, start_angle, sweep_angle, .. } => (3, vec![*radius, *thickness, *start_angle, *sweep_angle]),
            DrawCmd::StrokeQuad { rect, width, .. } => (4, [&rect.to_array()[..], &[*width]].concat()),
            DrawCmd::Custom(draw) => (5, draw.rect.to_array().to_vec()),
            DrawCmd::Icon { rect, .. } => (6, rect.to_array().to_vec()),
            DrawCmd::TextRun(run) => (7, run.rect.to_array().to_vec()),
            DrawCmd::Polyline { vertices, .. } => (8, vertices.iter().flat_map(|v| [v.pos[0], v.pos[1], v.width]).collect()),
            other => panic!("unexpected bubble command {other:?}"),
        }).collect()
    }

    #[test]
    fn a_pinched_color_bubble_paints_the_layout_it_commits() {
        for hdr in [false, true] {
            for (size, pinch) in [(334., 1.6), (334., 0.5), (532., 1.02), (136., 1.5)] {
                let target = layer_ui::pinched_size(size, pinch);
                let pinched = drawn_geometry(&color_bubble(size, hdr), Some(target));
                let committed = drawn_geometry(&color_bubble(target, hdr), None);
                assert_eq!(pinched.len(), committed.len(), "hdr {hdr}, {size} × {pinch}: the same commands as the committed bubble");
                for ((kind, drawn), (expected_kind, expected)) in pinched.iter().zip(&committed) {
                    assert_eq!(kind, expected_kind, "hdr {hdr}, {size} × {pinch}");
                    assert!(drawn.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3),
                        "hdr {hdr}, {size} × {pinch}: command {kind} drew {drawn:?}, the committed bubble draws {expected:?}");
                }
            }
        }
    }

    #[test]
    fn bubble_faces_show_selection_hover_and_press_over_switcher_glass() {
        for (name, theme) in [("light", CapyTheme::light_default()), ("dark", CapyTheme::dark_default())] {
            let switcher = theme.surface_style(CapySurface::HeaderWorkspaces, ctk::SurfaceTone::Glass);
            let fill = switcher.contrast.expect("switcher contrast");
            let paint = |selected: bool, face: Interaction| {
                let mut bubble = sample_bubble();
                bubble.view.selected = selected;
                let state = BubbleVisualState {
                    face, history_halves: [Interaction::default(); 2], lifted: false,
                    homing: false, lift_scale: 1.0, diameter: None, opacity: 1.0, targetable: true,
                };
                let (res, cmds) = capture([240.0, 240.0], |ctx| paint_bubble(ctx, &theme, &bubble, BubbleTextures::default(), |_| None,
                    (0., SdrRendition::default()), state, &BubbleMotionFrame::still(&bubble), None, TEST_SLOTS, test_hit));
                let glass = cmds.iter().find_map(|c| match *c {
                    DrawCmd::GlassPanel { rect, tint, contrast, .. } if rect == res.face_rect => Some((tint, contrast)),
                    _ => None,
                }).expect("face glass");
                let overlay = cmds.iter().find_map(|c| match *c {
                    DrawCmd::QuadSdf { rect, fill, .. } if rect == res.face_rect => Some(fill),
                    _ => None,
                }).unwrap_or([0.0; 4]);
                let ring = cmds.iter().find_map(|c| match *c {
                    DrawCmd::GlassArc { contrast, .. } => Some(contrast),
                    _ => None,
                }).expect("ring arc");
                (glass, overlay, ring)
            };
            let cases = [
                ("rest", paint(false, Interaction::NONE)),
                ("hover", paint(false, Interaction::HOVER)),
                ("press", paint(false, Interaction::PRESSED)),
                ("selected", paint(true, Interaction::NONE)),
            ];
            for (label, (glass, _, ring)) in &cases {
                assert_eq!(*glass, (fill.fallback.0, Some(fill.rule)), "{name} {label}: face keeps switcher glass");
                assert_eq!(*ring, Some(fill.rule), "{name} {label}: halo ring carries switcher rule");
            }
            assert_eq!(cases[0].1.1, [0.0; 4], "{name}: rest draws no overlay");
            assert_eq!(cases[3].1.1, theme.palette.switcher_selection_glass.0, "{name}: selected draws switcher_selection_glass");
            for i in 0..cases.len() {
                for j in (i + 1)..cases.len() {
                    assert_ne!(cases[i].1.1, cases[j].1.1, "{name}: {} and {} overlays must differ", cases[i].0, cases[j].0);
                }
            }
        }
    }

    #[test]
    fn selected_bubble_high_contrast_border_draws_above_the_selection_overlay() {
        for dark in [false, true] {
            for transparency in [layer_ui::Transparency::Off, layer_ui::Transparency::Medium] {
                let kind = if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light };
                let palette = layer_ui::Settings { transparency, ..layer_ui::Settings::default() }
                    .palette(kind, layer_ui::Platform::Gtk, None);
                let theme = CapyTheme::from_palette(&palette, dark).with_high_contrast(true);
                let mut bubble = sample_bubble();
                bubble.view.selected = true;
                let item = layer_ui::ChooserItem {
                    kind: ChooserKind::Tool, center: [0., -60.], label: "Pen".into(), icon: "brush-symbolic",
                    preview: None, selected: true, shown: false, enabled: true, tag: layer_ui::Bounds::default(),
                };
                let [iw, ih] = item.size();
                let item_rect = Rect::new(-iw * 0.5, -60. - ih * 0.5, iw, ih);
                bubble.view.chooser = vec![item];
                let state = BubbleVisualState {
                    face: Interaction::NONE, history_halves: [Interaction::default(); 2], lifted: false,
                    homing: false, lift_scale: 1.0, diameter: None, opacity: 1.0, targetable: true,
                };
                let (res, cmds) = capture([240.0, 240.0], |ctx| paint_bubble(ctx, &theme, &bubble, BubbleTextures::default(), |_| None,
                    (0., SdrRendition::default()), state, &BubbleMotionFrame::still(&bubble), None, TEST_SLOTS, test_hit));
                for (part, target) in [("face", res.face_rect), ("chooser item", item_rect)] {
                    let glass_bw = cmds.iter().find_map(|c| match *c {
                        DrawCmd::GlassPanel { rect, border_width, .. } if rect == target => Some(border_width),
                        _ => None,
                    }).expect("glass panel");
                    let overlay_idx = cmds.iter().position(|c| matches!(*c,
                        DrawCmd::QuadSdf { rect, fill, .. } if rect == target && fill == theme.palette.switcher_selection_glass.0
                    )).expect("selection overlay");
                    let border_idx = cmds.iter().rposition(|c| match *c {
                        DrawCmd::GlassPanel { rect, border_color, border_width, .. }
                        | DrawCmd::QuadSdf { rect, border_color, border_width, .. } => {
                            rect == target && border_width > 0.0 && border_color == theme.palette.accent.0
                        }
                        _ => false,
                    }).expect("high-contrast accent border");
                    assert_eq!(glass_bw, 0.0, "dark={dark} {transparency:?} {part}: glass must not draw border under overlay");
                    assert!(border_idx >= overlay_idx,
                        "dark={dark} {transparency:?} {part}: accent border ({border_idx}) must not precede selection overlay ({overlay_idx})");
                }
                bubble.view.selected = false;
                bubble.view.chooser.clear();
                let (rest_res, rest_cmds) = capture([240.0, 240.0], |ctx| paint_bubble(ctx, &theme, &bubble, BubbleTextures::default(), |_| None,
                    (0., SdrRendition::default()), state, &BubbleMotionFrame::still(&bubble), None, TEST_SLOTS, test_hit));
                assert!(!rest_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, .. } if rect == rest_res.face_rect)),
                    "dark={dark} {transparency:?}: unselected rest face adds no extra QuadSdf command");
            }
        }
    }

    #[test]
    fn bubble_motion_tweens_the_halo_beads_items_and_card_through_their_spans() {
        let open = sample_bubble();
        let mut closed = open.clone();
        (closed.view.rings, closed.rings) = (Vec::new(), Vec::new());
        let mut moved = closed.clone();
        moved.view.beads[0].placement.center = [0., 40.];
        let item = |label: &str| layer_ui::ChooserItem { kind: ChooserKind::Tool, center: [0., -60.], label: label.into(), icon: "brush-symbolic",
            preview: None, selected: false, shown: false, enabled: true, tag: layer_ui::Bounds { x: 0., y: 0., width: 10., height: 10. } };
        let mut chooser = moved.clone();
        chooser.view.chooser = vec![item("Pen"), item("Pencil")];
        let mut card = moved.clone();
        card.view.card = Some(layer_ui::BubbleCard { size: [200., 300.], metrics: None, full: false, properties: false, disclosure: String::new() });
        let placements = [layer_ui::BubblePlacement { id: 1, center: [0.; 2], lifted: false, homing: false, displaced: false }];
        let mut motion = BubbleInteraction::default();
        let at = |motion: &mut BubbleInteraction, bubble: &BubblePresentation, ms: u64|
            motion.step_layout_motion(std::slice::from_ref(bubble), &placements, 0, &[], ms * 1_000_000, false);
        at(&mut motion, &open, 0);
        at(&mut motion, &closed, 10);
        at(&mut motion, &closed, 60);
        let fading = motion_frame_of(&motion, &closed, |f| (f.halo, f.rings.len(), f.rings_live));
        assert!(fading.0 > 0. && fading.0 < 1. && fading.1 == 1 && !fading.2, "a closing halo fades out its last rings: {fading:?}");
        at(&mut motion, &closed, 200);
        assert_eq!(motion_frame_of(&motion, &closed, |f| (f.halo, f.rings.len())), (0., 0));
        at(&mut motion, &moved, 300);
        at(&mut motion, &moved, 400);
        let center = motion_frame_of(&motion, &moved, |f| f.beads[0].1.center);
        assert!(center[0] > 0. && center[0] < 40. && center[1] > 0. && center[1] < 40., "beads tween to new places: {center:?}");
        at(&mut motion, &moved, 600);
        assert_eq!(motion_frame_of(&motion, &moved, |f| f.beads[0].1.center), [0., 40.]);
        at(&mut motion, &chooser, 700);
        at(&mut motion, &chooser, 710);
        let born = motion_frame_of(&motion, &chooser, |f| f.items.iter().map(|(_, a)| *a).collect::<Vec<_>>());
        assert!(born[0] > born[1] && born[1] >= 0. && born[0] < 1., "items grow in one after another: {born:?}");
        at(&mut motion, &chooser, 1000);
        at(&mut motion, &moved, 1010);
        at(&mut motion, &moved, 1060);
        let leaving = motion_frame_of(&motion, &moved, |f| (f.items.len(), f.items_live, f.items[0].1));
        assert!(leaving.0 == 2 && !leaving.1 && leaving.2 > 0. && leaving.2 < 1., "closing items shrink away: {leaving:?}");
        at(&mut motion, &moved, 1200);
        assert!(motion_frame_of(&motion, &moved, |f| f.items.is_empty()));
        at(&mut motion, &card, 1300);
        at(&mut motion, &card, 1350);
        let unfolding = motion_frame_of(&motion, &card, |f| f.card);
        assert!(unfolding > 0. && unfolding < 1., "a card unfolds: {unfolding}");
        at(&mut motion, &moved, 1600);
        at(&mut motion, &moved, 1650);
        let ids = BubbleA11y::new(NodeId(1), 1, 100);
        let face = motion.visual_state(1, &placements, ids, |_, _| Interaction::default());
        assert!(face.lift_scale < 1. && face.opacity < 1. && face.targetable, "the face grows back in after the card: {face:?}");
        at(&mut motion, &moved, 1900);
        assert_eq!(motion.visual_state(1, &placements, ids, |_, _| Interaction::default()).opacity, 1.);
        assert!(!motion.has_layout_motion());
    }

    fn motion_frame_of<R>(motion: &BubbleInteraction, bubble: &BubblePresentation, read: impl FnOnce(&BubbleMotionFrame<'_>) -> R) -> R {
        read(&motion.motion_frame(bubble))
    }

    #[test]
    fn bubble_draws_untinted_stamp_and_color_swatch_white_in_both_themes() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let mut bubble = sample_bubble();
            bubble.view.preview = Some(1001);
            bubble.view.stamp = Some(layer_ui::BubbleStamp {
                center: [0.0, 0.0],
                size: [32.0, 32.0],
                color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.0]).unwrap(),
            });
            bubble.stamp_color = Some([0.1, 0.2, 0.9, 1.0]);
            let opacity = 0.7;
            let state = BubbleVisualState {
                face: Interaction::default(),
                history_halves: [Interaction::default(); 2],
                lifted: false,
                homing: false,
                lift_scale: 1.0,
                diameter: None,
                opacity,
                targetable: true,
            };
            for (untinted, expected_stamp) in [
                (true, Color::WHITE.with_alpha(opacity).0),
                (false, Color::rgba(0.1, 0.2, 0.9, opacity).0),
            ] {
                let (_, cmds) = capture([240.0, 240.0], |ctx| {
                    paint_bubble(
                        ctx,
                        &theme,
                        &bubble,
                        BubbleTextures { stamp: Some((888, 1.0, untinted)), layer: None },
                        |_| Some(crate::components::controls::BrushSwatchTexture::Color(999)),
                        (0., SdrRendition::default()),
                        state,
                        &BubbleMotionFrame::still(&bubble),
                        None,
                        BubbleSurfaceSlots {
                            chooser: ctk::SurfaceSlot(0),
                            pill: ctk::SurfaceSlot(1),
                            card: ctk::SurfaceSlot(2),
                        },
                        test_hit,
                    )
                });
                let stamp_tint = cmds.iter().find_map(|c| match *c {
                    DrawCmd::Image { texture_id: 888, tint, .. } => Some(tint),
                    _ => None,
                }).expect("bubble stamp image");
                let swatch_tint = cmds.iter().find_map(|c| match *c {
                    DrawCmd::Image { texture_id: 999, tint, .. } => Some(tint),
                    _ => None,
                }).expect("bubble color swatch image");
                assert_eq!(stamp_tint, expected_stamp, "dark={} untinted={untinted}", theme.palette.dark);
                assert_eq!(swatch_tint, Color::WHITE.with_alpha(0.78 * opacity).0, "dark={}", theme.palette.dark);
            }
        }
    }
}
