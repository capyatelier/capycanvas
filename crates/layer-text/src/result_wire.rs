use layer_core::authored::{
    Affine64,
    text::{
        ActualFace, CoverageRef, FaceHint, FontDescriptor, FontSlant, Gradient, GradientKind,
        OutlineSegment, ResultDraw, ResultRef, Tag4, TextOutline, TextRange, TextResult,
        canon_f32, canon_f64,
    },
    vector::{Cap, FillRule, Join, Paint, PaintEntry, Stroke, Style, WidthProfile},
};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::package::vector_records::{put_varuint, put_zigzag};
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self::default()
    }
    fn byte(&mut self, v: u8) {
        self.out.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.out.push(u8::from(v));
    }
    fn u(&mut self, v: u64) {
        put_varuint(&mut self.out, v);
    }
    fn q(&mut self, v: f64) {
        self.out
            .extend_from_slice(&canon_f64(v).to_le_bytes());
    }
    fn h(&mut self, v: f32) {
        self.out
            .extend_from_slice(&canon_f32(v).to_le_bytes());
    }
    fn xy(&mut self, v: [f64; 2]) {
        self.q(v[0]);
        self.q(v[1]);
    }
    fn matrix(&mut self, m: Affine64) {
        for v in m.canonical().0 {
            self.q(v);
        }
    }
    fn tag4(&mut self, t: Tag4) {
        self.out.extend_from_slice(&t.0);
    }
    fn raw(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
    }
    fn blob(&mut self, b: &[u8]) {
        self.u(b.len() as u64);
        self.out.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) {
        self.blob(s.as_bytes());
    }
    fn range(&mut self, r: TextRange) {
        self.u(r.start);
        self.u(r.len);
    }
    fn blob_with(&mut self, f: impl FnOnce(&mut Self)) {
        let mut b = Self::new();
        f(&mut b);
        self.blob(&b.out);
    }
    fn attr(&mut self, num: u64, flags: u8, val: &[u8]) {
        self.u((num << 5) | u64::from(flags));
        self.blob(val);
    }
    fn attr_with(&mut self, num: u64, flags: u8, f: impl FnOnce(&mut Self)) {
        let mut b = Self::new();
        f(&mut b);
        self.attr(num, flags, &b.out);
    }
}

fn write_ref(w: &mut Writer, r: ResultRef) {
    w.range(r.base);
    match r.aux {
        Some((mark, aux)) => {
            w.bool(true);
            w.u(mark);
            w.range(aux);
        }
        None => w.bool(false),
    }
}

fn write_glyph(w: &mut Writer, g: Option<layer_core::authored::text::GlyphProv>) {
    match g {
        Some(g) => {
            w.bool(true);
            w.u(g.face);
            w.u(u64::from(g.gid));
        }
        None => w.bool(false),
    }
}

fn encode_font_descriptor(d: &FontDescriptor) -> Vec<u8> {
    let mut w = Writer::new();
    w.attr_with(1, 0, |b| {
        b.u(d.families.len() as u64);
        for f in d.families.iter() {
            b.str(f);
        }
    });
    if let Some(s) = &d.subfamily {
        w.attr(2, 0, s.as_bytes());
    }
    if let Some(s) = &d.postscript {
        w.attr(3, 0, s.as_bytes());
    }
    if let Some(s) = &d.version {
        w.attr(4, 0, s.as_bytes());
    }
    if let Some(v) = d.weight {
        w.attr_with(5, 0, |b| b.q(v));
    }
    if let Some(v) = d.width {
        w.attr_with(6, 0, |b| b.q(v));
    }
    if let Some(s) = d.slant {
        w.attr_with(7, 0, |b| match s {
            FontSlant::Upright => b.byte(0),
            FontSlant::Italic => b.byte(1),
            FontSlant::Oblique(a) => {
                b.byte(2);
                b.q(a);
            }
        });
    }
    if let Some(v) = d.face {
        w.attr_with(8, 0, |b| b.u(v));
    }
    if let Some(h) = &d.digest {
        w.attr(9, 0, h);
    }
    if let Some(s) = &d.catalog {
        w.attr(10, 0, s.as_bytes());
    }
    w.out
}

