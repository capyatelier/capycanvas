use std::cell::Cell;

use ctk::{Border, PaintCtx, TypeStyle};
use ctk_scene::{Color, IconId, PolylineVertex, Radii, Rect, ShapeKind, TextAlign};
use layer_core::color::hdr::SdrRendition;
use layer_ui::{ColorState, Localizer, MessageId, Panel, QuickMenuOpener, SavedColor};

use super::charts::{ColorWheelHold, paint_color_wheel, paint_palette_swatch_tile};
use crate::theme::{CapyTheme, linear_srgb_from_rgb_color};

#[derive(Clone, Copy)]
pub struct QuickMenuVisuals<'a> {
    pub colors: &'a ColorState,
    pub headroom: f32,
    pub rendition: SdrRendition,
    pub palette: &'a [SavedColor],
    pub loc: &'a Localizer,
    pub highlights: Option<&'a Cell<u64>>,
}

const DEFAULT_SWATCHES: [u32; 15] = [
    0x26394a, 0x3a5a69, 0x5b8385, 0x93aba3, 0xc5cbb5, 0x4a2b33, 0x7a413d, 0xc0674a,
    0xd9966b, 0xeab884, 0x2e3832, 0x4d5d43, 0x6f8b5b, 0xa1ad75, 0xc7c795,
];
const DAY: [u32; 4] = [0xa9cfe3, 0xf6d27a, 0x5d7f95, 0x6f8f5a];
const WARM: [u32; 4] = [0xf0b98a, 0xfff0b8, 0xa0563f, 0x6e4a3c];
const GRAY: [u32; 4] = [0xc6c6c6, 0xefefef, 0x7c7c7c, 0x555555];
const PEAKS: [(f32, f32); 5] = [(0.0, 0.28), (0.31, 0.66), (0.53, 0.36), (0.73, 0.54), (1.0, 0.22)];

fn hex(v: u32, a: f32) -> Color {
    crate::color_from_hex(layer_color::HexColor([((v >> 16) & 0xff) as u8, ((v >> 8) & 0xff) as u8, (v & 0xff) as u8]), a)
}

pub(super) fn fit_box(rect: Rect, rw: f32, rh: f32) -> (f32, f32, f32) {
    let s = (rect.width / rw).min(rect.height / rh).max(0.01);
    (rect.x + (rect.width - rw * s) * 0.5, rect.y + (rect.height - rh * s) * 0.5, s)
}

fn bar<T, O>(ctx: &mut PaintCtx<'_, T, O>, r: Rect, rad: f32, fill: Color) {
    ctx.declare(r).radius(rad).fill(fill).finish();
}

fn circle<T, O>(ctx: &mut PaintCtx<'_, T, O>, cx: f32, cy: f32, rad: f32, fill: Color) {
    ctx.declare(Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0)).circle().fill(fill).finish();
}

fn icon<T, O>(ctx: &mut PaintCtx<'_, T, O>, r: Rect, name: &'static str, ink: Color, sz: f32) {
    ctx.declare(r).icon_id(IconId::from_static(name), ink, Some(sz)).finish();
}

fn sample_area<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, color: Color, f: impl Fn(f32) -> f32) {
    let n = (rect.width * 2.0).ceil().clamp(24.0, 256.0) as usize;
    let heights: Vec<f32> = (0..n).map(|i| f((i as f32 + 0.5) / n as f32).clamp(0.0, 1.0)).collect();
    ctx.step_area(rect, heights, color);
}

fn piecewise_linear(t: f32, pts: &[(f32, f32)]) -> f32 {
    for w in pts.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-5);
            return w[0].1 + (w[1].1 - w[0].1) * ((t - w[0].0) / span).clamp(0.0, 1.0);
        }
    }
    pts.last().map_or(0.0, |p| p.1)
}

fn ground_curve(t: f32) -> f32 {
    0.22 + 0.08 * (std::f32::consts::PI * (t * 0.85 + 0.08)).sin()
}

