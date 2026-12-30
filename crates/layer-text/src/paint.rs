use crate::result_wire::encode_style_bytes;
use crate::treat::{CellBox, TreatmentPlan, first_base_byte, is_hard_break_slice};
use layer_core::authored::{
    Affine64,
    text::{
        CharStyle, CoverageRef, GlyphProv, Gradient, GradientBox, ImageSampling, ResultDraw, Story, canon_f64,
        check_invertible, finite,
    },
    vector::{Fill, Paint, PaintEntry, Stroke, Style},
};
use layer_core::color::RgbColor;
use layer_core::package::text_result::InkBudget;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn default_black_style() -> Arc<Style> {
    Arc::new(Style {
        entries: vec![PaintEntry::Fill(Fill {
            paint: Paint::Color {
                color: RgbColor::BLACK,
                unknown: None,
            },
            unknown: None,
        })]
        .into(),
    })
}

pub fn paints_differ(a: &CharStyle, b: &CharStyle) -> bool {
    let effective = |style: &CharStyle| style.paint.clone().unwrap_or_else(default_black_style);
    effective(a) != effective(b)
}

pub fn style_has_frame_gradient(style: &Style) -> bool {
    style.entries.iter().any(|e| match e {
        PaintEntry::Fill(f) => matches!(
            &f.paint,
            Paint::Gradient { gradient, .. }
                if matches!(gradient.box_mode, GradientBox::OwnPiece | GradientBox::Run | GradientBox::WholeText)
        ),
        PaintEntry::Stroke(s) => matches!(
            &s.paint,
            Paint::Gradient { gradient, .. }
                if matches!(gradient.box_mode, GradientBox::OwnPiece | GradientBox::Run | GradientBox::WholeText)
        ),
        PaintEntry::Opaque(_) => false,
    })
}

fn nondegenerate_box(bounds: Option<[f64; 4]>) -> [f64; 4] {
    let Some([x0, y0, x1, y1]) = bounds else {
        return [0.0, 0.0, 1.0, 1.0];
    };
    let w = if (x1 - x0).abs() <= 0.0 { 1.0 } else { x1 - x0 };
    let h = if (y1 - y0).abs() <= 0.0 { 1.0 } else { y1 - y0 };
    [canon_f64(x0), canon_f64(y0), canon_f64(w), canon_f64(h)]
}

fn box_matrix(rect: [f64; 4]) -> Affine64 {
    Affine64([
        canon_f64(rect[2]),
        0.0,
        0.0,
        canon_f64(rect[3]),
        canon_f64(rect[0]),
        canon_f64(rect[1]),
    ])
}

#[derive(Clone, Copy, Debug)]
pub struct GradientBoxes {
    pub own_piece: Option<[f64; 4]>,
    pub own_transform: Affine64,
    pub run_box: Option<[f64; 4]>,
    pub whole_text: Option<[f64; 4]>,
}

fn bake_gradient(g: &Gradient, boxes: GradientBoxes) -> Result<Gradient, &'static str> {
    let (target, apply_t) = match g.box_mode {
        GradientBox::OwnPiece => (boxes.own_piece, true),
        GradientBox::Run => (boxes.run_box, false),
        GradientBox::WholeText => (boxes.whole_text, false),
        GradientBox::Item | GradientBox::Absolute => return Ok(g.clone()),
    };
    let bm = box_matrix(nondegenerate_box(target)).compose(g.transform).canonical();
    let baked = if apply_t {
        let t = boxes.own_transform;
        if !finite(&t.0) {
            return Err("Baked gradient transform is not finite");
        }
        if t.has_area() { t.compose(bm).canonical() } else { bm }
    } else {
        bm
    };
    if !check_invertible(baked) {
        return Err("Baked gradient transform is not invertible");
    }
    Ok(Gradient {
        kind: g.kind,
        box_mode: GradientBox::Absolute,
        spread: g.spread,
        mix: g.mix,
        transform: baked,
        stops: g.stops.clone(),
    })
}

