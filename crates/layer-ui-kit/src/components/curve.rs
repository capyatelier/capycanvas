use ctk::text_edit::{KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP, KeyPress};
use ctk::{Border, PaintCtx, PointerPhase};
use ctk_scene::{Edges, PolylineVertex, Rect, ShapeKind, StrokeAlign};
use layer_ui::{ContactPhase, CurveEditorAction, CurveEditorView};

use crate::CapyTheme;
use crate::components::form::FormEvent;

pub(crate) const CURVE_GRID_ALPHA: f32 = 0.20;
pub(crate) const CURVE_POLYGON_ALPHA: f32 = 0.35;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CurveTapState { first: (u64, usize), pending: (u64, usize) }

fn circle_rect(cx: f32, cy: f32, radius: f32) -> Rect { Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0) }
fn plot_point(plot: Rect, pos: [f32; 2]) -> [f32; 2] { [pos[0] - plot.x, pos[1] - plot.y] }

pub fn curve_contact(rect: Rect, inset: f32, epoch: u64, phase: ContactPhase, pos: [f32; 2], pick_radius: Option<f32>) -> CurveEditorAction {
    let plot = rect.inset(Edges::all(inset));
    CurveEditorAction::Contact { epoch, phase, point: plot_point(plot, pos), extent: [plot.width.max(1.0), plot.height.max(1.0)], pick_radius, contact: None }
}

pub fn curve_remove(rect: Rect, inset: f32, epoch: u64, pos: [f32; 2], point_count: Option<usize>, first_point: Option<[f32; 2]>, pick_radius: Option<f32>) -> CurveEditorAction {
    let plot = rect.inset(Edges::all(inset));
    CurveEditorAction::RemoveAt {
        epoch, point: plot_point(plot, pos), extent: [plot.width.max(1.0), plot.height.max(1.0)],
        point_count, first_point: first_point.map(|p| plot_point(plot, p)), pick_radius, contact: None,
    }
}

pub fn curve_key(epoch: u64, key: &KeyPress) -> Option<[CurveEditorAction; 2]> {
    if !matches!(key.keysym, KEYSYM_LEFT | KEYSYM_RIGHT | KEYSYM_UP | KEYSYM_DOWN | KEYSYM_DELETE | KEYSYM_BACKSPACE) { return None; }
    let key_event = key.name()?.name;
    let modifiers = layer_ui::Modifiers { command: key.modifiers.primary(), shift: key.modifiers.shift, alt: key.modifiers.alt };
    Some([true, false].map(|pressed| CurveEditorAction::Key { epoch, key_event: key_event.clone(), pressed, repeat: false, modifiers }))
}

pub fn curve_form_actions<I>(view: &CurveEditorView, event: &FormEvent<I>, tap: &mut CurveTapState) -> Vec<CurveEditorAction> {
    let (inset, epoch) = (view.controls.inset, view.controls.epoch);
    match *event {
        FormEvent::Contact { phase, point, start, rect, source, secondary, double_first, .. } => {
            if secondary {
                return if phase == PointerPhase::Down {
                    vec![curve_remove(rect, inset, epoch, point, None, None, Some(layer_ui::CURVE_PICK_RADIUS_PRECISE))]
                } else {
                    Vec::new()
                };
            }
            let radius = crate::pointer_kind(source).map(layer_ui::curve_pick_radius);
            let contact_phase = match phase {
                PointerPhase::Down => {
                    if let Some(first) = double_first && tap.first.0 == epoch {
                        let prev_count = tap.first.1;
                        tap.first = (epoch, view.points.len());
                        return vec![curve_remove(rect, inset, epoch, point, Some(prev_count), Some(first), radius)];
                    }
                    tap.pending = (epoch, view.points.len());
                    ContactPhase::Down
                }
                PointerPhase::Move => ContactPhase::Move,
                PointerPhase::Up => {
                    if let Some(first) = double_first && tap.first.0 == epoch {
                        let prev_count = tap.first.1;
                        tap.first = tap.pending;
                        return vec![curve_remove(rect, inset, epoch, start, Some(prev_count), Some(first), radius)];
                    }
                    tap.first = tap.pending;
                    ContactPhase::Up
                }
                PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
            };
            vec![curve_contact(rect, inset, epoch, contact_phase, point, radius)]
        }
        FormEvent::Key { ref key, .. } => curve_key(epoch, key).map_or_else(Vec::new, Vec::from),
        _ => Vec::new(),
    }
}

pub struct CurveEditor<'a> {
    pub view: &'a CurveEditorView,
    pub white: Option<f32>,
    pub disabled: bool,
    pub directions: Option<CurveDirections>,
    pub histogram: &'a [(usize, Vec<f32>)],
}