fn stroke_wave<T, O>(ctx: &mut PaintCtx<'_, T, O>, (ox, oy, s): (f32, f32, f32), x: f32, y: f32, w: f32, thick: f32, ink: Color) {
    let verts: Vec<_> = (0..=18).map(|i| {
        let k = i as f32 / 18.0;
        let px = ox + (x + w * k) * s;
        let py = oy + (y + 3.4 * (std::f32::consts::PI * k * 1.12).cos()) * s;
        let width = (thick * (std::f32::consts::PI * k.powf(0.8)).sin().max(0.0).powf(0.9) * s).max(0.6);
        PolylineVertex::new([px, py], width, ink.0)
    }).collect();
    ctx.polyline(verts, false);
}

fn paint_landscape<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, c: [u32; 4], rad: f32) {
    ctx.with_clip(rect, Radii::uniform(rad), |ctx| {
        ctx.declare(rect).fill(hex(c[0], 1.0)).finish();
        let sr = rect.width * 0.10;
        circle(ctx, rect.x + rect.width * 0.72, rect.y + rect.height * 0.30, sr, hex(c[1], 1.0));
        sample_area(ctx, rect, hex(c[2], 1.0), |t| piecewise_linear(t, &PEAKS));
        sample_area(ctx, rect, hex(c[3], 1.0), ground_curve);
    });
}

fn paint_word_rows<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, (ox, oy, s): (f32, f32, f32), rows: [(&'static str, &str); 3]) {
    let c = &theme.palette;
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);
    bar(ctx, r(10.0, 5.5, 88.0, 18.0), 6.0 * s, c.selection);
    let ts = TypeStyle { size: (11.5 * s).max(6.0), line_height: (14.0 * s).max(7.0), weight: 600.0 };
    for (i, (ic, word)) in rows.into_iter().enumerate() {
        let y = 8.5 + i as f32 * 18.5;
        icon(ctx, r(17.0, y, 12.0, 12.0), ic, c.text, 12.0 * s);
        ctx.declare(r(35.0, y - 0.8, 60.0, 14.0)).text(word, ts, c.text, TextAlign::Start).max_lines(Some(1)).finish();
    }
}