fn bake_paint(paint: &Paint, boxes: GradientBoxes) -> Result<Paint, &'static str> {
    match paint {
        Paint::Gradient { gradient, unknown } => Ok(Paint::Gradient {
            gradient: Arc::new(bake_gradient(gradient, boxes)?),
            unknown: unknown.clone(),
        }),
        other => Ok(other.clone()),
    }
}

pub fn bake_paint_entry(entry: &PaintEntry, boxes: GradientBoxes) -> Result<PaintEntry, &'static str> {
    match entry {
        PaintEntry::Fill(f) => Ok(PaintEntry::Fill(Fill {
            paint: bake_paint(&f.paint, boxes)?,
            unknown: f.unknown.clone(),
        })),
        PaintEntry::Stroke(s) => Ok(PaintEntry::Stroke(Stroke {
            paint: bake_paint(&s.paint, boxes)?,
            width: s.width,
            cap: s.cap,
            join: s.join,
            miter_limit: s.miter_limit,
            profile: s.profile.clone(),
            unknown: s.unknown.clone(),
        })),
        PaintEntry::Opaque(o) => Ok(PaintEntry::Opaque(o.clone())),
    }
}

pub fn bake_style(style: &Style, boxes: GradientBoxes) -> Result<Arc<Style>, &'static str> {
    let entries: Vec<PaintEntry> = style
        .entries
        .iter()
        .map(|e| bake_paint_entry(e, boxes))
        .collect::<Result<_, _>>()?;
    Ok(Arc::new(Style {
        entries: entries.into(),
    }))
}

fn bake_or_share(style: &Arc<Style>, boxes: GradientBoxes) -> Result<Arc<Style>, &'static str> {
    if style_has_frame_gradient(style) {
        bake_style(style, boxes)
    } else {
        Ok(Arc::clone(style))
    }
}

pub struct RunBoundsTable {
    run_ends: Vec<usize>,
    bounds: BTreeMap<usize, [f64; 4]>,
}

impl RunBoundsTable {
    pub fn empty() -> Self {
        Self {
            run_ends: Vec::new(),
            bounds: BTreeMap::new(),
        }
    }

    pub fn build(story: &Story, cells: &[CellBox]) -> Self {
        let mut run_ends = Vec::with_capacity(story.runs.len());
        let mut pos = 0usize;
        for &(len, _) in story.runs.iter() {
            pos += len as usize;
            run_ends.push(pos);
        }
        let mut bounds: BTreeMap<usize, [f64; 4]> = BTreeMap::new();
        for cell in cells {
            if story.text.get(cell.story_start..cell.story_end).is_none_or(is_hard_break_slice) {
                continue;
            }
            let fb = first_base_byte(&story.text, cell.story_start, cell.story_end);
            let r_idx = run_ends.partition_point(|&end| end <= fb);
            if r_idx >= run_ends.len() {
                continue;
            }
            for p in cell.corners_frame() {
                bounds
                    .entry(r_idx)
                    .and_modify(|b| {
                        b[0] = b[0].min(p[0]);
                        b[1] = b[1].min(p[1]);
                        b[2] = b[2].max(p[0]);
                        b[3] = b[3].max(p[1]);
                    })
                    .or_insert([p[0], p[1], p[0], p[1]]);
            }
        }
        Self { run_ends, bounds }
    }

    pub fn bounds_at(&self, byte: usize) -> Option<[f64; 4]> {
        let r_idx = self.run_ends.partition_point(|&end| end <= byte);
        let clamped = r_idx.min(self.run_ends.len().saturating_sub(1));
        self.bounds.get(&clamped).copied()
    }
}

#[derive(Clone, Debug)]
pub enum LeafKind {
    Instance(usize),
    Image {
        image_leaf_id: u64,
        media_key: u64,
        transform: Affine64,
        sampling: ImageSampling,
        cluster: Option<u64>,
        glyph: Option<GlyphProv>,
    },
}