fn encode_outline(w: &mut Writer, o: &TextOutline) {
    w.byte(match o.rule {
        FillRule::NonZero => 0,
        FillRule::EvenOdd => 1,
    });
    w.u(o.contours.len() as u64);
    for c in o.contours.iter() {
        w.h(c.start[0]);
        w.h(c.start[1]);
        w.u(c.segments.len() as u64);
        for s in c.segments.iter() {
            match *s {
                OutlineSegment::Line(p) => {
                    w.byte(0);
                    w.h(p[0]);
                    w.h(p[1]);
                }
                OutlineSegment::Cubic(a, b, p) => {
                    w.byte(1);
                    w.h(a[0]);
                    w.h(a[1]);
                    w.h(b[0]);
                    w.h(b[1]);
                    w.h(p[0]);
                    w.h(p[1]);
                }
            }
        }
    }
}

fn encode_color_bytes(c: &RgbColor) -> [u8; 18] {
    let space = match c.space {
        RgbSpace::Srgb => 0u8,
        RgbSpace::DisplayP3 => 1,
        RgbSpace::AdobeRgb => 2,
        RgbSpace::ProPhoto => 3,
    };
    let (form, rgba) = match c.linear_rgb {
        Some([r, g, b]) => (1u8, [r, g, b, c.rgba[3]]),
        None => (0u8, c.rgba),
    };
    let mut out = [0u8; 18];
    out[0] = space;
    out[1] = form;
    for (i, v) in rgba.into_iter().enumerate() {
        let bytes = canon_f32(v).to_le_bytes();
        out[2 + i * 4..6 + i * 4].copy_from_slice(&bytes);
    }
    out
}

fn encode_gradient_bytes(g: &Gradient) -> Vec<u8> {
    let mut w = Writer::new();
    match g.kind {
        GradientKind::Linear { start, end } => {
            w.byte(0);
            w.xy(start);
            w.xy(end);
        }
        GradientKind::Radial {
            center0,
            radius0,
            center1,
            radius1,
        } => {
            w.byte(1);
            w.xy(center0);
            w.q(radius0);
            w.xy(center1);
            w.q(radius1);
        }
    }
    w.byte(g.box_mode as u8);
    w.byte(g.spread as u8);
    w.byte(g.mix as u8);
    w.matrix(g.transform);
    w.u(g.stops.len() as u64);
    for (off, color) in g.stops.iter() {
        w.q(*off);
        w.raw(&encode_color_bytes(color));
    }
    w.out
}

fn put_prop(out: &mut Vec<u8>, tag: u64, val: &[u8]) {
    put_varuint(out, tag);
    put_varuint(out, val.len() as u64);
    out.extend_from_slice(val);
}

fn put_rec(out: &mut Vec<u8>, kind: u64, id: u64, props: &[u8]) {
    put_varuint(out, kind);
    put_varuint(out, id);
    put_varuint(out, props.len() as u64);
    out.extend_from_slice(props);
}

fn encode_profile(profile: &WidthProfile) -> Vec<u8> {
    let mut out = Vec::new();
    put_varuint(&mut out, profile.knots().len() as u64);
    let mut prev_seg = 0u64;
    for k in profile.knots().iter() {
        let seg = u64::from(k.segment());
        put_varuint(&mut out, seg - prev_seg);
        prev_seg = seg;
        let same = k.left() == k.right();
        let flags = u8::from(k.t() == 0.0) | (u8::from(k.t() == 1.0) << 1) | (u8::from(same) << 2);
        out.push(flags);
        if k.t() != 0.0 && k.t() != 1.0 {
            out.extend_from_slice(&canon_f32(k.t() as f32).to_le_bytes());
        }
        out.extend_from_slice(&canon_f32(k.left() as f32).to_le_bytes());
        if !same {
            out.extend_from_slice(&canon_f32(k.right() as f32).to_le_bytes());
        }
    }
    out
}

fn encode_paint(paint: &Paint) -> Vec<u8> {
    const COLOR: u64 = 4 << 4;
    const GRADIENT: u64 = 9 << 4;
    const V13_COLOR: u64 = 13 << 5;
    const V27_GRADIENT: u64 = 27 << 5;
    let mut out = Vec::new();
    match paint {
        Paint::Color { color, .. } => {
            let mut props = Vec::new();
            put_prop(&mut props, V13_COLOR, &encode_color_bytes(color));
            put_rec(&mut out, COLOR, 0, &props);
        }
        Paint::Gradient { gradient, .. } => {
            let mut props = Vec::new();
            put_prop(&mut props, V27_GRADIENT, &encode_gradient_bytes(gradient));
            put_rec(&mut out, GRADIENT, 0, &props);
        }
        Paint::Opaque(rec) => put_rec(&mut out, rec.kind, rec.id, &rec.properties),
    }
    out
}

