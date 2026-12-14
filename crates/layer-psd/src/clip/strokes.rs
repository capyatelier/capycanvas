use crate::{
    clip::{container::{ClipIndex, read_source_bounded}, tiles::ClipAdmission},
    error::PsdImportError,
    limits::check_cancelled,
    sqlite::{Table, Value},
};
use layer_core::{
    authored::vector::{
        Anchor, AnchorKind, Cap, ItemId, Join, MAX_COORDINATE, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke,
        Style, Subpath, VectorObject, WidthKnot, WidthProfile,
    },
    color::{RgbColor, RgbSpace},
};
use psd_format::ReadAt;
use std::{collections::HashMap, sync::{Arc, atomic::AtomicBool}};

const POINT_LEN: usize = 88;
const KIND_MASK: u32 = 0xf;
const NORMAL: u32 = 0x1;
const CURVE_MASK: u32 = 0xf0;
const STRAIGHT: u32 = 0x10;
const QUADRATIC: u32 = 0x20;
const CUBIC: u32 = 0x40;
const SPLINE: u32 = 0x80;
const CLOSED: u32 = 0x100;
const CORNER: u32 = 0x2;
const PRESSURE: u32 = 0x10;
const TILT: u32 = 0x20;
const VELOCITY: u32 = 0x40;
const IMAGE_TIP: i64 = 0x10;

#[derive(Clone, Debug)]
pub struct ClipStrokes {
    pub vector: VectorObject,
    pub simplified: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ClipBrush {
    pressure: Option<(f64, Vec<[f64; 2]>)>,
    velocity: Option<f64>,
    simplified: bool,
}

impl ClipBrush {
    pub fn retained_bytes(&self) -> u64 { self.pressure.as_ref().map_or(0, |(_, curve)| curve.len() as u64 * 16) }

    fn size_factor(&self, pressure: f64, velocity: f64) -> f64 {
        let by_pressure = self.pressure.as_ref().map_or(1., |(minimum, curve)| minimum + (1. - minimum) * curve_at(curve, pressure.clamp(0., 1.)).clamp(0., 1.));
        by_pressure * self.velocity.map_or(1., |minimum| 1. - (1. - minimum) * velocity.clamp(0., 1.))
    }
}

fn unit_f32(bits: Option<u32>) -> f64 {
    let value = bits.map_or(0., |bits| f64::from(f32::from_bits(bits)));
    if value.is_finite() { value.clamp(0., 1.) } else { 0. }
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> { Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?)) }
fn be_f64(data: &[u8], at: usize) -> Option<f64> { Some(f64::from_be_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?)) }

pub fn curve_at(points: &[[f64; 2]], x: f64) -> f64 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return x };
    if x <= first[0] { return first[1]; }
    if x >= last[0] { return if last[0] > 0. { last[1] * x / last[0] } else { last[1] }; }
    if points.len() == 2 { return first[1] + (last[1] - first[1]) * (x - first[0]) / (last[0] - first[0]); }
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    let n = points.len();
    let piece = (1..n - 1).find(|&i| i == n - 2 || x <= mid(points[i], points[i + 1])[0]).unwrap_or(n - 2);
    let start = if piece == 1 { points[0] } else { mid(points[piece - 1], points[piece]) };
    let end = if piece == n - 2 { points[n - 1] } else { mid(points[piece], points[piece + 1]) };
    let control = points[piece];
    let at = |t: f64, k: usize| (1. - t) * (1. - t) * start[k] + 2. * t * (1. - t) * control[k] + t * t * end[k];
    let (mut low, mut high) = (0., 1.);
    for _ in 0..40 {
        let t = (low + high) * 0.5;
        if at(t, 0) < x { low = t } else { high = t }
    }
    at((low + high) * 0.5, 1)
}

