use crate::result_wire::encode_style_bytes;
use crate::treat::CellBox;
use layer_core::authored::{
    Affine64,
    text::{
        CoverageRef, GlyphProv, Gradient, GradientBox, ImageSampling, ResultDraw, SpanBody,
        StepEntry, StepList, Story, canon_f64,
    },
    vector::{Fill, Paint, PaintEntry, Stroke, Style},
};
use layer_core::color::RgbColor;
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
    pub run_box: Option<[f64; 4]>,
    pub whole_text: Option<[f64; 4]>,
}

fn bake_gradient(g: &Gradient, boxes: GradientBoxes) -> Gradient {
    let target = match g.box_mode {
        GradientBox::OwnPiece => boxes.own_piece,
        GradientBox::Run => boxes.run_box,
        GradientBox::WholeText => boxes.whole_text,
        GradientBox::Item | GradientBox::Absolute => return g.clone(),
    };
    let b = box_matrix(nondegenerate_box(target));
    Gradient {
        kind: g.kind,
        box_mode: GradientBox::Absolute,
        spread: g.spread,
        mix: g.mix,
        transform: b.compose(g.transform).canonical(),
        stops: g.stops.clone(),
    }
}

fn bake_paint(paint: &Paint, boxes: GradientBoxes) -> Paint {
    match paint {
        Paint::Gradient { gradient, unknown } => Paint::Gradient {
            gradient: Arc::new(bake_gradient(gradient, boxes)),
            unknown: unknown.clone(),
        },
        other => other.clone(),
    }
}

pub fn bake_paint_entry(entry: &PaintEntry, boxes: GradientBoxes) -> PaintEntry {
    match entry {
        PaintEntry::Fill(f) => PaintEntry::Fill(Fill {
            paint: bake_paint(&f.paint, boxes),
            unknown: f.unknown.clone(),
        }),
        PaintEntry::Stroke(s) => PaintEntry::Stroke(Stroke {
            paint: bake_paint(&s.paint, boxes),
            width: s.width,
            cap: s.cap,
            join: s.join,
            miter_limit: s.miter_limit,
            profile: s.profile.clone(),
            unknown: s.unknown.clone(),
        }),
        PaintEntry::Opaque(o) => PaintEntry::Opaque(o.clone()),
    }
}

pub fn bake_style(style: &Style, boxes: GradientBoxes) -> Arc<Style> {
    let entries: Vec<PaintEntry> = style
        .entries
        .iter()
        .map(|e| bake_paint_entry(e, boxes))
        .collect();
    Arc::new(Style {
        entries: entries.into(),
    })
}

pub fn compute_run_bounds(story: &Story, cells: &[CellBox]) -> BTreeMap<usize, [f64; 4]> {
    let mut run_ranges = Vec::with_capacity(story.runs.len());
    let mut pos = 0usize;
    for &(len, _) in story.runs.iter() {
        let end = pos + len as usize;
        run_ranges.push((pos, end));
        pos = end;
    }
    let mut out: BTreeMap<usize, [f64; 4]> = BTreeMap::new();
    for cell in cells {
        let r_idx = run_ranges.partition_point(|&(_, end)| end <= cell.story_start);
        if r_idx >= run_ranges.len() {
            continue;
        }
        for p in cell.corners_frame() {
            out.entry(r_idx)
                .and_modify(|b| {
                    b[0] = b[0].min(p[0]);
                    b[1] = b[1].min(p[1]);
                    b[2] = b[2].max(p[0]);
                    b[3] = b[3].max(p[1]);
                })
                .or_insert([p[0], p[1], p[0], p[1]]);
        }
    }
    out
}

pub fn run_index_at(story: &Story, byte: usize) -> usize {
    let mut pos = 0usize;
    for (idx, &(len, _)) in story.runs.iter().enumerate() {
        let end = pos + len as usize;
        if byte < end {
            return idx;
        }
        pos = end;
    }
    story.runs.len().saturating_sub(1)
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
    pub has_coverage: bool,
    pub logical_index: usize,
    pub order: i64,
    pub stacked: bool,
    pub unit_group_id: usize,
    pub paint: Option<Arc<Style>>,
    pub paint_key: Vec<u8>,
    pub scope_chain: Vec<usize>,
}

