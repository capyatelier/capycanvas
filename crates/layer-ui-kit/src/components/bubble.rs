use ctk::{Border, GlassArcSpec, Interaction, PaintCtx, RingArcSpec, SurfaceCatalog};
use ctk_scene::{Color, CursorIcon, GlassMode, Radii, Rect, ShapeKind, StrokeAlign, TextAlign};
use layer_ui::{BubbleKind, BubblePresentation};

use crate::theme::{CapySurface, CapyTheme};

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
    lifted: bool,
    mode: GlassMode,
    face_state: Interaction,
    mut hits: BubbleHitOut<T>,
) -> BubblePaintResult {
    let m = &theme.metrics;
    let c = &theme.palette;
    let [fw, fh] = bubble.view.face;
    let (face_rect, radii) = bubble_face(bubble, theme);
    let mut bounds = face_rect;
    let halo_style = theme.surface_style(CapySurface::BubbleHalo, ctx.tone);

    if bubble.view.rings.is_empty()
        && let Some(halo_diam) = bubble.view.halo
    {
        let halo_rect = Rect::new(-halo_diam * 0.5, -halo_diam * 0.5, halo_diam, halo_diam);
        bounds = bounds.union(halo_rect);
        ctx.declare(halo_rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(halo_diam * 0.5))
            .glass(halo_style.tint, GlassMode::MovingOwnsBlur)
            .border(halo_style.border)
            .finish();
    }

    for (ring_idx, (ring, geom)) in bubble.view.rings.iter().zip(bubble.rings.iter()).enumerate() {
        let start_rad = ring.arc.start.to_radians();
        let sweep_rad = ring.arc.sweep.to_radians();
        let outer = ring.arc.radius + ring.arc.band * 0.5;
        bounds = bounds.union(Rect::new(-outer, -outer, outer * 2.0, outer * 2.0));
        ctx.glass_arc(GlassArcSpec {
            center: [0.0, 0.0],
            radius: ring.arc.radius,
            start_angle: start_rad,
            sweep_angle: sweep_rad,
            thickness: ring.arc.band,
            tint: halo_style.tint,
            mode: GlassMode::MovingOwnsBlur,
            round_caps: true,
            align: StrokeAlign::Center,
        });
        let active_sweep = sweep_rad * ring.fill.clamp(0.0, 1.0);
        if active_sweep.abs() > 1e-3 {
            let arc_col = if ring.active { c.accent } else { c.text.with_alpha(0.35) };
            ctx.ring_arc(RingArcSpec {
                center: [0.0, 0.0],
                radius: ring.arc.radius,
                start_angle: start_rad,
                sweep_angle: active_sweep,
                thickness: (ring.arc.band * 0.45).max(3.0),
                color: arc_col,
                round_caps: true,
                align: StrokeAlign::Center,
            });
        }
        let icon_rect = square_at(geom.icon, m.icon.md);
        let col = if ring.active { c.accent } else { c.text };
        ctx.declare(icon_rect).icon(ring.icon, col, None).finish();
        let thumb_r = m.bubble_ring_thumb_radius;
        let thumb_rect = square_at(geom.thumb, thumb_r * 2.0);
        ctx.declare(thumb_rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(thumb_r))
            .fill(col)
            .border(theme.std_border(c.border))
            .finish();
        bounds = bounds.union(icon_rect).union(thumb_rect);
        let hit_r = thumb_rect.expand(m.bubble_ring_hit_expand);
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
    let face_tint = theme.state_tint(face_style.tint, face_state, 0.07, 0.14);
    ctx.declare(face_rect)
        .shape(shape)
        .radii(radii)
        .shadow(theme.shadow(lifted))
        .glass(face_tint, mode)
        .border(face_style.border)
        .finish();
    let face_cursor = if lifted { CursorIcon::Grabbing } else { CursorIcon::Grab };
    ctx.shaped_hit(face_rect, shape, radii, face_cursor, hits.face);

    if let Some(stamp) = bubble.view.stamp {
        let (sw, sh) = (stamp.size[0].min(fw - 12.0).max(8.0), stamp.size[1].min(fh - 12.0).max(8.0));
        let stamp_rect = Rect::new(stamp.center[0] - sw * 0.5, stamp.center[1] - sh * 0.5, sw, sh);
        let tint = bubble.stamp_color.map_or(c.text, Color);
        let el = ctx.declare(stamp_rect).radii(Radii::uniform(sw.min(sh) * 0.5));
        match stamp_texture {
            Some(texture_id) => el.image(texture_id, [0.0, 0.0, 1.0, 1.0], tint),
            None => el.shape(ShapeKind::Circle).fill(tint),
        }
        .finish();
    } else if bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2 {
        let (btn_sz, icon_sz) = (m.bubble_history_btn_size, m.icon.xl);
        for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
            let hc = bubble.history[idx];
            let tint = if btn.enabled { c.text } else { c.secondary_text.with_alpha(0.4) };
            ctx.declare(square_at(hc, icon_sz)).icon(btn.icon, tint, None).finish();
            let hr = square_at(hc, btn_sz);
            ctx.shaped_hit(
                hr,
                ShapeKind::Circle,
                Radii::uniform(btn_sz * 0.5),
                CursorIcon::Pointer,
                (hits.history_half)(idx),
            );
        }
    } else if !bubble.view.icon.is_empty() {
        let icon_sz = m.icon_bubble.min(fw - 12.0).max(m.icon.chevron);
        let tint = if bubble.view.enabled { c.text } else { c.secondary_text.with_alpha(0.4) };
        ctx.declare(square_at([0.0, 0.0], icon_sz)).icon(bubble.view.icon, tint, None).finish();
    }

    for (bead_idx, (bead, rgba)) in bubble.view.beads.iter().zip(bubble.bead_colors.iter()).enumerate() {
        let p = bead.placement;
        if p.alpha <= 0.01 {
            continue;
        }
        let r = square_at(p.center, p.size);
        let fill = rgba.map_or(
            c.control_fill.with_alpha(p.alpha),
            |v| Color([v[0], v[1], v[2], v[3] * p.alpha]),
        );
        let border = if bead.selected {
            Border::new(c.accent, m.border.thumb)
        } else {
            theme.std_border(c.border)
        };
        let bead_radii = Radii::uniform(p.size * 0.5);
        ctx.declare(r)
            .shape(ShapeKind::Circle)
            .radii(bead_radii)
            .fill(fill)
            .border(border)
            .finish();
        bounds = bounds.union(r);
        ctx.shaped_hit(r, ShapeKind::Circle, bead_radii, CursorIcon::Pointer, (hits.bead)(bead_idx));
    }

    if let Some(readout) = &bubble.view.readout {
        let rc = bubble.readout;
        let (pw, ph) = (m.bubble_readout_width, m.bubble_readout_height);
        let pill = Rect::new(rc[0] - pw * 0.5, rc[1] - ph * 0.5, pw, ph);
        let pill_style = theme.surface_style(CapySurface::BubbleReadout, ctx.tone);
        ctx.declare(pill)
            .radii(Radii::uniform(ph * 0.5))
            .fill(pill_style.tint)
            .border(pill_style.border)
            .finish();
        let text_rect = Rect::new(
            pill.x + m.spacing.md,
            pill.y + (pill.height - m.typography.body.line_height) * 0.5,
            pill.width - m.spacing.md * 2.0,
            m.typography.body.line_height,
        );
        ctx.declare(text_rect)
            .text(readout.as_str(), m.typography.body, c.text, TextAlign::Center)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
        bounds = bounds.union(pill);
    }

    BubblePaintResult { bounds, face_rect, face_radii: radii }
}