#[derive(Clone, Debug)]
pub struct LeafPaintItem {
    pub kind: LeafKind,
    pub cov_ref: CoverageRef,
    pub letter_coverage: bool,
    pub source_start: usize,
    pub is_aux: bool,
    pub seq: u32,
    pub stacked: bool,
    pub unit_group_id: usize,
    pub paint: Option<Arc<Style>>,
    pub paint_key: Arc<[u8]>,
    pub piece_start: u32,
    pub piece_len: u16,
}

fn node_key(leaf: &LeafPaintItem, depth: usize, plan: &TreatmentPlan) -> (i64, usize, bool, bool, u32) {
    if let Some(app_id) = plan.piece_at(leaf.piece_start, leaf.piece_len, depth) {
        let app = plan.app(app_id);
        (app.order, app.first_source, false, false, app_id)
    } else {
        (0, leaf.source_start, leaf.is_aux, true, leaf.seq)
    }
}

fn cmp_leaves(a: &LeafPaintItem, b: &LeafPaintItem, plan: &TreatmentPlan) -> Ordering {
    let pa = plan.pieces(a.piece_start, a.piece_len);
    let pb = plan.pieces(b.piece_start, b.piece_len);
    let common = pa.len().min(pb.len());
    let mut d = 0usize;
    while d < common && pa[d] == pb[d] {
        d += 1;
    }
    node_key(a, d, plan).cmp(&node_key(b, d, plan))
}

type PendingPaint = (Arc<Style>, Arc<[u8]>, bool, usize);