pub(super) fn paint_panel_drawing<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, panel: Panel, visuals: QuickMenuVisuals<'_>,
) {
    if rect.is_empty() { return; }
    let c = &theme.palette;
    let fit @ (ox, oy, s) = fit_box(rect, 108.0, 66.0);
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);
    let (soft, track, btn, loc) = (c.secondary_text.with_alpha(0.68), if c.dark { c.surround } else { Color::WHITE }, c.native_control_fill, visuals.loc);
    match panel {
        Panel::Color => {
            let side = (s * 66.0).min(120.0).min(rect.width.min(rect.height)).max(8.0);
            let wheel = Rect::new(rect.x + (rect.width - side) * 0.5, rect.y + (rect.height - side) * 0.5, side, side);
            let _ = paint_color_wheel(ctx, theme, wheel, visuals.colors, visuals.headroom, visuals.rendition, ColorWheelHold { key: 0, hold: None });
        }
        Panel::Palettes => {
            let inset = theme.metrics.drawer.palette_tile_inset;
            let (sw, gap) = (17.2, 4.3);
            let (bx, by) = ((108.0 - (5.0 * sw + 4.0 * gap)) * 0.5, (66.0 - (3.0 * sw + 2.0 * gap)) * 0.5);
            for (i, &fallback) in DEFAULT_SWATCHES.iter().enumerate() {
                let cell = r(bx + (i % 5) as f32 * (sw + gap), by + (i / 5) as f32 * (sw + gap), sw, sw);
                if let Some(swatch) = visuals.palette.get(i) {
                    paint_palette_swatch_tile(ctx, theme, cell.expand(inset), Some(linear_srgb_from_rgb_color(swatch.color)), visuals.headroom, visuals.rendition, false, ctk::Interaction::default());
                } else {
                    ctx.declare(cell).radius(4.5 * s).shape(ShapeKind::Squircle).fill(hex(fallback, 1.0)).finish();
                }
            }
        }
        Panel::Sizes => {
            let radii = [1.0, 1.5, 2.1, 2.8, 3.5, 4.1, 4.6, 5.1, 5.6, 6.1, 6.5, 6.9, 7.3, 7.7, 8.1];
            for (i, rad) in radii.into_iter().enumerate() {
                let (cx, cy) = (17.0 + (i % 5) as f32 * 18.5, [13.0, 30.5, 50.5][i / 5]);
                circle(ctx, ox + cx * s, oy + cy * s, rad * s, c.text);
            }
        }
        Panel::ToolSettings => for (k, (lw, fw)) in [(26.0, 34.0), (20.0, 58.0), (32.0, 46.0)].into_iter().enumerate() {
            let y = 9.0 + k as f32 * 18.0;
            bar(ctx, r(12.0, y, lw, 4.0), 2.0 * s, soft);
            bar(ctx, r(84.0, y, 12.0, 4.0), 2.0 * s, soft);
            bar(ctx, r(12.0, y + 8.5, 84.0, 4.0), 2.0 * s, track);
            bar(ctx, r(12.0, y + 8.5, fw, 4.0), 2.0 * s, c.text);
        }
        Panel::BrushSets => paint_word_rows(ctx, theme, fit, [
            ("layer-pencil-symbolic", &loc.text(MessageId::TOOL_GROUP_PENCIL)),
            ("layer-pen-symbolic", &loc.text(MessageId::TOOL_GROUP_PEN)),
            ("layer-ink-symbolic", &loc.text(MessageId::TOOL_GROUP_INK)),
        ]),
        Panel::Brushes => {
            bar(ctx, r(10.0, 5.0, 42.0, 15.0), 5.0 * s, c.selection);
            icon(ctx, r(14.5, 7.5, 10.0, 10.0), "layer-pencil-symbolic", c.text, 10.0 * s);
            bar(ctx, r(29.0, 10.5, 17.0, 4.0), 2.0 * s, c.text);
            icon(ctx, r(61.0, 7.5, 10.0, 10.0), "layer-charcoal-symbolic", c.text, 10.0 * s);
            bar(ctx, r(75.5, 10.5, 18.0, 4.0), 2.0 * s, soft);
            bar(ctx, r(10.0, 24.5, 88.0, 18.0), 6.0 * s, c.selection);
            stroke_wave(ctx, fit, 20.0, 33.5, 68.0, 2.6, c.text);
            stroke_wave(ctx, fit, 20.0, 53.0, 68.0, 6.0, c.text);
        }
        Panel::Tools => {
            bar(ctx, r(10.0, 5.5, 88.0, 18.0), 6.0 * s, c.selection);
            for (i, t) in [2.2, 4.6, 8.0].into_iter().enumerate() { stroke_wave(ctx, fit, 20.0, 14.5 + i as f32 * 18.5, 68.0, t, c.text); }
        }
        Panel::SculptSets => paint_word_rows(ctx, theme, fit, [
            ("layer-blend-symbolic", &loc.text(MessageId::TOOL_GROUP_BLEND)),
            ("layer-liquify-symbolic", &loc.text(MessageId::TOOL_GROUP_LIQUIFY)),
            ("layer-heal-symbolic", &loc.text(MessageId::TOOL_GROUP_RETOUCH)),
        ]),
        Panel::Layers => {
            bar(ctx, r(8.0, 4.5, 92.0, 19.0), 6.0 * s, c.selection);
            for (i, nw) in [32.0, 24.0, 28.0].into_iter().enumerate() {
                let y = i as f32 * 19.0;
                icon(ctx, r(14.0, 8.5 + y, 11.0, 11.0), "layer-eye-symbolic", c.text, 11.0 * s);
                let thumb = r(31.0, 6.5 + y, 22.0, 15.0);
                ctx.with_clip(thumb, Radii::uniform(3.5 * s), |ctx| {
                    ctx.declare(thumb).fill(Color::WHITE).finish();
                    match i {
                        0 => circle(ctx, ox + 45.65 * s, oy + 11.35 * s, 2.95 * s, hex(0xe9b44c, 1.0)),
                        1 => sample_area(ctx, thumb, hex(0x5d7f95, 1.0), |t| piecewise_linear(t, &PEAKS)),
                        _ => sample_area(ctx, thumb, hex(0x6f8f5a, 1.0), |t| 0.34 + 0.14 * (std::f32::consts::PI * (t * 0.9 + 0.08)).sin()),
                    }
                });
                bar(ctx, r(60.0, 12.0 + y, nw, 4.0), 2.0 * s, if i == 0 { c.text } else { soft });
            }
        }
        Panel::Properties => {
            bar(ctx, r(12.0, 12.0, 24.0, 4.0), 2.0 * s, soft);
            bar(ctx, r(48.0, 12.0, 48.0, 4.0), 2.0 * s, track);
            bar(ctx, r(48.0, 12.0, 33.0, 4.0), 2.0 * s, c.text);
            for (i, (lw, vw)) in [(28.0, 22.0), (20.0, 16.0)].into_iter().enumerate() {
                let y = (i + 1) as f32 * 19.0;
                bar(ctx, r(12.0, 12.0 + y, lw, 4.0), 2.0 * s, soft);
                bar(ctx, r(48.0, 6.0 + y, 48.0, 16.0), 5.0 * s, btn);
                bar(ctx, r(54.0, 12.0 + y, vw, 4.0), 2.0 * s, c.text);
                icon(ctx, r(85.0, 10.0 + y, 8.0, 8.0), "layer-chevron-down-symbolic", c.text, 8.0 * s);
            }
        }
        Panel::Adjustments => for (i, pal) in [DAY, WARM, GRAY].into_iter().enumerate() {
            let x = 10.0 + i as f32 * 30.5;
            paint_landscape(ctx, r(x, 9.0, 27.0, 35.0), pal, 5.0 * s);
            bar(ctx, r(x + 5.0, 50.0, 17.0, 4.0), 2.0 * s, if i == 0 { c.text } else { soft });
        }
        Panel::FilterTypes => paint_word_rows(ctx, theme, fit, [
            ("layer-adjustments-symbolic", &loc.text(MessageId::RESOURCES_ALL_FILTERS)),
            ("layer-tone-symbolic", &loc.text(MessageId::RESOURCES_CATEGORY_TONE)),
            ("layer-blur-symbolic", &loc.text(MessageId::RESOURCES_CATEGORY_BLUR)),
        ]),
        Panel::Navigator => {
            paint_landscape(ctx, r(22.0, 5.0, 64.0, 42.0), DAY, 4.0 * s);
            let frame = r(37.0, 13.0, 31.0, 21.0);
            ctx.declare(frame).radius(3.0 * s).border(Border::new(Color::WHITE, (3.6 * s).max(1.8))).finish();
            ctx.declare(frame).radius(3.0 * s).border(Border::new(c.accent, (2.0 * s).max(1.0))).finish();
            for (i, ic) in ["layer-zoom-out-symbolic", "layer-zoom-in-symbolic", "layer-rotate-left-symbolic", "layer-flip-horizontal-symbolic"].into_iter().enumerate() {
                icon(ctx, r(24.0 + i as f32 * 16.7, 51.0, 10.0, 10.0), ic, c.text, 10.0 * s);
            }
        }
        Panel::Proof => for (col, cx, cy) in [(0x17a9d6, 44.0, 24.5), (0xd9448f, 64.0, 24.5), (0xf0c419, 54.0, 41.0)] {
            circle(ctx, ox + cx * s, oy + cy * s, 17.0 * s, hex(col, 0.82));
        }
        Panel::Histogram => {
            let area = r(10.0, 10.0, 88.0, 46.0);
            for (ch, (mu, sig, amp)) in [(0.32, 0.14, 0.78), (0.49, 0.16, 1.00), (0.69, 0.14, 0.74)].into_iter().enumerate() {
                sample_area(ctx, area, c.histogram_colors[ch].with_alpha(0.68), |t| amp * (-0.5 * ((t - mu) / sig).powi(2)).exp());
            }
            bar(ctx, r(10.0, 55.5, 88.0, 1.5), 0.7 * s, soft);
        }
        Panel::Waveform => {
            for y in [9.0, 24.5, 40.0, 55.5] { bar(ctx, r(10.0, y, 88.0, 1.0), 0.0, btn); }
            let waves: [(usize, f32, f32, f32, f32); 3] = [
                (0, 21.0, 7.5, 1.15, 0.10),
                (1, 33.5, 9.5, 1.05, 1.65),
                (2, 47.0, 5.5, 1.20, 0.85),
            ];
            for (ch, base, amp, freq, phase) in waves {
                let col = c.histogram_colors[ch];
                let pts: Vec<_> = (0..=40).map(|i| {
                    let t = i as f32 / 40.0;
                    let y = base - amp * (std::f32::consts::TAU * freq * t + phase).sin();
                    [ox + (12.0 + t * 84.0) * s, oy + y * s]
                }).collect();
                ctx.polyline(pts.iter().map(|&p| PolylineVertex::new(p, (5.5 * s).max(2.0), col.with_alpha(0.24).0)).collect::<Vec<_>>(), false);
                ctx.polyline(pts.iter().map(|&p| PolylineVertex::new(p, (1.6 * s).max(1.0), col.0)).collect::<Vec<_>>(), false);
            }
        }
        Panel::Stats => {
            let ts = TypeStyle { size: (12.0 * s).max(6.5), line_height: (14.0 * s).max(7.5), weight: 700.0 };
            ctx.declare(r(12.0, 9.0, 48.0, 14.0)).text(loc.text(MessageId::DIAGNOSTICS_FPS).as_ref(), ts, c.text, TextAlign::Start).max_lines(Some(1)).finish();
            ctx.declare(r(56.0, 9.0, 40.0, 14.0)).text("120", ts, c.text, TextAlign::End).max_lines(Some(1)).finish();
            bar(ctx, r(12.0, 29.0, 84.0, 1.0), 0.0, soft);
            for (i, h) in [13.0, 17.0, 12.0, 19.0, 14.0, 23.0, 13.0, 16.0, 20.0, 12.0, 15.0, 18.0].into_iter().enumerate() {
                bar(ctx, r(12.0 + i as f32 * 7.2, 57.0 - h, 4.8, h), 1.4 * s, c.histogram_colors[2]);
            }
        }
        _ => {}
    }
}