pub fn encode_style_bytes(style: &Style) -> Vec<u8> {
    const FILL: u64 = 2 << 4;
    const STROKE: u64 = 3 << 4;
    const V7_PAINT: u64 = (7 << 5) | 12;
    const V8_WIDTH: u64 = 8 << 5;
    const V9_CAP: u64 = 9 << 5;
    const V10_JOIN: u64 = 10 << 5;
    const V11_MITER: u64 = 11 << 5;
    const V12_PROFILE: u64 = 12 << 5;
    let _ = put_zigzag;

    let mut out = Vec::new();
    for entry in style.entries.iter() {
        match entry {
            PaintEntry::Fill(f) => {
                let mut props = Vec::new();
                put_prop(&mut props, V7_PAINT, &encode_paint(&f.paint));
                put_rec(&mut out, FILL, 0, &props);
            }
            PaintEntry::Stroke(s) => {
                let mut props = Vec::new();
                put_prop(&mut props, V7_PAINT, &encode_paint(&s.paint));
                if s.width != Stroke::DEFAULT_WIDTH {
                    let mut wb = Vec::new();
                    put_varuint(&mut wb, (s.width * 256.0).round() as u64);
                    put_prop(&mut props, V8_WIDTH, &wb);
                }
                if s.cap != Cap::Butt {
                    let c = match s.cap {
                        Cap::Butt => 0,
                        Cap::Round => 1,
                        Cap::Square => 2,
                    };
                    put_prop(&mut props, V9_CAP, &[c]);
                }
                if s.join != Join::Miter {
                    let j = match s.join {
                        Join::Miter => 0,
                        Join::Round => 1,
                        Join::Bevel => 2,
                    };
                    put_prop(&mut props, V10_JOIN, &[j]);
                }
                if s.miter_limit != Stroke::DEFAULT_MITER_LIMIT {
                    put_prop(
                        &mut props,
                        V11_MITER,
                        &canon_f64(s.miter_limit).to_le_bytes(),
                    );
                }
                if let Some(p) = &s.profile {
                    put_prop(&mut props, V12_PROFILE, &encode_profile(p));
                }
                put_rec(&mut out, STROKE, 0, &props);
            }
            PaintEntry::Opaque(rec) => put_rec(&mut out, rec.kind, rec.id, &rec.properties),
        }
    }
    out
}

fn write_cov_refs(w: &mut Writer, refs: &[CoverageRef]) {
    w.u(refs.len() as u64);
    for r in refs {
        match *r {
            CoverageRef::Instance(i) => {
                w.byte(0);
                w.u(i);
            }
            CoverageRef::Image(i) => {
                w.byte(1);
                w.u(i);
            }
        }
    }
}

