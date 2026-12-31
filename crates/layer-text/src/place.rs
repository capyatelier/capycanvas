use crate::analyze::{Boundaries, Paragraph};
use crate::annotations::{
    ShapedReadingPair, ZHUYIN_NEUTRAL_HEIGHT_OVER_EM, combined_cell_side_rows,
    is_zhuyin_neutral_tone, is_zhuyin_side_tone, unit_eligible_for_emphasis, zhuyin_room_px,
    zhuyin_stack_metrics,
};
use crate::api::{
    COMPOSER_STAMP, CaretGeometry, ClusterEditInfo, ComposeError, EditMap, LineEditInfo, Proposal,
    ProposalMedia, SHAPER_STAMP, UNICODE_STAMP,
};
use crate::breaks::{FlowLayout, PlacedLine, PlacedUnit};
use crate::color::{
    GlyphColorVisual, bake_em_style_to_frame, extract_color_visual, foreground_from_style,
};
use crate::compose::{FastHash, LayoutCache};
use crate::curve::{CurveSample, MeasuredCurve, curve_cell_transform};
use crate::display::ResolvedOrientation;
use crate::east_asian::punct_placement_offset_em;
use crate::fonts::InstantiatedFace;
use crate::metrics::{
    LineBandMetrics, UnitMetrics, default_mixed_size_align, face_line_metrics,
    mixed_size_baseline_offset,
};
use crate::outlines::{OutlineCache, outline_key, rect_outline};
use crate::paint::{
    GradientBoxes, LeafKind, LeafPaintItem, RunBoundsTable, bake_style, build_draws,
    default_black_style, style_has_frame_gradient, style_key,
};
use crate::shape::{ShapedGlyph, ShapedParagraph, UnitKind};
use crate::treat::{
    CellBox, LocalBasis, ReadingTreatment, TreatmentPlan, caret_correction, first_base_byte,
    merge_bounds, union_frame_bounds,
};
use harfrust::GlyphId;
use layer_core::authored::{
    Affine64,
    text::{
        ActualFace, CaretAffinity, CaretStop, CoverageRef, FaceHint, GlyphProv,
        ImageSampling, MAX_SMALL_TABLE, OutlineContour, OutlineSegment,
        OverlapMode, ReadingLayout, ResultCluster, ResultDraw, ResultFragment, ResultInstance,
        ResultMode, ResultRef, ResultStamp, SpanBody, Story, Tag4, TextOutline, TextPlayback,
        TextRange, TextResult, UnderlineSide, WritingMode, canon_f32, canon_f64, finite,
    },
    vector::{FillRule, Style},
};
use layer_core::package::text_result::InkBudget;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

const SYNTH_ITALIC_SHEAR: f64 = -0.212_556_56;

