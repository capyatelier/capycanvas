use crate::analyze::Paragraph;
use crate::annotations::{
    ShapedReadingPair, is_zhuyin_neutral_tone, is_zhuyin_side_tone, unit_eligible_for_emphasis,
};
use crate::api::{
    COMPOSER_STAMP, CaretGeometry, ClusterEditInfo, ComposeError, EditMap, LineEditInfo, Proposal,
    ProposalMedia, SHAPER_STAMP, UNICODE_STAMP,
};
use crate::breaks::FlowLayout;
use crate::color::{
    GlyphColorVisual, bake_em_style_to_frame, extract_color_visual, foreground_from_style,
};
use crate::curve::curve_cell_transform;
use crate::display::ResolvedOrientation;
use crate::east_asian::punct_placement_offset_em;
use crate::fonts::InstantiatedFace;
use crate::metrics::{default_mixed_size_align, face_line_metrics, mixed_size_baseline_offset};
use crate::outlines::{OutlineCache, rect_outline};
use crate::paint::{
    GradientBoxes, LeafKind, LeafPaintItem, bake_style, build_draw_tree, compute_run_bounds,
    default_black_style, filter_paint_scopes, run_index_at, style_key,
};
use crate::shape::{ShapedParagraph, UnitKind};
use crate::treat::{
    CellBox, LocalBasis, enclosing_treatments_for_byte, resolve_treatment_stack_transform,
    union_frame_bounds,
};
use harfrust::GlyphId;
use layer_core::authored::{
    Affine64,
    text::{
        ActualFace, CaretAffinity, CaretStop, CoverageRef, FaceHint, GlyphProv, ImageSampling,
        MAX_EXPANDED_INK, MAX_LIST, MAX_SMALL_TABLE, OutlineContour, OutlineSegment, OverlapMode,
        ReadingLayout, ResultCluster, ResultDraw, ResultFragment, ResultInstance, ResultMode,
        ResultRef, ResultStamp, Story, Tag4, TextOutline, TextPlayback, TextRange, TextResult,
        UnderlineSide, WritingMode, canon_f32, canon_f64,
    },
    vector::{FillRule, Style},
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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

fn outline_key(o: &TextOutline) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(match o.rule {
        FillRule::NonZero => 0,
        FillRule::EvenOdd => 1,
    });
    out.extend_from_slice(&(o.contours.len() as u32).to_le_bytes());
    for c in o.contours.iter() {
        out.extend_from_slice(&canon_f32(c.start[0]).to_bits().to_le_bytes());
        out.extend_from_slice(&canon_f32(c.start[1]).to_bits().to_le_bytes());
        out.extend_from_slice(&(c.segments.len() as u32).to_le_bytes());
        for s in c.segments.iter() {
            match *s {
                OutlineSegment::Line(p) => {
                    out.push(0);
                    out.extend_from_slice(&canon_f32(p[0]).to_bits().to_le_bytes());
                    out.extend_from_slice(&canon_f32(p[1]).to_bits().to_le_bytes());
                }
                OutlineSegment::Cubic(a, b, p) => {
                    out.push(1);
                    for pt in [a, b, p] {
                        out.extend_from_slice(&canon_f32(pt[0]).to_bits().to_le_bytes());
                        out.extend_from_slice(&canon_f32(pt[1]).to_bits().to_le_bytes());
                    }
                }
            }
        }
    }
    out
}

struct PendingInstance {
    outline: TextOutline,
    glyph_face: Option<Arc<InstantiatedFace>>,
    gid: Option<u32>,
    cluster: Option<u64>,
    transform: Affine64,
    in_silhouette: bool,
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
    outlines: &[TextOutline],
    expanded_ink: &mut usize,
) {
    for d in draws.iter_mut() {
        *expanded_ink = expanded_ink.saturating_add(1);
        match d {
            ResultDraw::Shape { coverage, .. } => {
                for cov in coverage.iter_mut() {
                    *expanded_ink = expanded_ink.saturating_add(1);
                    match cov {
                        CoverageRef::Instance(idx) => {
                            let ni = old_to_new[*idx as usize];
                            *idx = ni;
                            let o_idx = instances[ni as usize].outline as usize;
                            *expanded_ink =
                                expanded_ink.saturating_add(outlines[o_idx].expanded_segments());
                        }
                        CoverageRef::Image(leaf_id) => {
                            if let Some(&ord) = leaf_to_ordinal.get(leaf_id) {
                                *leaf_id = ord;
                            }
                        }
                    }
                }
            }
            ResultDraw::Group { children, .. } => {
                rebind_draws(
                    children,
                    old_to_new,
                    leaf_to_ordinal,
                    instances,
                    outlines,
                    expanded_ink,
                );
            }
            ResultDraw::Image { .. } => {}
        }
    }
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
    treat_order: i64,
    paint: Option<Arc<Style>>,
    paint_key: Vec<u8>,
    scope_chain: Vec<usize>,
    logical_index: usize,
    is_curved: bool,
}

fn emit_line_decorations(
    infos: &[DecoUnitInfo],
    writing: WritingMode,
    pending_instances: &mut Vec<PendingInstance>,
    paint_leaves: &mut Vec<LeafPaintItem>,
    next_unit_group: &mut usize,
) {
    let is_vert = writing != WritingMode::HorizontalTb;
    let bar_outline = rect_outline(0.0, -0.5, 1.0, 0.5);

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
                    && prev.scope_chain == cur.scope_chain
                    && prev.treat_order == cur.treat_order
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
                pending_instances.push(PendingInstance {
                    outline: bar_outline.clone(),
                    glyph_face: None,
                    gid: None,
                    cluster: None,
                    transform: m,
                    in_silhouette: false,
                });
                paint_leaves.push(LeafPaintItem {
                    kind: LeafKind::Instance(pid),
                    cov_ref: CoverageRef::Instance(pid as u64),
                    has_coverage: true,
                    logical_index: first.logical_index,
                    order: first.treat_order,
                    stacked: false,
                    unit_group_id: ug,
                    paint: first.paint.clone(),
                    paint_key: first.paint_key.clone(),
                    scope_chain: first.scope_chain.clone(),
                });
            }

            i = run_end;
        }
    }
}