fn device_fill(theme: &CapyTheme) -> Color {
    if theme.palette.dark { theme.palette.panel_opaque } else { Color::WHITE }
}

fn paint_keycap<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str) {
    let c = &theme.palette;
    let rad = (rect.height * 0.24).clamp(6.0, 12.0);
    let face = Rect::new(rect.x, rect.y, rect.width, (rect.height - 3.0).max(2.0));
    ctx.declare(face.translate(0.0, 3.0)).radius(rad).shape(ShapeKind::Squircle).fill(c.text).finish();
    ctx.declare(face).radius(rad).shape(ShapeKind::Squircle).fill(device_fill(theme)).border(Border::new(c.text, 2.0)).finish();
    if !label.is_empty() {
        let size = (face.height * 0.40).clamp(11.0, 18.0);
        let ts = TypeStyle { size, line_height: (size * 1.2).ceil(), weight: 600.0 };
        let tr = Rect::new(face.x + 4.0, face.y + (face.height - ts.line_height) * 0.5, (face.width - 8.0).max(4.0), ts.line_height);
        ctx.declare(tr).text(label, ts, c.text, TextAlign::Center).max_lines(Some(1)).finish();
    }
}

fn paint_mouse<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let c = &theme.palette;
    let (ox, oy, s) = fit_box(rect, 40.0, 64.0);
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);
    let (body, rad) = (r(2.0, 6.0, 36.0, 52.0), 18.0 * s);
    ctx.with_clip(body, Radii::uniform(rad), |ctx| {
        ctx.declare(body).fill(device_fill(theme)).finish();
        ctx.declare(r(20.0, 6.0, 18.0, 22.0)).fill(c.accent).finish();
    });
    ctx.declare(body).radius(rad).border(Border::new(c.text, (2.0 * s).max(1.2))).finish();
    bar(ctx, r(2.0, 27.0, 36.0, 2.0), 0.0, c.text);
    bar(ctx, r(19.0, 6.0, 2.0, 22.0), 0.0, c.text);
}