fn missing_box_outline() -> TextOutline {
    let outer = OutlineContour {
        start: [0.05, -0.75],
        segments: vec![
            OutlineSegment::Line([0.55, -0.75]),
            OutlineSegment::Line([0.55, 0.0]),
            OutlineSegment::Line([0.05, 0.0]),
        ]
        .into(),
    };
    let inner = OutlineContour {
        start: [0.12, -0.68],
        segments: vec![
            OutlineSegment::Line([0.12, -0.07]),
            OutlineSegment::Line([0.48, -0.07]),
            OutlineSegment::Line([0.48, -0.68]),
        ]
        .into(),
    };
    TextOutline {
        rule: FillRule::NonZero,
        contours: vec![outer, inner].into(),
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FaceInternKey {
    key_id: u64,
    face_index: u32,
    axes_bits: Vec<(Tag4, u32)>,
    synthesis: u8,
    reason: u8,
}

impl FaceInternKey {
    fn from_inst(inst: &InstantiatedFace) -> Self {
        let mut axes_bits: Vec<(Tag4, u32)> = inst
            .effective_axes
            .iter()
            .map(|&(t, v)| (t, canon_f32(v).to_bits()))
            .collect();
        axes_bits.sort_by_key(|(t, _)| t.0);
        Self {
            key_id: inst.loaded.key.0,
            face_index: inst.loaded.face_index,
            axes_bits,
            synthesis: inst.synthesis,
            reason: inst.reason as u8,
        }
    }
}

fn outline_ink_bounds(outline: &TextOutline, sx: f64, sy: f64) -> [f64; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut visit = |p: [f32; 2]| {
        let (x, y) = (f64::from(p[0]) * sx, f64::from(p[1]) * sy);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    for c in outline.contours.iter() {
        visit(c.start);
        for seg in c.segments.iter() {
            match *seg {
                OutlineSegment::Line(p) => visit(p),
                OutlineSegment::Cubic(p1, p2, p3) => {
                    visit(p1);
                    visit(p2);
                    visit(p3);
                }
            }
        }
    }
    if x0.is_finite() { [x0, y0, x1, y1] } else { [0.0, -sy, sx, 0.0] }
}

#[derive(Clone)]
struct PendingInstance {
    outline: Arc<TextOutline>,
    outline_key: Arc<[u8]>,
    glyph_face: Option<Arc<InstantiatedFace>>,
    gid: Option<u32>,
    cluster: Option<u64>,
    transform: Affine64,
    in_silhouette: bool,
    line_idx: usize,
}

fn can_cache_para(story: &Story, para: &Paragraph, sp: &ShapedParagraph, lines_p: &[PlacedLine], char_fg: &[bool]) -> bool {
    !lines_p.is_empty()
        && !lines_p.iter().any(|l| l.visual_units.iter().any(|u| u.path_sample.is_some()))
        && !story.spans.iter().any(|s| matches!(s.body, SpanBody::Treatment(_)) && (s.range.start as usize).saturating_add(s.range.len as usize) > para.story_start && (s.range.start as usize) < para.story_end)
        && !char_fg.get(para.insertion_style).copied().unwrap_or(false)
        && !sp.units.iter().any(|u| char_fg.get(u.first_char_style).copied().unwrap_or(false)
            || matches!(&u.kind, UnitKind::Combined(c) if c.sub_units.iter().any(|su| char_fg.get(su.first_char_style).copied().unwrap_or(false))))
        && !sp.annotations.reading_pairs.iter().any(|rp| rp.reading_style.paint.as_deref().is_some_and(style_has_frame_gradient))
}

fn assembly_cache_key(para_key: [u64; 2], lines_p: &[PlacedLine], para_start: usize) -> [u64; 2] {
    let mut h = FastHash::new();
    h.u64(para_key[0]);
    h.u64(para_key[1]);
    h.u64(lines_p.len() as u64);
    let f = |v: f64| canon_f64(v).to_bits();
    for l in lines_p {
        let PlacedLine {
            row: _, region: _, para_index: _, baseline_origin: _,
            story_start, story_end, content_end, unit_range, tangent, band,
            paragraph_level, inline_start, inline_end, is_last_line_of_para, visual_units,
        } = l;
        let LineBandMetrics {
            ascent, descent, leading: _, sideways_baseline_shift,
            over_underline, over_emphasis, over_reading,
            under_underline, under_emphasis, under_reading,
        } = *band;
        for v in [
            (*story_start - para_start) as u64, (*story_end - para_start) as u64, (*content_end - para_start) as u64,
            unit_range.0 as u64, unit_range.1 as u64, f(tangent[0]), f(tangent[1]),
            f(*inline_start), f(*inline_end), f(ascent), f(descent), f(sideways_baseline_shift),
            f(over_underline), f(over_emphasis), f(over_reading), f(under_underline), f(under_emphasis), f(under_reading),
            visual_units.len() as u64,
            u64::from(*paragraph_level) | (u64::from(*is_last_line_of_para) << 8),
        ] { h.u64(v); }
        for pu in visual_units {
            let PlacedUnit {
                para_index: _, unit_index, bidi_level, inline_offset, inline_advance, tracking_after,
                extra_justify, is_trailing_ws, metrics, path_sample, path_normal_shift, override_glyphs,
            } = pu;
            let UnitMetrics {
                inline_advance: m_adv, tracking_after: m_trk, ascent: m_asc, descent: m_desc,
                baseline_shift, sideways_center_shift, position_scale, leading: _,
                reading_pad, reading_over, zhuyin_extra,
            } = *metrics;
            let flags = u64::from(*is_trailing_ws)
                | (u64::from(*bidi_level) << 1)
                | (u64::from(path_sample.is_some()) << 9)
                | (u64::from(override_glyphs.is_some()) << 10);
            for v in [
                *unit_index as u64, f(*inline_offset), f(*inline_advance), f(*tracking_after),
                f(*extra_justify), f(*path_normal_shift), f(m_adv), f(m_trk), f(m_asc), f(m_desc),
                f(baseline_shift), f(sideways_center_shift), f(position_scale),
                f(reading_pad[0]), f(reading_pad[1]), f(reading_over[0]), f(reading_over[1]), f(zhuyin_extra), flags,
            ] { h.u64(v); }
            if let Some(gs) = override_glyphs {
                h.u64(gs.len() as u64);
                for &ShapedGlyph { gid, x_advance, y_advance, x_offset, y_offset, unsafe_to_break, unsafe_to_concat, safe_to_insert_tatweel } in gs {
                    let gflags = u64::from(unsafe_to_break)
                        | (u64::from(unsafe_to_concat) << 1)
                        | (u64::from(safe_to_insert_tatweel) << 2);
                    h.u64(u64::from(gid) | (u64::from(x_advance as u32) << 32));
                    h.u64(u64::from(y_advance as u32) | (u64::from(x_offset as u32) << 32));
                    h.u64(u64::from(y_offset as u32) | (gflags << 32));
                }
            }
        }
    }
    h.finish()
}

#[inline]
fn shift_pt(bo: [f64; 2], p: [f64; 2]) -> [f64; 2] { [canon_f64(bo[0] + p[0]), canon_f64(bo[1] + p[1])] }
#[inline]
fn shift_affine(bo: [f64; 2], m: Affine64) -> Affine64 {
    Affine64([m.0[0], m.0[1], m.0[2], m.0[3], canon_f64(bo[0] + m.0[4]), canon_f64(bo[1] + m.0[5])])
}

#[derive(Default)]
struct FaceInterner {
    last: Option<(usize, u64)>,
    ptr_map: HashMap<usize, u64>,
    face_map: HashMap<FaceInternKey, u64>,
    faces: Vec<ActualFace>,
    face_insts: Vec<Arc<InstantiatedFace>>,
}

impl FaceInterner {
    fn intern(&mut self, inst: &Arc<InstantiatedFace>) -> Result<u64, ComposeError> {
        let ptr = Arc::as_ptr(inst) as usize;
        if let Some((last_ptr, idx)) = self.last && last_ptr == ptr {
            return Ok(idx);
        }
        if let Some(&idx) = self.ptr_map.get(&ptr) {
            self.last = Some((ptr, idx));
            return Ok(idx);
        }
        let key = FaceInternKey::from_inst(inst);
        if let Some(&idx) = self.face_map.get(&key) {
            self.ptr_map.insert(ptr, idx);
            self.last = Some((ptr, idx));
            return Ok(idx);
        }
        if self.faces.len() >= MAX_SMALL_TABLE { return Err(ComposeError::AdmissionExceeded("R3 faces exceed 65,536")); }
        let idx = self.faces.len() as u64;
        self.faces.push(inst.to_actual_face());
        self.face_insts.push(Arc::clone(inst));
        self.face_map.insert(key, idx);
        self.ptr_map.insert(ptr, idx);
        self.last = Some((ptr, idx));
        Ok(idx)
    }
}

#[derive(Default)]
pub(crate) struct AsmSink {
    faces_tbl: FaceInterner,
    fragments: Vec<ResultFragment>,
    frag_line_idx: Vec<usize>,
    clusters: Vec<ResultCluster>,
    cluster_line_idx: Vec<usize>,
    total_stops: usize,
    edit_lines: Vec<LineEditInfo>,
    pending_instances: Vec<PendingInstance>,
    paint_leaves: Vec<LeafPaintItem>,
    pending_media: Vec<ProposalMedia>,
    silhouette_entries: Vec<CoverageRef>,
    next_image_leaf_id: u64,
    next_unit_group: usize,
    next_leaf_seq: u32,
    had_uncacheable_glyph: bool,
}

#[derive(Clone, Copy)]
struct GlyphSlot {
    cluster: Option<u64>,
    in_silhouette: bool,
    line_idx: usize,
    source_start: usize,
    is_aux: bool,
    stacked: bool,
    unit_group_id: usize,
    piece_start: u32,
    piece_len: u16,
}

impl AsmSink {
    #[allow(clippy::too_many_arguments)]
    fn push_instance(
        &mut self,
        outline: Arc<TextOutline>,
        outline_key: Arc<[u8]>,
        glyph_face: Option<Arc<InstantiatedFace>>,
        gid: Option<u32>,
        transform: Affine64,
        paint: Option<Arc<Style>>,
        paint_key: Arc<[u8]>,
        slot: GlyphSlot,
    ) {
        let pid = self.pending_instances.len();
        self.pending_instances.push(PendingInstance {
            outline,
            outline_key,
            glyph_face,
            gid,
            cluster: slot.cluster,
            transform,
            in_silhouette: slot.in_silhouette,
            line_idx: slot.line_idx,
        });
        if slot.in_silhouette {
            self.silhouette_entries.push(CoverageRef::Instance(pid as u64));
        }
        let seq = self.next_leaf_seq;
        self.next_leaf_seq += 1;
        self.paint_leaves.push(LeafPaintItem {
            kind: LeafKind::Instance(pid),
            cov_ref: CoverageRef::Instance(pid as u64),
            letter_coverage: slot.in_silhouette,
            source_start: slot.source_start,
            is_aux: slot.is_aux,
            seq,
            stacked: slot.stacked,
            unit_group_id: slot.unit_group_id,
            paint,
            paint_key,
            piece_start: slot.piece_start,
            piece_len: slot.piece_len,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn try_emit_color_glyph(
        &mut self,
        face: &Arc<InstantiatedFace>,
        gid: u32,
        face_size: f64,
        paint: Option<&Style>,
        base_m: Affine64,
        treat_m: Affine64,
        slot: GlyphSlot,
        empty_key: &Arc<[u8]>,
        outline_cache: &mut OutlineCache,
    ) -> Result<bool, ComposeError> {
        let Some(color_vis) = face.loaded.has_color_or_bitmap.then(|| {
            extract_color_visual(face, GlyphId::new(gid), face_size, foreground_from_style(paint), outline_cache)
        }).flatten() else {
            return Ok(false);
        };
        let glyph_m = treat_m.compose(base_m);
        match color_vis {
            GlyphColorVisual::VectorLayers(layers) => {
                let layer_slot = GlyphSlot { stacked: true, ..slot };
                for layer in layers {
                    if layer.has_gradient_in_em {
                        self.had_uncacheable_glyph = true;
                    }
                    let m = glyph_m.compose(layer.local_transform_em).canonical();
                    let lp = if layer.has_gradient_in_em {
                        bake_em_style_to_frame(&layer.paint, glyph_m, base_m)
                            .map_err(ComposeError::AdmissionExceeded)?
                    } else {
                        layer.paint
                    };
                    let lkey = style_key(&lp);
                    let okey = outline_key(&layer.outline);
                    self.push_instance(
                        Arc::new(layer.outline),
                        okey,
                        Some(Arc::clone(face)),
                        Some(gid),
                        m,
                        Some(lp),
                        lkey,
                        layer_slot,
                    );
                }
            }
            GlyphColorVisual::Bitmap { media, pixel_to_em, has_coverage } => {
                self.had_uncacheable_glyph = true;
                let media_key = if let Some(pos) = self.pending_media.iter().position(|m| m == &media) {
                    pos as u64
                } else {
                    let k = self.pending_media.len() as u64;
                    self.pending_media.push(media);
                    k
                };
                let r3_idx = self.faces_tbl.intern(face)?;
                let img_m = glyph_m.compose(pixel_to_em).canonical();
                let leaf_id = self.next_image_leaf_id;
                self.next_image_leaf_id += 1;
                let cov = has_coverage && slot.in_silhouette;
                if cov {
                    self.silhouette_entries.push(CoverageRef::Image(leaf_id));
                }
                let seq = self.next_leaf_seq;
                self.next_leaf_seq += 1;
                self.paint_leaves.push(LeafPaintItem {
                    kind: LeafKind::Image {
                        image_leaf_id: leaf_id,
                        media_key,
                        transform: img_m,
                        sampling: ImageSampling::Linear,
                        cluster: slot.cluster,
                        glyph: Some(GlyphProv { face: r3_idx, gid }),
                    },
                    cov_ref: CoverageRef::Image(leaf_id),
                    letter_coverage: cov,
                    source_start: slot.source_start,
                    is_aux: slot.is_aux,
                    seq,
                    stacked: true,
                    unit_group_id: slot.unit_group_id,
                    paint: None,
                    paint_key: Arc::clone(empty_key),
                    piece_start: slot.piece_start,
                    piece_len: slot.piece_len,
                });
            }
        }
        Ok(true)
    }
}

fn emit_cached_para(cached: &AsmSink, lines_p: &[PlacedLine], p_start: usize, p_idx: usize, sink: &mut AsmSink) -> Result<(), ComposeError> {
    let p_u64 = p_start as u64;
    let face_remap: Vec<u64> = cached.faces_tbl.face_insts.iter().map(|i| sink.faces_tbl.intern(i)).collect::<Result<_, _>>()?;
    let (frag_base, cl_base, inst_base, ug_base, seq_base) = (
        sink.fragments.len() as u64,
        sink.clusters.len() as u64,
        sink.pending_instances.len(),
        sink.next_unit_group,
        sink.next_leaf_seq,
    );
    sink.next_unit_group += cached.next_unit_group;
    sink.next_leaf_seq += cached.next_leaf_seq;
    sink.total_stops = sink.total_stops.saturating_add(cached.total_stops);
    sink.fragments.reserve(cached.fragments.len());
    sink.clusters.reserve(cached.clusters.len());
    sink.pending_instances.reserve(cached.pending_instances.len());
    sink.paint_leaves.reserve(cached.paint_leaves.len());
    sink.silhouette_entries.reserve(cached.silhouette_entries.len());
    sink.edit_lines.reserve(cached.edit_lines.len());
    sink.fragments.extend(cached.fragments.iter().zip(&cached.frag_line_idx).map(|(f, &li)| ResultFragment {
        source: ResultRef { base: TextRange::new(f.source.base.start + p_u64, f.source.base.len), aux: f.source.aux },
        origin: shift_pt(lines_p[li].baseline_origin, f.origin), row: lines_p[li].row, region: lines_p[li].region, ..*f
    }));
    sink.clusters.extend(cached.clusters.iter().zip(&cached.cluster_line_idx).map(|(c, &li)| {
        let (bo, shift_s) = (lines_p[li].baseline_origin, c.source.aux.is_none());
        ResultCluster {
            fragment: c.fragment + frag_base,
            source: ResultRef { base: TextRange::new(c.source.base.start + p_u64, c.source.base.len), aux: c.source.aux },
            primary_face: c.primary_face.map(|lf| face_remap[lf as usize]),
            origin: shift_pt(bo, c.origin),
            stops: c.stops.iter().map(|s| CaretStop { offset: if shift_s { s.offset + p_u64 } else { s.offset }, caret: shift_pt(bo, s.caret), affinity: s.affinity }).collect(),
            ..*c
        }
    }));
    sink.pending_instances.extend(cached.pending_instances.iter().map(|pi| PendingInstance {
        outline: Arc::clone(&pi.outline), outline_key: Arc::clone(&pi.outline_key), glyph_face: pi.glyph_face.clone(),
        cluster: pi.cluster.map(|c| c + cl_base), transform: shift_affine(lines_p[pi.line_idx].baseline_origin, pi.transform), ..*pi
    }));
    sink.paint_leaves.extend(cached.paint_leaves.iter().filter_map(|leaf| match leaf.kind {
        LeafKind::Instance(old) => Some(LeafPaintItem {
            kind: LeafKind::Instance(old + inst_base), cov_ref: CoverageRef::Instance((old + inst_base) as u64),
            source_start: leaf.source_start + p_start, seq: leaf.seq + seq_base,
            unit_group_id: leaf.unit_group_id + ug_base,
            paint: leaf.paint.clone(), paint_key: Arc::clone(&leaf.paint_key), piece_start: 0, piece_len: 0, ..*leaf
        }),
        LeafKind::Image { .. } => None,
    }));
    sink.silhouette_entries.extend(cached.silhouette_entries.iter().filter_map(|&e| match e {
        CoverageRef::Instance(pid) => Some(CoverageRef::Instance(pid + inst_base as u64)),
        CoverageRef::Image(_) => None,
    }));
    sink.edit_lines.extend(cached.edit_lines.iter().enumerate().map(|(li, el)| {
        let (line, bo) = (&lines_p[li], lines_p[li].baseline_origin);
        LineEditInfo {
            row: line.row, region: line.region, paragraph_index: p_idx, baseline_origin: bo, tangent: line.tangent,
            source_range: TextRange::new(el.source_range.start + p_u64, el.source_range.len),
            content_range: TextRange::new(el.content_range.start + p_u64, el.content_range.len),
            visual_stops: el.visual_stops.iter().map(|vs| CaretGeometry { origin: shift_pt(bo, vs.origin), row: line.row, offset: vs.offset + p_u64, ..*vs }).collect(),
            clusters: el.clusters.iter().map(|cl| ClusterEditInfo { source: TextRange::new(cl.source.start + p_u64, cl.source.len), origin: shift_pt(bo, cl.origin), cluster: cl.cluster + cl_base as usize, ..*cl }).collect(),
            ..*el
        }
    }));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_unit_stops(
    story_start: u64,
    story_end: u64,
    internal_stops: &[usize],
    bidi_level: u8,
    origin: [f64; 2],
    advance: [f64; 2],
    is_hard_break: bool,
    transform: Affine64,
) -> Vec<CaretStop> {
    let map_pt = |p: [f64; 2]| -> [f64; 2] {
        let q = transform.map(p);
        [canon_f64(q[0]), canon_f64(q[1])]
    };
    if story_start == story_end {
        return vec![CaretStop {
            offset: story_start,
            caret: map_pt(origin),
            affinity: CaretAffinity::Downstream,
        }];
    }
    if is_hard_break {
        return vec![CaretStop {
            offset: story_start,
            caret: map_pt(origin),
            affinity: CaretAffinity::Upstream,
        }];
    }

    let p_low = map_pt(origin);
    let p_high = map_pt([origin[0] + advance[0], origin[1] + advance[1]]);

    let total_parts = (internal_stops.len() + 1) as f64;
    let is_rtl = bidi_level % 2 == 1;

    if !is_rtl {
        let mut stops = Vec::with_capacity(2 + internal_stops.len());
        stops.push(CaretStop {
            offset: story_start,
            caret: p_low,
            affinity: CaretAffinity::Downstream,
        });
        for (i, &mid) in internal_stops.iter().enumerate() {
            let t = (i + 1) as f64 / total_parts;
            let pt = map_pt([origin[0] + advance[0] * t, origin[1] + advance[1] * t]);
            stops.push(CaretStop {
                offset: mid as u64,
                caret: pt,
                affinity: CaretAffinity::Downstream,
            });
        }
        stops.push(CaretStop {
            offset: story_end,
            caret: p_high,
            affinity: CaretAffinity::Upstream,
        });
        stops
    } else {
        let mut stops = Vec::with_capacity(2 + internal_stops.len());
        stops.push(CaretStop {
            offset: story_end,
            caret: p_low,
            affinity: CaretAffinity::Upstream,
        });
        for (i, &mid) in internal_stops.iter().rev().enumerate() {
            let t = (i + 1) as f64 / total_parts;
            let pt = map_pt([origin[0] + advance[0] * t, origin[1] + advance[1] * t]);
            stops.push(CaretStop {
                offset: mid as u64,
                caret: pt,
                affinity: CaretAffinity::Upstream,
            });
        }
        stops.push(CaretStop {
            offset: story_start,
            caret: p_high,
            affinity: CaretAffinity::Downstream,
        });
        stops
    }
}

fn collect_draw_instance_order(
    draws: &[ResultDraw],
    assigned: &mut [bool],
    order: &mut Vec<usize>,
) {
    for d in draws {
        match d {
            ResultDraw::Shape { coverage, .. } => {
                for cov in coverage.iter() {
                    if let CoverageRef::Instance(old_idx) = *cov {
                        let i = old_idx as usize;
                        if i < assigned.len() && !assigned[i] {
                            assigned[i] = true;
                            order.push(i);
                        }
                    }
                }
            }
            ResultDraw::Group { children, .. } => {
                collect_draw_instance_order(children, assigned, order);
            }
            ResultDraw::Image { .. } => {}
        }
    }
}

fn collect_image_preorder_ordinals(
    draws: &[ResultDraw],
    ordinal: &mut u64,
    out: &mut Vec<u64>,
) {
    for d in draws {
        let cur = *ordinal;
        *ordinal += 1;
        match d {
            ResultDraw::Image { .. } => out.push(cur),
            ResultDraw::Group { children, .. } => {
                collect_image_preorder_ordinals(children, ordinal, out);
            }
            ResultDraw::Shape { .. } => {}
        }
    }
}

fn rebind_draws(
    draws: &mut [ResultDraw],
    old_to_new: &[u64],
    leaf_to_ordinal: &HashMap<u64, u64>,
    instances: &[ResultInstance],
    outline_costs: &[usize],
    budget: &mut InkBudget,
) -> Result<(), &'static str> {
    for d in draws.iter_mut() {
        match d {
            ResultDraw::Shape { coverage, .. } => {
                for cov in coverage.iter_mut() {
                    match cov {
                        CoverageRef::Instance(idx) => {
                            *idx = old_to_new[*idx as usize];
                            let cost = outline_costs[instances[*idx as usize].outline as usize];
                            budget.add_expanded_cov(cost).map_err(|e| e.message)?;
                        }
                        CoverageRef::Image(leaf_id) => {
                            if let Some(&ord) = leaf_to_ordinal.get(leaf_id) {
                                *leaf_id = ord;
                            }
                            budget.add_expanded_cov(0).map_err(|e| e.message)?;
                        }
                    }
                }
            }
            ResultDraw::Group { children, .. } => {
                rebind_draws(children, old_to_new, leaf_to_ordinal, instances, outline_costs, budget)?;
            }
            ResultDraw::Image { .. } => {}
        }
    }
    Ok(())
}

fn resolve_underline_side_right(side: UnderlineSide, lang: &str) -> bool {
    match side {
        UnderlineSide::Right => true,
        UnderlineSide::Left => false,
        UnderlineSide::Auto => {
            let l = lang.to_ascii_lowercase();
            l == "ja" || l.starts_with("ja-") || l == "ko" || l.starts_with("ko-")
        }
    }
}

#[derive(Clone, Copy)]
struct DecoBarSpec {
    thickness: f64,
    center_offset: f64,
}

#[derive(Clone, Copy)]
struct FontDecoMetrics {
    underline: Option<DecoBarSpec>,
    strike: Option<DecoBarSpec>,
}

fn font_decoration_metrics(
    face: Option<&InstantiatedFace>,
    face_size: f64,
    scale_y: f64,
) -> FontDecoMetrics {
    let Some(f) = face else {
        return FontDecoMetrics {
            underline: None,
            strike: None,
        };
    };
    let upem = f64::from(f.instance.units_per_em().max(1));
    let sm = f.instance.style_metrics();
    let underline = sm.underline.and_then(|d| {
        let thick = f64::from(d.thickness.to_f32());
        if thick > 0.0 {
            let t = (thick / upem * face_size * scale_y).max(0.5);
            let y_top = -(f64::from(d.position.to_f32()) / upem) * face_size * scale_y;
            Some(DecoBarSpec {
                thickness: t,
                center_offset: y_top + 0.5 * t,
            })
        } else {
            None
        }
    });
    let strike = sm.strike_through.and_then(|d| {
        let thick = f64::from(d.thickness.to_f32());
        if thick > 0.0 {
            let t = (thick / upem * face_size * scale_y).max(0.5);
            let y_top = -(f64::from(d.position.to_f32()) / upem) * face_size * scale_y;
            Some(DecoBarSpec {
                thickness: t,
                center_offset: y_top + 0.5 * t,
            })
        } else {
            None
        }
    });
    FontDecoMetrics { underline, strike }
}

struct DecoUnitInfo {
    participates_mask: u8,
    base_size: f64,
    ascent: f64,
    descent: f64,
    own_advance: f64,
    underline_metrics: Option<DecoBarSpec>,
    strike_metrics: Option<DecoBarSpec>,
    underline_right: bool,
    cell: CellBox,
    treat_m: Affine64,
    paint: Option<Arc<Style>>,
    paint_key: Arc<[u8]>,
    piece_start: u32,
    piece_len: u16,
    logical_index: usize,
    is_curved: bool,
}

#[allow(clippy::too_many_arguments)]
fn emit_line_decorations(
    infos: &[DecoUnitInfo],
    plan: &TreatmentPlan,
    writing: WritingMode,
    local_line_idx: usize,
    bar_outline: &(Arc<TextOutline>, Arc<[u8]>),
    pending_instances: &mut Vec<PendingInstance>,
    paint_leaves: &mut Vec<LeafPaintItem>,
    next_unit_group: &mut usize,
    next_leaf_seq: &mut u32,
) {
    let is_vert = writing != WritingMode::HorizontalTb;

    for bit in [1u8, 2u8, 4u8] {
        let mut i = 0usize;
        while i < infos.len() {
            if (infos[i].participates_mask & bit) == 0 {
                i += 1;
                continue;
            }
            let run_start = i;
            let mut run_end = i + 1;
            while run_end < infos.len() {
                let prev = &infos[run_end - 1];
                let cur = &infos[run_end];
                let same_group = (cur.participates_mask & bit) != 0
                    && !prev.is_curved
                    && !cur.is_curved
                    && prev.paint_key == cur.paint_key
                    && plan.pieces(prev.piece_start, prev.piece_len)
                        == plan.pieces(cur.piece_start, cur.piece_len)
                    && prev.treat_m.0.map(f64::to_bits) == cur.treat_m.0.map(f64::to_bits)
                    && (bit != 1 || !is_vert || prev.underline_right == cur.underline_right);
                if same_group {
                    run_end += 1;
                } else {
                    break;
                }
            }

            let first = &infos[run_start];
            let last = &infos[run_end - 1];
            let tan = first.cell.basis.inline_dir;
            let start_orig = first.cell.basis.origin;
            let end_pt = [
                last.cell.basis.origin[0] + tan[0] * last.own_advance,
                last.cell.basis.origin[1] + tan[1] * last.own_advance,
            ];
            let bar_len = (end_pt[0] - start_orig[0]) * tan[0] + (end_pt[1] - start_orig[1]) * tan[1];

            if bar_len > 0.0 {
                let mut winner_idx = run_start;
                let mut max_ascent = first.ascent;
                let mut max_descent = first.descent;
                for (k, info) in infos.iter().enumerate().take(run_end).skip(run_start) {
                    max_ascent = max_ascent.max(info.ascent);
                    max_descent = max_descent.max(info.descent);
                    if info.base_size > infos[winner_idx].base_size {
                        winner_idx = k;
                    }
                }
                let w = &infos[winner_idx];
                let default_t = (w.base_size * 0.06).max(0.5);
                let (thickness, cross_off) = match bit {
                    1 => {
                        if is_vert {
                            let t = w.underline_metrics.map_or(default_t, |s| s.thickness);
                            let off = if w.underline_right {
                                -(max_ascent + t * 0.5)
                            } else {
                                max_descent + t * 0.5
                            };
                            (t, off)
                        } else if let Some(s) = w.underline_metrics {
                            (s.thickness, s.center_offset)
                        } else {
                            (default_t, w.base_size * 0.12)
                        }
                    }
                    2 => {
                        let t = w.underline_metrics.map_or(default_t, |s| s.thickness);
                        (t, -max_ascent + t * 0.5)
                    }
                    _ => {
                        if is_vert {
                            let t = w.strike_metrics.map_or(default_t, |s| s.thickness);
                            (t, 0.0)
                        } else if let Some(s) = w.strike_metrics {
                            (s.thickness, s.center_offset)
                        } else {
                            (default_t, -w.base_size * 0.30)
                        }
                    }
                };

                let local_to_frame = first.cell.basis.matrix_local_to_frame();
                let bar_local = Affine64([bar_len, 0.0, 0.0, thickness, 0.0, cross_off]);
                let m = first
                    .treat_m
                    .compose(local_to_frame.compose(bar_local))
                    .canonical();
                let pid = pending_instances.len();
                let ug = *next_unit_group;
                *next_unit_group += 1;
                let seq = *next_leaf_seq;
                *next_leaf_seq += 1;
                pending_instances.push(PendingInstance {
                    outline: Arc::clone(&bar_outline.0),
                    outline_key: Arc::clone(&bar_outline.1),
                    glyph_face: None,
                    gid: None,
                    cluster: None,
                    transform: m,
                    in_silhouette: false,
                    line_idx: local_line_idx,
                });
                paint_leaves.push(LeafPaintItem {
                    kind: LeafKind::Instance(pid),
                    cov_ref: CoverageRef::Instance(pid as u64),
                    letter_coverage: false,
                    source_start: first.logical_index,
                    is_aux: false,
                    seq,
                    stacked: false,
                    unit_group_id: ug,
                    paint: first.paint.clone(),
                    paint_key: Arc::clone(&first.paint_key),
                    piece_start: first.piece_start,
                    piece_len: first.piece_len,
                });
            }

            i = run_end;
        }
    }
}

fn build_line_cells(line: &PlacedLine, sp: &ShapedParagraph, base_origin: [f64; 2]) -> Vec<CellBox> {
    let v_len = line.visual_units.len();
    line.visual_units
        .iter()
        .enumerate()
        .map(|(v_idx, pu)| {
            let unit = &sp.units[pu.unit_index];
            let cell_adv = pu.inline_advance + pu.extra_justify + if v_idx + 1 < v_len { pu.tracking_after } else { 0.0 };
            let (orig, tan) = if let Some(sample) = pu.path_sample {
                let shift = pu.path_normal_shift;
                let base_mid = [sample.pos[0] + sample.tangent[1] * shift, sample.pos[1] - sample.tangent[0] * shift];
                ([canon_f64(base_mid[0] - sample.tangent[0] * (cell_adv * 0.5)), canon_f64(base_mid[1] - sample.tangent[1] * (cell_adv * 0.5))], sample.tangent)
            } else {
                ([canon_f64(base_origin[0] + line.tangent[0] * pu.inline_offset), canon_f64(base_origin[1] + line.tangent[1] * pu.inline_offset)], line.tangent)
            };
            CellBox {
                story_start: unit.story_start,
                story_end: unit.story_end,
                base_size: unit.base_size,
                basis: LocalBasis::from_tangent(orig, tan),
                inline_len: cell_adv,
                ascent: line.band.ascent,
                descent: line.band.descent,
            }
        })
        .collect()
}

type StaticPaint = (Option<Arc<Style>>, Arc<[u8]>);
type StaticPaintTable = [Option<StaticPaint>];

#[allow(clippy::too_many_arguments)]
fn assemble_lines_into(
    story: &Story,
    writing: WritingMode,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    lines_slice: &[PlacedLine],
    path_curve: Option<&(Arc<MeasuredCurve>, f64, f64)>,
    plan: &TreatmentPlan,
    mut cell_cursor: usize,
    whole_bounds: Option<[f64; 4]>,
    run_bounds: &RunBoundsTable,
    default_paint: &(Arc<Style>, Arc<[u8]>),
    char_paints: &StaticPaintTable,
    bar_outline: &(Arc<TextOutline>, Arc<[u8]>),
    missing_outline: &(Arc<TextOutline>, Arc<[u8]>),
    relative_to_line: bool,
    byte_shift: usize,
    outline_cache: &mut OutlineCache,
    sink: &mut AsmSink,
) -> Result<(), ComposeError> {
    let empty_key: Arc<[u8]> = Arc::from([]);

    for (local_li, line) in lines_slice.iter().enumerate() {
        let para = &paragraphs[line.para_index];
        let sp = &shaped[line.para_index];
        let para_style = &story.paragraphs[para.para_style];
        let mixed_align = default_mixed_size_align(para_style, writing);
        let base_origin = if relative_to_line { [0.0, 0.0] } else { line.baseline_origin };
        let line_cells = build_line_cells(line, sp, base_origin);

        let frag_idx = sink.fragments.len() as u64;
        let frag_range = TextRange::new(
            (line.story_start - byte_shift) as u64,
            line.story_end.saturating_sub(line.story_start) as u64,
        );
        sink.fragments.push(ResultFragment {
            source: ResultRef {
                base: frag_range,
                aux: None,
            },
            origin: base_origin,
            tangent: line.tangent,
            ascent: canon_f64(line.band.ascent.max(0.0)),
            descent: canon_f64(line.band.descent.max(0.0)),
            row: line.row,
            region: line.region,
        });
        sink.frag_line_idx.push(local_li);

        let av = [
            canon_f64(line.tangent[1] * line.band.ascent),
            canon_f64(-line.tangent[0] * line.band.ascent),
        ];
        let dv = [
            canon_f64(-line.tangent[1] * line.band.descent),
            canon_f64(line.tangent[0] * line.band.descent),
        ];

        let mut line_visual_stops: Vec<CaretGeometry> = Vec::new();
        let mut line_edit_clusters: Vec<ClusterEditInfo> = Vec::new();

        if line.visual_units.is_empty() {
            let primary_face = match &sp.insertion_face {
                Some(inst) => Some(sink.faces_tbl.intern(inst)?),
                None => None,
            };
            let orig = [
                canon_f64(base_origin[0] + line.tangent[0] * line.inline_start),
                canon_f64(base_origin[1] + line.tangent[1] * line.inline_start),
            ];
            let stop = CaretStop {
                offset: (line.story_start - byte_shift) as u64,
                caret: orig,
                affinity: CaretAffinity::Downstream,
            };
            sink.total_stops = sink.total_stops.saturating_add(1);
            sink.clusters.push(ResultCluster {
                fragment: frag_idx,
                source: ResultRef {
                    base: TextRange::new((line.story_start - byte_shift) as u64, 0),
                    aux: None,
                },
                primary_face,
                bidi_level: line.paragraph_level,
                origin: orig,
                advance: [0.0, 0.0],
                stops: vec![stop].into(),
            });
            sink.cluster_line_idx.push(local_li);
            line_visual_stops.push(CaretGeometry {
                origin: orig,
                ascent_vec: av,
                descent_vec: dv,
                row: line.row,
                bidi_level: line.paragraph_level,
                offset: (line.story_start - byte_shift) as u64,
                affinity: CaretAffinity::Downstream,
            });
        } else {
            let v_len = line.visual_units.len();
            let mut line_decos: Vec<DecoUnitInfo> = Vec::with_capacity(v_len);
            for (v_idx, pu) in line.visual_units.iter().enumerate() {
                let unit = &sp.units[pu.unit_index];
                let cell = line_cells[v_idx];
                let orig = cell.basis.origin;
                let tan = cell.basis.inline_dir;
                let adv_vec = [
                    canon_f64(tan[0] * cell.inline_len),
                    canon_f64(tan[1] * cell.inline_len),
                ];
                let [pad_before, pad_after] = pu.metrics.reading_pad;
                let word_orig = [orig[0] + tan[0] * pad_before, orig[1] + tan[1] * pad_before];

                let primary_face = match &unit.face {
                    Some(inst) => Some(sink.faces_tbl.intern(inst)?),
                    None => None,
                };

                let global_cell_idx = cell_cursor + v_idx;
                let (treat_m, is_hidden, piece_start, piece_len) = if relative_to_line {
                    (Affine64::default(), false, 0u32, 0u16)
                } else if let Some(res) = plan.cell_resolved(global_cell_idx) {
                    (res.transform, res.hidden, res.piece_start, res.piece_len)
                } else {
                    (Affine64::default(), false, 0u32, 0u16)
                };

                let u_start = unit.story_start - byte_shift;
                let u_end = unit.story_end - byte_shift;
                let stops = if let UnitKind::Combined(ref comb) = unit.kind {
                    let map_pt = |p: [f64; 2]| -> [f64; 2] {
                        let q = treat_m.map(p);
                        [canon_f64(q[0]), canon_f64(q[1])]
                    };
                    let comb_to_frame = Affine64([tan[1], -tan[0], tan[0], tan[1], orig[0], orig[1]]);
                    let mut st = Vec::with_capacity(2 + comb.stop_x_offsets.len());
                    st.push(CaretStop {
                        offset: u_start as u64,
                        caret: map_pt(orig),
                        affinity: CaretAffinity::Downstream,
                    });
                    let x_start = -0.5 * comb.total_h_advance * comb.compress_x;
                    for &(byte_off, cx) in &comb.stop_x_offsets {
                        st.push(CaretStop {
                            offset: (byte_off - byte_shift) as u64,
                            caret: map_pt(comb_to_frame.map([x_start + cx, pad_before + 0.5 * comb.em_size])),
                            affinity: CaretAffinity::Downstream,
                        });
                    }
                    st.push(CaretStop {
                        offset: u_end as u64,
                        caret: map_pt([orig[0] + adv_vec[0], orig[1] + adv_vec[1]]),
                        affinity: CaretAffinity::Upstream,
                    });
                    st
                } else {
                    let shifted_stops: Vec<usize>;
                    let internal: &[usize] = if byte_shift == 0 || unit.internal_stops.is_empty() {
                        &unit.internal_stops
                    } else {
                        shifted_stops = unit.internal_stops.iter().map(|&s| s - byte_shift).collect();
                        &shifted_stops
                    };
                    build_unit_stops(
                        u_start as u64,
                        u_end as u64,
                        internal,
                        pu.bidi_level,
                        orig,
                        adv_vec,
                        unit.kind == UnitKind::HardBreak,
                        treat_m,
                    )
                };

                let stops: Box<[CaretStop]> = stops.into();
                let local_av = treat_m.map_vector([canon_f64(tan[1] * line.band.ascent), canon_f64(-tan[0] * line.band.ascent)]);
                let local_dv = treat_m.map_vector([canon_f64(-tan[1] * line.band.descent), canon_f64(tan[0] * line.band.descent)]);
                for s in stops.iter() {
                    line_visual_stops.push(CaretGeometry {
                        origin: s.caret,
                        ascent_vec: local_av,
                        descent_vec: local_dv,
                        row: line.row,
                        bidi_level: pu.bidi_level,
                        offset: s.offset,
                        affinity: s.affinity,
                    });
                }

                let drawn = caret_correction(treat_m, orig, adv_vec, &stops).compose(treat_m).canonical();
                let cluster_idx = sink.clusters.len() as u64;
                let cluster_range = TextRange::new(
                    u_start as u64,
                    unit.story_end.saturating_sub(unit.story_start) as u64,
                );
                sink.total_stops = sink.total_stops.saturating_add(stops.len());
                sink.clusters.push(ResultCluster {
                    fragment: frag_idx,
                    source: ResultRef {
                        base: cluster_range,
                        aux: None,
                    },
                    primary_face,
                    bidi_level: pu.bidi_level,
                    origin: orig,
                    advance: adv_vec,
                    stops,
                });
                sink.cluster_line_idx.push(local_li);

                line_edit_clusters.push(ClusterEditInfo {
                    source: cluster_range,
                    origin: orig,
                    advance: adv_vec,
                    bidi_level: pu.bidi_level,
                    is_whitespace: unit.is_whitespace,
                    is_hard_break: unit.kind == UnitKind::HardBreak,
                    drawn,
                    cluster: cluster_idx as usize,
                });

                if is_hidden {
                    line_decos.push(DecoUnitInfo {
                        participates_mask: 0,
                        base_size: unit.base_size,
                        ascent: cell.ascent,
                        descent: cell.descent,
                        own_advance: pu.inline_advance + pu.extra_justify,
                        underline_metrics: None,
                        strike_metrics: None,
                        underline_right: false,
                        cell,
                        treat_m,
                        paint: None,
                        paint_key: Arc::clone(&empty_key),
                        piece_start: 0,
                        piece_len: 0,
                        logical_index: u_start,
                        is_curved: pu.path_sample.is_some(),
                    });
                    continue;
                }

                let style = &story.chars[unit.first_char_style];
                let resolve_paint = |ci: usize, st: &layer_core::authored::text::CharStyle| -> Result<StaticPaint, ComposeError> {
                    if let Some(Some((p, k))) = char_paints.get(ci) {
                        return Ok((p.clone(), Arc::clone(k)));
                    }
                    let own_bounds = plan
                        .letter_bounds(global_cell_idx)
                        .or_else(|| union_frame_bounds(std::iter::once(&cell)));
                    let fb = plan
                        .cell_first_base(global_cell_idx)
                        .unwrap_or_else(|| first_base_byte(&story.text, unit.story_start, unit.story_end));
                    let grad_boxes = GradientBoxes {
                        own_piece: own_bounds,
                        own_transform: treat_m,
                        run_box: run_bounds.bounds_at(fb),
                        whole_text: whole_bounds,
                    };
                    match &st.paint {
                        None => Ok((Some(Arc::clone(&default_paint.0)), Arc::clone(&default_paint.1))),
                        Some(p) if p.entries.is_empty() => Ok((None, Arc::clone(&empty_key))),
                        Some(p) => {
                            let baked = bake_style(p, grad_boxes).map_err(ComposeError::AdmissionExceeded)?;
                            let k = style_key(&baked);
                            Ok((Some(baked), k))
                        }
                    }
                };
                let (resolved_paint, paint_key) = resolve_paint(unit.first_char_style, style)?;
                let stacked = style.overlap == Some(OverlapMode::Stacked);
                let unit_group_id = sink.next_unit_group;
                sink.next_unit_group += 1;
                let logical_index = u_start;

                let shift_toward_ascent = mixed_size_baseline_offset(
                    mixed_align,
                    line.band,
                    pu.metrics,
                    writing,
                    unit.orientation == ResolvedOrientation::VerticalSideways,
                );
                let slot = GlyphSlot {
                    cluster: Some(cluster_idx),
                    in_silhouette: !unit.is_whitespace,
                    line_idx: local_li,
                    source_start: logical_index,
                    is_aux: false,
                    stacked,
                    unit_group_id,
                    piece_start,
                    piece_len,
                };

                match &unit.kind {
                    UnitKind::Tab | UnitKind::HardBreak => {}
                    UnitKind::Combined(comb) => {
                        let comb_slot = GlyphSlot { in_silhouette: true, ..slot };
                        let bx = word_orig[0] + tan[1] * shift_toward_ascent;
                        let by = word_orig[1] - tan[0] * shift_toward_ascent;
                        let comb_ink_to_frame = Affine64([tan[1], -tan[0], tan[0], tan[1], bx, by]);
                        let x_start = -0.5 * comb.total_h_advance * comb.compress_x;
                        let y_base = comb.em_size * comb.baseline_y_frac;
                        let mut sub_x = 0.0f64;
                        for su in &comb.sub_units {
                            let su_style = &story.chars[su.first_char_style];
                            let (su_paint, su_pkey) = resolve_paint(su.first_char_style, su_style)?;
                            if su.is_missing {
                                let sx = su.base_size * su.scale_x * comb.compress_x;
                                let sy = su.base_size * su.scale_y;
                                let base_m = comb_ink_to_frame.compose(Affine64([
                                    sx, 0.0, 0.0, sy, x_start + sub_x * comb.compress_x, y_base,
                                ]));
                                sink.push_instance(
                                    Arc::clone(&missing_outline.0),
                                    Arc::clone(&missing_outline.1),
                                    None,
                                    None,
                                    treat_m.compose(base_m).canonical(),
                                    su_paint,
                                    su_pkey,
                                    comb_slot,
                                );
                                sub_x += su.h_advance_px;
                                continue;
                            }
                            if let Some(ref f_inst) = su.face {
                                let upem = f64::from(f_inst.instance.units_per_em().max(1));
                                let sc = if su.reduced_small_cap { 0.75 } else { 1.0 };
                                let sx = su.face_size * su.width_ratio * su.scale_x * sc * comb.compress_x;
                                let sy = su.face_size * su.scale_y * sc;
                                let synth_bold = (f_inst.synthesis & 1) != 0;
                                let synth_italic = (f_inst.synthesis & 2) != 0;
                                let shear_m = if synth_italic {
                                    Affine64([1.0, 0.0, SYNTH_ITALIC_SHEAR, 1.0, 0.0, 0.0])
                                } else {
                                    Affine64::default()
                                };
                                let mut pen_x = 0.0f64;
                                let mut pen_y = 0.0f64;
                                for g in &su.glyphs {
                                    let gx_off = f64::from(g.x_offset) / upem;
                                    let gy_off = f64::from(g.y_offset) / upem;
                                    let gx_adv = f64::from(g.x_advance) / upem;
                                    let gy_adv = f64::from(g.y_advance) / upem;
                                    let local_m = Affine64([
                                        sx,
                                        0.0,
                                        0.0,
                                        sy,
                                        x_start + sub_x * comb.compress_x + (pen_x + gx_off) * sx,
                                        y_base - (pen_y + gy_off) * sy,
                                    ]);
                                    let base_glyph_m = comb_ink_to_frame.compose(local_m).compose(shear_m);
                                    if !sink.try_emit_color_glyph(
                                        f_inst, g.gid, su.face_size, su_paint.as_deref(),
                                        base_glyph_m, treat_m, comb_slot, &empty_key, outline_cache,
                                    )? && let Some((outline, okey)) = outline_cache.get_or_extract_with_key(
                                        f_inst.loaded.key.0,
                                        f_inst.loaded.face_index,
                                        &f_inst.instance,
                                        synth_bold,
                                        GlyphId::new(g.gid),
                                    ) {
                                        sink.push_instance(
                                            outline,
                                            okey,
                                            Some(Arc::clone(f_inst)),
                                            Some(g.gid),
                                            treat_m.compose(base_glyph_m).canonical(),
                                            su_paint.clone(),
                                            Arc::clone(&su_pkey),
                                            comb_slot,
                                        );
                                    }
                                    pen_x += gx_adv;
                                    pen_y += gy_adv;
                                }
                            }
                            sub_x += su.h_advance_px;
                        }
                    }
                    UnitKind::Drawing(outline, _) => {
                        let sx = unit.base_size * unit.scale_x;
                        let sy = unit.base_size * unit.scale_y;
                        let base_m = if let Some(sample) = pu.path_sample {
                            Affine64(curve_cell_transform(
                                sample,
                                writing,
                                unit.orientation == ResolvedOrientation::VerticalSideways,
                                pu.path_normal_shift + shift_toward_ascent,
                                -cell.inline_len * 0.5 + pad_before,
                                0.0,
                                sx,
                                sy,
                            ))
                        } else {
                            let bx = word_orig[0] + tan[1] * shift_toward_ascent;
                            let by = word_orig[1] - tan[0] * shift_toward_ascent;
                            if unit.orientation == ResolvedOrientation::VerticalSideways {
                                Affine64([0.0, sx, -sy, 0.0, bx, by])
                            } else {
                                Affine64([sx, 0.0, 0.0, sy, bx, by])
                            }
                        };
                        let okey = outline_key(outline);
                        sink.push_instance(
                            Arc::new((**outline).clone()),
                            okey,
                            None,
                            None,
                            treat_m.compose(base_m).canonical(),
                            resolved_paint.clone(),
                            Arc::clone(&paint_key),
                            GlyphSlot { in_silhouette: true, ..slot },
                        );
                    }
                    UnitKind::MissingBox => {
                        let sc = pu.metrics.position_scale;
                        let sx = unit.base_size * unit.scale_x * sc;
                        let sy = unit.base_size * unit.scale_y * sc;
                        let base_m = if let Some(sample) = pu.path_sample {
                            Affine64(curve_cell_transform(
                                sample,
                                writing,
                                unit.orientation == ResolvedOrientation::VerticalSideways,
                                pu.path_normal_shift + shift_toward_ascent,
                                -cell.inline_len * 0.5 + pad_before,
                                0.0,
                                sx,
                                sy,
                            ))
                        } else {
                            let bx = word_orig[0] + tan[1] * shift_toward_ascent;
                            let by = word_orig[1] - tan[0] * shift_toward_ascent;
                            if unit.orientation == ResolvedOrientation::VerticalSideways {
                                Affine64([0.0, sx, -sy, 0.0, bx, by])
                            } else {
                                Affine64([sx, 0.0, 0.0, sy, bx, by])
                            }
                        };
                        sink.push_instance(
                            Arc::clone(&missing_outline.0),
                            Arc::clone(&missing_outline.1),
                            None,
                            None,
                            treat_m.compose(base_m).canonical(),
                            resolved_paint.clone(),
                            Arc::clone(&paint_key),
                            slot,
                        );
                    }
                    UnitKind::Glyphs => {
                        let Some(face_inst) = &unit.face else {
                            continue;
                        };
                        let upem = unit.units_per_em();
                        let sc = pu.metrics.position_scale
                            * if unit.reduced_small_cap { 0.75 } else { 1.0 };
                        let sx = unit.face_size * unit.width_ratio * unit.scale_x * sc;
                        let sy = unit.face_size * unit.scale_y * sc;
                        let synth_bold = (face_inst.synthesis & 1) != 0;
                        let synth_italic = (face_inst.synthesis & 2) != 0;
                        let shear_m = if synth_italic {
                            Affine64([1.0, 0.0, SYNTH_ITALIC_SHEAR, 1.0, 0.0, 0.0])
                        } else {
                            Affine64::default()
                        };

                        let glyphs_slice = pu
                            .override_glyphs
                            .as_deref()
                            .unwrap_or(&unit.glyphs);

                        let mut pen_x = 0.0f64;
                        let mut pen_y = 0.0f64;

                        for g in glyphs_slice {
                            let gx_off = f64::from(g.x_offset) / upem;
                            let gy_off = f64::from(g.y_offset) / upem;
                            let gx_adv = f64::from(g.x_advance) / upem;
                            let gy_adv = f64::from(g.y_advance) / upem;

                            let build_base_m = |adj_dx: f64, adj_dy: f64| -> Affine64 {
                                if let Some(sample) = pu.path_sample {
                                    let is_sideways =
                                        unit.orientation == ResolvedOrientation::VerticalSideways;
                                    let (ldx, ldy) = if writing == WritingMode::HorizontalTb || is_sideways {
                                        (
                                            -cell.inline_len * 0.5 + pad_before + (pen_x + gx_off + adj_dx) * sx,
                                            (-(pen_y + gy_off) + adj_dy) * sy,
                                        )
                                    } else {
                                        (
                                            (pen_x + gx_off + adj_dx) * sx,
                                            -cell.inline_len * 0.5 + pad_before + (-(pen_y + gy_off) + adj_dy) * sy,
                                        )
                                    };
                                    Affine64(curve_cell_transform(
                                        sample,
                                        writing,
                                        is_sideways,
                                        pu.path_normal_shift + shift_toward_ascent,
                                        ldx,
                                        ldy,
                                        sx,
                                        sy,
                                    ))
                                } else {
                                    let bx = word_orig[0] + tan[1] * shift_toward_ascent;
                                    let by = word_orig[1] - tan[0] * shift_toward_ascent;
                                    match unit.orientation {
                                        ResolvedOrientation::Horizontal
                                        | ResolvedOrientation::VerticalUpright => Affine64([
                                            sx,
                                            0.0,
                                            0.0,
                                            sy,
                                            bx + (pen_x + gx_off + adj_dx) * sx,
                                            by + (-(pen_y + gy_off) + adj_dy) * sy,
                                        ]),
                                        ResolvedOrientation::VerticalSideways => {
                                            let lx = (pen_x + gx_off + adj_dx) * sx;
                                            let ly = (-(pen_y + gy_off) + adj_dy) * sy;
                                            Affine64([0.0, sx, -sy, 0.0, bx - ly, by + lx])
                                        }
                                    }
                                }
                            };

                            if !sink.try_emit_color_glyph(
                                face_inst, g.gid, unit.face_size, resolved_paint.as_deref(),
                                build_base_m(0.0, 0.0).compose(shear_m), treat_m, slot, &empty_key, outline_cache,
                            )? && let Some((outline, okey)) = outline_cache.get_or_extract_with_key(
                                face_inst.loaded.key.0,
                                face_inst.loaded.face_index,
                                &face_inst.instance,
                                synth_bold,
                                GlyphId::new(g.gid),
                            ) {
                                let [adj_dx, adj_dy] = punct_placement_offset_em(
                                    unit,
                                    &sp.display,
                                    story,
                                    para_style,
                                    writing,
                                    &outline,
                                );
                                let m = treat_m.compose(build_base_m(adj_dx, adj_dy)).compose(shear_m).canonical();
                                sink.push_instance(
                                    outline,
                                    okey,
                                    Some(Arc::clone(face_inst)),
                                    Some(g.gid),
                                    m,
                                    resolved_paint.clone(),
                                    Arc::clone(&paint_key),
                                    slot,
                                );
                            }

                            pen_x += gx_adv;
                            pen_y += gy_adv;
                        }
                    }
                }

                if let Some(emph) = sp.annotations.emphasis_by_style.get(&unit.first_char_style)
                    && unit_eligible_for_emphasis(unit, story)
                    && let Some(ref em_face) = emph.unit.face
                {
                    let upem = emph.unit.units_per_em();
                    let em_sx = emph.unit.face_size * emph.unit.width_ratio * emph.unit.scale_x;
                    let em_sy = emph.unit.face_size * emph.unit.scale_y;
                    let em_adv = emph.unit.natural_inline_px();
                    let lane_h = (emph.mark_size * 0.6).max(1.0);
                    let cross = if emph.is_over {
                        -(line.band.ascent + line.band.over_underline + lane_h * 0.5)
                    } else {
                        line.band.descent + line.band.under_underline + lane_h * 0.5
                    };
                    let center_inline = (cell.inline_len + pad_before - pad_after - pu.metrics.zhuyin_extra) * 0.5;
                    let anchor_pt = cell.basis.matrix_local_to_frame().map([center_inline, cross]);
                    let synth_bold = (em_face.synthesis & 1) != 0;
                    let emph_slot = GlyphSlot { cluster: None, in_silhouette: false, stacked: false, ..slot };
                    let mut pen_x = 0.0f64;
                    for g in &emph.unit.glyphs {
                        if let Some((outline, okey)) = outline_cache.get_or_extract_with_key(
                            em_face.loaded.key.0,
                            em_face.loaded.face_index,
                            &em_face.instance,
                            synth_bold,
                            GlyphId::new(g.gid),
                        ) {
                            let gx = f64::from(g.x_offset) / upem;
                            let gy = f64::from(g.y_offset) / upem;
                            let base_m = Affine64([
                                em_sx,
                                0.0,
                                0.0,
                                em_sy,
                                anchor_pt[0] - em_adv * 0.5 + (pen_x + gx) * em_sx,
                                anchor_pt[1] + emph.mark_size * 0.3 - gy * em_sy,
                            ]);
                            sink.push_instance(
                                outline,
                                okey,
                                Some(Arc::clone(em_face)),
                                Some(g.gid),
                                treat_m.compose(base_m).canonical(),
                                resolved_paint.clone(),
                                Arc::clone(&paint_key),
                                emph_slot,
                            );
                        }
                        pen_x += f64::from(g.x_advance) / upem;
                    }
                }

                let deco = style.decoration.unwrap_or(0);
                let participates = if deco != 0
                    && !pu.is_trailing_ws
                    && unit.kind != UnitKind::HardBreak
                    && cell.inline_len > 0.0
                {
                    deco
                } else {
                    0
                };
                let font_deco = if participates != 0 {
                    font_decoration_metrics(
                        unit.face.as_deref(),
                        unit.face_size * pu.metrics.position_scale,
                        unit.scale_y,
                    )
                } else {
                    FontDecoMetrics {
                        underline: None,
                        strike: None,
                    }
                };
                let lang = style.language.as_deref().unwrap_or("und");
                let u_side = style.underline_side.unwrap_or(UnderlineSide::Auto);
                line_decos.push(DecoUnitInfo {
                    participates_mask: participates,
                    base_size: unit.base_size,
                    ascent: cell.ascent,
                    descent: cell.descent,
                    own_advance: pu.inline_advance + pu.extra_justify,
                    underline_metrics: font_deco.underline,
                    strike_metrics: font_deco.strike,
                    underline_right: resolve_underline_side_right(u_side, lang),
                    cell,
                    treat_m,
                    paint: resolved_paint.clone(),
                    paint_key: Arc::clone(&paint_key),
                    piece_start,
                    piece_len,
                    logical_index,
                    is_curved: pu.path_sample.is_some(),
                });
                let _ = v_len;
            }
            emit_line_decorations(
                &line_decos,
                plan,
                writing,
                local_li,
                bar_outline,
                &mut sink.pending_instances,
                &mut sink.paint_leaves,
                &mut sink.next_unit_group,
                &mut sink.next_leaf_seq,
            );

            if !sp.annotations.reading_pairs.is_empty() {
                let line_pairs: Vec<&ShapedReadingPair> = sp
                    .annotations
                    .reading_pairs
                    .iter()
                    .filter(|rp| rp.base_start >= line.story_start && rp.base_end <= line.story_end)
                    .collect();

                struct BaseSpan {
                    low: f64,
                    high: f64,
                    zhuyin_extra: f64,
                    first_orig: [f64; 2],
                    first_tan: [f64; 2],
                    min_story: usize,
                    single_comb: Option<(usize, usize)>,
                }
                enum ReadingGlyphPlace {
                    Ordinary,
                    OrdinaryCurved { sample: CurveSample, total_asc: f64, u_adv: f64 },
                    ZhuyinBody { rig: Affine64, room_x0: f64, local_y: f64, r_em: f64 },
                    ZhuyinNeutral { rig: Affine64, col_x: f64, local_mid_y: f64 },
                    ZhuyinSide { rig: Affine64, tone_x0: f64, tone_x1: f64, tone_y: f64 },
                }
                struct ReadingCell<'a> {
                    pair_idx: usize,
                    rp: &'a ShapedReadingPair,
                    unit: &'a crate::shape::Unit,
                    orig: [f64; 2],
                    adv: [f64; 2],
                    bidi_level: u8,
                    own_bounds: Option<[f64; 4]>,
                    glyph_place: ReadingGlyphPlace,
                }
                struct ReadingFragPlan<'a> {
                    group: Vec<&'a ShapedReadingPair>,
                    origin: [f64; 2],
                    tangent: [f64; 2],
                    ascent: f64,
                    descent: f64,
                    cells: Vec<ReadingCell<'a>>,
                }
                struct PairMeta {
                    rt: ReadingTreatment,
                    first_base: usize,
                    stacked: bool,
                    static_paint: Option<StaticPaint>,
                }
                struct CombinedRun<'a> {
                    low: f64,
                    high: f64,
                    pairs: Vec<&'a ShapedReadingPair>,
                    total_len: f64,
                }

                let base_span_of = |b_start: usize, b_end: usize| -> Option<BaseSpan> {
                    let (mut low, mut high, mut zhuyin_extra, mut first_orig, mut first_tan) =
                        (f64::INFINITY, f64::NEG_INFINITY, 0.0f64, base_origin, line.tangent);
                    let (mut min_story, mut single_comb, mut hits) = (usize::MAX, None, 0usize);
                    let mut over = [0.0f64; 2];
                    for (vi, pu) in line.visual_units.iter().enumerate() {
                        let u = &sp.units[pu.unit_index];
                        if u.story_start < b_end && u.story_end > b_start {
                            let c = &line_cells[vi];
                            let p0 = pu.inline_offset;
                            let p1 = p0 + pu.inline_advance + pu.extra_justify;
                            if hits == 0 {
                                over[0] = pu.metrics.reading_over[0];
                                first_orig = c.basis.origin;
                                first_tan = c.basis.inline_dir;
                                if matches!(u.kind, UnitKind::Combined(_))
                                    && b_start >= u.story_start
                                    && b_end <= u.story_end
                                {
                                    single_comb = Some((u.story_start, u.story_end));
                                }
                            } else {
                                single_comb = None;
                            }
                            hits += 1;
                            over[1] = pu.metrics.reading_over[1];
                            low = low.min(p0);
                            high = high.max(p1);
                            zhuyin_extra = zhuyin_extra.max(pu.metrics.zhuyin_extra);
                            min_story = min_story.min(u.story_start);
                        }
                    }
                    let word_shift = 0.5 * (over[1] - over[0]);
                    (hits > 0 && high >= low).then_some(BaseSpan {
                        low: low + word_shift, high: high + word_shift, zhuyin_extra, first_orig, first_tan, min_story, single_comb,
                    })
                };

                let resolve_reading_paint = |rp: &ShapedReadingPair,
                                             own_bounds: Option<[f64; 4]>,
                                             own_transform: Affine64,
                                             pair_run_bounds: Option<[f64; 4]>|
                 -> Result<StaticPaint, ComposeError> {
                    match &rp.reading_style.paint {
                        None => Ok((Some(Arc::clone(&default_paint.0)), Arc::clone(&default_paint.1))),
                        Some(p) if p.entries.is_empty() => Ok((None, Arc::clone(&empty_key))),
                        Some(p) if !style_has_frame_gradient(p) => Ok((Some(Arc::clone(p)), style_key(p))),
                        Some(p) => {
                            let baked = bake_style(
                                p,
                                GradientBoxes { own_piece: own_bounds, own_transform, run_box: pair_run_bounds, whole_text: whole_bounds },
                            )
                            .map_err(ComposeError::AdmissionExceeded)?;
                            let k = style_key(&baked);
                            Ok((Some(baked), k))
                        }
                    }
                };

                let is_vert = writing != WritingMode::HorizontalTb;
                #[allow(clippy::too_many_arguments)]
                fn build_ordinary_plan<'a>(
                    base_origin: [f64; 2],
                    tangent: [f64; 2],
                    path_curve: Option<&(Arc<MeasuredCurve>, f64, f64)>,
                    group: Vec<&'a ShapedReadingPair>,
                    r_start: f64,
                    r_gap: f64,
                    r_ascent: f64,
                    r_descent: f64,
                    cross_dist: f64,
                ) -> ReadingFragPlan<'a> {
                    let (nx, ny) = (-tangent[1], tangent[0]);
                    let (mut origin, mut frag_tangent) = if let Some((curve, win_start, path_normal_shift)) = path_curve {
                        let s = curve.sample(win_start + r_start);
                        let total_asc = path_normal_shift - cross_dist;
                        (
                            [canon_f64(s.pos[0] + s.tangent[1] * total_asc), canon_f64(s.pos[1] - s.tangent[0] * total_asc)],
                            s.tangent,
                        )
                    } else {
                        (
                            [
                                canon_f64(base_origin[0] + tangent[0] * r_start + nx * cross_dist),
                                canon_f64(base_origin[1] + tangent[1] * r_start + ny * cross_dist),
                            ],
                            tangent,
                        )
                    };
                    let total_u: usize = group.iter().map(|rp| rp.units.len()).sum();
                    let mut cells = Vec::with_capacity(total_u);
                    let (mut cur, mut u_idx) = (r_start, 0usize);
                    for (gi, &rp) in group.iter().enumerate() {
                        for ru in &rp.units {
                            let u_adv = ru.natural_inline_px();
                            let (orig, cell_tan, glyph_place) = if let Some((curve, win_start, path_normal_shift)) = path_curve {
                                let sample = curve.sample(win_start + cur + u_adv * 0.5);
                                let total_asc = path_normal_shift - cross_dist;
                                let mid = [
                                    sample.pos[0] + sample.tangent[1] * total_asc,
                                    sample.pos[1] - sample.tangent[0] * total_asc,
                                ];
                                let o = [
                                    canon_f64(mid[0] - sample.tangent[0] * (u_adv * 0.5)),
                                    canon_f64(mid[1] - sample.tangent[1] * (u_adv * 0.5)),
                                ];
                                (o, sample.tangent, ReadingGlyphPlace::OrdinaryCurved { sample, total_asc, u_adv })
                            } else {
                                let o = [
                                    canon_f64(base_origin[0] + tangent[0] * cur + nx * cross_dist),
                                    canon_f64(base_origin[1] + tangent[1] * cur + ny * cross_dist),
                                ];
                                (o, tangent, ReadingGlyphPlace::Ordinary)
                            };
                            if u_idx == 0 {
                                origin = orig;
                                frag_tangent = cell_tan;
                            }
                            let adv = [canon_f64(cell_tan[0] * u_adv), canon_f64(cell_tan[1] * u_adv)];
                            let cell_box = CellBox {
                                story_start: 0, story_end: 0, base_size: rp.reading_em,
                                basis: LocalBasis::from_tangent(orig, cell_tan),
                                inline_len: u_adv, ascent: r_ascent, descent: r_descent,
                            };
                            cells.push(ReadingCell {
                                pair_idx: gi, rp, unit: ru, orig, adv, bidi_level: ru.bidi_level,
                                own_bounds: union_frame_bounds(std::iter::once(&cell_box)),
                                glyph_place,
                            });
                            cur += u_adv;
                            u_idx += 1;
                            if u_idx < total_u { cur += r_gap; }
                        }
                    }
                    ReadingFragPlan { group, origin, tangent: frag_tangent, ascent: r_ascent, descent: r_descent, cells }
                }

                let reading_cross = |is_over: bool, r_asc: f64, r_desc: f64| {
                    if is_over {
                        let base_off = line.band.ascent + line.band.over_underline + line.band.over_emphasis;
                        if is_vert { -(base_off + r_asc) } else { -(base_off + r_desc) }
                    } else {
                        line.band.descent + line.band.under_underline + line.band.under_emphasis + r_asc
                    }
                };
                let combined_multi_row = |rp: &ShapedReadingPair| -> Option<CombinedRun<'_>> {
                    if rp.layout == ReadingLayout::Zhuyin { return None; }
                    let span = base_span_of(rp.base_start, rp.base_end)?;
                    let (us, ue) = span.single_comb?;
                    let row = combined_cell_side_rows(&sp.annotations.reading_pairs, us, ue)
                        .into_iter()
                        .find(|r| r.is_over == rp.is_over)?;
                    (row.pairs.len() >= 2).then_some(CombinedRun {
                        low: span.low, high: span.high, pairs: row.pairs, total_len: row.total_len,
                    })
                };

                let mut frag_plans: Vec<ReadingFragPlan<'_>> = Vec::new();
                let mut handled = vec![false; line_pairs.len()];
                let mut pi = 0usize;
                while pi < line_pairs.len() {
                    if handled[pi] {
                        pi += 1;
                        continue;
                    }
                    let first_rp = line_pairs[pi];
                    if let Some(CombinedRun { low: base_low, high: base_high, pairs: row_pairs, total_len }) = combined_multi_row(first_rp) {
                        for (k, &lp) in line_pairs.iter().enumerate() {
                            if row_pairs.iter().any(|&p| std::ptr::eq(lp, p)) {
                                handled[k] = true;
                            }
                        }
                        let r_ascent = row_pairs.iter().map(|r| r.ascent).fold(0.0f64, f64::max);
                        let r_descent = row_pairs.iter().map(|r| r.descent).fold(0.0f64, f64::max);
                        let cross_dist = reading_cross(first_rp.is_over, r_ascent, r_descent);
                        let mut cur = base_low + ((base_high - base_low) - total_len) * 0.5;
                        for rp in row_pairs {
                            frag_plans.push(build_ordinary_plan(base_origin, line.tangent, path_curve, vec![rp], cur, 0.0, r_ascent, r_descent, cross_dist));
                            cur += rp.natural_inline_len;
                        }
                        pi += 1;
                        continue;
                    }

                    let mut pj = pi + 1;
                    if first_rp.layout == ReadingLayout::Together {
                        while pj < line_pairs.len()
                            && !handled[pj]
                            && line_pairs[pj].mark == first_rp.mark
                            && line_pairs[pj].base_start == line_pairs[pj - 1].base_end
                            && combined_multi_row(line_pairs[pj]).is_none()
                        {
                            pj += 1;
                        }
                    }
                    for flag in &mut handled[pi..pj] { *flag = true; }
                    let group = &line_pairs[pi..pj];
                    if let Some(span) = base_span_of(group[0].base_start, group[group.len() - 1].base_end) {
                        if first_rp.layout == ReadingLayout::Zhuyin {
                            let r_em = first_rp.reading_em;
                            let room_w = zhuyin_room_px(r_em);
                            let neutral_h = r_em * ZHUYIN_NEUTRAL_HEIGHT_OVER_EM;
                            let (body_h, _) = zhuyin_stack_metrics(&first_rp.units, &first_rp.display, r_em);
                            let vert_curved = is_vert.then_some(path_curve).flatten();
                            let (const_rig, room_x0, col_top, base_span, const_tan) = if is_vert {
                                let lane_off = line.band.ascent + line.band.over_underline + line.band.over_emphasis;
                                if vert_curved.is_some() {
                                    (Affine64::default(), lane_off, span.low, span.high - span.low, [0.0, 1.0])
                                } else {
                                    (Affine64::default(), base_origin[0] + lane_off, base_origin[1] + span.low, span.high - span.low, [0.0, 1.0])
                                }
                            } else {
                                let z_w = if span.zhuyin_extra > 0.0 { span.zhuyin_extra } else { room_w };
                                let body_w = (span.high - span.low - z_w).max(0.0);
                                let [tx, ty] = span.first_tan;
                                (
                                    Affine64([tx, ty, -ty, tx, span.first_orig[0], span.first_orig[1]]),
                                    body_w,
                                    -line.band.ascent,
                                    line.band.ascent + line.band.descent,
                                    [canon_f64(-ty), canon_f64(tx)],
                                )
                            };
                            let (col_x, tone_x0, tone_x1) = (room_x0 + r_em * 0.5, room_x0 + r_em, room_x0 + room_w);
                            let mut cur_y = col_top + (base_span - body_h) * 0.5;
                            let mut last_letter_y = cur_y;
                            let mut cells = Vec::with_capacity(first_rp.units.len());
                            let (mut frag_orig, mut frag_tan) = if let Some((curve, win_start, path_normal_shift)) = vert_curved {
                                let s = curve.sample(win_start + cur_y);
                                (
                                    [
                                        canon_f64(s.pos[0] + s.tangent[1] * (path_normal_shift + col_x)),
                                        canon_f64(s.pos[1] - s.tangent[0] * (path_normal_shift + col_x)),
                                    ],
                                    s.tangent,
                                )
                            } else {
                                let fo = const_rig.map([col_x, col_top]);
                                ([canon_f64(fo[0]), canon_f64(fo[1])], const_tan)
                            };
                            for ru in &first_rp.units {
                                let ch = first_rp.display[ru.display_range.0].original_ch;
                                let (is_side, is_neutral) = (is_zhuyin_side_tone(ch), is_zhuyin_neutral_tone(ch));
                                let step_h = if is_side { 0.0 } else if is_neutral { neutral_h } else { r_em };
                                let (y_pos, cl_x) = if is_side {
                                    (last_letter_y, (tone_x0 + tone_x1) * 0.5)
                                } else {
                                    let y = cur_y;
                                    if !is_neutral { last_letter_y = y; }
                                    cur_y += step_h;
                                    (y, col_x)
                                };
                                let (rig, local_y, cell_tan) = if let Some((curve, win_start, path_normal_shift)) = vert_curved {
                                    let half = if is_side { r_em * 0.5 } else { step_h * 0.5 };
                                    let s = curve.sample(win_start + y_pos + half);
                                    let [tx, ty] = s.tangent;
                                    (
                                        Affine64([ty, -tx, tx, ty, s.pos[0] + ty * path_normal_shift, s.pos[1] - tx * path_normal_shift]),
                                        -half,
                                        s.tangent,
                                    )
                                } else {
                                    (const_rig, y_pos, const_tan)
                                };
                                let o = rig.map([cl_x, local_y]);
                                let orig = [canon_f64(o[0]), canon_f64(o[1])];
                                if vert_curved.is_some() && cells.is_empty() {
                                    frag_orig = orig;
                                    frag_tan = cell_tan;
                                }
                                let glyph_place = if is_side {
                                    ReadingGlyphPlace::ZhuyinSide { rig, tone_x0, tone_x1, tone_y: local_y }
                                } else if is_neutral {
                                    ReadingGlyphPlace::ZhuyinNeutral { rig, col_x, local_mid_y: local_y + neutral_h * 0.5 }
                                } else {
                                    ReadingGlyphPlace::ZhuyinBody { rig, room_x0, local_y, r_em }
                                };
                                let adv = [canon_f64(cell_tan[0] * step_h), canon_f64(cell_tan[1] * step_h)];
                                let cell_box = CellBox {
                                    story_start: 0, story_end: 0, base_size: r_em,
                                    basis: LocalBasis::from_tangent(orig, cell_tan),
                                    inline_len: step_h, ascent: r_em * 0.5, descent: r_em * 0.5,
                                };
                                cells.push(ReadingCell {
                                    pair_idx: 0, rp: first_rp, unit: ru, orig, adv,
                                    bidi_level: 0, own_bounds: union_frame_bounds(std::iter::once(&cell_box)), glyph_place,
                                });
                            }
                            frag_plans.push(ReadingFragPlan {
                                group: vec![first_rp],
                                origin: frag_orig,
                                tangent: frag_tan,
                                ascent: r_em * 0.5,
                                descent: r_em * 0.5,
                                cells,
                            });
                        } else {
                            let r_ascent = group.iter().map(|r| r.ascent).fold(0.0f64, f64::max);
                            let r_descent = group.iter().map(|r| r.descent).fold(0.0f64, f64::max);
                            let cross_dist = reading_cross(first_rp.is_over, r_ascent, r_descent);
                            let unit_count: usize = group.iter().map(|rp| rp.units.len()).sum();
                            let r_total: f64 = group.iter().map(|rp| rp.natural_inline_len).sum();
                            let base_span = span.high - span.low;
                            let (r_start, r_gap) = if r_total >= base_span || unit_count <= 1 {
                                (span.low + (base_span - r_total) * 0.5, 0.0)
                            } else {
                                let step = (base_span - r_total) / unit_count as f64;
                                (span.low + step * 0.5, step)
                            };
                            frag_plans.push(build_ordinary_plan(base_origin, line.tangent, path_curve, group.to_vec(), r_start, r_gap, r_ascent, r_descent, cross_dist));
                        }
                    }
                    pi = pj;
                }

                for fp in frag_plans {
                    let g_base_start = fp.group[0].base_start;
                    let g_base_end = fp.group[fp.group.len() - 1].base_end;
                    let g_aux_start = fp.group[0].aux_start;
                    let g_aux_end = fp.group[fp.group.len() - 1].aux_end;
                    let aux_frag_idx = sink.fragments.len() as u64;
                    sink.fragments.push(ResultFragment {
                        source: ResultRef {
                            base: TextRange::new((g_base_start - byte_shift) as u64, (g_base_end - g_base_start) as u64),
                            aux: Some((fp.group[0].mark, TextRange::new(g_aux_start as u64, (g_aux_end - g_aux_start) as u64))),
                        },
                        origin: fp.origin,
                        tangent: fp.tangent,
                        ascent: canon_f64(fp.ascent.max(0.0)),
                        descent: canon_f64(fp.descent.max(0.0)),
                        row: line.row,
                        region: line.region,
                    });
                    sink.frag_line_idx.push(local_li);

                    let mut pair_run_bounds: Vec<Option<[f64; 4]>> = vec![None; fp.group.len()];
                    for cell in &fp.cells {
                        pair_run_bounds[cell.pair_idx] = match (pair_run_bounds[cell.pair_idx], cell.own_bounds) {
                            (Some(a), Some(b)) => Some(merge_bounds(a, b)),
                            (a, b) => a.or(b),
                        };
                    }
                    let pair_meta: Vec<PairMeta> = fp
                        .group
                        .iter()
                        .map(|rp| {
                            let rt = if relative_to_line {
                                ReadingTreatment::default()
                            } else {
                                plan.reading_treatment(rp.base_start, rp.base_end)
                            };
                            let first_base = rt
                                .first_base
                                .unwrap_or_else(|| base_span_of(rp.base_start, rp.base_end).map_or(rp.base_start, |s| s.min_story))
                                - byte_shift;
                            let has_fg = rp.reading_style.paint.as_deref().is_some_and(style_has_frame_gradient);
                            Ok(PairMeta {
                                rt,
                                first_base,
                                stacked: rp.reading_style.overlap == Some(OverlapMode::Stacked),
                                static_paint: if has_fg {
                                    None
                                } else {
                                    Some(resolve_reading_paint(rp, None, Affine64::default(), None)?)
                                },
                            })
                        })
                        .collect::<Result<_, ComposeError>>()?;

                    for cell in fp.cells {
                        let PairMeta { rt, first_base: pair_first_base, stacked: r_stacked, ref static_paint } = pair_meta[cell.pair_idx];
                        let ru = cell.unit;
                        let u_aux_s = cell.rp.aux_start + ru.story_start;
                        let u_aux_e = cell.rp.aux_start + ru.story_end;
                        let pface = match &ru.face {
                            Some(inst) => Some(sink.faces_tbl.intern(inst)?),
                            None => None,
                        };
                        let inner_stops: Vec<usize> = ru.internal_stops.iter().map(|&at| cell.rp.aux_start + at).collect();
                        let cl_stops = build_unit_stops(
                            u_aux_s as u64, u_aux_e as u64, &inner_stops, cell.bidi_level, cell.orig, cell.adv, false, rt.transform,
                        );
                        let aux_cl_idx = sink.clusters.len() as u64;
                        sink.total_stops = sink.total_stops.saturating_add(cl_stops.len());
                        sink.clusters.push(ResultCluster {
                            fragment: aux_frag_idx,
                            source: ResultRef {
                                base: TextRange::new((cell.rp.base_start - byte_shift) as u64, (cell.rp.base_end - cell.rp.base_start) as u64),
                                aux: Some((cell.rp.mark, TextRange::new(u_aux_s as u64, (u_aux_e - u_aux_s) as u64))),
                            },
                            primary_face: pface,
                            bidi_level: cell.bidi_level,
                            origin: cell.orig,
                            advance: cell.adv,
                            stops: cl_stops.into(),
                        });
                        sink.cluster_line_idx.push(local_li);

                        if rt.hidden { continue; }
                        let Some(ref f_inst) = ru.face else { continue };
                        let (r_paint, r_pkey) = match static_paint {
                            Some((p, k)) => (p.clone(), Arc::clone(k)),
                            None => resolve_reading_paint(cell.rp, cell.own_bounds, rt.transform, pair_run_bounds[cell.pair_idx])?,
                        };
                        let upem = ru.units_per_em();
                        let (sx, sy) = (ru.face_size * ru.width_ratio * ru.scale_x, ru.face_size * ru.scale_y);
                        let synth_bold = (f_inst.synthesis & 1) != 0;
                        let ug = sink.next_unit_group;
                        sink.next_unit_group += 1;
                        let slot = GlyphSlot {
                            cluster: Some(aux_cl_idx),
                            in_silhouette: !ru.is_whitespace,
                            line_idx: local_li,
                            source_start: pair_first_base,
                            is_aux: true,
                            stacked: r_stacked,
                            unit_group_id: ug,
                            piece_start: rt.piece_start,
                            piece_len: rt.piece_len,
                        };
                        let (mut pen_x, mut pen_y) = (0.0f64, 0.0f64);
                        for g in &ru.glyphs {
                            let (gx, gy) = (f64::from(g.x_offset) / upem, f64::from(g.y_offset) / upem);
                            let direct_base_m = match cell.glyph_place {
                                ReadingGlyphPlace::Ordinary => Some(match ru.orientation {
                                    ResolvedOrientation::Horizontal | ResolvedOrientation::VerticalUpright => Affine64([
                                        sx, 0.0, 0.0, sy, cell.orig[0] + (pen_x + gx) * sx, cell.orig[1] - (pen_y + gy) * sy,
                                    ]),
                                    ResolvedOrientation::VerticalSideways => {
                                        let cs = face_line_metrics(Some(f_inst), ru.face_size, ru.scale_x, ru.scale_y, writing, ru.orientation).sideways_center_shift;
                                        let (lx, ly) = ((pen_x + gx) * sx, -(pen_y + gy) * sy);
                                        Affine64([0.0, sx, -sy, 0.0, cell.orig[0] + cs - ly, cell.orig[1] + lx])
                                    }
                                }),
                                ReadingGlyphPlace::OrdinaryCurved { sample, total_asc, u_adv } => {
                                    let is_sideways = ru.orientation == ResolvedOrientation::VerticalSideways;
                                    let cs = if is_sideways {
                                        face_line_metrics(Some(f_inst), ru.face_size, ru.scale_x, ru.scale_y, writing, ru.orientation).sideways_center_shift
                                    } else {
                                        0.0
                                    };
                                    let (ldx, ldy) = if writing == WritingMode::HorizontalTb || is_sideways {
                                        (-u_adv * 0.5 + (pen_x + gx) * sx, -(pen_y + gy) * sy)
                                    } else {
                                        ((pen_x + gx) * sx, -u_adv * 0.5 - (pen_y + gy) * sy)
                                    };
                                    Some(Affine64(curve_cell_transform(sample, writing, is_sideways, total_asc + cs, ldx, ldy, sx, sy)))
                                }
                                ReadingGlyphPlace::ZhuyinBody { rig, room_x0, local_y, r_em } => Some(rig.compose(Affine64([
                                    sx, 0.0, 0.0, sy, room_x0 + (pen_x + gx) * sx, local_y + r_em * 0.85 - gy * sy,
                                ]))),
                                ReadingGlyphPlace::ZhuyinNeutral { .. } | ReadingGlyphPlace::ZhuyinSide { .. } => None,
                            };
                            let color_done = if let Some(base_m) = direct_base_m {
                                sink.try_emit_color_glyph(
                                    f_inst, g.gid, ru.face_size, r_paint.as_deref(),
                                    base_m, rt.transform, slot, &empty_key, outline_cache,
                                )?
                            } else {
                                false
                            };
                            if !color_done && let Some((outline, okey)) = outline_cache.get_or_extract_with_key(
                                f_inst.loaded.key.0, f_inst.loaded.face_index, &f_inst.instance, synth_bold, GlyphId::new(g.gid),
                            ) {
                                let base_m = match direct_base_m {
                                    Some(m) => m,
                                    None => match cell.glyph_place {
                                        ReadingGlyphPlace::ZhuyinNeutral { rig, col_x, local_mid_y } => {
                                            let [ox0, oy0, ox1, oy1] = outline_ink_bounds(&outline, sx, sy);
                                            rig.compose(Affine64([sx, 0.0, 0.0, sy, col_x - (ox0 + ox1) * 0.5, local_mid_y - (oy0 + oy1) * 0.5]))
                                        }
                                        ReadingGlyphPlace::ZhuyinSide { rig, tone_x0, tone_x1, tone_y } => {
                                            let [ox0, oy0, ox1, oy1] = outline_ink_bounds(&outline, sx, sy);
                                            rig.compose(Affine64([sx, 0.0, 0.0, sy, ((tone_x0 + tone_x1) * 0.5 - (ox0 + ox1) * 0.5).max(tone_x0 - ox0), tone_y - (oy0 + oy1) * 0.5]))
                                        }
                                        _ => unreachable!(),
                                    },
                                };
                                sink.push_instance(
                                    outline,
                                    okey,
                                    Some(Arc::clone(f_inst)),
                                    Some(g.gid),
                                    rt.transform.compose(base_m).canonical(),
                                    r_paint.clone(),
                                    Arc::clone(&r_pkey),
                                    slot,
                                );
                            }
                            pen_x += f64::from(g.x_advance) / upem;
                            pen_y += f64::from(g.y_advance) / upem;
                        }
                    }
                }
            }
        }

        cell_cursor += line.visual_units.len();
        let content_range = TextRange::new(
            (line.story_start - byte_shift) as u64,
            line.content_end.saturating_sub(line.story_start) as u64,
        );
        sink.edit_lines.push(LineEditInfo {
            row: line.row,
            region: line.region,
            paragraph_index: line.para_index,
            source_range: frag_range,
            content_range,
            baseline_origin: base_origin,
            tangent: line.tangent,
            ascent: line.band.ascent,
            descent: line.band.descent,
            inline_start: line.inline_start,
            inline_end: line.inline_end,
            paragraph_level: line.paragraph_level,
            visual_stops: line_visual_stops,
            clusters: line_edit_clusters,
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn assemble_proposal(
    story: &Story,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    para_keys: &[Option<[u64; 2]>],
    flow: FlowLayout,
    fit_ratio: f64,
    asm_cache: &mut LayoutCache<[u64; 2], Arc<AsmSink>>,
    outline_cache: &mut OutlineCache,
) -> Result<Proposal, ComposeError> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let story_len = story.text.len() as u64;
    let consumed = TextRange::new(0, flow.consumed_end as u64);
    let overset = TextRange::new(flow.consumed_end as u64, story_len.saturating_sub(flow.consumed_end as u64));

    let def_s = default_black_style();
    let default_paint = (Arc::clone(&def_s), style_key(&def_s));
    let empty_key: Arc<[u8]> = Arc::from([]);
    let char_frame_grad: Vec<bool> = story.chars.iter().map(|c| c.paint.as_deref().is_some_and(style_has_frame_gradient)).collect();
    let char_paints: Vec<Option<StaticPaint>> = story.chars.iter().zip(&char_frame_grad).map(|(c, &fg)| {
        (!fg).then(|| match &c.paint {
            None => (Some(Arc::clone(&default_paint.0)), Arc::clone(&default_paint.1)),
            Some(p) if p.entries.is_empty() => (None, Arc::clone(&empty_key)),
            Some(p) => (Some(Arc::clone(p)), style_key(p)),
        })
    }).collect();
    let (bar_o, miss_o) = (rect_outline(0.0, -0.5, 1.0, 0.5), missing_box_outline());
    let (bar_outline, missing_outline) = ((Arc::new(bar_o.clone()), outline_key(&bar_o)), (Arc::new(miss_o.clone()), outline_key(&miss_o)));

    let needs_global_cells = story.has_treatments()
        || char_frame_grad.iter().any(|&b| b)
        || shaped.iter().any(|sp| sp.annotations.reading_pairs.iter().any(|rp| rp.reading_style.paint.as_deref().is_some_and(style_has_frame_gradient)));
    let (plan, whole_bounds, run_bounds) = if needs_global_cells {
        let cells: Vec<CellBox> = flow.lines.iter().flat_map(|l| build_line_cells(l, &shaped[l.para_index], l.baseline_origin)).collect();
        let plan = TreatmentPlan::build(story, &cells);
        let wb = plan.whole_bounds();
        let rb = RunBoundsTable::build(story, &cells);
        (plan, wb, rb)
    } else {
        (TreatmentPlan::default(), None, RunBoundsTable::empty())
    };
    let empty_plan = TreatmentPlan::default();

    let mut sink = AsmSink::default();
    let mut ls = 0usize;
    let mut global_cell_cursor = 0usize;
    while ls < flow.lines.len() {
        let p_idx = flow.lines[ls].para_index;
        let mut le = ls + 1;
        while le < flow.lines.len() && flow.lines[le].para_index == p_idx { le += 1; }
        let (lines_p, para, sp) = (&flow.lines[ls..le], &paragraphs[p_idx], &shaped[p_idx]);
        let para_cell_count: usize = lines_p.iter().map(|l| l.visual_units.len()).sum();
        if let Some(pk) = para_keys.get(p_idx).copied().flatten() && can_cache_para(story, para, sp, lines_p, &char_frame_grad) {
            let akey = assembly_cache_key(pk, lines_p, para.story_start);
            let cached = if let Some(hit) = asm_cache.get(&akey) {
                Some(Arc::clone(hit))
            } else {
                let mut local = AsmSink::default();
                assemble_lines_into(story, writing, paragraphs, shaped, lines_p, None, &empty_plan, 0, None, &run_bounds, &default_paint, &char_paints, &bar_outline, &missing_outline, true, para.story_start, outline_cache, &mut local)?;
                if local.had_uncacheable_glyph { None } else {
                    let built = Arc::new(local);
                    asm_cache.insert(akey, Arc::clone(&built));
                    Some(built)
                }
            };
            if let Some(cached) = cached {
                emit_cached_para(&cached, lines_p, para.story_start, p_idx, &mut sink)?;
                global_cell_cursor += para_cell_count;
                ls = le;
                continue;
            }
        }
        assemble_lines_into(story, writing, paragraphs, shaped, lines_p, flow.path_curve.as_ref(), &plan, global_cell_cursor, whole_bounds, &run_bounds, &default_paint, &char_paints, &bar_outline, &missing_outline, false, 0, outline_cache, &mut sink)?;
        global_cell_cursor += para_cell_count;
        ls = le;
    }

    let AsmSink { mut faces_tbl, fragments, clusters, total_stops, edit_lines, pending_instances, paint_leaves, pending_media, silhouette_entries, .. } = sink;
    let (mut ink, emitted_image_leaf_ids, mut budget) =
        build_draws(paint_leaves, &plan, whole_bounds).map_err(ComposeError::AdmissionExceeded)?;

    let mut image_ordinals: Vec<u64> = Vec::with_capacity(emitted_image_leaf_ids.len());
    let mut preorder_cursor = 0u64;
    collect_image_preorder_ordinals(&ink, &mut preorder_cursor, &mut image_ordinals);
    let leaf_to_ordinal: HashMap<u64, u64> = emitted_image_leaf_ids.into_iter().zip(image_ordinals).collect();

    let mut r7_order: Vec<usize> = Vec::with_capacity(pending_instances.len());
    let mut assigned = vec![false; pending_instances.len()];
    collect_draw_instance_order(&ink, &mut assigned, &mut r7_order);
    for (idx, pi) in pending_instances.iter().enumerate() {
        if pi.in_silhouette && !assigned[idx] { assigned[idx] = true; r7_order.push(idx); }
    }
    for (idx, &flag) in assigned.iter().enumerate() { if !flag { r7_order.push(idx); } }

    let mut old_to_new_inst = vec![0u64; pending_instances.len()];
    for (new_idx, &old_idx) in r7_order.iter().enumerate() { old_to_new_inst[old_idx] = new_idx as u64; }

    let mut ptr_map: HashMap<usize, u64> = HashMap::new();
    let mut outline_map: HashMap<Arc<[u8]>, u64> = HashMap::new();
    let (mut outlines, mut outline_costs, mut instances) = (Vec::new(), Vec::new(), Vec::with_capacity(r7_order.len()));
    for &old_idx in &r7_order {
        let pi = &pending_instances[old_idx];
        let ptr = Arc::as_ptr(&pi.outline_key) as *const () as usize;
        let o_idx = if let Some(&idx) = ptr_map.get(&ptr) {
            idx
        } else if let Some(&idx) = outline_map.get(&pi.outline_key) {
            ptr_map.insert(ptr, idx);
            idx
        } else {
            let mut o = (*pi.outline).clone();
            let cost = budget.add_outline(&mut o).map_err(|e| ComposeError::AdmissionExceeded(e.message))?;
            let ni = outlines.len() as u64;
            outlines.push(o);
            outline_costs.push(cost);
            outline_map.insert(Arc::clone(&pi.outline_key), ni);
            ptr_map.insert(ptr, ni);
            ni
        };
        let glyph = match (&pi.glyph_face, pi.gid) {
            (Some(f), Some(gid)) => Some(GlyphProv { face: faces_tbl.intern(f)?, gid }),
            _ => None,
        };
        instances.push(ResultInstance { outline: o_idx, glyph, cluster: pi.cluster, transform: pi.transform });
    }

    rebind_draws(&mut ink, &old_to_new_inst, &leaf_to_ordinal, &instances, &outline_costs, &mut budget)
        .map_err(ComposeError::AdmissionExceeded)?;

    budget.add_silhouette_refs(silhouette_entries.len()).map_err(|e| ComposeError::AdmissionExceeded(e.message))?;
    let mut silhouette: Vec<CoverageRef> = Vec::with_capacity(silhouette_entries.len());
    for entry in silhouette_entries {
        match entry {
            CoverageRef::Instance(old_idx) => {
                let new_idx = old_to_new_inst[old_idx as usize];
                let cost = outline_costs[instances[new_idx as usize].outline as usize];
                budget.add_expanded_cov(cost).map_err(|e| ComposeError::AdmissionExceeded(e.message))?;
                silhouette.push(CoverageRef::Instance(new_idx));
            }
            CoverageRef::Image(leaf_id) => {
                if let Some(&ord) = leaf_to_ordinal.get(&leaf_id) {
                    budget.add_expanded_cov(0).map_err(|e| ComposeError::AdmissionExceeded(e.message))?;
                    silhouette.push(CoverageRef::Image(ord));
                }
            }
        }
    }

    type HintMapKey = ([u8; 32], u64, Vec<(Tag4, u32)>);
    let mut hints_map: BTreeMap<HintMapKey, FaceHint> = BTreeMap::new();
    for inst in &faces_tbl.face_insts {
        let Some(digest) = inst.loaded.digest else {
            continue;
        };
        let face_num = u64::from(inst.loaded.face_index);
        let mut axes_key: Vec<(Tag4, u32)> = inst
            .effective_axes
            .iter()
            .map(|&(t, v)| (t, canon_f32(v).to_bits()))
            .collect();
        axes_key.sort_by_key(|(t, _)| t.0);
        let key = (digest, face_num, axes_key);
        hints_map.entry(key).or_insert_with(|| {
            let upem = f32::from(inst.instance.units_per_em().max(1));
            let x_height = inst
                .instance
                .metrics()
                .x_height
                .map(|xh| canon_f32(xh.to_f32() / upem))
                .filter(|&x| x.is_finite() && x > 0.0);
            FaceHint {
                digest,
                face: face_num,
                axes: inst.effective_axes.clone().into(),
                class: inst.loaded.family_class,
                x_height,
                scripts: Vec::new().into(),
            }
        });
    }
    let hints: Vec<FaceHint> = hints_map.into_values().collect();

    let playback = TextPlayback {
        stamp: ResultStamp {
            mode: ResultMode::Native,
            composer: Arc::from(COMPOSER_STAMP),
            shaper: Arc::from(SHAPER_STAMP),
            unicode: Arc::from(UNICODE_STAMP),
            data_hash: None,
        },
        outlines: outlines.into(),
        instances: instances.into(),
        ink: ink.into(),
        silhouette: silhouette.into(),
    };

    let result = TextResult {
        consumed,
        faces: faces_tbl.faces.into(),
        fragments: fragments.into(),
        clusters: clusters.into(),
        playback,
        fit: canon_f64(fit_ratio),
        hints: hints.into(),
        unknown_ignorable: Vec::new().into(),
    };
    let carets_finite = edit_lines.iter().flat_map(|line| &line.visual_stops).all(|stop| finite(&stop.ascent_vec) && finite(&stop.descent_vec));
    let block_finite = flow.auto_block.as_ref().is_none_or(|block| finite(&block.new_size) && finite(&block.new_placement.0));
    if !(result.is_finite() && carets_finite && block_finite) {
        return Err(ComposeError::NonFiniteGeometry("Text geometry is not finite"));
    }
    budget.check_result_limits(&result, total_stops).map_err(ComposeError::AdmissionExceeded)?;

    let found = Boundaries::of(paragraphs, story_len);
    let edit_map = EditMap {
        writing,
        story_len,
        consumed,
        overset,
        lines: edit_lines,
        paragraph_ranges: found.paragraphs,
        word_boundaries: found.words,
        grapheme_boundaries: found.graphemes,
    };

    Ok(Proposal {
        result,
        edit_map,
        auto_block: flow.auto_block,
        media: pending_media,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_cache_key_hashes_every_non_rebased_field() {
        let base_unit = PlacedUnit {
            para_index: 0, unit_index: 0, bidi_level: 0, inline_offset: 0.0, inline_advance: 12.0,
            tracking_after: 1.0, extra_justify: 0.0, is_trailing_ws: false,
            metrics: UnitMetrics {
                inline_advance: 12.0, tracking_after: 1.0, ascent: 14.0, descent: 4.0, baseline_shift: 0.0,
                sideways_center_shift: 0.0, position_scale: 1.0, leading: 20.0,
                reading_pad: [0.0; 2], reading_over: [0.0; 2], zhuyin_extra: 0.0,
            },
            path_sample: None, path_normal_shift: 0.0, override_glyphs: None,
        };
        let base = PlacedLine {
            row: 0, region: 0, para_index: 0, story_start: 10, story_end: 11, content_end: 11,
            unit_range: (0, 1), baseline_origin: [0.0, 20.0], tangent: [1.0, 0.0],
            band: LineBandMetrics {
                ascent: 14.0, descent: 4.0, leading: 20.0, sideways_baseline_shift: 0.0,
                over_underline: 0.0, over_emphasis: 0.0, over_reading: 0.0,
                under_underline: 0.0, under_emphasis: 0.0, under_reading: 0.0,
            },
            paragraph_level: 0, inline_start: 0.0, inline_end: 12.0, is_last_line_of_para: true,
            visual_units: vec![base_unit],
        };
        let pk = [7u64, 11u64];
        let k0 = assembly_cache_key(pk, std::slice::from_ref(&base), 10);
        let mut rebased = base.clone();
        (rebased.row, rebased.region, rebased.para_index, rebased.baseline_origin, rebased.band.leading, rebased.visual_units[0].para_index, rebased.visual_units[0].metrics.leading) = (5, 2, 3, [42.0, 99.0], 24.0, 3, 24.0);
        assert_eq!(assembly_cache_key(pk, &[rebased], 10), k0);

        let check = |name: &str, mutate: fn(&mut PlacedLine)| {
            let mut changed = base.clone();
            mutate(&mut changed);
            assert_ne!(assembly_cache_key(pk, &[changed], 10), k0, "{name}");
        };
        check("inline_advance", |l| l.visual_units[0].inline_advance = 14.0);
        check("tracking_after", |l| l.visual_units[0].tracking_after = 2.5);
        check("position_scale", |l| l.visual_units[0].metrics.position_scale = 0.65);
        check("reading_pad", |l| l.visual_units[0].metrics.reading_pad[0] = 4.0);
        check("reading_over", |l| l.visual_units[0].metrics.reading_over[1] = 4.0);
        check("zhuyin_extra", |l| l.visual_units[0].metrics.zhuyin_extra = 6.0);
        check("sideways_baseline_shift", |l| l.band.sideways_baseline_shift = 2.0);
        check("is_last_line_of_para", |l| l.is_last_line_of_para = false);
    }
}