fn write_draw_list(w: &mut Writer, draws: &[ResultDraw]) {
    w.u(draws.len() as u64);
    for d in draws {
        match d {
            ResultDraw::Shape { coverage, paints } => {
                w.byte(0);
                w.blob_with(|b| {
                    write_cov_refs(b, coverage);
                    b.blob(&encode_style_bytes(paints));
                });
            }
            ResultDraw::Image {
                media_key,
                transform,
                sampling,
                cluster,
                glyph,
            } => {
                w.byte(1);
                w.blob_with(|b| {
                    b.u(*media_key);
                    b.matrix(*transform);
                    b.byte(*sampling as u8);
                    match cluster {
                        Some(c) => {
                            b.bool(true);
                            b.u(*c);
                        }
                        None => b.bool(false),
                    }
                    write_glyph(b, *glyph);
                });
            }
            ResultDraw::Group { opacity, children } => {
                w.byte(2);
                w.blob_with(|b| {
                    b.q(*opacity);
                    write_draw_list(b, children);
                });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AxisBits(u32);
impl AxisBits {
    fn new(v: f32) -> Self {
        Self(canon_f32(v).to_bits())
    }
    fn f32(self) -> f32 {
        f32::from_bits(self.0)
    }
}
impl Ord for AxisBits {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.f32().total_cmp(&other.f32())
    }
}
impl PartialOrd for AxisBits {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

type HintKey = ([u8; 32], u64, Box<[(Tag4, AxisBits)]>);

fn canonical_axes(axes: &[(Tag4, f32)]) -> Box<[(Tag4, AxisBits)]> {
    let mut v: Vec<_> = axes.iter().map(|&(t, x)| (t, AxisBits::new(x))).collect();
    v.sort_by_key(|&(t, _)| t.0);
    v.into()
}

pub fn encode_text_result(r: &TextResult) -> Vec<u8> {
    let mut w = Writer::new();
    w.attr_with(1, 0, |b| b.range(r.consumed));
    let stamp = &r.playback.stamp;
    w.attr_with(2, 0, |b| {
        b.byte(stamp.mode as u8);
        b.str(&stamp.composer);
        b.str(&stamp.shaper);
        b.str(&stamp.unicode);
        match &stamp.data_hash {
            Some(h) => {
                b.bool(true);
                b.raw(h);
            }
            None => b.bool(false),
        }
    });
    w.attr_with(3, 0, |b| {
        b.u(r.faces.len() as u64);
        for f in r.faces.iter() {
            write_actual_face(b, f);
        }
    });
    w.attr_with(4, 0, |b| {
        b.u(r.fragments.len() as u64);
        for f in r.fragments.iter() {
            write_ref(b, f.source);
            b.xy(f.origin);
            b.xy(f.tangent);
            b.q(f.ascent);
            b.q(f.descent);
            b.u(f.row);
            b.u(f.region);
        }
    });
    w.attr_with(5, 0, |b| {
        b.u(r.clusters.len() as u64);
        for c in r.clusters.iter() {
            b.u(c.fragment);
            write_ref(b, c.source);
            match c.primary_face {
                Some(f) => {
                    b.bool(true);
                    b.u(f);
                }
                None => b.bool(false),
            }
            b.byte(c.bidi_level);
            b.xy(c.origin);
            b.xy(c.advance);
            b.u(c.stops.len() as u64);
            for s in c.stops.iter() {
                b.u(s.offset);
                b.xy(s.caret);
                b.byte(s.affinity as u8);
            }
        }
    });
    w.attr_with(6, 0, |b| {
        b.u(r.playback.outlines.len() as u64);
        for o in r.playback.outlines.iter() {
            encode_outline(b, o);
        }
    });
    w.attr_with(7, 0, |b| {
        b.u(r.playback.instances.len() as u64);
        for inst in r.playback.instances.iter() {
            b.u(inst.outline);
            write_glyph(b, inst.glyph);
            match inst.cluster {
                Some(c) => {
                    b.bool(true);
                    b.u(c);
                }
                None => b.bool(false),
            }
            b.matrix(inst.transform);
        }
    });
    w.attr_with(8, 0, |b| write_draw_list(b, &r.playback.ink));
    w.attr_with(9, 0, |b| write_cov_refs(b, &r.playback.silhouette));
    w.attr_with(10, 0, |b| b.q(r.fit));

    let r3_keys: HashSet<HintKey> = r
        .faces
        .iter()
        .filter_map(|f| {
            let d = f.descriptor.digest?;
            Some((d, f.descriptor.face.unwrap_or(0), canonical_axes(&f.axes)))
        })
        .collect();
    let mut usable: BTreeMap<HintKey, &FaceHint> = BTreeMap::new();
    for h in r.hints.iter() {
        let key = (h.digest, h.face, canonical_axes(&h.axes));
        if r3_keys.contains(&key) {
            usable.entry(key).or_insert(h);
        }
    }
    if !usable.is_empty() {
        w.attr_with(11, 1, |b| {
            b.u(usable.len() as u64);
            for (_, h) in usable {
                b.raw(&h.digest);
                b.u(h.face);
                let mut axes = h.axes.to_vec();
                axes.sort_by_key(|(t, _)| t.0);
                b.u(axes.len() as u64);
                for (t, v) in axes {
                    b.tag4(t);
                    b.h(v);
                }
                b.byte(h.class as u8);
                match h.x_height {
                    Some(x) => {
                        b.bool(true);
                        b.h(x);
                    }
                    None => b.bool(false),
                }
                let mut scripts = h.scripts.to_vec();
                scripts.sort_by_key(|s| s.0);
                b.u(scripts.len() as u64);
                for s in scripts {
                    b.tag4(s);
                }
            }
        });
    }
    let mut extras: Vec<_> = r.unknown_ignorable.iter().collect();
    extras.sort_by_key(|(n, _)| *n);
    for (n, v) in extras {
        w.attr(*n, 1, v);
    }
    w.out
}

fn write_actual_face(b: &mut Writer, f: &ActualFace) {
    b.blob(&encode_font_descriptor(&f.descriptor));
    let mut axes = f.axes.to_vec();
    axes.sort_by_key(|(t, _)| t.0);
    b.u(axes.len() as u64);
    for (t, v) in axes {
        b.tag4(t);
        b.h(v);
    }
    b.byte(f.synthesis);
    b.byte(f.reason as u8);
}
