use ctk::{Border, GlassArcSpec, Interaction, PaintCtx, RingArcSpec, Shadow, SurfaceCatalog};
use ctk_scene::{
    Color, CursorIcon, GlassMode, Radii, Rect, ShadowCutout, ShapeKind, StrokeAlign, TextAlign,
};
use layer_ui::{Bead, BubbleKind, BubblePresentation, RING_TRACK};

use crate::theme::{CapySurface, CapyTheme};

pub const BUBBLE_HOMING_ALPHA: f32 = 0.55;
pub const BUBBLE_HOMING_SCALE: f32 = 0.82;
pub const BUBBLE_LIFTED_SCALE: f32 = 1.04;
pub const BUBBLE_DISABLED_ALPHA: f32 = 0.45;
const BUBBLE_SHADOW_SPREAD: f32 = 8.0;
const BUBBLE_SHADOW_DROP: f32 = 2.0;
const BUBBLE_SHADOW_ALPHA: f32 = 0.08;
const BUBBLE_LIFTED_SPREAD: f32 = 12.0;
const BUBBLE_LIFTED_DROP: f32 = 4.5;
const BUBBLE_LIFTED_ALPHA: f32 = 0.16;
const BEAD_SHADOW_SPREAD: f32 = 3.0;
const BEAD_SHADOW_DROP: f32 = 1.0;
const BEAD_SHADOW_ALPHA: f32 = 0.13;
const BEAD_HALO_STANDARD: f32 = 1.0;
const BEAD_HALO_SELECTED: f32 = 3.0;
const RING_TRACK_ALPHA: f32 = 0.18;
const RING_FILL_ALPHA: f32 = 0.50;
const RING_FILL_EPSILON: f32 = 0.004;
const RING_THUMB_RADIUS: f32 = 7.0;
const RING_THUMB_ACTIVE_RADIUS: f32 = 7.5;
const RING_THUMB_BORDER_ALPHA: f32 = 0.60;
const RING_HIT_SAMPLES: usize = 8;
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
    pub apply_lift_scale: bool,
}

impl BubbleVisualState {
    pub fn scale(&self) -> f32 {
        if self.homing {
            BUBBLE_HOMING_SCALE
        } else if self.lifted && self.apply_lift_scale {
            BUBBLE_LIFTED_SCALE
        } else {
            1.0
        }
    }

    pub fn alpha(&self, enabled: bool) -> f32 {
        let base = if enabled { 1.0 } else { BUBBLE_DISABLED_ALPHA };
        if self.homing { base * BUBBLE_HOMING_ALPHA } else { base }
    }
}

pub struct BubbleHitOut<T> {
    pub face: T,
    pub history_half: Box<dyn FnMut(usize) -> T>,
    pub ring: Box<dyn FnMut(usize) -> T>,
    pub bead: Box<dyn FnMut(usize) -> T>,
}

pub struct BubblePaintResult {
    pub bounds: Rect,
    pub face_rect: Rect,
    pub face_radii: Radii,
}

fn square_at(center: [f32; 2], size: f32) -> Rect {
    Rect::new(center[0] - size * 0.5, center[1] - size * 0.5, size, size)
}

fn mul_alpha(color: Color, factor: f32) -> Color {
    color.with_alpha(color.0[3] * factor)
}

pub fn bubble_face(bubble: &BubblePresentation, theme: &CapyTheme) -> (Rect, Radii) {
    let [fw, fh] = bubble.view.face;
    let radius = match bubble.view.kind {
        BubbleKind::Layers => theme.metrics.radius.surface,
        BubbleKind::History => fh * 0.5,
        _ => fw.min(fh) * 0.5,
    };
    (Rect::new(-fw * 0.5, -fh * 0.5, fw, fh), Radii::uniform(radius))
}

