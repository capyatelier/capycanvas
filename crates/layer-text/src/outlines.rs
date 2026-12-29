use crate::bold::thicken;
use harfrust::{Font, GlyphId};
use layer_core::authored::{
    text::{OutlineContour, OutlineSegment, TextOutline, canon_f32},
    vector::FillRule,
};
use read_fonts::model::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use std::collections::HashMap;
use std::sync::Arc;

struct OutlineBuilder {
    inv_upem: f64,
    contours: Vec<OutlineContour>,
    current_start: Option<[f64; 2]>,
    current_pt: [f64; 2],
    current_segs: Vec<OutlineSegment>,
}

impl OutlineBuilder {
    fn new(upem: u16) -> Self {
        let upem_f = f64::from(upem.max(1));
        Self {
            inv_upem: 1.0 / upem_f,
            contours: Vec::new(),
            current_start: None,
            current_pt: [0.0, 0.0],
            current_segs: Vec::new(),
        }
    }

    #[inline]
    fn to_em(&self, x: f32, y: f32) -> [f64; 2] {
        [f64::from(x) * self.inv_upem, -f64::from(y) * self.inv_upem]
    }

    #[inline]
    fn to_h(p: [f64; 2]) -> [f32; 2] {
        [canon_f32(p[0] as f32), canon_f32(p[1] as f32)]
    }

    fn flush_contour(&mut self) {
        if let Some(start) = self.current_start.take()
            && !self.current_segs.is_empty()
        {
            let segs = std::mem::take(&mut self.current_segs);
            self.contours.push(OutlineContour {
                start: Self::to_h(start),
                segments: segs.into(),
            });
        } else {
            self.current_segs.clear();
        }
    }

    fn finish(mut self) -> Option<TextOutline> {
        self.flush_contour();
        if self.contours.is_empty() {
            return None;
        }
        Some(TextOutline {
            rule: FillRule::NonZero,
            contours: self.contours.into(),
        })
    }
}

impl PathSink for OutlineBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush_contour();
        let p = self.to_em(x, y);
        self.current_start = Some(p);
        self.current_pt = p;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.to_em(x, y);
        self.current_segs.push(OutlineSegment::Line(Self::to_h(p)));
        self.current_pt = p;
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let p = self.current_pt;
        let q = self.to_em(cx0, cy0);
        let r = self.to_em(x, y);
        let c1 = [
            p[0] + (2.0 / 3.0) * (q[0] - p[0]),
            p[1] + (2.0 / 3.0) * (q[1] - p[1]),
        ];
        let c2 = [
            r[0] + (2.0 / 3.0) * (q[0] - r[0]),
            r[1] + (2.0 / 3.0) * (q[1] - r[1]),
        ];
        self.current_segs.push(OutlineSegment::Cubic(
            Self::to_h(c1),
            Self::to_h(c2),
            Self::to_h(r),
        ));
        self.current_pt = r;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let c1 = self.to_em(cx0, cy0);
        let c2 = self.to_em(cx1, cy1);
        let r = self.to_em(x, y);
        self.current_segs.push(OutlineSegment::Cubic(
            Self::to_h(c1),
            Self::to_h(c2),
            Self::to_h(r),
        ));
        self.current_pt = r;
    }

    fn close(&mut self) {
        self.flush_contour();
    }
}

pub fn extract_outline(
    font: &Font,
    gid: GlyphId,
    scratch: &mut Vec<u8>,
) -> Option<TextOutline> {
    let outlines = font.outline_glyphs();
    let glyph = outlines.get(gid)?;
    let needed = glyph.required_memory_size();
    if scratch.len() < needed {
        scratch.resize(needed, 0);
    }
    let mut builder = OutlineBuilder::new(font.units_per_em());
    let mem = if needed > 0 {
        DrawMemory::Buffer(&mut scratch[..needed])
    } else {
        DrawMemory::Scratch
    };
    glyph.draw(&DrawOptions::new(), mem, &mut builder).ok()?;
    builder.finish()
}

pub fn glyph_has_outline_ink(font: &Font, gid: GlyphId, scratch: &mut Vec<u8>) -> bool {
    struct InkDetector {
        has_segment: bool,
    }
    impl PathSink for InkDetector {
        fn move_to(&mut self, _x: f32, _y: f32) {}
        fn line_to(&mut self, _x: f32, _y: f32) {
            self.has_segment = true;
        }
        fn quad_to(&mut self, _cx0: f32, _cy0: f32, _x: f32, _y: f32) {
            self.has_segment = true;
        }
        fn curve_to(&mut self, _cx0: f32, _cy0: f32, _cx1: f32, _cy1: f32, _x: f32, _y: f32) {
            self.has_segment = true;
        }
        fn close(&mut self) {}
    }

    let outlines = font.outline_glyphs();
    let Some(glyph) = outlines.get(gid) else {
        return false;
    };
    let needed = glyph.required_memory_size();
    if scratch.len() < needed {
        scratch.resize(needed, 0);
    }
    let mut detector = InkDetector { has_segment: false };
    let mem = if needed > 0 {
        DrawMemory::Buffer(&mut scratch[..needed])
    } else {
        DrawMemory::Scratch
    };
    if glyph.draw(&DrawOptions::new(), mem, &mut detector).is_err() {
        return false;
    }
    detector.has_segment
}

pub fn glyph_has_color_or_bitmap(font: &Font, gid: GlyphId) -> bool {
    if font.color_glyphs().get(gid).is_some() {
        return true;
    }
    font.bitmap_strikes()
        .iter()
        .any(|strike| strike.get(gid).is_some())
}