pub(crate) fn paint_histogram_series<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    series: &[(usize, Vec<f32>)],
    disabled: bool,
) {
    let alpha = if disabled { 0.16 } else if theme.palette.dark { 0.36 } else { 0.32 };
    for (channel, bins) in series {
        if bins.len() >= 2 && bins.iter().any(|&h| h > 0.0) {
            ctx.step_area(rect, bins.clone(), theme.palette.histogram_colors[(*channel).min(3)].with_alpha(alpha));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CurveDirections {
    pub input: Option<[f32; 2]>,
    pub adjusted: Option<[f32; 2]>,
}

impl CurveDirections {
    fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
        let c = &theme.palette;
        let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let radius = rect.width.min(rect.height) * 0.5 - 5.0;
        ctx.declare(circle_rect(center[0], center[1], radius)).circle()
            .stroke(c.text.with_alpha(0.18), 1.0, 0.0, StrokeAlign::Center).finish();
        for (vector, color, width) in [(self.input, c.text.with_alpha(0.55), 1.5), (self.adjusted, c.calibration_curve, 2.5)] {
            let Some([x, y]) = vector else { continue };
            let tip = [center[0] + x * radius, center[1] + y * radius];
            ctx.polyline(vec![PolylineVertex::new(center, width, color.0), PolylineVertex::new(tip, width, color.0)], false);
            let length = (x * radius).hypot(y * radius);
            if length > 3.0 {
                let (ux, uy) = (x * radius / length, y * radius / length);
                let head = |side: f32| PolylineVertex::new([tip[0] - ux * 6.0 - uy * 3.0 * side, tip[1] - uy * 6.0 + ux * 3.0 * side], width, color.0);
                ctx.polyline(vec![head(1.0), PolylineVertex::new(tip, width, color.0), head(-1.0)], false);
            }
        }
    }
}

impl CurveEditor<'_> {
    pub fn plot(&self, rect: Rect) -> Rect { rect.inset(Edges::all(self.view.controls.inset)) }

    pub fn height(&self, width: f32, square: bool) -> f32 {
        if square { width.min(CurveEditorView::MINIMUM[1] * 1.6) } else { (width * 0.5).max(CurveEditorView::MINIMUM[1]) }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
        let view = self.view;
        let c = &theme.palette;
        let m = &theme.metrics;
        ctx.declare(rect)
            .fill(c.native_control_fill)
            .radius(m.radius.sm)
            .shape(ShapeKind::Squircle)
            .border(Border::new(c.border, 1.0))
            .finish();
        let inner = self.plot(rect);
        if inner.width < 8.0 || inner.height < 8.0 {
            return;
        }
        paint_histogram_series(ctx, theme, inner, self.histogram, self.disabled);
        let to_xy = |[gx, gy]: [f32; 2]| {
            [
                inner.x + gx.clamp(0.0, 1.0) * inner.width,
                inner.y + (1.0 - gy.clamp(0.0, 1.0)) * inner.height,
            ]
        };
        let grid = c.text.with_alpha(CURVE_GRID_ALPHA);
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
            let poly_col = c.text.with_alpha(CURVE_POLYGON_ALPHA).0;
            let verts: Vec<_> = view.points.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.0, poly_col)).collect();
            ctx.polyline(verts, false);
        }
        let curve_src: &[[f32; 2]] = if view.plot.len() >= 2 { &view.plot } else { &view.points };
        if curve_src.len() >= 2 {
            let stroke = if self.disabled { c.secondary_text.with_alpha(0.5) } else { c.text };
            let verts: Vec<_> = curve_src.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.5, stroke.0)).collect();
            ctx.polyline(verts, false);
        }
        if let Some(marker) = view.marker {
            let pos = to_xy(marker);
            ctx.declare(circle_rect(pos[0], pos[1], 5.0)).circle().stroke(c.text.with_alpha(0.8), 1.5, 0.0, StrokeAlign::Center).finish();
        }
        if let Some(directions) = self.directions { directions.paint(ctx, theme, inner); }
        let handle_stroke = if self.disabled { c.secondary_text.with_alpha(0.5) } else { c.text };
        for (idx, &p) in view.points.iter().enumerate() {
            let pos = to_xy(p);
            if view.controls.selected == Some(idx) && !self.disabled {
                let sr = 6.0;
                ctx.declare(circle_rect(pos[0], pos[1], sr))
                    .circle()
                    .stroke(c.accent, 1.5, 0.0, StrokeAlign::Center)
                    .finish();
            }
            let hr = 3.5;
            ctx.declare(circle_rect(pos[0], pos[1], hr))
                .circle()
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
        let Some(CurveEditorAction::Contact { point, extent, epoch, pick_radius, .. }) =
            Some(curve_contact(Rect::new(10.0, 20.0, 116.0, 116.0), 8.0, 3, ContactPhase::Down, [68.0, 53.0], Some(16.0)))
            else { unreachable!() };
        assert_eq!((point, extent, epoch, pick_radius), ([50.0, 25.0], [100.0, 100.0], 3, Some(16.0)));
        let removed = curve_remove(Rect::new(10.0, 20.0, 116.0, 116.0), 8.0, 3, [68.0, 53.0], Some(4), Some([60.0, 53.0]), Some(16.0));
        assert_eq!(removed, CurveEditorAction::RemoveAt {
            epoch: 3, point: [50.0, 25.0], extent: [100.0, 100.0], point_count: Some(4), first_point: Some([42.0, 25.0]), pick_radius: Some(16.0), contact: None,
        });
    }

    #[test]
    fn arrow_and_delete_keys_press_and_release_the_shared_curve_key() {
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: ctk::text_edit::KeyModifiers { shift: true, ..Default::default() } };
        let [down, up] = curve_key(5, &key(KEYSYM_LEFT)).unwrap();
        assert!(matches!(down, CurveEditorAction::Key { epoch: 5, ref key_event, pressed: true, modifiers, .. } if key_event == "ArrowLeft" && modifiers.shift));
        assert!(matches!(up, CurveEditorAction::Key { pressed: false, .. }));
        assert!(matches!(curve_key(5, &key(KEYSYM_DELETE)), Some([CurveEditorAction::Key { ref key_event, .. }, _]) if key_event == "Delete"));
        assert!(curve_key(5, &key(0x61)).is_none());
    }
}