#[allow(clippy::too_many_arguments)]
pub fn paint_bubble<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bubble: &BubblePresentation,
    stamp_texture: Option<u64>,
    state: BubbleVisualState,
    mode: GlassMode,
    mut hits: BubbleHitOut<T>,
) -> BubblePaintResult {
    let m = &theme.metrics;
    let c = &theme.palette;
    let scale = state.scale();
    let alpha = state.alpha(bubble.view.enabled);
    let sp = |pt: [f32; 2]| [pt[0] * scale, pt[1] * scale];
    let [fw, fh] = [bubble.view.face[0] * scale, bubble.view.face[1] * scale];
    let (base_face_rect, base_radii) = bubble_face(bubble, theme);
    let face_rect = base_face_rect.scale(scale);
    let radii = base_radii.scale(scale);
    let mut bounds = face_rect;
    let halo_style = theme.surface_style(CapySurface::BubbleHalo, ctx.tone);

    for (ring_idx, (ring, geom)) in bubble.view.rings.iter().zip(bubble.rings.iter()).enumerate() {
        let arc = ring.arc;
        let [ix, iy] = arc.icon_point();
        let band_start_deg = iy.atan2(ix).to_degrees();
        let lead = (band_start_deg - arc.start + 540.0).rem_euclid(360.0) - 180.0;
        let band_sweep_deg = arc.sweep - lead;
        let r_scaled = arc.radius * scale;
        let band_scaled = arc.band * scale;
        let outer = r_scaled + band_scaled * 0.5;
        bounds = bounds.union(Rect::new(-outer, -outer, outer * 2.0, outer * 2.0));

        ctx.glass_arc(GlassArcSpec {
            center: [0.0, 0.0],
            radius: r_scaled,
            start_angle: band_start_deg.to_radians(),
            sweep_angle: band_sweep_deg.to_radians(),
            thickness: band_scaled,
            tint: mul_alpha(halo_style.tint, alpha),
            mode: GlassMode::MovingOwnsBlur,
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
            color: c.text.with_alpha(RING_TRACK_ALPHA * alpha),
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
                color: c.text.with_alpha(RING_FILL_ALPHA * alpha),
                round_caps: true,
                align: StrokeAlign::Center,
            });
        }
        let icon_rect = square_at(sp(geom.icon), m.icon.md * scale);
        ctx.declare(icon_rect)
            .icon(ring.icon, c.text.with_alpha(alpha), Some(m.icon.md * scale))
            .finish();
        let thumb_r = (if ring.active { RING_THUMB_ACTIVE_RADIUS } else { RING_THUMB_RADIUS }) * scale;
        let thumb_rect = square_at(sp(geom.thumb), thumb_r * 2.0);
        ctx.declare(thumb_rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(thumb_r))
            .fill(c.thumb.with_alpha(alpha))
            .border(Border::new(c.text.with_alpha(RING_THUMB_BORDER_ALPHA * alpha), 1.0))
            .finish();
        bounds = bounds.union(icon_rect).union(thumb_rect);
        for step in 0..=RING_HIT_SAMPLES {
            let t = step as f32 / RING_HIT_SAMPLES as f32;
            let sample_r = square_at(sp(arc.point(t)), band_scaled);
            ctx.shaped_hit(
                sample_r,
                ShapeKind::Circle,
                Radii::uniform(sample_r.width * 0.5),
                CursorIcon::Grab,
                (hits.ring)(ring_idx),
            );
        }
        let hit_r = thumb_rect.expand(m.bubble_ring_hit_expand * scale);
        ctx.shaped_hit(
            hit_r,
            ShapeKind::Circle,
            Radii::uniform(hit_r.width * 0.5),
            CursorIcon::Grab,
            (hits.ring)(ring_idx),
        );
    }

    let shape = if matches!(bubble.view.kind, BubbleKind::Layers | BubbleKind::History) {
        ShapeKind::Squircle
    } else {
        ShapeKind::Circle
    };
    let face_class = if bubble.view.selected {
        CapySurface::BubbleFaceSelected
    } else {
        CapySurface::BubbleFace
    };
    let face_style = theme.surface_style(face_class, ctx.tone);
    let face_tint = mul_alpha(theme.state_tint(face_style.tint, state.face, 0.07, 0.14), alpha);
    let (spread, drop_y, shadow_alpha) = if state.lifted {
        (BUBBLE_LIFTED_SPREAD * scale, BUBBLE_LIFTED_DROP * scale, BUBBLE_LIFTED_ALPHA * alpha)
    } else {
        (BUBBLE_SHADOW_SPREAD * scale, BUBBLE_SHADOW_DROP * scale, BUBBLE_SHADOW_ALPHA * alpha)
    };
    let face_shadow = Shadow {
        color: c.shadow.with_alpha(shadow_alpha),
        offset: [0.0, drop_y],
        blur_radius: spread,
    };
    ctx.declare(face_rect)
        .shape(shape)
        .radii(radii)
        .shadow(face_shadow)
        .shadow_cutout(ShadowCutout { rect: face_rect, radii, shape })
        .glass(face_tint, mode)
        .border(face_style.border)
        .finish();
    let face_cursor = if state.lifted { CursorIcon::Grabbing } else { CursorIcon::Grab };
    ctx.shaped_hit(face_rect, shape, radii, face_cursor, hits.face);

    if let Some(stamp) = bubble.view.stamp {
        let sw = (stamp.size[0] * scale).min(fw - 12.0 * scale).max(8.0);
        let sh = (stamp.size[1] * scale).min(fh - 12.0 * scale).max(8.0);
        let [scx, scy] = sp(stamp.center);
        let stamp_rect = Rect::new(scx - sw * 0.5, scy - sh * 0.5, sw, sh);
        let tint = bubble.stamp_color.map_or(c.text.with_alpha(alpha), |v| {
            Color::rgba(v[0], v[1], v[2], v[3] * alpha)
        });
        let el = ctx.declare(stamp_rect).radii(Radii::uniform(sw.min(sh) * 0.5));
        match stamp_texture {
            Some(texture_id) => el.image(texture_id, [0.0, 0.0, 1.0, 1.0], tint),
            None => el.shape(ShapeKind::Circle).fill(tint),
        }
        .finish();
    } else if bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2 {
        let btn_sz = m.bubble_history_btn_size * scale;
        let icon_sz = m.icon.xl * scale;
        for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
            let hc = sp(bubble.history[idx]);
            let hr = square_at(hc, btn_sz);
            let hr_radii = Radii::uniform(btn_sz * 0.5);
            if btn.enabled {
                let half_fill = mul_alpha(
                    theme.state_tint(Color::TRANSPARENT, state.history_halves[idx], 0.07, 0.14),
                    alpha,
                );
                if half_fill.0[3] > 0.0 {
                    ctx.declare(hr)
                        .shape(ShapeKind::Circle)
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
                ShapeKind::Circle,
                hr_radii,
                if state.lifted { CursorIcon::Grabbing } else { CursorIcon::Pointer },
                (hits.history_half)(idx),
            );
        }
    } else if !bubble.view.icon.is_empty() {
        let icon_sz = (m.icon.xl * scale).min(fw - 10.0 * scale).max(m.icon.chevron);
        ctx.declare(square_at([0.0, 0.0], icon_sz))
            .icon(bubble.view.icon, c.text.with_alpha(alpha), Some(icon_sz))
            .finish();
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

    for (bead_idx, (bead, rgba)) in bubble.view.beads.iter().zip(bubble.bead_colors.iter()).enumerate() {
        let p = bead.placement;
        if p.alpha <= 0.01 {
            continue;
        }
        let bead_alpha = p.alpha * alpha;
        let bead_rect = square_at(sp(p.center), p.size * scale);
        let halo_w = (if bead.selected || p.bead == Bead::Foreground {
            BEAD_HALO_SELECTED
        } else {
            BEAD_HALO_STANDARD
        }) * scale;
        let halo_rect = bead_rect.expand(halo_w);
        let halo_radii = Radii::uniform(halo_rect.width * 0.5);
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
        let bead_radii = Radii::uniform(bead_rect.width * 0.5);
        ctx.declare(bead_rect)
            .shape(ShapeKind::Circle)
            .radii(bead_radii)
            .fill(fill)
            .finish();
        bounds = bounds.union(halo_rect);
        ctx.shaped_hit(
            bead_rect,
            ShapeKind::Circle,
            bead_radii,
            CursorIcon::Pointer,
            (hits.bead)(bead_idx),
        );
    }

    if let Some(readout) = &bubble.view.readout {
        let rc = sp(bubble.readout);
        let measured = ctx.measure_text(readout.as_str(), m.typography.body, None);
        let ph = (m.typography.body.line_height + READOUT_PAD_Y * 2.0) * scale;
        let pw = (measured.width + READOUT_PAD_X * 2.0).max(ph) * scale;
        let pill = Rect::new(rc[0] - pw * 0.5, rc[1] - ph * 0.5, pw, ph);
        let pill_style = theme.surface_style(CapySurface::BubbleReadout, ctx.tone);
        ctx.declare(pill)
            .radii(Radii::uniform(ph * 0.5))
            .glass(mul_alpha(pill_style.tint, alpha), mode)
            .border(pill_style.border)
            .finish();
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

    BubblePaintResult { bounds, face_rect, face_radii: radii }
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
        fn fingerprint(&self, _: &()) -> u64 { 1 }
        fn build(&mut self, _: &(), out: &mut PaintCtx<'_, u32, u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, u32, u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new();
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, u32, u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0);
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

    #[test]
    fn bubble_paints_curved_ring_arc_halo_cutout_shadow_beads_and_tnum_readout() {
        let theme = CapyTheme::dark_default();
        let bubble = sample_bubble();
        let state = BubbleVisualState {
            face: Interaction::default(),
            history_halves: [Interaction::default(); 2],
            lifted: false,
            homing: false,
            apply_lift_scale: true,
        };
        let (res, cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                None,
                state,
                GlassMode::StillContentBlur,
                BubbleHitOut {
                    face: 1,
                    history_half: Box::new(|i| 10 + i as u32),
                    ring: Box::new(|i| 20 + i as u32),
                    bead: Box::new(|i| 30 + i as u32),
                },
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
    fn bubble_homing_and_lifted_apply_exact_scale_alpha_and_shadow() {
        let theme = CapyTheme::dark_default();
        let bubble = sample_bubble();
        let homing_state = BubbleVisualState {
            face: Interaction::default(),
            history_halves: [Interaction::default(); 2],
            lifted: false,
            homing: true,
            apply_lift_scale: true,
        };
        let (homing_res, homing_cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                None,
                homing_state,
                GlassMode::MovingOwnsBlur,
                BubbleHitOut {
                    face: 1,
                    history_half: Box::new(|i| 10 + i as u32),
                    ring: Box::new(|i| 20 + i as u32),
                    bead: Box::new(|i| 30 + i as u32),
                },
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
            apply_lift_scale: true,
        };
        let (lifted_res, lifted_cmds) = capture([240.0, 240.0], |ctx| {
            paint_bubble(
                ctx,
                &theme,
                &bubble,
                None,
                lifted_state,
                GlassMode::MovingOwnsBlur,
                BubbleHitOut {
                    face: 1,
                    history_half: Box::new(|i| 10 + i as u32),
                    ring: Box::new(|i| 20 + i as u32),
                    bead: Box::new(|i| 30 + i as u32),
                },
            )
        });
        assert!((lifted_res.face_rect.width - 56.0 * BUBBLE_LIFTED_SCALE).abs() < 0.05);
        assert!(lifted_cmds.iter().any(|c| matches!(
            *c,
            DrawCmd::ShadowSdf { blur_radius, color, .. }
                if (blur_radius - BUBBLE_LIFTED_SPREAD * BUBBLE_LIFTED_SCALE).abs() < 0.05
                    && (color[3] - BUBBLE_LIFTED_ALPHA).abs() < 0.01
        )));
    }
}