pub fn rect_outline(x0: f32, y0: f32, x1: f32, y1: f32) -> TextOutline {
    TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [canon_f32(x0), canon_f32(y0)],
            segments: vec![
                OutlineSegment::Line([canon_f32(x1), canon_f32(y0)]),
                OutlineSegment::Line([canon_f32(x1), canon_f32(y1)]),
                OutlineSegment::Line([canon_f32(x0), canon_f32(y1)]),
            ]
            .into(),
        }]
        .into(),
    }
}

pub fn outline_key(o: &TextOutline) -> Arc<[u8]> {
    let mut out = vec![u8::from(matches!(o.rule, FillRule::EvenOdd))];
    out.extend_from_slice(&(o.contours.len() as u32).to_le_bytes());
    let pt = |out: &mut Vec<u8>, p: [f32; 2]| {
        out.extend_from_slice(&canon_f32(p[0]).to_bits().to_le_bytes());
        out.extend_from_slice(&canon_f32(p[1]).to_bits().to_le_bytes());
    };
    for c in o.contours.iter() {
        pt(&mut out, c.start);
        out.extend_from_slice(&(c.segments.len() as u32).to_le_bytes());
        for s in c.segments.iter() {
            match *s {
                OutlineSegment::Line(p) => { out.push(0); pt(&mut out, p); }
                OutlineSegment::Cubic(a, b, p) => { out.push(1); pt(&mut out, a); pt(&mut out, b); pt(&mut out, p); }
            }
        }
    }
    Arc::from(out)
}

const MAX_OUTLINE_FACES: usize = 32;

struct FaceOutlines {
    font_id: u64,
    face_index: u32,
    coords: Box<[i16]>,
    synthesis_bold: bool,
    stamp: u64,
    glyphs: HashMap<u32, Option<CachedOutline>>,
}

type CachedOutline = (Arc<TextOutline>, Arc<[u8]>);
#[derive(Default)]
pub struct OutlineCache {
    faces: Vec<FaceOutlines>,
    last_face: usize,
    clock: u64,
    scratch: Vec<u8>,
}

impl OutlineCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn face_slot(&mut self, font_id: u64, face_index: u32, font: &Font, synthesis_bold: bool) -> usize {
        let nc = font.normalized_coords();
        let matches = |f: &FaceOutlines| {
            f.font_id == font_id
                && f.face_index == face_index
                && f.synthesis_bold == synthesis_bold
                && f.coords.len() == nc.len()
                && f.coords.iter().zip(nc).all(|(&a, b)| a == b.to_bits())
        };
        if let Some(f) = self.faces.get(self.last_face) && matches(f) {
            return self.last_face;
        }
        self.clock += 1;
        if let Some(idx) = self.faces.iter().position(matches) {
            self.faces[idx].stamp = self.clock;
            self.last_face = idx;
            return idx;
        }
        let face = FaceOutlines {
            font_id,
            face_index,
            coords: nc.iter().map(|c| c.to_bits()).collect(),
            synthesis_bold,
            stamp: self.clock,
            glyphs: HashMap::new(),
        };
        let idx = if self.faces.len() < MAX_OUTLINE_FACES {
            self.faces.push(face);
            self.faces.len() - 1
        } else {
            let victim = self.faces.iter().enumerate().min_by_key(|(_, f)| f.stamp).map_or(0, |(i, _)| i);
            self.faces[victim] = face;
            victim
        };
        self.last_face = idx;
        idx
    }

    pub fn get_or_extract_with_key(
        &mut self,
        font_id: u64,
        face_index: u32,
        font: &Font,
        synthesis_bold: bool,
        gid: GlyphId,
    ) -> Option<(Arc<TextOutline>, Arc<[u8]>)> {
        let slot = self.face_slot(font_id, face_index, font, synthesis_bold);
        let gid_u32 = gid.to_u32();
        if let Some(cached) = self.faces[slot].glyphs.get(&gid_u32) {
            return cached.clone();
        }
        let outline = extract_outline(font, gid, &mut self.scratch).map(|o| {
            let final_o = if synthesis_bold {
                thicken(&o)
            } else {
                o
            };
            let k = outline_key(&final_o);
            (Arc::new(final_o), k)
        });
        self.faces[slot].glyphs.insert(gid_u32, outline.clone());
        outline
    }

    pub fn get_or_extract(
        &mut self,
        font_id: u64,
        face_index: u32,
        font: &Font,
        synthesis_bold: bool,
        gid: GlyphId,
    ) -> Option<Arc<TextOutline>> {
        self.get_or_extract_with_key(font_id, face_index, font, synthesis_bold, gid)
            .map(|(o, _)| o)
    }

    pub fn clear(&mut self) {
        self.faces.clear();
        self.last_face = 0;
    }

    pub fn len(&self) -> usize {
        self.faces.iter().map(|f| f.glyphs.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.faces.iter().all(|f| f.glyphs.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn face_count(&self) -> usize {
        self.faces.len()
    }
}

pub fn outline_bounds(outline: &TextOutline) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut include = |p: [f32; 2]| {
        let x = f64::from(p[0]);
        let y = f64::from(p[1]);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for c in outline.contours.iter() {
        include(c.start);
        for seg in c.segments.iter() {
            match *seg {
                OutlineSegment::Line(p) => include(p),
                OutlineSegment::Cubic(a, b, p) => {
                    include(a);
                    include(b);
                    include(p);
                }
            }
        }
    }
    if min_x.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}