#[allow(clippy::too_many_arguments)]
fn fold_draws(
    leaves: &[LeafPaintItem],
    depth: usize,
    group_depth: u32,
    plan: &TreatmentPlan,
    whole_bounds: Option<[f64; 4]>,
    out: &mut Vec<ResultDraw>,
    emitted_images: &mut Vec<u64>,
    budget: &mut InkBudget,
) -> Result<(), &'static str> {
    let mut pending_cov: Vec<CoverageRef> = Vec::new();
    let mut pending_paint: Option<PendingPaint> = None;
    let flush = |draws: &mut Vec<ResultDraw>,
                 cov: &mut Vec<CoverageRef>,
                 paint: &mut Option<PendingPaint>,
                 budget: &mut InkBudget| -> Result<(), &'static str> {
        if let Some((style, key, _, _)) = paint.take() && !cov.is_empty() {
            budget.add_shape(cov.len(), key.len()).map_err(|e| e.message)?;
            draws.push(ResultDraw::Shape {
                coverage: std::mem::take(cov).into(),
                paints: style,
            });
        }
        cov.clear();
        Ok(())
    };

    let mut i = 0usize;
    while i < leaves.len() {
        if let Some(app_id) = plan.piece_at(leaves[i].piece_start, leaves[i].piece_len, depth) {
            flush(out, &mut pending_cov, &mut pending_paint, budget)?;
            let mut j = i + 1;
            while j < leaves.len()
                && plan.piece_at(leaves[j].piece_start, leaves[j].piece_len, depth) == Some(app_id)
            {
                j += 1;
            }
            let slice = &leaves[i..j];
            let app = plan.app(app_id);
            let next_group_depth = if app.opacity < 1.0 {
                InkBudget::check_group_depth(group_depth).map_err(|e| e.message)?;
                budget.add_draws(1).map_err(|e| e.message)?;
                group_depth + 1
            } else {
                group_depth
            };

            let mut inner_draws = Vec::new();
            fold_draws(
                slice,
                depth + 1,
                next_group_depth,
                plan,
                whole_bounds,
                &mut inner_draws,
                emitted_images,
                budget,
            )?;

            let mut piece_draws = Vec::new();
            if let Some(spec_idx) = app.paint_spec {
                let union_cov: Vec<CoverageRef> = slice
                    .iter()
                    .filter(|l| l.letter_coverage)
                    .map(|l| l.cov_ref)
                    .collect();
                let sp = plan.span_paint(spec_idx);
                let boxes = GradientBoxes {
                    own_piece: Some(app.bounds),
                    own_transform: app.own_transform,
                    run_box: Some(app.bounds),
                    whole_text: whole_bounds,
                };
                if let Some((style, style_bytes)) = &sp.before && !union_cov.is_empty() {
                    budget.add_shape(union_cov.len(), *style_bytes).map_err(|e| e.message)?;
                    piece_draws.push(ResultDraw::Shape {
                        coverage: if sp.after.is_some() { union_cov.clone().into() } else { union_cov.as_slice().into() },
                        paints: bake_or_share(style, boxes)?,
                    });
                }
                piece_draws.extend(inner_draws);
                if let Some((style, style_bytes)) = &sp.after && !union_cov.is_empty() {
                    budget.add_shape(union_cov.len(), *style_bytes).map_err(|e| e.message)?;
                    piece_draws.push(ResultDraw::Shape {
                        coverage: union_cov.into(),
                        paints: bake_or_share(style, boxes)?,
                    });
                }
            } else {
                piece_draws = inner_draws;
            }

            if app.opacity < 1.0 {
                out.push(ResultDraw::Group {
                    opacity: canon_f64(app.opacity),
                    children: piece_draws.into(),
                });
            } else {
                out.extend(piece_draws);
            }
            i = j;
            continue;
        }

        let leaf = &leaves[i];
        match &leaf.kind {
            LeafKind::Image {
                image_leaf_id,
                media_key,
                transform,
                sampling,
                cluster,
                glyph,
            } => {
                flush(out, &mut pending_cov, &mut pending_paint, budget)?;
                budget.add_draws(1).map_err(|e| e.message)?;
                emitted_images.push(*image_leaf_id);
                out.push(ResultDraw::Image {
                    media_key: *media_key,
                    transform: *transform,
                    sampling: *sampling,
                    cluster: *cluster,
                    glyph: *glyph,
                });
            }
            LeafKind::Instance(_) => {
                let Some(paint) = &leaf.paint else {
                    flush(out, &mut pending_cov, &mut pending_paint, budget)?;
                    i += 1;
                    continue;
                };
                let can_merge = pending_paint.as_ref().is_some_and(|(_, k, st, ug)| {
                    if leaf.stacked {
                        *st && *ug == leaf.unit_group_id && *k == leaf.paint_key
                    } else {
                        !*st && *k == leaf.paint_key
                    }
                });
                if !can_merge {
                    flush(out, &mut pending_cov, &mut pending_paint, budget)?;
                    pending_paint = Some((
                        Arc::clone(paint),
                        Arc::clone(&leaf.paint_key),
                        leaf.stacked,
                        leaf.unit_group_id,
                    ));
                }
                pending_cov.push(leaf.cov_ref);
            }
        }
        i += 1;
    }
    flush(out, &mut pending_cov, &mut pending_paint, budget)?;
    Ok(())
}

pub fn build_draws(
    mut leaves: Vec<LeafPaintItem>,
    plan: &TreatmentPlan,
    whole_bounds: Option<[f64; 4]>,
) -> Result<(Vec<ResultDraw>, Vec<u64>, InkBudget), &'static str> {
    if !leaves.is_sorted_by(|a, b| cmp_leaves(a, b, plan) != Ordering::Greater) {
        leaves.sort_by(|a, b| cmp_leaves(a, b, plan));
    }
    let mut draws = Vec::new();
    let mut emitted_images = Vec::new();
    let mut budget = InkBudget::default();
    fold_draws(
        &leaves,
        0,
        0,
        plan,
        whole_bounds,
        &mut draws,
        &mut emitted_images,
        &mut budget,
    )?;
    Ok((draws, emitted_images, budget))
}

pub fn style_key(style: &Style) -> Arc<[u8]> {
    Arc::from(encode_style_bytes(style))
}