fn paint_stylus_body<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, (ox, oy, s): (f32, f32, f32), [cx, cy]: [f32; 2], barrel: f32,
) -> impl Fn(f32, f32) -> [f32; 2] + use<T, O> {
    let c = &theme.palette;
    let (cs, sn) = ((-32.0_f32).to_radians().cos(), (-32.0_f32).to_radians().sin());
    let rot = move |x: f32, y: f32| {
        [ox + (cx + (x - 48.0) * cs - (y - 32.0) * sn) * s, oy + (cy + (x - 48.0) * sn + (y - 32.0) * cs) * s]
    };
    let stroke = (2.0 * s).max(1.2);
    let (outer_w, inner_w, half) = (barrel * s + stroke * 2.0, (barrel * s - stroke * 1.4).max(2.0), barrel * 0.5);
    ctx.polyline(vec![
        PolylineVertex::new(rot(11.0, 32.0), stroke, c.text.0),
        PolylineVertex::new(rot(26.5, 32.0), outer_w, c.text.0),
        PolylineVertex::new(rot(82.5, 32.0), outer_w, c.text.0),
    ], false);
    ctx.polyline(vec![
        PolylineVertex::new(rot(15.0, 32.0), (stroke * 0.4).max(0.5), device_fill(theme).0),
        PolylineVertex::new(rot(26.5, 32.0), inner_w, device_fill(theme).0),
        PolylineVertex::new(rot(82.5, 32.0), inner_w, device_fill(theme).0),
    ], false);
    ctx.polyline(vec![
        PolylineVertex::new(rot(26.5, 32.0 - half), stroke, c.text.0),
        PolylineVertex::new(rot(26.5, 32.0 + half), stroke, c.text.0),
    ], false);
    rot
}

