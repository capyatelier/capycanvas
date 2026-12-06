use ctk::{Border, PaintCtx};
use ctk_scene::{Edges, PolylineVertex, Rect, ShapeKind, StrokeAlign};
use layer_ui::{ContactPhase, CurveEditorAction, CurveEditorView};

use crate::CapyTheme;

fn circle_rect(cx: f32, cy: f32, radius: f32) -> Rect { Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0) }

pub fn curve_contact(rect: Rect, inset: f32, epoch: u64, phase: ContactPhase, pos: [f32; 2]) -> CurveEditorAction {
    let plot = rect.inset(Edges::all(inset));
    CurveEditorAction::Contact { epoch, phase, point: [pos[0] - plot.x, pos[1] - plot.y], extent: [plot.width.max(1.0), plot.height.max(1.0)] }
}

pub struct CurveEditor<'a> {
    pub view: &'a CurveEditorView,
    pub white: Option<f32>,
    pub disabled: bool,
}

impl CurveEditor<'_> {
    pub fn plot(&self, rect: Rect) -> Rect { rect.inset(Edges::all(self.view.controls.inset)) }

    pub fn height(&self, width: f32, square: bool) -> f32 {
        if square { width.min(CurveEditorView::MINIMUM[1] * 1.6) } else { (width * 0.5).max(CurveEditorView::MINIMUM[1]) }
    }

    pub fn contact(&self, rect: Rect, phase: ContactPhase, pos: [f32; 2]) -> CurveEditorAction {
        curve_contact(rect, self.view.controls.inset, self.view.controls.epoch, phase, pos)
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
        let view = self.view;
        let c = &theme.palette;
        let m = &theme.metrics;
        ctx.declare(rect)
            .fill(c.surface_subtle)
            .radius(m.radius.sm)
            .shape(ShapeKind::Squircle)
            .border(Border::new(c.border, 1.0))
            .finish();
        let inner = self.plot(rect);
        if inner.width < 8.0 || inner.height < 8.0 {
            return;
        }
        let to_xy = |[gx, gy]: [f32; 2]| {
            [
                inner.x + gx.clamp(0.0, 1.0) * inner.width,
                inner.y + (1.0 - gy.clamp(0.0, 1.0)) * inner.height,
            ]
        };
        let grid = c.text.with_alpha(0.08);
        for step in 1..4 {
            let f = step as f32 * 0.25;
            ctx.declare(Rect::new(inner.x + inner.width * f, inner.y, 1.0, inner.height))
                .fill(grid)
                .finish();
            ctx.declare(Rect::new(inner.x, inner.y + inner.height * f, inner.width, 1.0))
                .fill(grid)
                .finish();
        }
        let diag = c.text.with_alpha(0.18).0;
        ctx.polyline(
            vec![PolylineVertex::new(to_xy([0.0, 0.0]), 1.0, diag), PolylineVertex::new(to_xy([1.0, 1.0]), 1.0, diag)],
            false,
        );
        if let Some(white) = self.white.filter(|w| w.is_finite() && *w > 0.0 && *w < 1.0) {
            let wc = c.text.with_alpha(0.28).0;
            ctx.polyline(vec![PolylineVertex::new(to_xy([white, 1.0]), 1.0, wc), PolylineVertex::new(to_xy([white, 0.0]), 1.0, wc)], false);
            ctx.polyline(vec![PolylineVertex::new(to_xy([0.0, white]), 1.0, wc), PolylineVertex::new(to_xy([1.0, white]), 1.0, wc)], false);
        }
        if view.controls.control_polygon && view.points.len() >= 2 {
            let poly_col = c.text.with_alpha(0.25).0;
            let verts: Vec<_> = view.points.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.0, poly_col)).collect();
            ctx.polyline(verts, false);
        }
        let curve_src: &[[f32; 2]] = if view.plot.len() >= 2 { &view.plot } else { &view.points };
        if curve_src.len() >= 2 {
            let stroke = if self.disabled { c.secondary_text.with_alpha(0.5) } else { c.accent };
            let verts: Vec<_> = curve_src.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.5, stroke.0)).collect();
            ctx.polyline(verts, false);
        }
        if let Some(marker) = view.marker {
            let pos = to_xy(marker);
            ctx.declare(circle_rect(pos[0], pos[1], 5.0)).shape(ShapeKind::Circle).radius(5.0).stroke(c.text.with_alpha(0.8), 1.5, 0.0, StrokeAlign::Center).finish();
        }
        let handle_stroke = if self.disabled { c.secondary_text.with_alpha(0.5) } else { c.text };
        for (idx, &p) in view.points.iter().enumerate() {
            let pos = to_xy(p);
            if view.controls.selected == Some(idx) && !self.disabled {
                let sr = 6.0;
                ctx.declare(circle_rect(pos[0], pos[1], sr))
                    .shape(ShapeKind::Circle)
                    .radius(sr)
                    .stroke(c.accent, 1.5, 0.0, StrokeAlign::Center)
                    .finish();
            }
            let hr = 3.5;
            ctx.declare(circle_rect(pos[0], pos[1], hr))
                .shape(ShapeKind::Circle)
                .radius(hr)
                .fill(c.panel_opaque)
                .border(Border::new(handle_stroke, 1.5))
                .finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contacts_map_into_the_painted_plot_inside_the_inset() {
        let Some(CurveEditorAction::Contact { point, extent, epoch, .. }) = Some(curve_contact(Rect::new(10.0, 20.0, 116.0, 116.0), 8.0, 3, ContactPhase::Down, [68.0, 53.0]))
            else { unreachable!() };
        assert_eq!((point, extent, epoch), ([50.0, 25.0], [100.0, 100.0], 3));
    }
}