struct ScopeNode {
    span_index: Option<usize>,
    order: i64,
    first_logical: usize,
    opacity: f64,
    paints: Option<Arc<StepList>>,
    bounds: Option<[f64; 4]>,
    children: Vec<ScopeChild>,
}

enum ScopeChild {
    Leaf(Box<LeafPaintItem>),
    Scope(Box<ScopeNode>),
}

impl ScopeChild {
    fn sort_key(&self) -> (i64, usize) {
        match self {
            Self::Leaf(l) => (l.order, l.logical_index),
            Self::Scope(s) => (s.order, s.first_logical),
        }
    }

    fn collect_visible_cov(&self, out: &mut Vec<CoverageRef>) {
        match self {
            Self::Leaf(l) => {
                if l.has_coverage {
                    out.push(l.cov_ref);
                }
            }
            Self::Scope(s) => {
                for ch in &s.children {
                    ch.collect_visible_cov(out);
                }
            }
        }
    }
}

fn is_paint_scope_span(story: &Story, span_idx: usize) -> bool {
    let SpanBody::Treatment(tr) = &story.spans[span_idx].body else {
        return false;
    };
    tr.paints.is_some()
        || tr.opacity.is_some_and(|o| o < 1.0)
        || tr.order.is_some_and(|o| o != 0)
}

pub fn filter_paint_scopes(story: &Story, chain: &[usize]) -> Vec<usize> {
    chain
        .iter()
        .copied()
        .filter(|&idx| is_paint_scope_span(story, idx))
        .collect()
}

fn insert_leaf(
    node: &mut ScopeNode,
    leaf: LeafPaintItem,
    depth: usize,
    story: &Story,
    cells: &[CellBox],
) {
    if depth >= leaf.scope_chain.len() {
        node.children.push(ScopeChild::Leaf(Box::new(leaf)));
        return;
    }
    let span_idx = leaf.scope_chain[depth];
    let existing = node.children.iter_mut().find_map(|c| match c {
        ScopeChild::Scope(s) if s.span_index == Some(span_idx) => Some(s),
        _ => None,
    });
    if let Some(child_scope) = existing {
        insert_leaf(child_scope, leaf, depth + 1, story, cells);
        return;
    }

    let sp = &story.spans[span_idx];
    let SpanBody::Treatment(tr) = &sp.body else {
        node.children.push(ScopeChild::Leaf(Box::new(leaf)));
        return;
    };
    let s = sp.range.start as usize;
    let e = s.saturating_add(sp.range.len as usize);
    let bounds = crate::treat::union_frame_bounds(
        cells.iter().filter(|c| c.story_start < e && c.story_end > s),
    );
    let mut new_scope = Box::new(ScopeNode {
        span_index: Some(span_idx),
        order: tr.order.unwrap_or(0),
        first_logical: leaf.logical_index,
        opacity: tr.opacity.unwrap_or(1.0),
        paints: tr.paints.clone(),
        bounds,
        children: Vec::new(),
    });
    insert_leaf(&mut new_scope, leaf, depth + 1, story, cells);
    node.children.push(ScopeChild::Scope(new_scope));
}