fn paint_pen<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, num: Option<u8>) {
    let c = &theme.palette;
    let fit @ (ox, oy, s) = fit_box(rect, 78.0, 64.0);
    let rot = paint_stylus_body(ctx, theme, fit, [36.0, 32.0], 16.0);
    ctx.polyline(vec![
        PolylineVertex::new(rot(42.0, 32.0), (8.5 * s).max(2.5), c.accent.0),
        PolylineVertex::new(rot(60.0, 32.0), (8.5 * s).max(2.5), c.accent.0),
    ], false);
    if let Some(n) = num {
        let badge = Rect::new(ox + 1.5 * s, oy + 6.0 * s, 22.0 * s, 22.0 * s);
        circle(ctx, badge.x + badge.width * 0.5, badge.y + badge.height * 0.5, 11.0 * s, c.accent);
        let ts = TypeStyle { size: (14.0 * s).max(9.0), line_height: (16.0 * s).max(10.0), weight: 700.0 };
        let tr = Rect::new(badge.x, badge.y + (badge.height - ts.line_height) * 0.5, badge.width, ts.line_height);
        ctx.declare(tr).text(n.to_string(), ts, c.accent_fg, TextAlign::Center).max_lines(Some(1)).finish();
    }
}

fn paint_taps<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, count: usize) {
    let c = &theme.palette;
    let (ox, oy, s) = fit_box(rect, 72.0, 48.0);
    let xs: &[f32] = match count { 2 => &[36.0, 60.0], 3 => &[27.0, 48.0, 69.0], _ => &[21.0, 39.0, 57.0, 75.0] };
    for (i, &x) in xs.iter().enumerate() {
        let arc = if xs.len() > 2 { (std::f32::consts::PI * (i as f32 + 0.5) / xs.len() as f32).sin() * 12.0 } else { i as f32 * 4.0 };
        let (cx, cy, or, ir) = (ox + (x - 12.0) * s, oy + (30.0 - arc) * s, 11.0 * s, 6.0 * s);
        ctx.declare(Rect::new(cx - or, cy - or, or * 2.0, or * 2.0)).circle()
            .border(Border::new(c.accent.with_alpha(0.45), (1.6 * s).max(1.0))).finish();
        circle(ctx, cx, cy, ir, c.accent);
    }
}

fn paint_pencil_double_tap<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let c = &theme.palette;
    let fit @ (_, _, s) = fit_box(rect, 96.0, 64.0);
    let rot = paint_stylus_body(ctx, theme, fit, [50.0, 35.0], 12.0);
    let [tx, ty] = rot(38.0, 17.5);
    let stroke = (1.6 * s).max(1.0);
    for (rad, alpha) in [(13.0 * s, 0.30), (9.0 * s, 0.55)] {
        ctx.declare(Rect::new(tx - rad, ty - rad, rad * 2.0, rad * 2.0))
            .circle().border(Border::new(c.accent.with_alpha(alpha), stroke)).finish();
    }
    circle(ctx, tx, ty, 4.6 * s, c.accent);
}

