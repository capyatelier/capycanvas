use super::vector_records::{self, put_varuint, put_zigzag};
use crate::authored::{
    Affine64,
    text::{
        CheckError, CheckOutcome, CheckResult, Gradient, GradientBox, GradientKind, GradientMix,
        GradientSpread, Length, MAX_LIST, OutlineContour, OutlineSegment, StepOp, Tag4,
        TextOutline, TextRange, canon_f32, canon_f64, check_invertible,
    },
    vector::{FillRule, PathGeometry},
};
use crate::color::RgbColor;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct WireReader<'a> { data: &'a [u8], at: usize }
impl<'a> WireReader<'a> {
    pub const fn new(data: &'a [u8]) -> Self { Self { data, at: 0 } }
    pub const fn remaining(&self) -> usize { self.data.len() - self.at }
    pub const fn done(&self) -> bool { self.at == self.data.len() }
    pub fn rest(&self) -> &'a [u8] { &self.data[self.at..] }
    pub fn finish(self) -> CheckResult<()> { if self.done() { Ok(()) } else { Err(CheckError::invalid(3, "trailing bytes")) } }
    pub fn take(&mut self, count: usize) -> CheckResult<&'a [u8]> {
        let end = self.at.checked_add(count).filter(|&end| end <= self.data.len()).ok_or_else(|| CheckError::invalid(2, "truncated value"))?;
        let slice = &self.data[self.at..end];
        self.at = end;
        Ok(slice)
    }
    pub fn byte(&mut self) -> CheckResult<u8> { Ok(self.take(1)?[0]) }
    pub fn bool(&mut self) -> CheckResult<bool> { match self.byte()? { 0 => Ok(false), 1 => Ok(true), _ => Err(CheckError::invalid(2, "boolean outside 0 or 1")) } }
    pub fn u(&mut self) -> CheckResult<u64> {
        let mut value = 0u64;
        for (index, &byte) in self.data[self.at..].iter().enumerate().take(10) {
            value |= u64::from(byte & 0x7f) << (7 * index);
            if byte < 0x80 {
                if byte == 0 && index > 0 { return Err(CheckError::invalid(2, "nonminimal varuint")); }
                if index == 9 && byte > 1 { return Err(CheckError::invalid(2, "varuint overflow")); }
                self.at += index + 1;
                return Ok(value);
            }
        }
        Err(CheckError::invalid(2, if self.remaining() < 10 { "truncated varuint" } else { "varuint too long" }))
    }
    pub fn z(&mut self) -> CheckResult<i64> { let v = self.u()?; Ok((v >> 1) as i64 ^ -((v & 1) as i64)) }
    pub fn q(&mut self) -> CheckResult<f64> {
        let v = f64::from_le_bytes(self.take(8)?.try_into().unwrap());
        if v.is_finite() { Ok(canon_f64(v)) } else { Err(CheckError::invalid(2, "nonfinite f64")) }
    }
    pub fn h(&mut self) -> CheckResult<f32> {
        let v = f32::from_le_bytes(self.take(4)?.try_into().unwrap());
        if v.is_finite() { Ok(canon_f32(v)) } else { Err(CheckError::invalid(2, "nonfinite f32")) }
    }
    pub fn xy(&mut self) -> CheckResult<[f64; 2]> { Ok([self.q()?, self.q()?]) }
    pub fn rect_raw(&mut self) -> CheckResult<[f64; 4]> { Ok([self.q()?, self.q()?, self.q()?, self.q()?]) }
    pub fn matrix(&mut self) -> CheckResult<Affine64> { Ok(Affine64([self.q()?, self.q()?, self.q()?, self.q()?, self.q()?, self.q()?])) }
    pub fn hash(&mut self) -> CheckResult<[u8; 32]> { Ok(self.take(32)?.try_into().unwrap()) }
    pub fn blob(&mut self) -> CheckResult<&'a [u8]> {
        let len = usize::try_from(self.u()?).ok().filter(|&n| n <= self.remaining()).ok_or_else(|| CheckError::invalid(3, "length exceeds container"))?;
        self.take(len)
    }
    pub fn str(&mut self) -> CheckResult<&'a str> { Self::raw_str(self.blob()?) }
    pub fn raw_str(bytes: &'a [u8]) -> CheckResult<&'a str> { std::str::from_utf8(bytes).map_err(|_| CheckError::invalid(2, "ill-formed UTF-8")) }
    pub fn range(&mut self) -> CheckResult<TextRange> { Ok(TextRange { start: self.u()?, len: self.u()? }) }
    pub fn length_raw(&mut self) -> CheckResult<(u8, f64)> { Ok((self.byte()?, self.q()?)) }
    pub fn list_count(&mut self, min_row: usize, max_rows: usize) -> CheckResult<usize> {
        let count = self.u()?;
        let max_fit = self.remaining().checked_div(min_row).unwrap_or(usize::MAX);
        if count > max_fit as u64 { return Err(CheckError::invalid(3, "list count exceeds remaining bytes")); }
        if count > max_rows as u64 { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
        Ok(count as usize)
    }
    pub fn opt<T>(&mut self, f: impl FnOnce(&mut Self) -> CheckResult<T>) -> CheckResult<Option<T>> { if self.bool()? { Ok(Some(f(self)?)) } else { Ok(None) } }
    pub fn rule(&mut self, outcome: CheckOutcome, rule: u8) -> CheckResult<FillRule> {
        match self.byte()? { 0 => Ok(FillRule::NonZero), 1 => Ok(FillRule::EvenOdd), _ => Err(CheckError { outcome, rule, message: "unknown fill rule" }) }
    }
    pub fn geometry_prefix(
        &mut self,
        empty: CheckError,
        limit: CheckError,
        unsup: CheckError,
        unknown_anchor: Option<CheckError>,
    ) -> CheckResult<PathGeometry> {
        let (geo, used) = vector_records::decode_geometry_checked(self.rest(), empty, limit, unsup, unknown_anchor)?;
        self.at += used;
        Ok(geo)
    }
    pub fn color_18(&mut self, outcome: CheckOutcome, rule: u8) -> CheckResult<RgbColor> {
        let err = CheckError { outcome, rule, message: "unsupported color" };
        vector_records::decode_color_checked(self.take(18)?, err, err)
    }
}

pub struct SetReader<'a> { wire: WireReader<'a>, previous: u64, count: usize }
impl<'a> SetReader<'a> {
    pub const fn new(data: &'a [u8]) -> Self { Self { wire: WireReader::new(data), previous: 0, count: 0 } }
    pub fn next_attr(&mut self) -> CheckResult<Option<(u64, u8, &'a [u8])>> {
        if self.wire.done() { return Ok(None); }
        let header = self.wire.u()?;
        let (number, flags) = (header >> 5, (header & 0x1f) as u8);
        if number == 0 || number <= self.previous { return Err(CheckError::invalid(4, "set attribute numbers must be positive and strictly increasing")); }
        self.previous = number;
        let value = self.wire.blob()?;
        self.count += 1;
        if self.count > MAX_LIST { return Err(CheckError::picture(6, "set attribute count exceeds admission limit")); }
        Ok(Some((number, flags, value)))
    }
}

#[derive(Default)]
pub struct WireWriter { pub out: Vec<u8> }
#[allow(dead_code)]
impl WireWriter {
    pub fn new() -> Self { Self { out: Vec::new() } }
    pub fn into_bytes(self) -> Vec<u8> { self.out }
    pub fn byte(&mut self, v: u8) { self.out.push(v); }
    pub fn bool(&mut self, v: bool) { self.out.push(u8::from(v)); }
    pub fn u(&mut self, v: u64) { put_varuint(&mut self.out, v); }
    pub fn z(&mut self, v: i64) { put_zigzag(&mut self.out, v); }
    pub fn q(&mut self, v: f64) { self.out.extend_from_slice(&canon_f64(v).to_le_bytes()); }
    pub fn h(&mut self, v: f32) { self.out.extend_from_slice(&canon_f32(v).to_le_bytes()); }
    pub fn xy(&mut self, v: [f64; 2]) { self.q(v[0]); self.q(v[1]); }
    pub fn rect(&mut self, r: [f64; 4]) { for v in r { self.q(v); } }
    pub fn matrix(&mut self, m: Affine64) { for v in m.canonical().0 { self.q(v); } }
    pub fn tag4(&mut self, t: Tag4) { self.out.extend_from_slice(&t.0); }
    pub fn hash(&mut self, h: &[u8; 32]) { self.out.extend_from_slice(h); }
    pub fn raw(&mut self, b: &[u8]) { self.out.extend_from_slice(b); }
    pub fn blob(&mut self, b: &[u8]) { self.u(b.len() as u64); self.out.extend_from_slice(b); }
    pub fn str(&mut self, s: &str) { self.blob(s.as_bytes()); }
    pub fn range(&mut self, r: TextRange) { self.u(r.start); self.u(r.len); }
    pub fn length(&mut self, l: Length) { self.byte(l.unit as u8); self.q(l.value); }
    pub fn rule(&mut self, r: FillRule) { self.byte(match r { FillRule::NonZero => 0, FillRule::EvenOdd => 1 }); }
    pub fn geometry(&mut self, g: &PathGeometry) { self.out.extend_from_slice(&vector_records::encode_geometry(g)); }
    pub fn color_18(&mut self, c: &RgbColor) { self.out.extend_from_slice(&vector_records::encode_color_bytes(c)); }
    pub fn blob_with(&mut self, f: impl FnOnce(&mut Self)) { let mut b = Self::new(); f(&mut b); self.blob(&b.out); }
    pub fn attr(&mut self, num: u64, flags: u8, val: &[u8]) { debug_assert!(num > 0 && flags < 32); self.u((num << 5) | u64::from(flags)); self.blob(val); }
    pub fn attr_with(&mut self, num: u64, flags: u8, f: impl FnOnce(&mut Self)) { let mut b = Self::new(); f(&mut b); self.attr(num, flags, &b.out); }
}

pub fn exact<'a, T>(data: &'a [u8], f: impl FnOnce(&mut WireReader<'a>) -> CheckResult<T>) -> CheckResult<T> {
    let mut w = WireReader::new(data);
    let v = f(&mut w)?;
    w.finish()?;
    Ok(v)
}

pub fn enum_of<T: Copy>(data: &[u8], table: &[T]) -> CheckResult<T> {
    table.get(usize::from(exact(data, WireReader::byte)?)).copied().ok_or_else(|| CheckError::settled(8, "unknown enum value"))
}

pub fn check_flags(flags: u8, expected: u8) -> CheckResult<()> {
    if flags == expected { Ok(()) } else { Err(CheckError::invalid(4, "altered flags on known attribute")) }
}

fn check_outline_header(count: usize, contours_total: &mut usize, outcome: CheckOutcome, rule_id: u8) -> CheckResult<()> {
    if count == 0 { return Err(CheckError { outcome, rule: rule_id, message: "empty outline" }); }
    *contours_total = contours_total.saturating_add(count);
    if count > MAX_LIST || *contours_total > MAX_LIST { return Err(CheckError::picture(6, "contour count exceeds admission limit")); }
    Ok(())
}

fn check_contour_count(seg_count: usize, segments_total: &mut usize, outcome: CheckOutcome, rule_id: u8) -> CheckResult<()> {
    if seg_count == 0 { return Err(CheckError { outcome, rule: rule_id, message: "empty contour" }); }
    *segments_total = segments_total.saturating_add(seg_count);
    if seg_count > MAX_LIST || *segments_total > MAX_LIST { return Err(CheckError::picture(6, "stored segment count exceeds admission limit")); }
    Ok(())
}

pub fn outline_cost(o: &TextOutline) -> usize {
    o.contours.iter().map(|c| c.segments.len().saturating_add(1)).sum()
}

pub fn decode_outline(
    wire: &mut WireReader<'_>, contours_total: &mut usize, segments_total: &mut usize,
    outcome: CheckOutcome, rule_id: u8,
) -> CheckResult<TextOutline> {
    let bad = |msg: &'static str| CheckError { outcome, rule: rule_id, message: msg };
    let (rule, count) = (wire.rule(outcome, rule_id)?, wire.list_count(9, MAX_LIST)?);
    check_outline_header(count, contours_total, outcome, rule_id)?;
    let mut contours = Vec::with_capacity(count);
    for _ in 0..count {
        let (start, seg_count) = ([wire.h()?, wire.h()?], wire.list_count(1, MAX_LIST)?);
        check_contour_count(seg_count, segments_total, outcome, rule_id)?;
        let segments: Vec<_> = (0..seg_count).map(|_| match wire.byte()? {
            0 => Ok(OutlineSegment::Line([wire.h()?, wire.h()?])),
            1 => Ok(OutlineSegment::Cubic([wire.h()?, wire.h()?], [wire.h()?, wire.h()?], [wire.h()?, wire.h()?])),
            _ => Err(bad("unknown outline segment")),
        }).collect::<CheckResult<_>>()?;
        contours.push(OutlineContour { start, segments: segments.into() });
    }
    Ok(TextOutline { rule, contours: contours.into() })
}

pub fn check_outline(
    o: &mut TextOutline, contours_total: &mut usize, segments_total: &mut usize,
    outcome: CheckOutcome, rule_id: u8,
) -> CheckResult<usize> {
    let mut negative_zero = false;
    let mut check = |p: &[f32; 2]| {
        if !p.iter().all(|v| v.is_finite()) { return Err(CheckError::invalid(2, "nonfinite f32")); }
        negative_zero |= p.iter().any(|v| *v == 0. && v.is_sign_negative());
        Ok(())
    };
    check_outline_header(o.contours.len(), contours_total, outcome, rule_id)?;
    for c in o.contours.iter() {
        check(&c.start)?;
        check_contour_count(c.segments.len(), segments_total, outcome, rule_id)?;
        for s in &c.segments {
            match s { OutlineSegment::Line(p) => check(p)?, OutlineSegment::Cubic(a, b, p) => { check(a)?; check(b)?; check(p)?; } }
        }
    }
    if negative_zero {
        let canon = |p: &mut [f32; 2]| *p = (*p).map(canon_f32);
        for c in Arc::make_mut(&mut o.contours) {
            canon(&mut c.start);
            for s in &mut c.segments {
                match s { OutlineSegment::Line(p) => canon(p), OutlineSegment::Cubic(a, b, p) => { canon(a); canon(b); canon(p); } }
            }
        }
    }
    Ok(outline_cost(o))
}

#[allow(dead_code)]
pub fn encode_outline(w: &mut WireWriter, outline: &TextOutline) {
    w.rule(outline.rule);
    w.u(outline.contours.len() as u64);
    for c in outline.contours.iter() {
        w.h(c.start[0]); w.h(c.start[1]);
        w.u(c.segments.len() as u64);
        for s in c.segments.iter() {
            match *s {
                OutlineSegment::Line(p) => { w.byte(0); w.h(p[0]); w.h(p[1]); }
                OutlineSegment::Cubic(a, b, p) => { w.byte(1); w.h(a[0]); w.h(a[1]); w.h(b[0]); w.h(b[1]); w.h(p[0]); w.h(p[1]); }
            }
        }
    }
}

pub fn decode_gradient(data: &[u8], allowed_boxes: u8, outcome: CheckOutcome) -> CheckResult<Gradient> {
    let mut w = WireReader::new(data);
    let bad = |msg: &'static str| CheckError { outcome, rule: 25, message: msg };
    let kind = match w.byte()? {
        0 => {
            let (start, end) = (w.xy()?, w.xy()?);
            if start == end { return Err(bad("coincident linear endpoints")); }
            GradientKind::Linear { start, end }
        }
        1 => {
            let (center0, radius0, center1, radius1) = (w.xy()?, w.q()?, w.xy()?, w.q()?);
            if radius0 < 0. || radius1 < 0. || (center0 == center1 && radius0 == radius1) { return Err(bad("invalid radial circles")); }
            GradientKind::Radial { center0, radius0, center1, radius1 }
        }
        _ => return Err(bad("unsupported gradient kind")),
    };
    let box_byte = w.byte()?;
    let box_mode = GradientBox::from_byte(box_byte).filter(|_| (allowed_boxes & (1 << box_byte)) != 0).ok_or_else(|| bad("unsupported gradient box"))?;
    let spread = GradientSpread::from_byte(w.byte()?).ok_or_else(|| bad("unsupported gradient spread"))?;
    let mix = GradientMix::from_byte(w.byte()?).ok_or_else(|| bad("unsupported gradient mix"))?;
    let transform = w.matrix()?;
    if !check_invertible(transform) { return Err(CheckError { outcome, rule: 24, message: "gradient transform has no usable inverse" }); }
    let count = w.list_count(26, MAX_LIST)?;
    if count < 2 { return Err(bad("gradient requires at least two stops")); }
    let (mut stops, mut prev) = (Vec::with_capacity(count), -1.0f64);
    for _ in 0..count {
        let off = w.q()?;
        if !(0.0..=1.0).contains(&off) || off < prev { return Err(bad("invalid gradient stop offset")); }
        prev = off;
        stops.push((off, w.color_18(outcome, 25)?));
    }
    w.finish()?;
    Ok(Gradient { kind, box_mode, spread, mix, transform, stops: stops.into() })
}

pub fn encode_gradient(g: &Gradient) -> Vec<u8> {
    let mut w = WireWriter::new();
    match g.kind {
        GradientKind::Linear { start, end } => { w.byte(0); w.xy(start); w.xy(end); }
        GradientKind::Radial { center0, radius0, center1, radius1 } => { w.byte(1); w.xy(center0); w.q(radius0); w.xy(center1); w.q(radius1); }
    }
    w.byte(g.box_mode as u8); w.byte(g.spread as u8); w.byte(g.mix as u8);
    w.matrix(g.transform);
    w.u(g.stops.len() as u64);
    for (off, color) in g.stops.iter() { w.q(*off); w.color_18(color); }
    w.into_bytes()
}

pub fn check_perspective_quad(c: [[f64; 2]; 4]) -> bool {
    for i in 0..4 {
        let (a, b, d) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        let cross = (b[0] - a[0]) * (d[1] - b[1]) - (b[1] - a[1]) * (d[0] - b[0]);
        if !cross.is_finite() || cross <= 0. { return false; }
    }
    let [tl, tr, br, bl] = c;
    let (dx1, dy1, dx2, dy2) = (tr[0] - br[0], tr[1] - br[1], bl[0] - br[0], bl[1] - br[1]);
    let (sx, sy, denom) = (tl[0] - tr[0] + br[0] - bl[0], tl[1] - tr[1] + br[1] - bl[1], dx1 * dy2 - dx2 * dy1);
    if !denom.is_finite() || denom == 0. { return false; }
    let (g, h) = ((sx * dy2 - sy * dx2) / denom, (dx1 * sy - dy1 * sx) / denom);
    g.is_finite() && h.is_finite() && 1. + g > 0. && 1. + h > 0. && 1. + g + h > 0.
}

pub fn decode_step_op(data: &[u8]) -> CheckResult<StepOp> {
    let mut w = WireReader::new(data);
    let op = match w.byte()? {
        0 => {
            let m = w.matrix()?;
            w.finish()?;
            if !check_invertible(m) { return Err(CheckError::picture(24, "affine step has no usable inverse")); }
            StepOp::Affine(m)
        }
        1 => {
            let (style, vertical, bend, hd, vd) = (w.byte()?, w.bool()?, w.q()?, w.q()?, w.q()?);
            let rect = w.rect_raw()?;
            w.finish()?;
            if !(rect[2] > 0. && rect[3] > 0.)
                || style > 15 || !(-1.0..=1.0).contains(&bend) || !(-1.0..=1.0).contains(&hd) || !(-1.0..=1.0).contains(&vd)
                || (style == 0 && (bend != 0. || hd != 0. || vd != 0.))
            { return Err(CheckError::picture(26, "invalid bend parameters")); }
            StepOp::Bend { style, vertical, bend, hd, vd, rect }
        }
        2 => {
            let rect = w.rect_raw()?;
            if !(rect[2] > 0. && rect[3] > 0.) { return Err(CheckError::picture(26, "perspective rectangle must be positive")); }
            let corners = [w.xy()?, w.xy()?, w.xy()?, w.xy()?];
            w.finish()?;
            if !check_perspective_quad(corners) { return Err(CheckError::picture(27, "invalid perspective quadrilateral")); }
            StepOp::Perspective { rect, corners }
        }
        3 => {
            let rect = w.rect_raw()?;
            if !(rect[2] > 0. && rect[3] > 0.) { return Err(CheckError::picture(26, "grid rectangle must be positive")); }
            let breaks = |w: &mut WireReader<'_>| -> CheckResult<Vec<f64>> {
                let n = w.list_count(8, MAX_LIST)?;
                (0..n).map(|_| w.q()).collect()
            };
            let (u, v) = (breaks(&mut w)?, breaks(&mut w)?);
            let c_len = w.list_count(16, MAX_LIST)?;
            let controls: Vec<_> = (0..c_len).map(|_| w.xy()).collect::<CheckResult<_>>()?;
            w.finish()?;
            let breaks_ok = |b: &[f64]| b.len() >= 2 && b[0] == 0. && b[b.len() - 1] == 1. && b.windows(2).all(|p| p[0] < p[1]);
            let expected = u.len().checked_sub(1).and_then(|m| m.checked_mul(3)?.checked_add(1))
                .and_then(|cols| v.len().checked_sub(1).and_then(|n| n.checked_mul(3)?.checked_add(1))?.checked_mul(cols));
            if !breaks_ok(&u) || !breaks_ok(&v) || expected != Some(controls.len()) {
                return Err(CheckError::picture(26, "invalid grid breaks or controls"));
            }
            StepOp::Grid { rect, u: u.into(), v: v.into(), controls: controls.into() }
        }
        _ => return Err(CheckError::picture(11, "unsupported step opcode")),
    };
    if crate::authored::vector::map::PlaneMap::new(&op).is_none() {
        return Err(CheckError::picture(27, "step map exceeds numerical support"));
    }
    Ok(op)
}

pub fn encode_step_op(op: &StepOp) -> Vec<u8> {
    let mut w = WireWriter::new();
    match op {
        StepOp::Affine(m) => { w.byte(0); w.matrix(*m); }
        StepOp::Bend { style, vertical, bend, hd, vd, rect } => { w.byte(1); w.byte(*style); w.bool(*vertical); w.q(*bend); w.q(*hd); w.q(*vd); w.rect(*rect); }
        StepOp::Perspective { rect, corners } => { w.byte(2); w.rect(*rect); for c in corners { w.xy(*c); } }
        StepOp::Grid { rect, u, v, controls } => {
            w.byte(3); w.rect(*rect);
            w.u(u.len() as u64); for &x in u.iter() { w.q(x); }
            w.u(v.len() as u64); for &y in v.iter() { w.q(y); }
            w.u(controls.len() as u64); for &p in controls.iter() { w.xy(p); }
        }
    }
    w.into_bytes()
}
