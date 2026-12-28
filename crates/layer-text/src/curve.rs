use crate::api::ComposeError;
use layer_core::authored::{
    text::{Frame, Length, LengthUnit, PathAlign, TextAlign, WritingMode, canon_f64},
    vector::{PathGeometry, Segment},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveSample {
    pub pos: [f64; 2],
    pub tangent: [f64; 2],
}

#[derive(Clone, Copy, Debug)]
struct ArcPiece {
    s_start: f64,
    s_end: f64,
    seg_index: usize,
    t0: f64,
    t1: f64,
    p0: [f64; 2],
    p1: [f64; 2],
    is_line: bool,
}

#[derive(Clone, Debug)]
pub struct MeasuredCurve {
    segments: Vec<Segment>,
    pieces: Vec<ArcPiece>,
    total_length: f64,
    closed: bool,
}

fn dist2d(a: [f64; 2], b: [f64; 2]) -> f64 {
    libm::hypot(b[0] - a[0], b[1] - a[1])
}

fn reverse_segment(seg: Segment) -> Segment {
    Segment {
        from: seg.to,
        control: [seg.control[1], seg.control[0]],
        to: seg.from,
    }
}

fn is_constant_segment(seg: &Segment) -> bool {
    seg.from == seg.control[0] && seg.from == seg.control[1] && seg.from == seg.to
}

fn segment_derivative(seg: &Segment, t: f64) -> [f64; 2] {
    let u = 1.0 - t;
    let p0 = seg.from;
    let p1 = seg.control[0];
    let p2 = seg.control[1];
    let p3 = seg.to;
    let dx = 3.0 * u * u * (p1[0] - p0[0])
        + 6.0 * u * t * (p2[0] - p1[0])
        + 3.0 * t * t * (p3[0] - p2[0]);
    let dy = 3.0 * u * u * (p1[1] - p0[1])
        + 6.0 * u * t * (p2[1] - p1[1])
        + 3.0 * t * t * (p3[1] - p2[1]);
    [dx, dy]
}

fn segment_tangent(seg: &Segment, t: f64) -> [f64; 2] {
    let d = segment_derivative(seg, t);
    let len = libm::hypot(d[0], d[1]);
    if len > 1e-12 {
        return [d[0] / len, d[1] / len];
    }
    let eps = 1e-5;
    let t_alt = if t < 0.5 {
        (t + eps).min(1.0)
    } else {
        (t - eps).max(0.0)
    };
    let d2 = segment_derivative(seg, t_alt);
    let len2 = libm::hypot(d2[0], d2[1]);
    if len2 > 1e-12 {
        return [d2[0] / len2, d2[1] / len2];
    }
    let chord = [seg.to[0] - seg.from[0], seg.to[1] - seg.from[1]];
    let clen = libm::hypot(chord[0], chord[1]);
    if clen > 1e-12 {
        [chord[0] / clen, chord[1] / clen]
    } else {
        [1.0, 0.0]
    }
}

fn subdivide_arc(
    seg: Segment,
    seg_index: usize,
    t0: f64,
    t1: f64,
    depth: u32,
    s_cursor: &mut f64,
    out: &mut Vec<ArcPiece>,
) {
    let chord = dist2d(seg.from, seg.to);
    if seg.is_line() {
        if chord > 0.0 {
            let s_start = *s_cursor;
            let s_end = s_start + chord;
            *s_cursor = s_end;
            out.push(ArcPiece {
                s_start,
                s_end,
                seg_index,
                t0,
                t1,
                p0: seg.from,
                p1: seg.to,
                is_line: true,
            });
        }
        return;
    }
    let poly = dist2d(seg.from, seg.control[0])
        + dist2d(seg.control[0], seg.control[1])
        + dist2d(seg.control[1], seg.to);
    let mid_chord = [0.5 * (seg.from[0] + seg.to[0]), 0.5 * (seg.from[1] + seg.to[1])];
    let mid_err = dist2d(seg.point(0.5), mid_chord);
    if depth >= 14
        || ((poly - chord) <= 1e-7 * (1.0 + poly) && mid_err <= 1e-6 * (1.0 + chord))
    {
        let len = 0.5 * (chord + poly);
        if len > 0.0 {
            let s_start = *s_cursor;
            let s_end = s_start + len;
            *s_cursor = s_end;
            out.push(ArcPiece {
                s_start,
                s_end,
                seg_index,
                t0,
                t1,
                p0: seg.from,
                p1: seg.to,
                is_line: false,
            });
        }
        return;
    }
    let (left, right) = seg.split(0.5);
    let tm = 0.5 * (t0 + t1);
    subdivide_arc(left, seg_index, t0, tm, depth + 1, s_cursor, out);
    subdivide_arc(right, seg_index, tm, t1, depth + 1, s_cursor, out);
}

impl MeasuredCurve {
    pub fn from_geometry(geo: &PathGeometry, reverse: bool) -> Result<Self, ComposeError> {
        let subpaths = geo.subpaths();
        if subpaths.len() != 1 {
            return Err(ComposeError::InvalidFrame(
                "Path frame requires exactly one subpath",
            ));
        }
        let sp = &subpaths[0];
        let mut raw_segs: Vec<Segment> = sp
            .segments()
            .filter(|s| !is_constant_segment(s))
            .collect();
        if raw_segs.is_empty() {
            return Err(ComposeError::InvalidFrame(
                "Path frame curve has no nonconstant segment",
            ));
        }
        if reverse {
            raw_segs.reverse();
            for s in &mut raw_segs {
                *s = reverse_segment(*s);
            }
        }

        let mut pieces = Vec::new();
        let mut s_cursor = 0.0f64;
        for (idx, seg) in raw_segs.iter().copied().enumerate() {
            subdivide_arc(seg, idx, 0.0, 1.0, 0, &mut s_cursor, &mut pieces);
        }
        if s_cursor <= 0.0 || !s_cursor.is_finite() {
            return Err(ComposeError::InvalidFrame(
                "Path frame curve has zero length",
            ));
        }
        Ok(Self {
            segments: raw_segs,
            pieces,
            total_length: s_cursor,
            closed: sp.closed,
        })
    }

    pub fn total_length(&self) -> f64 {
        self.total_length
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn resolve_window(&self, start: Option<Length>, end: Option<Length>) -> (f64, f64) {
        let len = self.total_length;
        let to_px = |l: Length| match l.unit {
            LengthUnit::Px => l.value,
            LengthUnit::Fraction => l.value * len,
            LengthUnit::Em => l.value,
        };
        let raw_start = start.map_or(0.0, to_px);
        let raw_end = match end {
            Some(l) => to_px(l),
            None => {
                if self.closed {
                    raw_start + len
                } else {
                    len
                }
            }
        };

        if !self.closed {
            let s0 = raw_start.clamp(0.0, len);
            let s1 = raw_end.clamp(0.0, len);
            if s1 <= s0 {
                (s0, 0.0)
            } else {
                (s0, s1 - s0)
            }
        } else {
            let diff = raw_end - raw_start;
            if diff <= 0.0 {
                (raw_start.rem_euclid(len), 0.0)
            } else {
                let capped = diff.min(len);
                (raw_start.rem_euclid(len), capped)
            }
        }
    }

    pub fn sample(&self, station: f64) -> CurveSample {
        let s = if self.closed {
            station.rem_euclid(self.total_length)
        } else {
            station.clamp(0.0, self.total_length)
        };
        if self.pieces.is_empty() {
            return CurveSample {
                pos: [0.0, 0.0],
                tangent: [1.0, 0.0],
            };
        }
        if !self.closed && station >= self.total_length {
            let last_seg = self.segments.last().unwrap();
            return CurveSample {
                pos: [canon_f64(last_seg.to[0]), canon_f64(last_seg.to[1])],
                tangent: normalize_unit(segment_tangent(last_seg, 1.0)),
            };
        }
        if s <= 0.0 {
            let first_seg = &self.segments[0];
            return CurveSample {
                pos: [canon_f64(first_seg.from[0]), canon_f64(first_seg.from[1])],
                tangent: normalize_unit(segment_tangent(first_seg, 0.0)),
            };
        }

        let idx = self
            .pieces
            .partition_point(|p| p.s_end < s)
            .min(self.pieces.len() - 1);
        let piece = &self.pieces[idx];
        let span = (piece.s_end - piece.s_start).max(1e-12);
        let frac = ((s - piece.s_start) / span).clamp(0.0, 1.0);
        if piece.is_line {
            let pos = [
                piece.p0[0] + (piece.p1[0] - piece.p0[0]) * frac,
                piece.p0[1] + (piece.p1[1] - piece.p0[1]) * frac,
            ];
            let tan = normalize_unit([piece.p1[0] - piece.p0[0], piece.p1[1] - piece.p0[1]]);
            return CurveSample {
                pos: [canon_f64(pos[0]), canon_f64(pos[1])],
                tangent: tan,
            };
        }
        let seg = &self.segments[piece.seg_index];
        let t = piece.t0 + (piece.t1 - piece.t0) * frac;
        let pos = seg.point(t);
        let tan = normalize_unit(segment_tangent(seg, t));
        CurveSample {
            pos: [canon_f64(pos[0]), canon_f64(pos[1])],
            tangent: tan,
        }
    }
}

fn normalize_unit(v: [f64; 2]) -> [f64; 2] {
    let len = libm::hypot(v[0], v[1]);
    if len > 1e-12 {
        [canon_f64(v[0] / len), canon_f64(v[1] / len)]
    } else {
        [1.0, 0.0]
    }
}

pub fn path_alignment_shift(
    align: PathAlign,
    flip_normal: bool,
    ascent: f64,
    descent: f64,
) -> f64 {
    let base = match align {
        PathAlign::Baseline => 0.0,
        PathAlign::Ascender => -ascent,
        PathAlign::Descender => descent,
        PathAlign::Center => 0.5 * (descent - ascent),
    };
    if flip_normal { -base } else { base }
}

pub fn path_anchor_offset(
    align: TextAlign,
    para_level: u8,
    window_len: f64,
    total_advance: f64,
    start_indent: f64,
    end_indent: f64,
) -> f64 {
    let is_rtl = para_level % 2 == 1;
    let low = if is_rtl { end_indent } else { start_indent };
    let high = window_len - if is_rtl { start_indent } else { end_indent };
    let avail = (high - low).max(0.0);
    match align {
        TextAlign::Left => low,
        TextAlign::Right => high - total_advance,
        TextAlign::Center => low + 0.5 * (avail - total_advance),
        TextAlign::Start | TextAlign::Justify => {
            if is_rtl {
                high - total_advance
            } else {
                low
            }
        }
        TextAlign::End => {
            if is_rtl {
                low
            } else {
                high - total_advance
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn curve_cell_transform(
    sample: CurveSample,
    writing: WritingMode,
    is_sideways: bool,
    normal_shift: f64,
    local_dx: f64,
    local_dy: f64,
    sx: f64,
    sy: f64,
) -> [f64; 6] {
    let [tx, ty] = sample.tangent;
    let asc_x = ty;
    let asc_y = -tx;
    let base_x = sample.pos[0] + asc_x * normal_shift;
    let base_y = sample.pos[1] + asc_y * normal_shift;

    if writing == WritingMode::HorizontalTb || is_sideways {
        let px = base_x + tx * local_dx - ty * local_dy;
        let py = base_y + ty * local_dx + tx * local_dy;
        [
            canon_f64(tx * sx),
            canon_f64(ty * sx),
            canon_f64(-ty * sy),
            canon_f64(tx * sy),
            canon_f64(px),
            canon_f64(py),
        ]
    } else {
        let px = base_x + ty * local_dx + tx * local_dy;
        let py = base_y - tx * local_dx + ty * local_dy;
        [
            canon_f64(ty * sx),
            canon_f64(-tx * sx),
            canon_f64(tx * sy),
            canon_f64(ty * sy),
            canon_f64(px),
            canon_f64(py),
        ]
    }
}

pub fn frame_curve(frame: &Frame) -> Result<MeasuredCurve, ComposeError> {
    let geo = frame
        .curve
        .as_ref()
        .ok_or(ComposeError::InvalidFrame("Path frame missing curve"))?;
    let reverse = (frame.path_flags.unwrap_or(0) & 1) != 0;
    MeasuredCurve::from_geometry(geo, reverse)
}