fn paint_pencil_squeeze<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let c = &theme.palette;
    let fit @ (_, _, s) = fit_box(rect, 96.0, 64.0);
    let rot = paint_stylus_body(ctx, theme, fit, [48.0, 32.0], 12.0);
    let (stroke, soft) = ((2.4 * s).max(1.4), (2.0 * s).max(1.1));
    for dir in [-1.0_f32, 1.0] {
        for (offset, width, color) in [(14.5, soft, c.accent.with_alpha(0.45)), (10.0, stroke, c.accent)] {
            let (tip, wing) = (32.0 + dir * offset, 32.0 + dir * (offset + 6.5));
            ctx.polyline(vec![
                PolylineVertex::new(rot(35.0, wing), width, color.0),
                PolylineVertex::new(rot(41.5, tip), width, color.0),
                PolylineVertex::new(rot(48.0, wing), width, color.0),
            ], false);
        }
    }
}

pub(super) fn paint_opener_picture<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, opener: &QuickMenuOpener, key_parts: &[String]) {
    match opener {
        QuickMenuOpener::Key { .. } => {
            let (cap_h, gap) = ((rect.height * 0.82).clamp(32.0, 48.0), 5.0);
            let ts = TypeStyle { size: (cap_h * 0.40).clamp(11.0, 17.0), line_height: cap_h, weight: 600.0 };
            let widths: Vec<f32> = key_parts.iter().map(|p| (ctx.measure_text(p, ts, None).width.ceil() + 20.0).max(cap_h)).collect();
            let total: f32 = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
            let scale = if total > rect.width && total > 0.0 { rect.width / total } else { 1.0 };
            let (mut x, h) = (rect.x + (rect.width - total * scale) * 0.5, (cap_h * scale).max(26.0));
            for (part, w) in key_parts.iter().zip(widths) {
                paint_keycap(ctx, theme, Rect::new(x, rect.y + (rect.height - h) * 0.5, w * scale, h), part);
                x += (w + gap) * scale;
            }
        }
        QuickMenuOpener::RightClick => paint_mouse(ctx, theme, rect),
        QuickMenuOpener::Gesture { trigger } => match trigger.as_str() {
            "pen.button.primary" => paint_pen(ctx, theme, rect, Some(1)),
            "pen.button.secondary" => paint_pen(ctx, theme, rect, Some(2)),
            "pen.button.tertiary" => paint_pen(ctx, theme, rect, Some(3)),
            "touch.tap.2" => paint_taps(ctx, theme, rect, 2),
            "touch.tap.3" => paint_taps(ctx, theme, rect, 3),
            "touch.tap.4" => paint_taps(ctx, theme, rect, 4),
            "pencil.double_tap" => paint_pencil_double_tap(ctx, theme, rect),
            "pencil.squeeze" => paint_pencil_squeeze(ctx, theme, rect),
            _ => {}
        },
    }
}

pub(super) fn paint_listen_devices<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, pen_buttons: bool) {
    let gap = (rect.width * 0.07).clamp(16.0, 32.0);
    let dev_h = rect.height.min(74.0);
    let (cap_s, mouse_w, pen_w) = ((dev_h * 0.78).min(56.0), dev_h * (40.0 / 64.0), dev_h * (78.0 / 64.0));
    let gaps = if pen_buttons { 2.0 } else { 1.0 };
    let scale = ((rect.width - gap * gaps) / (cap_s + mouse_w + if pen_buttons { pen_w } else { 0.0 })).clamp(0.25, 1.0);
    let (h, cap, mouse, pen) = (dev_h * scale, cap_s * scale, mouse_w * scale, pen_w * scale);
    let total_w = cap + gap + mouse + if pen_buttons { gap + pen } else { 0.0 };
    let (x0, cy) = (rect.x + (rect.width - total_w) * 0.5, rect.y + rect.height * 0.5);
    paint_keycap(ctx, theme, Rect::new(x0, cy - cap * 0.5, cap, cap), "");
    paint_mouse(ctx, theme, Rect::new(x0 + cap + gap, cy - h * 0.5, mouse, h));
    if pen_buttons {
        paint_pen(ctx, theme, Rect::new(x0 + cap + mouse + gap * 2.0, cy - h * 0.5, pen, h), None);
    }
}