pub fn assemble_proposal(
    story: &Story,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    flow: FlowLayout,
    outline_cache: &mut OutlineCache,
) -> Result<Proposal, ComposeError> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let story_len = story.text.len() as u64;
    let consumed = TextRange::new(0, flow.consumed_end as u64);
    let overset = TextRange::new(
        flow.consumed_end as u64,
        story_len.saturating_sub(flow.consumed_end as u64),
    );

    let mut face_map: HashMap<FaceInternKey, u64> = HashMap::new();
    let mut faces: Vec<ActualFace> = Vec::new();
    let mut face_insts: Vec<Arc<InstantiatedFace>> = Vec::new();

    let mut intern_face = |inst: &Arc<InstantiatedFace>| -> Result<u64, ComposeError> {
        let key = FaceInternKey::from_inst(inst);
        if let Some(&idx) = face_map.get(&key) {
            return Ok(idx);
        }
        if faces.len() >= MAX_SMALL_TABLE {
            return Err(ComposeError::AdmissionExceeded("R3 faces exceed 65,536"));
        }
        let idx = faces.len() as u64;
        faces.push(inst.to_actual_face());
        face_insts.push(Arc::clone(inst));
        face_map.insert(key, idx);
        Ok(idx)
    };

    let mut all_cells: Vec<CellBox> = Vec::new();
    let mut unit_cell_indices: Vec<Vec<usize>> = Vec::with_capacity(flow.lines.len());

    for line in &flow.lines {
        let sp = &shaped[line.para_index];
        let mut row_cells = Vec::with_capacity(line.visual_units.len());
        let v_len = line.visual_units.len();
        for (v_idx, pu) in line.visual_units.iter().enumerate() {
            let unit = &sp.units[pu.unit_index];
            let cell_adv = pu.inline_advance
                + pu.extra_justify
                + if v_idx + 1 < v_len {
                    pu.tracking_after
                } else {
                    0.0
                };
            let (orig, tan) = if let Some(sample) = pu.path_sample {
                let shift = pu.path_normal_shift;
                let base_mid = [
                    sample.pos[0] + sample.tangent[1] * shift,
                    sample.pos[1] - sample.tangent[0] * shift,
                ];
                let o = [
                    canon_f64(base_mid[0] - sample.tangent[0] * (cell_adv * 0.5)),
                    canon_f64(base_mid[1] - sample.tangent[1] * (cell_adv * 0.5)),
                ];
                (o, sample.tangent)
            } else {
                let o = [
                    canon_f64(line.baseline_origin[0] + line.tangent[0] * pu.inline_offset),
                    canon_f64(line.baseline_origin[1] + line.tangent[1] * pu.inline_offset),
                ];
                (o, line.tangent)
            };
            let cell_idx = all_cells.len();
            all_cells.push(CellBox {
                story_start: unit.story_start,
                story_end: unit.story_end,
                base_size: unit.base_size,
                basis: LocalBasis::from_tangent(orig, tan),
                inline_len: cell_adv,
                ascent: line.band.ascent,
                descent: line.band.descent,
            });
            row_cells.push(cell_idx);
        }
        unit_cell_indices.push(row_cells);
    }

    let whole_bounds = union_frame_bounds(all_cells.iter());
    let run_bounds_map = compute_run_bounds(story, &all_cells);
    let default_paint = default_black_style();

    let mut fragments: Vec<ResultFragment> = Vec::with_capacity(flow.lines.len());
    let mut clusters: Vec<ResultCluster> = Vec::new();
    let mut edit_lines: Vec<LineEditInfo> = Vec::with_capacity(flow.lines.len());
    let mut pending_instances: Vec<PendingInstance> = Vec::new();
    let mut paint_leaves: Vec<LeafPaintItem> = Vec::new();
    let mut pending_media: Vec<ProposalMedia> = Vec::new();
    let mut silhouette_entries: Vec<CoverageRef> = Vec::new();
    let mut next_image_leaf_id = 0u64;
    let mut next_unit_group = 0usize;

    for (line_idx, line) in flow.lines.iter().enumerate() {
        let para = &paragraphs[line.para_index];
        let sp = &shaped[line.para_index];
        let para_style = &story.paragraphs[para.para_style];
        let mixed_align = default_mixed_size_align(para_style, writing);

        let frag_idx = fragments.len() as u64;
        let frag_range = TextRange::new(
            line.story_start as u64,
            line.story_end.saturating_sub(line.story_start) as u64,
        );
        fragments.push(ResultFragment {
            source: ResultRef {
                base: frag_range,
                aux: None,
            },
            origin: line.baseline_origin,
            tangent: line.tangent,
            ascent: canon_f64(line.band.ascent.max(0.0)),
            descent: canon_f64(line.band.descent.max(0.0)),
            row: line.row,
            region: line.region,
        });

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
                Some(inst) => Some(intern_face(inst)?),
                None => None,
            };
            let orig = [
                canon_f64(line.baseline_origin[0] + line.tangent[0] * line.inline_start),
                canon_f64(line.baseline_origin[1] + line.tangent[1] * line.inline_start),
            ];
            let stop = CaretStop {
                offset: line.story_start as u64,
                caret: orig,
                affinity: CaretAffinity::Downstream,
            };
            clusters.push(ResultCluster {
                fragment: frag_idx,
                source: ResultRef {
                    base: TextRange::new(line.story_start as u64, 0),
                    aux: None,
                },
                primary_face,
                bidi_level: line.paragraph_level,
                origin: orig,
                advance: [0.0, 0.0],
                stops: vec![stop].into(),
            });
            line_visual_stops.push(CaretGeometry {
                origin: orig,
                ascent_vec: av,
                descent_vec: dv,
                row: line.row,
                bidi_level: line.paragraph_level,
                offset: line.story_start as u64,
                affinity: CaretAffinity::Downstream,
            });
        } else {
            let v_len = line.visual_units.len();
            let mut line_decos: Vec<DecoUnitInfo> = Vec::with_capacity(v_len);
            for (v_idx, pu) in line.visual_units.iter().enumerate() {
                let unit = &sp.units[pu.unit_index];
                let cell = all_cells[unit_cell_indices[line_idx][v_idx]];
                let orig = cell.basis.origin;
                let tan = cell.basis.inline_dir;
                let adv_vec = [
                    canon_f64(tan[0] * cell.inline_len),
                    canon_f64(tan[1] * cell.inline_len),
                ];

                let primary_face = match &unit.face {
                    Some(inst) => Some(intern_face(inst)?),
                    None => None,
                };

                let treat_chain = enclosing_treatments_for_byte(story, unit.story_start);
                let (treat_m, is_hidden, treat_order) =
                    resolve_treatment_stack_transform(story, &treat_chain, &cell, &all_cells);
                let scope_chain = filter_paint_scopes(story, &treat_chain);

                let stops = if let UnitKind::Combined(ref comb) = unit.kind {
                    let map_pt = |p: [f64; 2]| -> [f64; 2] {
                        let q = treat_m.map(p);
                        [canon_f64(q[0]), canon_f64(q[1])]
                    };
                    let mut st = Vec::with_capacity(2 + comb.stop_x_offsets.len());
                    st.push(CaretStop {
                        offset: unit.story_start as u64,
                        caret: map_pt(orig),
                        affinity: CaretAffinity::Downstream,
                    });
                    let x_start = -0.5 * comb.total_h_advance * comb.compress_x;
                    let y_mid = orig[1] + cell.inline_len * 0.5;
                    for &(byte_off, cx) in &comb.stop_x_offsets {
                        st.push(CaretStop {
                            offset: byte_off as u64,
                            caret: map_pt([orig[0] + x_start + cx, y_mid]),
                            affinity: CaretAffinity::Downstream,
                        });
                    }
                    st.push(CaretStop {
                        offset: unit.story_end as u64,
                        caret: map_pt([orig[0] + adv_vec[0], orig[1] + adv_vec[1]]),
                        affinity: CaretAffinity::Upstream,
                    });
                    st
                } else {
                    build_unit_stops(
                        unit.story_start as u64,
                        unit.story_end as u64,
                        &unit.internal_stops,
                        pu.bidi_level,
                        orig,
                        adv_vec,
                        unit.kind == UnitKind::HardBreak,
                        treat_m,
                    )
                };

                let cluster_idx = clusters.len() as u64;
                let cluster_range = TextRange::new(
                    unit.story_start as u64,
                    unit.story_end.saturating_sub(unit.story_start) as u64,
                );
                clusters.push(ResultCluster {
                    fragment: frag_idx,
                    source: ResultRef {
                        base: cluster_range,
                        aux: None,
                    },
                    primary_face,
                    bidi_level: pu.bidi_level,
                    origin: orig,
                    advance: adv_vec,
                    stops: stops.clone().into(),
                });

                let local_av = [canon_f64(tan[1] * line.band.ascent), canon_f64(-tan[0] * line.band.ascent)];
                let local_dv = [canon_f64(-tan[1] * line.band.descent), canon_f64(tan[0] * line.band.descent)];
                for s in &stops {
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

                line_edit_clusters.push(ClusterEditInfo {
                    source: cluster_range,
                    origin: orig,
                    advance: adv_vec,
                    bidi_level: pu.bidi_level,
                    is_whitespace: unit.is_whitespace,
                    is_hard_break: unit.kind == UnitKind::HardBreak,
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
                        treat_order,
                        paint: None,
                        paint_key: Vec::new(),
                        scope_chain: Vec::new(),
                        logical_index: unit.story_start,
                        is_curved: pu.path_sample.is_some(),
                    });
                    continue;
                }

                let style = &story.chars[unit.first_char_style];
                let own_bounds = union_frame_bounds(std::iter::once(&cell));
                let run_idx = run_index_at(story, unit.story_start);
                let run_box = run_bounds_map.get(&run_idx).copied();
                let grad_boxes = GradientBoxes {
                    own_piece: own_bounds,
                    run_box,
                    whole_text: whole_bounds,
                };
                let (resolved_paint, paint_key) = match &style.paint {
                    None => {
                        let k = style_key(&default_paint);
                        (Some(Arc::clone(&default_paint)), k)
                    }
                    Some(p) if p.entries.is_empty() => (None, Vec::new()),
                    Some(p) => {
                        let baked = bake_style(p, grad_boxes);
                        let k = style_key(&baked);
                        (Some(baked), k)
                    }
                };
                let stacked = style.overlap == Some(OverlapMode::Stacked);
                let unit_group_id = next_unit_group;
                next_unit_group += 1;
                let logical_index = unit.story_start;

                let shift_toward_ascent = mixed_size_baseline_offset(
                    mixed_align,
                    line.band,
                    pu.metrics,
                    writing,
                    unit.orientation == ResolvedOrientation::VerticalSideways,
                );

                let push_inst = |pending: &mut Vec<PendingInstance>,
                                 leaves: &mut Vec<LeafPaintItem>,
                                 sil: &mut Vec<CoverageRef>,
                                 inst: PendingInstance,
                                 paint_opt: Option<Arc<Style>>,
                                 pkey: Vec<u8>,
                                 is_stacked: bool,
                                 u_group: usize,
                                 s_chain: Vec<usize>| {
                    let pid = pending.len();
                    let in_sil = inst.in_silhouette;
                    pending.push(inst);
                    if in_sil {
                        sil.push(CoverageRef::Instance(pid as u64));
                    }
                    leaves.push(LeafPaintItem {
                        kind: LeafKind::Instance(pid),
                        cov_ref: CoverageRef::Instance(pid as u64),
                        has_coverage: true,
                        logical_index,
                        order: treat_order,
                        stacked: is_stacked,
                        unit_group_id: u_group,
                        paint: paint_opt,
                        paint_key: pkey,
                        scope_chain: s_chain,
                    });
                };

                match &unit.kind {
                    UnitKind::Tab | UnitKind::HardBreak => {}
                    UnitKind::Combined(comb) => {
                        let bx = orig[0] + tan[1] * shift_toward_ascent;
                        let by = orig[1] - tan[0] * shift_toward_ascent;
                        let x_start = -0.5 * comb.total_h_advance * comb.compress_x;
                        let y_base = by + comb.em_size * comb.baseline_y_frac;
                        let mut sub_x = 0.0f64;
                        for su in &comb.sub_units {
                            let su_style = &story.chars[su.first_char_style];
                            let (su_paint, su_pkey) = match &su_style.paint {
                                None => (Some(Arc::clone(&default_paint)), style_key(&default_paint)),
                                Some(p) if p.entries.is_empty() => (None, Vec::new()),
                                Some(p) => {
                                    let baked = bake_style(p, grad_boxes);
                                    let k = style_key(&baked);
                                    (Some(baked), k)
                                }
                            };
                            if su.is_missing {
                                let sx = su.base_size * su.scale_x * comb.compress_x;
                                let sy = su.base_size * su.scale_y;
                                let base_m = Affine64([
                                    sx,
                                    0.0,
                                    0.0,
                                    sy,
                                    bx + x_start + sub_x * comb.compress_x,
                                    y_base,
                                ]);
                                let m = treat_m.compose(base_m).canonical();
                                push_inst(
                                    &mut pending_instances,
                                    &mut paint_leaves,
                                    &mut silhouette_entries,
                                    PendingInstance {
                                        outline: missing_box_outline(),
                                        glyph_face: None,
                                        gid: None,
                                        cluster: Some(cluster_idx),
                                        transform: m,
                                        in_silhouette: true,
                                    },
                                    su_paint,
                                    su_pkey,
                                    stacked,
                                    unit_group_id,
                                    scope_chain.clone(),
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
                                    if let Some(outline) = outline_cache.get_or_extract(
                                        f_inst.loaded.key.0,
                                        f_inst.loaded.face_index,
                                        &f_inst.instance,
                                        synth_bold,
                                        GlyphId::new(g.gid),
                                    ) {
                                        let tx = bx + x_start + sub_x * comb.compress_x + (pen_x + gx_off) * sx;
                                        let ty = y_base - (pen_y + gy_off) * sy;
                                        let base_m = Affine64([sx, 0.0, 0.0, sy, tx, ty]);
                                        let m = treat_m.compose(base_m).compose(shear_m).canonical();
                                        push_inst(
                                            &mut pending_instances,
                                            &mut paint_leaves,
                                            &mut silhouette_entries,
                                            PendingInstance {
                                                outline: (*outline).clone(),
                                                glyph_face: Some(Arc::clone(f_inst)),
                                                gid: Some(g.gid),
                                                cluster: Some(cluster_idx),
                                                transform: m,
                                                in_silhouette: true,
                                            },
                                            su_paint.clone(),
                                            su_pkey.clone(),
                                            stacked,
                                            unit_group_id,
                                            scope_chain.clone(),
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
                            let arr = curve_cell_transform(
                                sample,
                                writing,
                                unit.orientation == ResolvedOrientation::VerticalSideways,
                                pu.path_normal_shift + shift_toward_ascent,
                                -cell.inline_len * 0.5,
                                0.0,
                                sx,
                                sy,
                            );
                            Affine64(arr)
                        } else {
                            let bx = orig[0] + tan[1] * shift_toward_ascent;
                            let by = orig[1] - tan[0] * shift_toward_ascent;
                            if unit.orientation == ResolvedOrientation::VerticalSideways {
                                Affine64([0.0, sx, -sy, 0.0, bx, by])
                            } else {
                                Affine64([sx, 0.0, 0.0, sy, bx, by])
                            }
                        };
                        let m = treat_m.compose(base_m).canonical();
                        push_inst(
                            &mut pending_instances,
                            &mut paint_leaves,
                            &mut silhouette_entries,
                            PendingInstance {
                                outline: (**outline).clone(),
                                glyph_face: None,
                                gid: None,
                                cluster: Some(cluster_idx),
                                transform: m,
                                in_silhouette: true,
                            },
                            resolved_paint.clone(),
                            paint_key.clone(),
                            stacked,
                            unit_group_id,
                            scope_chain.clone(),
                        );
                    }
                    UnitKind::MissingBox => {
                        let sc = pu.metrics.position_scale;
                        let sx = unit.base_size * unit.scale_x * sc;
                        let sy = unit.base_size * unit.scale_y * sc;
                        let base_m = if let Some(sample) = pu.path_sample {
                            let arr = curve_cell_transform(
                                sample,
                                writing,
                                unit.orientation == ResolvedOrientation::VerticalSideways,
                                pu.path_normal_shift + shift_toward_ascent,
                                -cell.inline_len * 0.5,
                                0.0,
                                sx,
                                sy,
                            );
                            Affine64(arr)
                        } else {
                            let bx = orig[0] + tan[1] * shift_toward_ascent;
                            let by = orig[1] - tan[0] * shift_toward_ascent;
                            if unit.orientation == ResolvedOrientation::VerticalSideways {
                                Affine64([0.0, sx, -sy, 0.0, bx, by])
                            } else {
                                Affine64([sx, 0.0, 0.0, sy, bx, by])
                            }
                        };
                        let m = treat_m.compose(base_m).canonical();
                        push_inst(
                            &mut pending_instances,
                            &mut paint_leaves,
                            &mut silhouette_entries,
                            PendingInstance {
                                outline: missing_box_outline(),
                                glyph_face: None,
                                gid: None,
                                cluster: Some(cluster_idx),
                                transform: m,
                                in_silhouette: !unit.is_whitespace,
                            },
                            resolved_paint.clone(),
                            paint_key.clone(),
                            stacked,
                            unit_group_id,
                            scope_chain.clone(),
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
                                            -cell.inline_len * 0.5 + (pen_x + gx_off + adj_dx) * sx,
                                            (-(pen_y + gy_off) + adj_dy) * sy,
                                        )
                                    } else {
                                        (
                                            (pen_x + gx_off + adj_dx) * sx,
                                            -cell.inline_len * 0.5 + (-(pen_y + gy_off) + adj_dy) * sy,
                                        )
                                    };
                                    let arr = curve_cell_transform(
                                        sample,
                                        writing,
                                        is_sideways,
                                        pu.path_normal_shift + shift_toward_ascent,
                                        ldx,
                                        ldy,
                                        sx,
                                        sy,
                                    );
                                    Affine64(arr)
                                } else {
                                    let pad_b = pu.metrics.reading_pad_before;
                                    let bx = orig[0] + tan[0] * pad_b + tan[1] * shift_toward_ascent;
                                    let by = orig[1] + tan[1] * pad_b - tan[0] * shift_toward_ascent;
                                    match unit.orientation {
                                        ResolvedOrientation::Horizontal
                                        | ResolvedOrientation::VerticalUpright => {
                                            let tx = bx + (pen_x + gx_off + adj_dx) * sx;
                                            let ty = by + (-(pen_y + gy_off) + adj_dy) * sy;
                                            Affine64([sx, 0.0, 0.0, sy, tx, ty])
                                        }
                                        ResolvedOrientation::VerticalSideways => {
                                            let lx = (pen_x + gx_off + adj_dx) * sx;
                                            let ly = (-(pen_y + gy_off) + adj_dy) * sy;
                                            let tx = bx - ly;
                                            let ty = by + lx;
                                            Affine64([0.0, sx, -sy, 0.0, tx, ty])
                                        }
                                    }
                                }
                            };

                            let fg_color = foreground_from_style(resolved_paint.as_deref());
                            if let Some(color_vis) = extract_color_visual(
                                face_inst,
                                GlyphId::new(g.gid),
                                unit.face_size,
                                fg_color,
                                outline_cache,
                            ) {
                                let glyph_m = treat_m.compose(build_base_m(0.0, 0.0)).compose(shear_m);
                                match color_vis {
                                    GlyphColorVisual::VectorLayers(layers) => {
                                        for layer in layers {
                                            let m = glyph_m
                                                .compose(layer.local_transform_em)
                                                .canonical();
                                            let lp = if layer.has_gradient_in_em {
                                                bake_em_style_to_frame(&layer.paint, glyph_m)
                                            } else {
                                                layer.paint
                                            };
                                            let lkey = style_key(&lp);
                                            push_inst(
                                                &mut pending_instances,
                                                &mut paint_leaves,
                                                &mut silhouette_entries,
                                                PendingInstance {
                                                    outline: layer.outline,
                                                    glyph_face: Some(Arc::clone(face_inst)),
                                                    gid: Some(g.gid),
                                                    cluster: Some(cluster_idx),
                                                    transform: m,
                                                    in_silhouette: !unit.is_whitespace,
                                                },
                                                Some(lp),
                                                lkey,
                                                true,
                                                unit_group_id,
                                                scope_chain.clone(),
                                            );
                                        }
                                    }
                                    GlyphColorVisual::Bitmap {
                                        media,
                                        pixel_to_em,
                                        has_coverage,
                                    } => {
                                        let media_key = if let Some(pos) =
                                            pending_media.iter().position(|m| m == &media)
                                        {
                                            pos as u64
                                        } else {
                                            let k = pending_media.len() as u64;
                                            pending_media.push(media);
                                            k
                                        };
                                        let r3_idx = intern_face(face_inst)?;
                                        let img_m = glyph_m.compose(pixel_to_em).canonical();
                                        let leaf_id = next_image_leaf_id;
                                        next_image_leaf_id += 1;
                                        if has_coverage && !unit.is_whitespace {
                                            silhouette_entries.push(CoverageRef::Image(leaf_id));
                                        }
                                        paint_leaves.push(LeafPaintItem {
                                            kind: LeafKind::Image {
                                                image_leaf_id: leaf_id,
                                                media_key,
                                                transform: img_m,
                                                sampling: ImageSampling::Linear,
                                                cluster: Some(cluster_idx),
                                                glyph: Some(GlyphProv {
                                                    face: r3_idx,
                                                    gid: g.gid,
                                                }),
                                            },
                                            cov_ref: CoverageRef::Image(leaf_id),
                                            has_coverage,
                                            logical_index,
                                            order: treat_order,
                                            stacked: true,
                                            unit_group_id,
                                            paint: None,
                                            paint_key: Vec::new(),
                                            scope_chain: scope_chain.clone(),
                                        });
                                    }
                                }
                            } else if let Some(outline) = outline_cache.get_or_extract(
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
                                let base_m = build_base_m(adj_dx, adj_dy);
                                let m = treat_m.compose(base_m).compose(shear_m).canonical();
                                push_inst(
                                    &mut pending_instances,
                                    &mut paint_leaves,
                                    &mut silhouette_entries,
                                    PendingInstance {
                                        outline: (*outline).clone(),
                                        glyph_face: Some(Arc::clone(face_inst)),
                                        gid: Some(g.gid),
                                        cluster: Some(cluster_idx),
                                        transform: m,
                                        in_silhouette: !unit.is_whitespace,
                                    },
                                    resolved_paint.clone(),
                                    paint_key.clone(),
                                    stacked,
                                    unit_group_id,
                                    scope_chain.clone(),
                                );
                            }

                            pen_x += gx_adv;
                            pen_y += gy_adv;
                        }
                    }
                }

                if unit_eligible_for_emphasis(unit, story)
                    && let Some(emph) = sp.annotations.emphasis_by_style.get(&unit.first_char_style)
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
                    let center_inline = (cell.inline_len - pu.metrics.zhuyin_extra) * 0.5;
                    let local_to_frame = cell.basis.matrix_local_to_frame();
                    let anchor_pt = local_to_frame.map([center_inline, cross]);
                    let synth_bold = (em_face.synthesis & 1) != 0;
                    let mut pen_x = 0.0f64;
                    for g in &emph.unit.glyphs {
                        if let Some(outline) = outline_cache.get_or_extract(
                            em_face.loaded.key.0,
                            em_face.loaded.face_index,
                            &em_face.instance,
                            synth_bold,
                            GlyphId::new(g.gid),
                        ) {
                            let gx = f64::from(g.x_offset) / upem;
                            let gy = f64::from(g.y_offset) / upem;
                            let tx = anchor_pt[0] - em_adv * 0.5 + (pen_x + gx) * em_sx;
                            let ty = anchor_pt[1] + emph.mark_size * 0.3 - gy * em_sy;
                            let base_m = Affine64([em_sx, 0.0, 0.0, em_sy, tx, ty]);
                            let m = treat_m.compose(base_m).canonical();
                            push_inst(
                                &mut pending_instances,
                                &mut paint_leaves,
                                &mut silhouette_entries,
                                PendingInstance {
                                    outline: (*outline).clone(),
                                    glyph_face: Some(Arc::clone(em_face)),
                                    gid: Some(g.gid),
                                    cluster: None,
                                    transform: m,
                                    in_silhouette: false,
                                },
                                resolved_paint.clone(),
                                paint_key.clone(),
                                false,
                                unit_group_id,
                                scope_chain.clone(),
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
                    treat_order,
                    paint: resolved_paint.clone(),
                    paint_key: paint_key.clone(),
                    scope_chain: scope_chain.clone(),
                    logical_index,
                    is_curved: pu.path_sample.is_some(),
                });
                let _ = v_len;
            }
            emit_line_decorations(
                &line_decos,
                writing,
                &mut pending_instances,
                &mut paint_leaves,
                &mut next_unit_group,
            );

            if !sp.annotations.reading_pairs.is_empty() {
                let line_pairs: Vec<&ShapedReadingPair> = sp
                    .annotations
                    .reading_pairs
                    .iter()
                    .filter(|rp| rp.base_start >= line.story_start && rp.base_end <= line.story_end)
                    .collect();

                let mut pi = 0usize;
                while pi < line_pairs.len() {
                    let first_rp = line_pairs[pi];
                    let mut pj = pi + 1;
                    if first_rp.layout == ReadingLayout::Together {
                        while pj < line_pairs.len()
                            && line_pairs[pj].mark == first_rp.mark
                            && line_pairs[pj].base_start == line_pairs[pj - 1].base_end
                        {
                            pj += 1;
                        }
                    }
                    let group = &line_pairs[pi..pj];
                    let g_base_start = group[0].base_start;
                    let g_base_end = group[group.len() - 1].base_end;
                    let g_aux_start = group[0].aux_start;
                    let g_aux_end = group[group.len() - 1].aux_end;

                    let mut base_low = f64::INFINITY;
                    let mut base_high = f64::NEG_INFINITY;
                    let mut base_zhuyin_extra = 0.0f64;
                    let mut first_base_orig = line.baseline_origin;
                    let mut found_base = false;
                    for (vi, pu) in line.visual_units.iter().enumerate() {
                        let u = &sp.units[pu.unit_index];
                        if u.story_start >= g_base_start && u.story_end <= g_base_end {
                            let c = &all_cells[unit_cell_indices[line_idx][vi]];
                            let p0 = (c.basis.origin[0] - line.baseline_origin[0]) * line.tangent[0]
                                + (c.basis.origin[1] - line.baseline_origin[1]) * line.tangent[1];
                            let p1 = p0 + pu.inline_advance + pu.extra_justify;
                            if !found_base {
                                first_base_orig = c.basis.origin;
                                found_base = true;
                            }
                            base_low = base_low.min(p0);
                            base_high = base_high.max(p1);
                            base_zhuyin_extra = base_zhuyin_extra.max(pu.metrics.zhuyin_extra);
                        }
                    }

                    if found_base && base_high >= base_low {
                        let r_style = &first_rp.reading_style;
                        let (r_paint, r_pkey) = match &r_style.paint {
                            None => (Some(Arc::clone(&default_paint)), style_key(&default_paint)),
                            Some(p) if p.entries.is_empty() => (None, Vec::new()),
                            Some(p) => {
                                let grad_boxes = GradientBoxes {
                                    own_piece: whole_bounds,
                                    run_box: whole_bounds,
                                    whole_text: whole_bounds,
                                };
                                let baked = bake_style(p, grad_boxes);
                                let k = style_key(&baked);
                                (Some(baked), k)
                            }
                        };
                        let r_stacked = r_style.overlap == Some(OverlapMode::Stacked);

                        if first_rp.layout == ReadingLayout::Zhuyin {
                            let z_w = if base_zhuyin_extra > 0.0 {
                                base_zhuyin_extra
                            } else {
                                first_rp.reading_em
                            };
                            let base_body_w = (base_high - base_low - z_w).max(0.0);
                            let col_x = first_base_orig[0] + base_body_w + z_w * 0.5;
                            let col_top = first_base_orig[1] - line.band.ascent;
                            let r_em = first_rp.reading_em;

                            let aux_frag_idx = fragments.len() as u64;
                            fragments.push(ResultFragment {
                                source: ResultRef {
                                    base: TextRange::new(
                                        g_base_start as u64,
                                        (g_base_end - g_base_start) as u64,
                                    ),
                                    aux: Some((
                                        first_rp.mark,
                                        TextRange::new(
                                            g_aux_start as u64,
                                            (g_aux_end - g_aux_start) as u64,
                                        ),
                                    )),
                                },
                                origin: [canon_f64(col_x), canon_f64(col_top)],
                                tangent: [0.0, 1.0],
                                ascent: canon_f64(r_em * 0.5),
                                descent: canon_f64(r_em * 0.5),
                                row: line.row,
                                region: line.region,
                            });

                            let main_count = first_rp
                                .units
                                .iter()
                                .filter(|u| {
                                    let ch = first_rp.display[u.display_range.0].original_ch;
                                    !is_zhuyin_side_tone(ch)
                                })
                                .count()
                                .max(1);
                            let stack_h = main_count as f64 * r_em;
                            let base_h = (line.band.ascent + line.band.descent).max(stack_h);
                            let mut cur_y = col_top + (base_h - stack_h) * 0.5;
                            let mut last_letter_y = cur_y;

                            for ru in &first_rp.units {
                                let ch = first_rp.display[ru.display_range.0].original_ch;
                                let is_side = is_zhuyin_side_tone(ch);
                                let is_neutral = is_zhuyin_neutral_tone(ch);
                                let (cl_x, cl_y) = if is_side {
                                    (col_x + r_em * 0.55, last_letter_y)
                                } else {
                                    let y = cur_y;
                                    if !is_neutral {
                                        last_letter_y = y;
                                    }
                                    cur_y += r_em;
                                    (col_x, y)
                                };
                                let u_aux_s = first_rp.aux_start + ru.story_start;
                                let u_aux_e = first_rp.aux_start + ru.story_end;
                                let pface = match &ru.face {
                                    Some(inst) => Some(intern_face(inst)?),
                                    None => None,
                                };
                                let cl_orig = [canon_f64(cl_x), canon_f64(cl_y)];
                                let cl_adv = if is_side { [0.0, 0.0] } else { [0.0, canon_f64(r_em)] };
                                let cl_stops = build_unit_stops(
                                    u_aux_s as u64,
                                    u_aux_e as u64,
                                    &[],
                                    0,
                                    cl_orig,
                                    cl_adv,
                                    false,
                                    Affine64::default(),
                                );
                                let aux_cl_idx = clusters.len() as u64;
                                clusters.push(ResultCluster {
                                    fragment: aux_frag_idx,
                                    source: ResultRef {
                                        base: TextRange::new(
                                            first_rp.base_start as u64,
                                            (first_rp.base_end - first_rp.base_start) as u64,
                                        ),
                                        aux: Some((
                                            first_rp.mark,
                                            TextRange::new(
                                                u_aux_s as u64,
                                                (u_aux_e - u_aux_s) as u64,
                                            ),
                                        )),
                                    },
                                    primary_face: pface,
                                    bidi_level: 0,
                                    origin: cl_orig,
                                    advance: cl_adv,
                                    stops: cl_stops.into(),
                                });

                                if let Some(ref f_inst) = ru.face {
                                    let upem = ru.units_per_em();
                                    let sx = ru.face_size * ru.width_ratio * ru.scale_x;
                                    let sy = ru.face_size * ru.scale_y;
                                    let synth_bold = (f_inst.synthesis & 1) != 0;
                                    let ug = next_unit_group;
                                    next_unit_group += 1;
                                    let mut pen_x = 0.0f64;
                                    for g in &ru.glyphs {
                                        if let Some(outline) = outline_cache.get_or_extract(
                                            f_inst.loaded.key.0,
                                            f_inst.loaded.face_index,
                                            &f_inst.instance,
                                            synth_bold,
                                            GlyphId::new(g.gid),
                                        ) {
                                            let gx = f64::from(g.x_offset) / upem;
                                            let gy = f64::from(g.y_offset) / upem;
                                            let tx = cl_x - r_em * 0.5 + (pen_x + gx) * sx;
                                            let ty = cl_y + r_em * 0.8 - gy * sy;
                                            let m = Affine64([sx, 0.0, 0.0, sy, tx, ty]).canonical();
                                            let pid = pending_instances.len();
                                            pending_instances.push(PendingInstance {
                                                outline: (*outline).clone(),
                                                glyph_face: Some(Arc::clone(f_inst)),
                                                gid: Some(g.gid),
                                                cluster: Some(aux_cl_idx),
                                                transform: m,
                                                in_silhouette: true,
                                            });
                                            silhouette_entries.push(CoverageRef::Instance(pid as u64));
                                            paint_leaves.push(LeafPaintItem {
                                                kind: LeafKind::Instance(pid),
                                                cov_ref: CoverageRef::Instance(pid as u64),
                                                has_coverage: true,
                                                logical_index: g_base_start,
                                                order: 0,
                                                stacked: r_stacked,
                                                unit_group_id: ug,
                                                paint: r_paint.clone(),
                                                paint_key: r_pkey.clone(),
                                                scope_chain: Vec::new(),
                                            });
                                        }
                                        pen_x += f64::from(g.x_advance) / upem;
                                    }
                                }
                            }
                        } else {
                            let is_vert = writing != WritingMode::HorizontalTb;
                            let r_ascent = group.iter().map(|r| r.ascent).fold(0.0f64, f64::max);
                            let r_descent = group.iter().map(|r| r.descent).fold(0.0f64, f64::max);
                            let cross_dist = if first_rp.is_over {
                                let base_off = line.band.ascent
                                    + line.band.over_underline
                                    + line.band.over_emphasis;
                                if is_vert {
                                    -(base_off + r_ascent)
                                } else {
                                    -(base_off + r_descent)
                                }
                            } else {
                                line.band.descent
                                    + line.band.under_underline
                                    + line.band.under_emphasis
                                    + r_ascent
                            };

                            let all_r_units: Vec<(&ShapedReadingPair, &crate::shape::Unit)> = group
                                .iter()
                                .flat_map(|rp| rp.units.iter().map(move |u| (*rp, u)))
                                .collect();
                            let r_total: f64 =
                                all_r_units.iter().map(|(_, u)| u.natural_inline_px()).sum();
                            let base_span = base_high - base_low;
                            let (r_start_inline, r_gap) = if r_total >= base_span || all_r_units.len() <= 1 {
                                (base_low + (base_span - r_total) * 0.5, 0.0)
                            } else {
                                let spare = base_span - r_total;
                                let step = spare / all_r_units.len() as f64;
                                (base_low + step * 0.5, step)
                            };

                            let nx = -line.tangent[1];
                            let ny = line.tangent[0];
                            let frag_orig = [
                                canon_f64(
                                    line.baseline_origin[0]
                                        + line.tangent[0] * r_start_inline
                                        + nx * cross_dist,
                                ),
                                canon_f64(
                                    line.baseline_origin[1]
                                        + line.tangent[1] * r_start_inline
                                        + ny * cross_dist,
                                ),
                            ];

                            let aux_frag_idx = fragments.len() as u64;
                            fragments.push(ResultFragment {
                                source: ResultRef {
                                    base: TextRange::new(
                                        g_base_start as u64,
                                        (g_base_end - g_base_start) as u64,
                                    ),
                                    aux: Some((
                                        first_rp.mark,
                                        TextRange::new(
                                            g_aux_start as u64,
                                            (g_aux_end - g_aux_start) as u64,
                                        ),
                                    )),
                                },
                                origin: frag_orig,
                                tangent: line.tangent,
                                ascent: canon_f64(r_ascent.max(0.0)),
                                descent: canon_f64(r_descent.max(0.0)),
                                row: line.row,
                                region: line.region,
                            });

                            let mut r_cursor = r_start_inline;
                            for (u_idx, (rp, ru)) in all_r_units.iter().enumerate() {
                                let u_adv = ru.natural_inline_px();
                                let cl_orig = [
                                    canon_f64(
                                        line.baseline_origin[0]
                                            + line.tangent[0] * r_cursor
                                            + nx * cross_dist,
                                    ),
                                    canon_f64(
                                        line.baseline_origin[1]
                                            + line.tangent[1] * r_cursor
                                            + ny * cross_dist,
                                    ),
                                ];
                                let cl_adv = [
                                    canon_f64(line.tangent[0] * u_adv),
                                    canon_f64(line.tangent[1] * u_adv),
                                ];
                                let u_aux_s = rp.aux_start + ru.story_start;
                                let u_aux_e = rp.aux_start + ru.story_end;
                                let pface = match &ru.face {
                                    Some(inst) => Some(intern_face(inst)?),
                                    None => None,
                                };
                                let cl_stops = build_unit_stops(
                                    u_aux_s as u64,
                                    u_aux_e as u64,
                                    &[],
                                    ru.bidi_level,
                                    cl_orig,
                                    cl_adv,
                                    false,
                                    Affine64::default(),
                                );
                                let aux_cl_idx = clusters.len() as u64;
                                clusters.push(ResultCluster {
                                    fragment: aux_frag_idx,
                                    source: ResultRef {
                                        base: TextRange::new(
                                            rp.base_start as u64,
                                            (rp.base_end - rp.base_start) as u64,
                                        ),
                                        aux: Some((
                                            rp.mark,
                                            TextRange::new(
                                                u_aux_s as u64,
                                                (u_aux_e - u_aux_s) as u64,
                                            ),
                                        )),
                                    },
                                    primary_face: pface,
                                    bidi_level: ru.bidi_level,
                                    origin: cl_orig,
                                    advance: cl_adv,
                                    stops: cl_stops.into(),
                                });

                                if let Some(ref f_inst) = ru.face {
                                    let upem = ru.units_per_em();
                                    let sx = ru.face_size * ru.width_ratio * ru.scale_x;
                                    let sy = ru.face_size * ru.scale_y;
                                    let synth_bold = (f_inst.synthesis & 1) != 0;
                                    let ug = next_unit_group;
                                    next_unit_group += 1;
                                    let mut pen_x = 0.0f64;
                                    let mut pen_y = 0.0f64;
                                    for g in &ru.glyphs {
                                        if let Some(outline) = outline_cache.get_or_extract(
                                            f_inst.loaded.key.0,
                                            f_inst.loaded.face_index,
                                            &f_inst.instance,
                                            synth_bold,
                                            GlyphId::new(g.gid),
                                        ) {
                                            let gx = f64::from(g.x_offset) / upem;
                                            let gy = f64::from(g.y_offset) / upem;
                                            let m = match ru.orientation {
                                                ResolvedOrientation::Horizontal
                                                | ResolvedOrientation::VerticalUpright => Affine64([
                                                    sx,
                                                    0.0,
                                                    0.0,
                                                    sy,
                                                    cl_orig[0] + (pen_x + gx) * sx,
                                                    cl_orig[1] - (pen_y + gy) * sy,
                                                ]),
                                                ResolvedOrientation::VerticalSideways => {
                                                    let cs = face_line_metrics(
                                                        Some(f_inst),
                                                        ru.face_size,
                                                        ru.scale_x,
                                                        ru.scale_y,
                                                        writing,
                                                        ru.orientation,
                                                    )
                                                    .sideways_center_shift;
                                                    let lx = (pen_x + gx) * sx;
                                                    let ly = -(pen_y + gy) * sy;
                                                    Affine64([
                                                        0.0,
                                                        sx,
                                                        -sy,
                                                        0.0,
                                                        cl_orig[0] + cs - ly,
                                                        cl_orig[1] + lx,
                                                    ])
                                                }
                                            }
                                            .canonical();
                                            let pid = pending_instances.len();
                                            let in_sil = !ru.is_whitespace;
                                            pending_instances.push(PendingInstance {
                                                outline: (*outline).clone(),
                                                glyph_face: Some(Arc::clone(f_inst)),
                                                gid: Some(g.gid),
                                                cluster: Some(aux_cl_idx),
                                                transform: m,
                                                in_silhouette: in_sil,
                                            });
                                            if in_sil {
                                                silhouette_entries
                                                    .push(CoverageRef::Instance(pid as u64));
                                            }
                                            paint_leaves.push(LeafPaintItem {
                                                kind: LeafKind::Instance(pid),
                                                cov_ref: CoverageRef::Instance(pid as u64),
                                                has_coverage: true,
                                                logical_index: g_base_start,
                                                order: 0,
                                                stacked: r_stacked,
                                                unit_group_id: ug,
                                                paint: r_paint.clone(),
                                                paint_key: r_pkey.clone(),
                                                scope_chain: Vec::new(),
                                            });
                                        }
                                        pen_x += f64::from(g.x_advance) / upem;
                                        pen_y += f64::from(g.y_advance) / upem;
                                    }
                                }

                                r_cursor += u_adv;
                                if u_idx + 1 < all_r_units.len() {
                                    r_cursor += r_gap;
                                }
                            }
                        }
                    }

                    pi = pj;
                }
            }
        }

        let content_range = TextRange::new(
            line.story_start as u64,
            line.content_end.saturating_sub(line.story_start) as u64,
        );
        edit_lines.push(LineEditInfo {
            row: line.row,
            region: line.region,
            paragraph_index: line.para_index,
            source_range: frag_range,
            content_range,
            baseline_origin: line.baseline_origin,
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

    let (mut ink, emitted_image_leaf_ids) =
        build_draw_tree(story, paint_leaves, &all_cells, whole_bounds);

    let mut image_ordinals: Vec<u64> = Vec::with_capacity(emitted_image_leaf_ids.len());
    let mut preorder_cursor = 0u64;
    collect_image_preorder_ordinals(&ink, &mut preorder_cursor, &mut image_ordinals);
    let mut leaf_to_ordinal: HashMap<u64, u64> = HashMap::new();
    for (leaf_id, ord) in emitted_image_leaf_ids.into_iter().zip(image_ordinals) {
        leaf_to_ordinal.insert(leaf_id, ord);
    }

    let mut r7_order: Vec<usize> = Vec::with_capacity(pending_instances.len());
    let mut assigned = vec![false; pending_instances.len()];
    collect_draw_instance_order(&ink, &mut assigned, &mut r7_order);

    for (idx, pi) in pending_instances.iter().enumerate() {
        if pi.in_silhouette && !assigned[idx] {
            assigned[idx] = true;
            r7_order.push(idx);
        }
    }
    for (idx, &flag) in assigned.iter().enumerate() {
        if !flag {
            r7_order.push(idx);
        }
    }

    if r7_order.len() > MAX_LIST {
        return Err(ComposeError::AdmissionExceeded("R7 instances exceed limit"));
    }

    let mut old_to_new_inst = vec![0u64; pending_instances.len()];
    for (new_idx, &old_idx) in r7_order.iter().enumerate() {
        old_to_new_inst[old_idx] = new_idx as u64;
    }

    let mut outline_map: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut outlines: Vec<TextOutline> = Vec::new();
    let mut instances: Vec<ResultInstance> = Vec::with_capacity(r7_order.len());

    for &old_idx in &r7_order {
        let pi = &pending_instances[old_idx];
        let o_key = outline_key(&pi.outline);
        let o_idx = if let Some(&existing) = outline_map.get(&o_key) {
            existing
        } else {
            let ni = outlines.len() as u64;
            outlines.push(pi.outline.clone());
            outline_map.insert(o_key, ni);
            ni
        };
        let glyph = match (&pi.glyph_face, pi.gid) {
            (Some(f), Some(gid)) => {
                let r3_idx = intern_face(f)?;
                Some(GlyphProv { face: r3_idx, gid })
            }
            _ => None,
        };
        instances.push(ResultInstance {
            outline: o_idx,
            glyph,
            cluster: pi.cluster,
            transform: pi.transform,
        });
    }

    let mut expanded_ink = 0usize;
    rebind_draws(
        &mut ink,
        &old_to_new_inst,
        &leaf_to_ordinal,
        &instances,
        &outlines,
        &mut expanded_ink,
    );

    let mut silhouette: Vec<CoverageRef> = Vec::with_capacity(silhouette_entries.len());
    for entry in silhouette_entries {
        match entry {
            CoverageRef::Instance(old_idx) => {
                let ni = old_to_new_inst[old_idx as usize];
                let o_idx = instances[ni as usize].outline as usize;
                expanded_ink = expanded_ink
                    .saturating_add(1)
                    .saturating_add(outlines[o_idx].expanded_segments());
                silhouette.push(CoverageRef::Instance(ni));
            }
            CoverageRef::Image(leaf_id) => {
                if let Some(&ord) = leaf_to_ordinal.get(&leaf_id) {
                    expanded_ink = expanded_ink.saturating_add(1);
                    silhouette.push(CoverageRef::Image(ord));
                }
            }
        }
    }

    if expanded_ink > MAX_EXPANDED_INK {
        return Err(ComposeError::AdmissionExceeded(
            "Expanded ink exceeds 4,194,304",
        ));
    }

    type HintMapKey = ([u8; 32], u64, Vec<(Tag4, u32)>);
    let mut hints_map: BTreeMap<HintMapKey, FaceHint> = BTreeMap::new();
    for inst in &face_insts {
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
        faces: faces.into(),
        fragments: fragments.into(),
        clusters: clusters.into(),
        playback,
        fit: 1.0,
        hints: hints.into(),
        unknown_ignorable: Vec::new().into(),
    };

    let mut paragraph_ranges = Vec::with_capacity(paragraphs.len());
    let mut grapheme_set: BTreeSet<u64> = BTreeSet::new();
    let mut word_set: BTreeSet<u64> = BTreeSet::new();
    grapheme_set.insert(0);
    word_set.insert(0);
    for p in paragraphs {
        paragraph_ranges.push(TextRange::new(
            p.story_start as u64,
            (p.story_end - p.story_start) as u64,
        ));
        grapheme_set.insert(p.story_start as u64);
        word_set.insert(p.story_start as u64);
        for s in &p.scalars {
            if s.is_grapheme_start {
                grapheme_set.insert(s.story_start as u64);
            }
            if s.is_word_boundary {
                word_set.insert(s.story_start as u64);
            }
        }
        grapheme_set.insert(p.story_end as u64);
        word_set.insert(p.story_end as u64);
    }
    grapheme_set.insert(story_len);
    word_set.insert(story_len);

    let edit_map = EditMap {
        writing,
        story_len,
        consumed,
        overset,
        lines: edit_lines,
        paragraph_ranges,
        word_boundaries: word_set.into_iter().collect(),
        grapheme_boundaries: grapheme_set.into_iter().collect(),
    };

    Ok(Proposal {
        result,
        edit_map,
        auto_block: flow.auto_block,
        media: pending_media,
    })
}