pub fn brushes(styles: &Table, graphs: Option<&Table>) -> HashMap<i64, ClipBrush> {
    let curves: HashMap<i64, Vec<[f64; 2]>> = graphs.map(|t| t.rows.iter().filter_map(|r| {
        let id = t.get(r, "MainId").and_then(Value::as_int)?;
        let count = t.get(r, "ControlNumber").and_then(Value::as_int).and_then(|n| usize::try_from(n).ok()).unwrap_or(usize::MAX);
        let data = t.get(r, "ControlPoints").and_then(Value::as_blob)?;
        let points = data.as_chunks::<16>().0.iter().take(count)
            .map(|pair| [0, 8].map(|at| be_f64(pair, at).unwrap_or(f64::NAN)))
            .filter(|p| p.iter().all(|v| v.is_finite())).collect();
        Some((id, points))
    }).collect()).unwrap_or_default();
    let int = |r: &[Value], k: &str| styles.get(r, k).and_then(Value::as_int).unwrap_or(0);
    styles.rows.iter().filter_map(|r| {
        let id = styles.get(r, "MainId").and_then(Value::as_int)?;
        let size = styles.get(r, "SizeEffector").and_then(Value::as_blob).unwrap_or_default();
        let flags = be_u32(size, 0).unwrap_or(0);
        let pressure = (flags & PRESSURE != 0).then(|| {
            let curve = be_u32(size, 8).and_then(|graph| curves.get(&i64::from(graph))).cloned().unwrap_or_default();
            (unit_f32(be_u32(size, 4)), curve)
        });
        let velocity_at = 4 * (1 + 2 * usize::from(flags & PRESSURE != 0) + usize::from(flags & TILT != 0));
        let velocity = (flags & VELOCITY != 0).then(|| unit_f32(be_u32(size, velocity_at)));
        let simplified = int(r, "PatternStyle") > 0 || int(r, "StyleFlag") & IMAGE_TIP != 0 || int(r, "TexturePattern") > 0
            || int(r, "SprayFlag") != 0 || int(r, "UseWaterColor") != 0 || int(r, "WaterEdgeFlag") != 0;
        Some((id, ClipBrush { pressure, velocity, simplified }))
    }).collect()
}