fn emit_scope_draws(
    node: &mut ScopeNode,
    whole_bounds: Option<[f64; 4]>,
    out: &mut Vec<ResultDraw>,
    emitted_images: &mut Vec<u64>,
) {
    node.children.sort_by_key(ScopeChild::sort_key);

    let mut inner_draws: Vec<ResultDraw> = Vec::new();
    let mut pending_cov: Vec<CoverageRef> = Vec::new();
    let mut pending_paint: Option<(Arc<Style>, Vec<u8>, bool, usize)> = None;

    let flush_pending = |draws: &mut Vec<ResultDraw>,
                         cov: &mut Vec<CoverageRef>,
                         paint: &mut Option<(Arc<Style>, Vec<u8>, bool, usize)>| {
        if let Some((style, _, _, _)) = paint.take()
            && !cov.is_empty()
        {
            draws.push(ResultDraw::Shape {
                coverage: std::mem::take(cov).into(),
                paints: style,
            });
        }
        cov.clear();
    };

    for child in &mut node.children {
        match child {
            ScopeChild::Leaf(leaf) => {
                match leaf.kind {
                    LeafKind::Image {
                        image_leaf_id,
                        media_key,
                        transform,
                        sampling,
                        cluster,
                        glyph,
                    } => {
                        flush_pending(&mut inner_draws, &mut pending_cov, &mut pending_paint);
                        emitted_images.push(image_leaf_id);
                        inner_draws.push(ResultDraw::Image {
                            media_key,
                            transform,
                            sampling,
                            cluster,
                            glyph,
                        });
                    }
                    LeafKind::Instance(_) => {
                        let Some(ref paint) = leaf.paint else {
                            flush_pending(&mut inner_draws, &mut pending_cov, &mut pending_paint);
                            continue;
                        };
                        let can_merge = pending_paint.as_ref().is_some_and(|(_, k, st, ug)| {
                            if leaf.stacked {
                                *st && *ug == leaf.unit_group_id && *k == leaf.paint_key
                            } else {
                                !*st && *k == leaf.paint_key
                            }
                        });
                        if can_merge {
                            pending_cov.push(leaf.cov_ref);
                        } else {
                            flush_pending(&mut inner_draws, &mut pending_cov, &mut pending_paint);
                            pending_cov.push(leaf.cov_ref);
                            pending_paint = Some((
                                Arc::clone(paint),
                                leaf.paint_key.clone(),
                                leaf.stacked,
                                leaf.unit_group_id,
                            ));
                        }
                    }
                }
            }
            ScopeChild::Scope(sub) => {
                flush_pending(&mut inner_draws, &mut pending_cov, &mut pending_paint);
                emit_scope_draws(sub, whole_bounds, &mut inner_draws, emitted_images);
            }
        }
    }
    flush_pending(&mut inner_draws, &mut pending_cov, &mut pending_paint);

    let mut scope_draws: Vec<ResultDraw> = Vec::new();
    if let Some(ref steps) = node.paints {
        let mut union_cov = Vec::new();
        for ch in &node.children {
            ch.collect_visible_cov(&mut union_cov);
        }
        let boxes = GradientBoxes {
            own_piece: node.bounds,
            run_box: node.bounds,
            whole_text: whole_bounds,
        };
        let mut before_entries = Vec::new();
        let mut after_entries = Vec::new();
        let mut seen_contents = false;
        for entry in steps.entries.iter() {
            match entry {
                StepEntry::Contents { .. } => {
                    seen_contents = true;
                }
                StepEntry::Paint(pe) => {
                    let baked = bake_paint_entry(pe, boxes);
                    if seen_contents {
                        after_entries.push(baked);
                    } else {
                        before_entries.push(baked);
                    }
                }
                StepEntry::Map { .. } => {}
            }
        }
        if !before_entries.is_empty() && !union_cov.is_empty() {
            scope_draws.push(ResultDraw::Shape {
                coverage: union_cov.clone().into(),
                paints: Arc::new(Style {
                    entries: before_entries.into(),
                }),
            });
        }
        scope_draws.extend(inner_draws);
        if !after_entries.is_empty() && !union_cov.is_empty() {
            scope_draws.push(ResultDraw::Shape {
                coverage: union_cov.into(),
                paints: Arc::new(Style {
                    entries: after_entries.into(),
                }),
            });
        }
    } else {
        scope_draws = inner_draws;
    }

    if node.opacity < 1.0 {
        out.push(ResultDraw::Group {
            opacity: canon_f64(node.opacity),
            children: scope_draws.into(),
        });
    } else {
        out.extend(scope_draws);
    }
}

pub fn build_draw_tree(
    story: &Story,
    leaves: Vec<LeafPaintItem>,
    cells: &[CellBox],
    whole_bounds: Option<[f64; 4]>,
) -> (Vec<ResultDraw>, Vec<u64>) {
    let mut root = ScopeNode {
        span_index: None,
        order: 0,
        first_logical: 0,
        opacity: 1.0,
        paints: None,
        bounds: whole_bounds,
        children: Vec::new(),
    };
    for leaf in leaves {
        insert_leaf(&mut root, leaf, 0, story, cells);
    }
    let mut draws = Vec::new();
    let mut emitted_images = Vec::new();
    emit_scope_draws(&mut root, whole_bounds, &mut draws, &mut emitted_images);
    (draws, emitted_images)
}

pub fn style_key(style: &Style) -> Vec<u8> {
    encode_style_bytes(style)
}