pub fn layer_strokes(
    keys: &[Option<Vec<u8>>], brushes: &HashMap<i64, ClipBrush>, offset: [i64; 2], index: &ClipIndex, source: &dyn ReadAt,
    admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<ClipStrokes>, PsdImportError> {
    if keys.is_empty() { return Ok(None); }
    let mut records = Vec::new();
    let mut simplified = false;
    for key in keys {
        let Some(&(at, len)) = key.as_ref().and_then(|key| index.exta.get(key)) else { return Ok(None) };
        admission.check_working(len.saturating_mul(2))?;
        let payload = read_source_bounded(source, at, len, admission.remaining(), cancelled)?;
        let mut pos = 0;
        while pos < payload.len() {
            if records.len() & 63 == 0 { check_cancelled(cancelled)?; }
            let Some((item, next, plain)) = read_object(&payload, pos, brushes, offset, records.len() as u64 + 1) else { return Ok(None) };
            simplified |= plain;
            records.extend(item.map(Record::Path));
            pos = next;
        }
        admission.charge_decoded(len / 2)?;
    }
    let vector = VectorObject::from_records(records);
    Ok(vector.validate().is_ok().then_some(ClipStrokes { vector, simplified }))
}

fn read_object(payload: &[u8], pos: usize, brushes: &HashMap<i64, ClipBrush>, offset: [i64; 2], id: u64) -> Option<(Option<PathItem>, usize, bool)> {
    let word = |at: usize| be_u32(payload, pos.checked_add(at)?);
    let (header_len, stride, count, flags) = (word(0)? as usize, word(8)? as usize, word(16)? as usize, word(20)?);
    let controls = match flags & CURVE_MASK {
        STRAIGHT | SPLINE => 0,
        QUADRATIC => 1,
        CUBIC => 2,
        _ => return None,
    };
    if !matches!(header_len, 88 | 92) || flags & KIND_MASK != NORMAL || stride < POINT_LEN + controls * 16 { return None; }
    let end = count.checked_mul(stride)?.checked_add(header_len)?.checked_add(pos)?;
    let header = payload.get(pos..pos + header_len)?;
    let points = payload.get(pos + header_len..end)?;
    let size_at = header_len - 12;
    let brush_size = be_f64(header, size_at)?;
    let opacity = be_f64(header, 64)?;
    if !brush_size.is_finite() || brush_size < 0. || brush_size * 2. >= MAX_COORDINATE || !opacity.is_finite() { return None; }
    let brush = (72..size_at).step_by(4).filter_map(|at| be_u32(header, at)).find_map(|style| brushes.get(&i64::from(style)));
    let brush = brush.cloned().unwrap_or_default();
    if count == 0 { return Some((None, end, false)); }

    let place = |raw: &[u8], at: usize| -> Option<[f64; 2]> {
        let p = [be_f64(raw, at)? + offset[0] as f64, be_f64(raw, at + 8)? + offset[1] as f64];
        p.iter().all(|v| v.is_finite() && v.abs() < MAX_COORDINATE).then_some(p)
    };
    let mut samples = Vec::with_capacity(count);
    for raw in points.chunks_exact(stride) {
        let value = |index: usize| be_u32(raw, 36 + 4 * index).map(f32::from_bits).map(f64::from).filter(|v| v.is_finite());
        let width = value(5)?.max(0.) * brush.size_factor(value(0).unwrap_or(1.), value(2).unwrap_or(0.));
        let handles = [place(raw, 88), place(raw, 104)];
        samples.push((place(raw, 0)?, be_u32(raw, 32)? & CORNER != 0, width, handles));
    }
    let closed = flags & CLOSED != 0 && count > 2;
    let mut anchors: Vec<Anchor> = samples.iter().map(|&(p, ..)| Anchor::corner(p)).collect();
    for i in 0..count {
        let (p, corner, _, handles) = samples[i];
        let next = (i + 1 < count || closed).then(|| samples[(i + 1) % count].0);
        let toward = |a: [f64; 2], b: [f64; 2], k: f64| [(b[0] - a[0]) * k / 3., (b[1] - a[1]) * k / 3.];
        let relative = |handle: [f64; 2], from: [f64; 2], k: f64| [(handle[0] - from[0]) * k, (handle[1] - from[1]) * k];
        let (out, into_next) = match (flags & CURVE_MASK, next) {
            (QUADRATIC, Some(q)) => (relative(handles[0]?, p, 2. / 3.), Some(relative(handles[0]?, q, 2. / 3.))),
            (CUBIC, Some(q)) => (relative(handles[0]?, p, 1.), Some(relative(handles[1]?, q, 1.))),
            (SPLINE, _) if !corner && count > 2 => {
                let tangent = if closed {
                    toward(samples[(i + count - 1) % count].0, samples[(i + 1) % count].0, 0.7)
                } else if i == 0 {
                    toward(p, samples[1].0, 0.55)
                } else if i == count - 1 {
                    toward(samples[i - 1].0, p, 0.55)
                } else {
                    toward(samples[i - 1].0, samples[i + 1].0, 0.7)
                };
                anchors[i] = Anchor::new(p, [-tangent[0], -tangent[1]], tangent, AnchorKind::SMOOTH);
                continue;
            }
            _ => continue,
        };
        anchors[i] = anchors[i].with_out_handle(out);
        if let Some(handle) = into_next {
            let j = (i + 1) % count;
            anchors[j] = Anchor::new(anchors[j].point(), handle, anchors[j].out_handle(), anchors[j].kind);
        }
    }
    let geometry = Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, closed)]).ok()?);
    let segments = geometry.segment_count();

    let color = [40, 44, 48].map(|at| (be_u32(header, at).unwrap_or(0) >> 24) as f32 / 255.);
    let paint = Paint::color(RgbColor::new(RgbSpace::Srgb, [color[0], color[1], color[2], opacity.clamp(0., 1.) as f32]).ok()?);
    let mut stroke = Stroke::new(paint, brush_size * 2.);
    stroke.cap = Cap::Round;
    stroke.join = Join::Round;
    if samples.iter().any(|sample| sample.2 != 1.) {
        let factor = |i: usize| samples[i % count].2;
        let mut knots: Vec<WidthKnot> = (0..count.min(segments.max(1))).map(|i| WidthKnot::new(i as u32, 0., factor(i), factor(i))).collect();
        if segments > 0 { knots.push(WidthKnot::new(segments as u32 - 1, 1., factor(segments), factor(segments))); }
        stroke.profile = Some(Arc::new(WidthProfile::new(knots).ok()?));
    }
    let item = PathItem::new(ItemId(id), geometry, Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
    item.validate().ok()?;
    Some((Some(item), end, brush.simplified))
}
