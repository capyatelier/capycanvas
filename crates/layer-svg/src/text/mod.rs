pub mod baseline;
pub mod fonts;
pub mod frame;
pub mod walk;

use crate::dom::{NodeKind, ResolvedNode};
use crate::geometry::{build_shape_geometry, united};
use crate::limits::{SvgImportError, SvgImportLimits};
use crate::paint::PaintContext;
use crate::style::{
    ComputedStyle, LengthAxis, SODIPODI_NS, Stylesheet, UnitContext, affine_scale, affine_translate,
};
use crate::text::baseline::settle_baselines;
use crate::text::fonts::{
    CombinedFontSource, EmbeddedFonts, parse_font_families, parse_paragraph_style,
    parse_writing_mode, resolve_font_entry, build_requested_descriptor,
};
use crate::text::frame::{
    TextFramePlan, nearest_subpath_station, resolve_flow_root_frame, resolve_inline_size_frame,
    resolve_shape_inside_frame, resolve_text_path_frame,
};
use crate::text::walk::{
    TextWalkError, WalkOptions, WalkedText, WrappedFallbackRun, parse_number_list,
    refine_dx_pair_kerning, refine_x_list_kerning, walk_svg_text,
};
use layer_core::authored::text::{
    CharStyle, CoverageRef, FamilyClass, FitAdjust, FitSpan, FontDescriptor, FontSlant, Frame,
    FrameKind, Gradient, GradientBox, OutlineSegment, PenAnchor, PenSpan, ResultCluster,
    ResultDraw, ResultInstance, ResultMode, ResultStamp, Span, SpanBody, Story, TextAlign,
    TextItem, TextOutline, TextPlayback, TextRange, TextResult, UprightMode, UprightSpan,
    WritingMode, canon_f64, has_hard_break,
};
use layer_core::authored::vector::{Fill, FillRule, ItemId, Paint, PaintEntry, Stroke, Style};
use layer_core::authored::{Affine64, Image, ImportReportKind, ImportTextSetting, bounded_name};
use layer_core::package::text_result::encode_result;
use layer_text::{
    ComposeInput, Composer, FontSource, Outcome, ProposalMedia, UnsupportedFeature, Work,
    area::AreaSources, check_supported,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::AtomicBool};

pub struct ImportedTextItem {
    pub item: TextItem,
    pub story_bytes: Vec<u8>,
    pub result_bytes: Vec<u8>,
    pub media_images: Vec<Image>,
    pub notes: Vec<ImportReportKind>,
}

pub enum TextImportAction {
    Items(Vec<ImportedTextItem>),
    FallbackRaster { reason: ImportReportKind },
    Empty,
}

fn resolve_non_path_text_plan<'a, 'input>(
    node: &ResolvedNode,
    xml_node: roxmltree::Node<'a, 'input>,
    writing: WritingMode,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<TextFramePlan, SvgImportError> {
    if let Some(p) =
        resolve_shape_inside_frame(node, xml_node, id_index, sheet, limits, cancelled)?
    {
        return Ok(p);
    }
    if node.style.get("inline-size").is_some() {
        let first_coord = |el: roxmltree::Node<'_, '_>, attr: &str, axis: LengthAxis, u: UnitContext| {
            el.attribute(attr)
                .and_then(|s| s.split(|c: char| c == ',' || c.is_ascii_whitespace()).find(|t| !t.is_empty()))
                .and_then(|t| u.resolve_length(t, axis))
        };
        let first_tspan = xml_node
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "tspan");
        let ts_units = first_tspan.map(|ts| {
            let ts_style = ComputedStyle::resolve(ts, Some(&node.style), sheet, node.units, limits);
            node.units.with_font_size(ts_style.font_size)
        });
        let init_x = first_coord(xml_node, "x", LengthAxis::X, node.units)
            .or_else(|| first_tspan.zip(ts_units).and_then(|(ts, u)| first_coord(ts, "x", LengthAxis::X, u)))
            .unwrap_or(0.0);
        let init_y = first_coord(xml_node, "y", LengthAxis::Y, node.units)
            .or_else(|| first_tspan.zip(ts_units).and_then(|(ts, u)| first_coord(ts, "y", LengthAxis::Y, u)))
            .unwrap_or(0.0);
        let para_preview = fonts::parse_paragraph_style(&node.style, node.units, true);
        if let Some(p) = resolve_inline_size_frame(node, init_x, init_y, writing, para_preview.direction) {
            return Ok(p);
        }
    }
    Ok(TextFramePlan::Point {
        frame: Frame::point(),
        placement: node.world_transform.canonical(),
    })
}

struct ComposedPiece {
    walked: WalkedText,
    frame: Frame,
    placement: Affine64,
    result: TextResult,
    media: Vec<Image>,
    notes: Vec<ImportReportKind>,
    clip_station: Option<(f64, f64)>,
    letters_box: Option<[f64; 4]>,
}

struct ComposedLetters {
    result: TextResult,
    media: Vec<Image>,
    letters_box: Option<[f64; 4]>,
}

enum CollectOutcome {
    Pieces(Vec<ComposedPiece>),
    Fallback(ImportReportKind),
}

fn first_attr_length(el: roxmltree::Node<'_, '_>, attr: &str, axis: LengthAxis, u: UnitContext) -> Option<f64> {
    el.attribute(attr)?
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .find(|t| !t.is_empty())
        .and_then(|t| u.resolve_length(t, axis))
        .filter(|v| v.is_finite())
}

type ShiftedLineGroup = (std::ops::Range<usize>, (Option<f64>, Option<f64>));

fn split_shifted_line_role_groups(
    xml_node: roxmltree::Node<'_, '_>,
    root_style: &ComputedStyle,
    root_units: UnitContext,
    writing: WritingMode,
    sheet: &Stylesheet<'_>,
    limits: &SvgImportLimits,
) -> Option<Vec<ShiftedLineGroup>> {
    let is_vert = writing != WritingMode::HorizontalTb;
    let mut cur_x = first_attr_length(xml_node, "x", LengthAxis::X, root_units);
    let mut cur_y = first_attr_length(xml_node, "y", LengthAxis::Y, root_units);
    let mut groups: Vec<ShiftedLineGroup> = Vec::new();
    let mut group_axis: Option<f64> = None;

    for (idx, child) in xml_node.children().enumerate() {
        if child.is_text() {
            if child.text().is_some_and(|t| !t.trim().is_empty()) {
                return None;
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if child.tag_name().name() != "tspan"
            || !child
                .attribute((SODIPODI_NS, "role"))
                .is_some_and(|v| v.eq_ignore_ascii_case("line"))
        {
            return None;
        }
        let cstyle = ComputedStyle::resolve(child, Some(root_style), sheet, root_units, limits);
        if cstyle.display_none {
            continue;
        }
        let cunits = root_units.with_font_size(cstyle.font_size);
        let own_x = first_attr_length(child, "x", LengthAxis::X, cunits);
        let own_y = first_attr_length(child, "y", LengthAxis::Y, cunits);
        let own_dx = first_attr_length(child, "dx", LengthAxis::X, cunits).unwrap_or(0.0);
        let own_dy = first_attr_length(child, "dy", LengthAxis::Y, cunits).unwrap_or(0.0);
        let prev_x = cur_x;
        let prev_y = cur_y;
        let eff_x = own_x.or(cur_x).unwrap_or(0.0) + own_dx;
        let eff_y = own_y.or(cur_y).unwrap_or(0.0) + own_dy;
        let axis_val = if is_vert { eff_y } else { eff_x };
        if let Some(ga) = group_axis {
            if (axis_val - ga).abs() > 0.5 {
                let inh = (
                    own_x.is_none().then_some(prev_x.unwrap_or(0.0)),
                    own_y.is_none().then_some(prev_y.unwrap_or(0.0)),
                );
                groups.push((idx..idx + 1, inh));
                group_axis = Some(axis_val);
            } else if let Some(last) = groups.last_mut() {
                last.0.end = idx + 1;
            }
        } else {
            groups.push((idx..idx + 1, (None, None)));
            group_axis = Some(axis_val);
        }
        cur_x = Some(eff_x);
        cur_y = Some(eff_y);
    }

    (groups.len() >= 2).then_some(groups)
}

#[expect(clippy::too_many_arguments, reason = "Unified text collector handles live and raster paths for text, flowRoot and textPath")]
fn collect_text_pieces<'a, 'input>(
    node: &ResolvedNode,
    xml_node: roxmltree::Node<'a, 'input>,
    is_flow: bool,
    for_raster: bool,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    missing_glyphs: &mut bool,
) -> Result<CollectOutcome, SvgImportError> {
    let writing = parse_writing_mode(&node.style);
    let mut pieces = Vec::new();

    let mut compose_one = |walked: WalkedText, frame: Frame, placement: Affine64, inline_baseline: Option<(Affine64, f64)>, clip_station: Option<(f64, f64)>| -> Result<Option<Option<[f64; 2]>>, SvgImportError> {
        if let Some(mut piece) = compose_walked_text(
            walked, frame, placement, inline_baseline, embedded_fonts, caller_fonts, cancelled,
        )? {
            piece.clip_station = clip_station;
            if for_raster && has_missing_printable_glyphs(&piece.walked.story, &piece.result) {
                *missing_glyphs = true;
            }
            let end_pt = piece.result.clusters.last().map(|cl| {
                piece.placement.map([cl.origin[0] + cl.advance[0], cl.origin[1] + cl.advance[1]])
            });
            pieces.push(piece);
            Ok(Some(end_pt))
        } else {
            if for_raster {
                *missing_glyphs = true;
            }
            Ok(None)
        }
    };

    if !is_flow && xml_node.children().any(|c| c.is_element() && c.tag_name().name() == "textPath") {
        if !for_raster
            && (attr_has_multiple_entries(xml_node.attribute("x"))
                || attr_has_multiple_entries(xml_node.attribute("y"))
                || attr_has_multiple_entries(xml_node.attribute("dx"))
                || attr_has_multiple_entries(xml_node.attribute("dy"))
                || xml_node.attribute("textLength").is_some())
        {
            return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
        }
        let root_rotates = parse_number_list(xml_node.attribute("rotate"));
        let mut root_rot_cursor = 0usize;
        let remaining_rotates = |cursor: usize| -> Vec<f64> {
            if root_rotates.is_empty() {
                Vec::new()
            } else if cursor < root_rotates.len() {
                root_rotates[cursor..].to_vec()
            } else {
                vec![*root_rotates.last().unwrap()]
            }
        };
        let children: Vec<roxmltree::Node<'a, 'input>> = xml_node.children().collect();
        let mut seg_start = 0usize;
        let mut seen_path = false;
        let mut last_end: Option<[f64; 2]> = None;

        for idx in 0..=children.len() {
            let is_tp = children.get(idx).is_some_and(|c| c.is_element() && c.tag_name().name() == "textPath");
            if !is_tp && idx < children.len() {
                continue;
            }
            if seg_start < idx && slice_has_visible_content(&children[seg_start..idx]) {
                let walked_opt = match walk_svg_text(
                    xml_node, &node.style, node.units, sheet, id_index, embedded_fonts,
                    WalkOptions {
                        child_range: Some(seg_start..idx),
                        apply_root_pos: !seen_path,
                        ignore_paint: for_raster,
                        inherited_rotate: if !seen_path && root_rot_cursor == 0 {
                            Vec::new()
                        } else {
                            remaining_rotates(root_rot_cursor)
                        },
                        ..WalkOptions::new(FrameKind::Point, writing)
                    },
                    paint_ctx, limits, cancelled,
                )? {
                    Ok(w) => w,
                    Err(TextWalkError::UnsupportedPaint) => return Ok(CollectOutcome::Fallback(ImportReportKind::PatternFillAsPixels)),
                    Err(TextWalkError::UnsupportedElement(_)) => return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)),
                };
                if let Some(mut walked) = walked_opt {
                    root_rot_cursor += walked.addressable_count;
                    if seen_path {
                        let first_elem = children[seg_start..idx].iter().find(|c| {
                            c.is_element() || (c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty()))
                        });
                        let has_both_xy = first_elem.is_some_and(|n| n.is_element() && n.has_attribute("x") && n.has_attribute("y"));
                        if walked.folded_origin.is_none() || !has_both_xy {
                            if !for_raster {
                                return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
                            }
                            if walked.folded_origin.is_none() && let Some(ep) = last_end {
                                walked.folded_origin = Some(ep);
                            }
                        }
                    }
                    let placement = node.world_transform.canonical();
                    if placement.validate().is_err() {
                        if !for_raster { return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)); }
                    } else if let Some(ep) = compose_one(walked, Frame::point(), placement, None, None)? {
                        last_end = ep.or(last_end);
                    } else if !for_raster {
                        return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
                    }
                }
            }
            if is_tp {
                seen_path = true;
                let child = children[idx];
                let tp_style = ComputedStyle::resolve(child, Some(&node.style), sheet, node.units, limits);
                if !tp_style.display_none {
                    let tp_units = node.units.with_font_size(tp_style.font_size);
                    let para_preview = fonts::parse_paragraph_style(&tp_style, tp_units, false);
                    let frame_along = |along: f64| resolve_text_path_frame(
                        node, child, &tp_style, para_preview.alignment, para_preview.direction,
                        id_index, sheet, limits, cancelled, for_raster, along,
                    );
                    if let Some(plan) = frame_along(0.0)? {
                        let TextFramePlan::Path { frame, placement, path_length_ratio, .. } = plan else {
                            if !for_raster {
                                return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
                            }
                            seg_start = idx + 1;
                            continue;
                        };
                        let curve_end = frame.curve.as_ref().and_then(|c| {
                            c.subpaths().last()?.anchors().last().map(|a| placement.map(a.point()))
                        });
                        match walk_svg_text(
                            child, &tp_style, tp_units, sheet, id_index, embedded_fonts,
                            WalkOptions {
                                path_length_ratio,
                                ignore_paint: for_raster,
                                inherited_rotate: remaining_rotates(root_rot_cursor),
                                ..WalkOptions::new(FrameKind::Path, writing)
                            },
                            paint_ctx, limits, cancelled,
                        )? {
                            Ok(Some(w)) => {
                                root_rot_cursor += w.addressable_count;
                                last_end = curve_end.or(last_end);
                                for (chunk, along) in split_on_path(w) {
                                    let composed = match frame_along(along)? {
                                        Some(TextFramePlan::Path { frame, placement, clip_station, .. }) => {
                                            compose_one(chunk, frame, placement, None, clip_station)?
                                        }
                                        _ => None,
                                    };
                                    if composed.is_none() && !for_raster {
                                        return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
                                    }
                                }
                            }
                            Ok(None) => last_end = curve_end.or(last_end),
                            Err(TextWalkError::UnsupportedPaint) => return Ok(CollectOutcome::Fallback(ImportReportKind::PatternFillAsPixels)),
                            Err(TextWalkError::UnsupportedElement(_)) => return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)),
                        }
                    }
                }
                seg_start = idx + 1;
            }
        }
        return Ok(CollectOutcome::Pieces(pieces));
    }

    let (frame, placement, ignore_child_pos, path_len_ratio, inline_baseline, clip_station) = if is_flow {
        let Some(plan) = resolve_flow_root_frame(node, xml_node, id_index, sheet, limits, cancelled)? else {
            return Ok(CollectOutcome::Pieces(pieces));
        };
        match plan {
            TextFramePlan::Box { frame, placement, .. } | TextFramePlan::Area { frame, placement, .. } => {
                (frame, placement, true, 1.0, None, None)
            }
            _ => return Ok(CollectOutcome::Pieces(pieces)),
        }
    } else {
        match resolve_non_path_text_plan(node, xml_node, writing, id_index, sheet, limits, cancelled)? {
            TextFramePlan::Point { frame, placement } => (frame, placement, false, 1.0, None, None),
            TextFramePlan::Box { frame, placement, ignore_child_positions, inline_baseline } => {
                (frame, placement, ignore_child_positions, 1.0, inline_baseline.map(|b| (node.world_transform, b)), None)
            }
            TextFramePlan::Area { frame, placement, ignore_child_positions } => {
                (frame, placement, ignore_child_positions, 1.0, None, None)
            }
            TextFramePlan::Path { frame, placement, path_length_ratio, clip_station } => {
                (frame, placement, false, path_length_ratio, None, clip_station)
            }
            TextFramePlan::UnsupportedPathWindow => return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)),
        }
    };
    if placement.validate().is_err() {
        return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
    }
    let text_to_frame = placement.inverse().map_or(Affine64::default(), |inv| inv.compose(node.world_transform));

    if !is_flow
        && frame.kind == FrameKind::Point
        && !ignore_child_pos
        && let Some(line_groups) =
            split_shifted_line_role_groups(xml_node, &node.style, node.units, writing, sheet, limits)
    {
        for (gi, (child_range, inherited_origin)) in line_groups.into_iter().enumerate() {
            let walked = match walk_svg_text(
                xml_node,
                &node.style,
                node.units,
                sheet,
                id_index,
                embedded_fonts,
                WalkOptions {
                    child_range: Some(child_range),
                    apply_root_pos: gi == 0,
                    text_to_frame,
                    ignore_paint: for_raster,
                    inherited_origin,
                    ..WalkOptions::new(FrameKind::Point, writing)
                },
                paint_ctx,
                limits,
                cancelled,
            )? {
                Ok(Some(w)) => w,
                Ok(None) => continue,
                Err(TextWalkError::UnsupportedPaint) => return Ok(CollectOutcome::Fallback(ImportReportKind::PatternFillAsPixels)),
                Err(TextWalkError::UnsupportedElement(_)) => return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)),
            };
            if compose_one(walked, Frame::point(), placement, None, None)?.is_none() && !for_raster {
                return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
            }
        }
        return Ok(CollectOutcome::Pieces(pieces));
    }

    let walked = match walk_svg_text(
        xml_node, &node.style, node.units, sheet, id_index, embedded_fonts,
        WalkOptions {
            ignore_child_positions: ignore_child_pos,
            is_flow_root: is_flow,
            path_length_ratio: path_len_ratio,
            text_to_frame,
            ignore_paint: for_raster,
            ..WalkOptions::new(frame.kind, writing)
        },
        paint_ctx, limits, cancelled,
    )? {
        Ok(Some(w)) => w,
        Ok(None) => return Ok(CollectOutcome::Pieces(pieces)),
        Err(TextWalkError::UnsupportedPaint) => return Ok(CollectOutcome::Fallback(ImportReportKind::PatternFillAsPixels)),
        Err(TextWalkError::UnsupportedElement(_)) => return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels)),
    };
    if compose_one(walked, frame, placement, inline_baseline, clip_station)?.is_none() && !for_raster {
        return Ok(CollectOutcome::Fallback(ImportReportKind::TextAsPixels));
    }
    Ok(CollectOutcome::Pieces(pieces))
}

#[expect(clippy::too_many_arguments, reason = "Text node import threads resolved node, XML node, flow flag, stylesheet, ID index, fonts, paint context, limits and cancellation")]
pub fn import_text_node<'a, 'input>(
    node: &ResolvedNode,
    xml_node: roxmltree::Node<'a, 'input>,
    is_flow: bool,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    alloc_id: &mut impl FnMut() -> ItemId,
) -> Result<TextImportAction, SvgImportError> {
    let mut ignored = false;
    match collect_text_pieces(
        node, xml_node, is_flow, false, sheet, id_index, embedded_fonts, caller_fonts,
        paint_ctx, limits, cancelled, &mut ignored,
    )? {
        CollectOutcome::Fallback(reason) => Ok(TextImportAction::FallbackRaster { reason }),
        CollectOutcome::Pieces(pieces) if pieces.is_empty() => Ok(TextImportAction::Empty),
        CollectOutcome::Pieces(pieces) => {
            let mut items = Vec::with_capacity(pieces.len());
            for p in pieces {
                let Some(built) = encode_composed_piece(p, node.display_name().map(bounded_name), !node.is_visible(), alloc_id()) else {
                    return Ok(TextImportAction::FallbackRaster { reason: ImportReportKind::TextAsPixels });
                };
                items.push(built);
            }
            Ok(TextImportAction::Items(items))
        }
    }
}

fn encode_composed_piece(
    p: ComposedPiece,
    name: Option<Arc<str>>,
    hidden: bool,
    id: ItemId,
) -> Option<ImportedTextItem> {
    let story_bytes = p.walked.story.canonical_encode().ok()?;
    let frame_bytes = p.frame.canonical_encode().ok()?;
    let result_bytes = encode_result(&p.result);
    let mut item = TextItem::new(id, 0, 1, frame_bytes.into());
    item.placement = p.placement;
    item.name = name;
    item.hidden = hidden;
    Some(ImportedTextItem { item, story_bytes, result_bytes, media_images: p.media, notes: p.notes })
}

fn split_on_path(walked: WalkedText) -> Vec<(WalkedText, f64)> {
    let ends = walked.path_chunks.iter().skip(1).map(|next| next.start).chain([walked.story.text.len()]);
    let parts = walked.path_chunks.iter().zip(ends).filter_map(|(chunk, end)| {
        let story = match walked.path_chunks.len() {
            1 => walked.story.clone(),
            _ => slice_plain_story(&walked.story, chunk.start, end)?,
        };
        Some((WalkedText { story, ..walked.clone() }, chunk.along))
    });
    parts.collect()
}

fn attr_has_multiple_entries(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| s.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|t| !t.is_empty()).count() > 1)
}

fn slice_has_visible_content(children: &[roxmltree::Node<'_, '_>]) -> bool {
    children.iter().any(|c| {
        if c.is_text() {
            c.text().is_some_and(|t| !t.trim().is_empty())
        } else if c.is_element() {
            !matches!(
                c.tag_name().name(),
                "title" | "desc" | "metadata" | "defs" | "style" | "script" | "animate" | "animateTransform" | "animateMotion" | "set"
            ) && c.descendants().any(|d| d.is_text() && d.text().is_some_and(|t| !t.trim().is_empty()))
        } else {
            false
        }
    })
}

fn parse_capy_mark(raw: &str) -> Option<(usize, &str)> {
    let (off_str, text) = raw.split_once(':')?;
    let off = off_str.parse::<usize>().ok()?;
    if text.is_empty() || has_hard_break(text) {
        return None;
    }
    Some((off, text))
}

pub struct MarkedCapyGroupResult {
    pub main_index: usize,
    pub item: ImportedTextItem,
    pub consumed_indices: std::collections::HashSet<usize>,
    pub skipped_grandchildren: HashMap<usize, HashSet<usize>>,
}

fn emoji_drawing_hull(emoji_node: &ResolvedNode, inv_placement: Affine64) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for child in &emoji_node.children {
        if child.kind == NodeKind::Path
            && let Some((geom, _)) = build_shape_geometry(child)
            && let Ok(mapped) = geom.transformed(|p| inv_placement.map(child.world_transform.map(p)))
        {
            let h = mapped.hull();
            min_x = min_x.min(h[0]);
            min_y = min_y.min(h[1]);
            max_x = max_x.max(h[2]);
            max_y = max_y.max(h[3]);
        } else if child.kind == NodeKind::Image {
            let (ix, iy, iw, ih) = crate::raster::image_node_rect(child);
            if let (Some(w), Some(h)) = (iw, ih)
                && w > 0.0
                && h > 0.0
            {
                for pt in [[ix, iy], [ix + w, iy], [ix, iy + h], [ix + w, iy + h]] {
                    let p = inv_placement.map(child.world_transform.map(pt));
                    min_x = min_x.min(p[0]);
                    min_y = min_y.min(p[1]);
                    max_x = max_x.max(p[0]);
                    max_y = max_y.max(p[1]);
                }
            }
        }
    }
    (min_x < max_x && min_y < max_y).then_some([min_x, min_y, max_x, max_y])
}

fn synthesize_empty_marked_walked(
    main_child: &ResolvedNode,
    main_xml: roxmltree::Node<'_, '_>,
    writing: WritingMode,
    sample_text: &str,
    hull: Option<[f64; 4]>,
    embedded_fonts: &EmbeddedFonts,
) -> WalkedText {
    let first_tspan = main_xml
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "tspan");
    let explicit_x = first_attr_length(main_xml, "x", LengthAxis::X, main_child.units)
        .or_else(|| first_tspan.and_then(|t| first_attr_length(t, "x", LengthAxis::X, main_child.units)));
    let explicit_y = first_attr_length(main_xml, "y", LengthAxis::Y, main_child.units)
        .or_else(|| first_tspan.and_then(|t| first_attr_length(t, "y", LengthAxis::Y, main_child.units)));
    let explicit_size = main_child.style.get("font-size").is_some();
    let size = if explicit_size {
        main_child.style.font_size.max(1.0)
    } else if let Some(h) = hull {
        (h[3] - h[1]).max(h[2] - h[0]).clamp(1.0, 2000.0)
    } else {
        main_child.style.font_size.max(1.0)
    };
    let folded_origin = match (explicit_x, explicit_y, hull) {
        (Some(x), Some(y), _) => Some([x, y]),
        (_, _, Some(h)) => {
            let (ox, oy) = if writing == WritingMode::HorizontalTb {
                (h[0], h[1] + (h[3] - h[1]) * 0.85)
            } else {
                (0.5 * (h[0] + h[2]), h[1])
            };
            Some([explicit_x.unwrap_or(ox), explicit_y.unwrap_or(oy)])
        }
        (Some(x), None, None) => Some([x, 0.0]),
        (None, Some(y), None) => Some([0.0, y]),
        (None, None, None) => None,
    };
    let families = main_child
        .style
        .get("font-family")
        .map(parse_font_families)
        .unwrap_or_default();
    let mut fonts = Vec::new();
    let requested = build_requested_descriptor(&families, main_child.style.font_weight, 1.0, FontSlant::Upright, false, false, false);
    let resolved = resolve_font_entry(&mut fonts, requested, sample_text, None, embedded_fonts);
    let mut cs = CharStyle::new(resolved.face_idx);
    cs.size = Some(canon_f64(size));
    cs.paint = Some(Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: Paint::color(layer_core::color::RgbColor::BLACK),
        unknown: None,
    })])));
    cs.stand_in = resolved.stand_in;
    let para = parse_paragraph_style(&main_child.style, main_child.units, false);
    let story = Story {
        text: Arc::from(""),
        fonts: fonts.into(),
        chars: Box::from([cs]),
        paragraphs: Box::from([para]),
        runs: Box::default(),
        para_rows: Box::from([(0, 0)]),
        spans: Box::default(),
        writing: (writing != WritingMode::HorizontalTb).then_some(writing),
        next_mark: None,
    };
    WalkedText {
        story,
        folded_origin,
        first_fallback_baseline: None,
        wrapped_fallback_runs: Vec::new(),
        not_kept: Vec::new(),
        raw_line_anchors: Vec::new(),
        char_paint_attrs: Vec::new(),
        baseline_edges: Vec::new(),
        path_chunks: Vec::new(),
        addressable_count: 0,
    }
}

#[expect(clippy::too_many_arguments, reason = "Capy marked group reconstruction restores marked upright digits and emoji inside a text group")]
pub fn try_import_marked_capy_text_group<'a, 'input>(
    group_node: &ResolvedNode,
    node_by_xml_id: &HashMap<usize, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    alloc_id: &mut impl FnMut() -> ItemId,
) -> Result<Option<MarkedCapyGroupResult>, SvgImportError> {
    if group_node.children.len() < 2 {
        return Ok(None);
    }

    let mut main_idx: Option<usize> = None;
    enum MarkEntry<'s> {
        Upright { child_idx: usize, offset: usize, digits: &'s str },
        Emoji { child_idx: usize, offset: usize, grapheme: &'s str },
    }
    let mut marks: Vec<MarkEntry<'_>> = Vec::new();

    for (i, child) in group_node.children.iter().enumerate() {
        let Some(&cxml) = node_by_xml_id.get(&child.xml_id) else {
            continue;
        };
        if child.kind == crate::dom::NodeKind::Text
            && let Some(raw) = cxml.attribute("data-capy-upright")
            && let Some((offset, digits)) = parse_capy_mark(raw)
        {
            marks.push(MarkEntry::Upright { child_idx: i, offset, digits });
        } else if child.kind == crate::dom::NodeKind::Group
            && let Some(raw) = cxml.attribute("data-capy-emoji")
            && let Some((offset, grapheme)) = parse_capy_mark(raw)
        {
            marks.push(MarkEntry::Emoji { child_idx: i, offset, grapheme });
        } else if child.kind == crate::dom::NodeKind::Text {
            if main_idx.is_some() {
                return Ok(None);
            }
            main_idx = Some(i);
        }
    }

    let (Some(m_idx), false) = (main_idx, marks.is_empty()) else {
        return Ok(None);
    };
    let main_child = &group_node.children[m_idx];
    let Some(&main_xml) = node_by_xml_id.get(&main_child.xml_id) else {
        return Ok(None);
    };
    if main_xml
        .children()
        .any(|c| c.is_element() && c.tag_name().name() == "textPath")
    {
        return Ok(None);
    }

    let writing = parse_writing_mode(&main_child.style);
    let plan = if let Some(p) =
        resolve_shape_inside_frame(main_child, main_xml, id_index, sheet, limits, cancelled)?
    {
        p
    } else {
        TextFramePlan::Point {
            frame: Frame::point(),
            placement: main_child.world_transform.canonical(),
        }
    };
    let (frame, placement, ignore_child_pos) = match plan {
        TextFramePlan::Point { frame, placement } => (frame, placement, false),
        TextFramePlan::Box { frame, placement, ignore_child_positions, .. }
        | TextFramePlan::Area { frame, placement, ignore_child_positions } => {
            (frame, placement, ignore_child_positions)
        }
        _ => return Ok(None),
    };
    if placement.validate().is_err() {
        return Ok(None);
    }
    let text_to_frame = placement
        .inverse()
        .map_or(Affine64::default(), |inv| inv.compose(main_child.world_transform));

    let walked_res = walk_svg_text(
        main_xml,
        &main_child.style,
        main_child.units,
        sheet,
        id_index,
        embedded_fonts,
        WalkOptions {
            ignore_child_positions: ignore_child_pos,
            text_to_frame,
            ..WalkOptions::new(frame.kind, writing)
        },
        paint_ctx,
        limits,
        cancelled,
    )?;
    let mut main_walked = match walked_res {
        Ok(Some(w)) => w,
        Ok(None) => {
            let zero_emoji = marks.iter().find_map(|m| match *m {
                MarkEntry::Emoji { child_idx, offset: 0, grapheme } => Some((child_idx, grapheme)),
                _ => None,
            });
            let Some((e_idx, grapheme)) = zero_emoji else {
                return Ok(None);
            };
            let inv = placement.inverse().unwrap_or_default();
            let hull = emoji_drawing_hull(&group_node.children[e_idx], inv);
            synthesize_empty_marked_walked(main_child, main_xml, writing, grapheme, hull, embedded_fonts)
        }
        Err(_) => return Ok(None),
    };

    marks.sort_by_key(|m| match *m {
        MarkEntry::Upright { offset, .. } | MarkEntry::Emoji { offset, .. } => offset,
    });

    let mut consumed = std::collections::HashSet::new();
    let mut skipped_grandchildren: HashMap<usize, HashSet<usize>> = HashMap::new();
    consumed.insert(m_idx);
    let mut merged_any = false;

    for mark in marks {
        match mark {
            MarkEntry::Upright { child_idx, offset, digits } => {
                if writing == WritingMode::HorizontalTb {
                    continue;
                }
                let cell_node = &group_node.children[child_idx];
                let Some(&cxml) = node_by_xml_id.get(&cell_node.xml_id) else {
                    continue;
                };
                let Ok(Some(cell_walked)) = walk_svg_text(
                    cxml,
                    &cell_node.style,
                    cell_node.units,
                    sheet,
                    id_index,
                    embedded_fonts,
                    WalkOptions::new(FrameKind::Point, WritingMode::HorizontalTb),
                    paint_ctx,
                    limits,
                    cancelled,
                )?
                else {
                    continue;
                };
                if cell_walked.story.text.as_ref() != digits {
                    continue;
                }
                let [ox, oy] = cell_walked.folded_origin.unwrap_or([0.0, 0.0]);
                let cell_world = cell_node.world_transform.map([ox, oy]);
                let cell_frame = placement
                    .inverse()
                    .map_or(cell_world, |inv| inv.map(cell_world));
                let font_size = main_child.style.font_size.max(8.0);
                let near_frame = match frame.size {
                    Some([bw, bh]) => {
                        (-font_size * 2.0..=bw + font_size * 2.0).contains(&cell_frame[0])
                            && (-font_size * 2.0..=bh + font_size * 2.0).contains(&cell_frame[1])
                    }
                    None => {
                        let [mx, my] = main_walked.folded_origin.unwrap_or([0.0, 0.0]);
                        let base_str = main_walked.story.text.as_ref();
                        if offset > base_str.len() || !base_str.is_char_boundary(offset) {
                            false
                        } else {
                            let step = main_walked.story.chars.first().and_then(|c| c.leading).map_or_else(
                                || main_walked.story.paragraphs.first().and_then(|p| p.auto_leading).unwrap_or(1.2) * font_size,
                                |l| if l.unit == layer_core::authored::text::LengthUnit::Px { l.value } else { l.value * font_size },
                            );
                            let dir = if writing == WritingMode::VerticalRl { -1.0 } else { 1.0 };
                            let col_idx = base_str[..offset].bytes().filter(|&b| b == b'\n').count();
                            let col_start = base_str[..offset].rfind('\n').map_or(0, |p| p + 1);
                            let col_end = base_str[col_start..].find('\n').map_or(base_str.len(), |p| col_start + p);
                            let col_chars = base_str[col_start..col_end].chars().count();
                            let anchor = main_walked.raw_line_anchors.iter().find(|a| a.byte_start == col_start);
                            let col_x = anchor.and_then(|a| a.x.map(|ax| mx + ax)).unwrap_or(mx + dir * step * col_idx as f64);
                            let col_y = anchor.and_then(|a| a.y.map(|ay| my + ay)).unwrap_or(my);
                            let y_lo = col_y - font_size * 1.5;
                            let y_hi = col_y + (col_chars as f64 + 1.5) * font_size * 1.35;
                            (cell_frame[0] - col_x).abs() <= font_size * 2.0
                                && (y_lo..=y_hi).contains(&cell_frame[1])
                        }
                    }
                };
                if !near_frame {
                    continue;
                }
                if insert_marked_piece(
                    &mut main_walked,
                    offset,
                    digits,
                    Some(&cell_walked.story),
                    true,
                ) {
                    consumed.insert(child_idx);
                    merged_any = true;
                }
            }
            MarkEntry::Emoji { child_idx, offset, grapheme } => {
                let emoji_node = &group_node.children[child_idx];
                let own_drawing: HashSet<usize> = emoji_node
                    .children
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| matches!(c.kind, NodeKind::Path | NodeKind::Image))
                    .map(|(ci, _)| ci)
                    .collect();
                if !own_drawing.is_empty()
                    && insert_marked_piece(&mut main_walked, offset, grapheme, None, false)
                {
                    if own_drawing.len() == emoji_node.children.len() {
                        consumed.insert(child_idx);
                    } else {
                        skipped_grandchildren.insert(child_idx, own_drawing);
                    }
                    merged_any = true;
                }
            }
        }
    }

    if !merged_any {
        return Ok(None);
    }

    let Some(piece) = compose_walked_text(
        main_walked, frame, placement, None, embedded_fonts, caller_fonts, cancelled,
    )?
    else {
        return Ok(None);
    };
    let Some(built) = encode_composed_piece(
        piece,
        group_node.display_name().or_else(|| main_child.display_name()).map(bounded_name),
        !group_node.is_visible() || !main_child.is_visible(),
        alloc_id(),
    ) else {
        return Ok(None);
    };

    Ok(Some(MarkedCapyGroupResult {
        main_index: m_idx,
        item: built,
        consumed_indices: consumed,
        skipped_grandchildren,
    }))
}

fn insert_marked_piece(
    target: &mut WalkedText,
    offset: usize,
    piece_text: &str,
    piece_story: Option<&Story>,
    mark_upright_combine: bool,
) -> bool {
    let base_str = target.story.text.as_ref();
    if offset > base_str.len() || !base_str.is_char_boundary(offset) {
        return false;
    }
    let add_len = piece_text.len();
    let mut new_text = String::with_capacity(base_str.len() + add_len);
    new_text.push_str(&base_str[..offset]);
    new_text.push_str(piece_text);
    new_text.push_str(&base_str[offset..]);

    let mut fonts = target.story.fonts.to_vec();
    let mut chars = target.story.chars.to_vec();

    let piece_runs: Vec<(u64, u64)> = if let Some(ps) = piece_story {
        let font_remap: Vec<u64> = ps
            .fonts
            .iter()
            .map(|f| {
                if let Some(pos) = fonts.iter().position(|x| x == f) {
                    pos as u64
                } else {
                    let idx = fonts.len() as u64;
                    fonts.push(f.clone());
                    idx
                }
            })
            .collect();
        let char_remap: Vec<u64> = ps
            .chars
            .iter()
            .map(|c| {
                let mut remapped = c.clone();
                remapped.remap_faces(|old| font_remap.get(old as usize).copied().unwrap_or(0));
                if let Some(pos) = chars.iter().position(|x| x == &remapped) {
                    pos as u64
                } else {
                    let idx = chars.len() as u64;
                    chars.push(remapped);
                    idx
                }
            })
            .collect();
        ps.runs
            .iter()
            .map(|&(len, ci)| (len, char_remap.get(ci as usize).copied().unwrap_or(0)))
            .collect()
    } else {
        let mut style_at_offset = target.story.runs.first().map_or(0, |&(_, c)| c);
        let mut cursor = 0usize;
        for &(len, ci) in target.story.runs.iter() {
            let end = cursor + len as usize;
            if offset <= end {
                style_at_offset = ci;
                break;
            }
            cursor = end;
        }
        vec![(add_len as u64, style_at_offset)]
    };

    let mut new_runs: Vec<(u64, u64)> = Vec::with_capacity(target.story.runs.len() + piece_runs.len() + 1);
    let mut push_run = |len: u64, ci: u64| {
        if len == 0 {
            return;
        }
        if let Some(last) = new_runs.last_mut()
            && last.1 == ci
        {
            last.0 += len;
        } else {
            new_runs.push((len, ci));
        }
    };
    let mut cursor = 0usize;
    let mut inserted = false;
    for &(len, ci) in target.story.runs.iter() {
        let end = cursor + len as usize;
        if !inserted && offset <= end {
            let left = (offset - cursor) as u64;
            let right = (end - offset) as u64;
            push_run(left, ci);
            for &(plen, pci) in &piece_runs {
                push_run(plen, pci);
            }
            push_run(right, ci);
            inserted = true;
        } else {
            push_run(len, ci);
        }
        cursor = end;
    }
    if !inserted {
        for &(plen, pci) in &piece_runs {
            push_run(plen, pci);
        }
    }

    let mut raw_spans: Vec<(TextRange, SpanBody)> = Vec::new();
    for sp in target.story.spans.iter() {
        let s = sp.range.start as usize;
        let e = sp.range.end().unwrap_or(sp.range.start) as usize;
        if matches!(sp.body, SpanBody::Pen(_)) && (mark_upright_combine || s == offset) {
            continue;
        }
        let (ns, ne) = if e <= offset {
            (s, e)
        } else if s >= offset {
            (s + add_len, e + add_len)
        } else {
            (s, e + add_len)
        };
        let body = match &sp.body {
            SpanBody::Pair(_) if s < offset && e > offset => continue,
            other => other.clone(),
        };
        raw_spans.push((TextRange::new(ns as u64, (ne - ns) as u64), body));
    }
    target.wrapped_fallback_runs.retain_mut(|r| {
        if r.byte_start == offset {
            return false;
        }
        if r.byte_start > offset {
            r.byte_start += add_len;
            r.byte_end += add_len;
        } else if r.byte_end > offset {
            r.byte_end += add_len;
        }
        true
    });
    if mark_upright_combine && add_len > 0 {
        raw_spans.push((
            TextRange::new(offset as u64, add_len as u64),
            SpanBody::Upright(UprightSpan {
                mode: UprightMode::Combine,
            }),
        ));
    }
    raw_spans.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then_with(|| b.0.len.cmp(&a.0.len))
    });
    let spans: Vec<Span> = raw_spans
        .into_iter()
        .enumerate()
        .map(|(i, (range, body))| Span {
            mark: (i as u64) + 1,
            range,
            body,
        })
        .collect();

    let next_mark = (!spans.is_empty()).then_some(spans.len() as u64 + 1);
    target.story = Story {
        text: Arc::from(new_text),
        fonts: fonts.into(),
        chars: chars.into(),
        paragraphs: target.story.paragraphs.clone(),
        runs: new_runs.into(),
        para_rows: target.story.para_rows.clone(),
        spans: spans.into(),
        writing: target.story.writing,
        next_mark,
    };
    true
}

fn compose_walked_text(
    mut walked: WalkedText,
    mut frame: Frame,
    mut placement: Affine64,
    inline_baseline: Option<(Affine64, f64)>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    cancelled: &AtomicBool,
) -> Result<Option<ComposedPiece>, SvgImportError> {
    if caller_fonts.is_none() && embedded_fonts.is_empty() {
        return Ok(None);
    }
    let combined = CombinedFontSource {
        primary: &embedded_fonts.source,
        fallback: caller_fonts,
    };
    for ch in walked.story.chars.iter_mut() {
        if ch.stand_in.is_some()
            && let Some(asked) = walked.story.fonts.get(ch.face as usize)
            && layer_text::fonts::best_match_candidate(asked, &combined).is_ok_and(|best| {
                best.origin == layer_text::FontOrigin::Device
                    && !matches!(combined.load(best.key), layer_text::Load::Unavailable)
            })
        {
            ch.stand_in = None;
        }
    }
    let baseline_drop = match frame.kind {
        FrameKind::Point => settle_baselines(&mut walked, &combined, cancelled)?,
        _ => 0.0,
    };
    let [ox, oy] = walked.folded_origin.map_or([0.0, baseline_drop], |[x, y]| [x, y + baseline_drop]);
    if [ox, oy] != [0.0, 0.0] {
        placement = placement.compose(affine_translate(ox, oy)).canonical();
        if placement.validate().is_err() {
            return Ok(None);
        }
        let grad_offset = affine_translate(-ox, -oy);
        for ch in walked.story.chars.iter_mut() {
            if let Some(paint) = ch.paint.as_mut() {
                *paint = rebase_style(paint, grad_offset);
            }
        }
    }

    refine_dx_pair_kerning(&mut walked.story, &combined, cancelled)?;
    if frame.kind == FrameKind::Point {
        refine_x_list_kerning(&mut walked.story, &combined, cancelled)?;
    }

    let mut notes: Vec<ImportReportKind> = walked
        .not_kept
        .iter()
        .map(|&setting| ImportReportKind::TextSettingNotKept { setting })
        .collect();

    let ComposedLetters { mut result, media, letters_box: outlined_box } = match check_supported(&walked.story, &frame) {
        Ok(()) => {
            let mut input =
                ComposeInput::new(Arc::new(walked.story.clone()), Arc::new(frame.clone()))
                    .with_placement(placement);
            if frame.kind == FrameKind::Area
                || frame.kind == FrameKind::Box
                || frame.exclusions.is_some()
            {
                input = input.with_area_sources(Arc::new(AreaSources::empty()));
            }
            let mut composer = Composer::new();
            let mut work = Work::with_cancel(cancelled);
            match composer.compose(&input, &combined, &mut work) {
                Outcome::Ready(proposal) => {
                    if promote_displaced_wrapped_runs(
                        &mut walked.story,
                        &walked.wrapped_fallback_runs,
                        &proposal.result,
                    ) {
                        let note = ImportReportKind::TextSettingNotKept {
                            setting: ImportTextSetting::Spacing,
                        };
                        if !notes.contains(&note) {
                            notes.push(note);
                        }
                        match compose_source_outlines(&walked.story, &frame, &combined, cancelled, &mut notes)? {
                            Some(built) => built,
                            None => return Ok(None),
                        }
                    } else {
                        collect_font_report_notes(&walked.story, &proposal.result, &combined, &mut notes);
                        if let Some(grown) = proposal.auto_block {
                            frame.size = Some(grown.new_size);
                            placement = grown.new_placement;
                        }
                        let imgs: Vec<Image> = proposal
                            .media
                            .iter()
                            .filter_map(|m| ProposalMedia::to_image(m).ok())
                            .collect();
                        ComposedLetters { result: proposal.result, media: imgs, letters_box: None }
                    }
                }
                Outcome::NeedAssets(_) => return Err(SvgImportError::PendingFonts),
                Outcome::Cancelled => return Err(SvgImportError::Cancelled),
                Outcome::NeedChoice(_) | Outcome::Failed(_) => return Ok(None),
            }
        }
        Err(layer_text::ComposeError::Unsupported(feat)) => {
            match feat {
                UnsupportedFeature::AreaFrame | UnsupportedFeature::Exclusions => {
                    notes.push(ImportReportKind::TextInShape);
                }
                UnsupportedFeature::PenSpan
                | UnsupportedFeature::FitSpan
                | UnsupportedFeature::FrameFit
                | UnsupportedFeature::MongolianScript => {
                    let note = ImportReportKind::TextSettingNotKept {
                        setting: ImportTextSetting::Spacing,
                    };
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                }
            }
            match compose_source_outlines(&walked.story, &frame, &combined, cancelled, &mut notes)? {
                Some(built) => built,
                None => return Ok(None),
            }
        }
        Err(_) => return Ok(None),
    };

    if result.mode() == ResultMode::Native
        && let Some(frag) = result.fragments.first()
    {
        let writing = walked.story.writing.unwrap_or(WritingMode::HorizontalTb);
        let shift = if let Some((text_world, target_coord)) = inline_baseline {
            let local_origin = text_world
                .inverse()
                .map_or(placement, |inv| inv.compose(placement))
                .map(frag.origin);
            let [dx, dy] = if writing == WritingMode::HorizontalTb {
                [0.0, target_coord - local_origin[1]]
            } else {
                [target_coord - local_origin[0], 0.0]
            };
            (dx.is_finite() && dy.is_finite() && (dx.abs() > 1e-4 || dy.abs() > 1e-4)).then_some([dx, dy])
        } else if let Some(target_baseline) = walked.first_fallback_baseline {
            let [dx, dy] = if writing == WritingMode::HorizontalTb {
                [0.0, target_baseline - frag.origin[1]]
            } else {
                [target_baseline - frag.origin[0], 0.0]
            };
            (dx.is_finite() && dy.is_finite() && (dx.abs() > 1e-4 || dy.abs() > 1e-4)).then_some([dx, dy])
        } else {
            None
        };
        if let Some([dx, dy]) = shift {
            let shifted = placement.compose(affine_translate(dx, dy)).canonical();
            if shifted.validate().is_ok() {
                placement = shifted;
                let grad_offset = affine_translate(-dx, -dy);
                for ch in walked.story.chars.iter_mut() {
                    if let Some(paint) = ch.paint.as_mut() {
                        *paint = rebase_style(paint, grad_offset);
                    }
                }
                for draw in result.playback.ink.iter_mut() {
                    rebase_draw_gradients(draw, grad_offset);
                }
            }
        }
    }

    let letters_box = outlined_box.or_else(|| letters_box(&result));
    Ok(Some(ComposedPiece {
        letters_box,
        walked,
        frame,
        placement,
        result,
        media,
        notes,
        clip_station: None,
    }))
}

#[expect(clippy::too_many_arguments, reason = "Raster text shaping needs XML node, style, units, stylesheet, ID index, fonts, limits, cancellation and missing-glyph flag")]
fn shaped_text_pieces<'a, 'input>(
    xml_node: roxmltree::Node<'a, 'input>,
    style: &ComputedStyle,
    units: UnitContext,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    missing_glyphs: &mut bool,
) -> Result<Vec<ComposedPiece>, SvgImportError> {
    let is_flow = xml_node.tag_name().name() == "flowRoot";
    let node = ResolvedNode::alone(xml_node, if is_flow { NodeKind::FlowRoot } else { NodeKind::Text }, style, units);
    let outcome = collect_text_pieces(
        &node, xml_node, is_flow, true, sheet, id_index, embedded_fonts, caller_fonts,
        &PaintContext::default(), limits, cancelled, missing_glyphs,
    )?;
    Ok(match outcome {
        CollectOutcome::Pieces(pieces) => pieces,
        CollectOutcome::Fallback(_) => Vec::new(),
    })
}

#[expect(clippy::too_many_arguments, reason = "Raster text shaping needs XML node, style, units, stylesheet, ID index, fonts, limits, cancellation and missing-glyph flag")]
pub(crate) fn text_node_to_svg_paths<'a, 'input>(
    xml_node: roxmltree::Node<'a, 'input>,
    style: &ComputedStyle,
    units: UnitContext,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    missing_glyphs: &mut bool,
) -> Result<Option<String>, SvgImportError> {
    let pieces = shaped_text_pieces(
        xml_node, style, units, sheet, id_index, embedded_fonts, caller_fonts, limits, cancelled, missing_glyphs,
    )?;
    Ok((!pieces.is_empty()).then(|| format_raster_pieces_as_svg_group(xml_node, style, &pieces)))
}

#[expect(clippy::too_many_arguments, reason = "Text measuring needs XML node, style, units, stylesheet, ID index, fonts, limits and cancellation")]
pub(crate) fn text_box<'a, 'input>(
    xml_node: roxmltree::Node<'a, 'input>,
    style: &ComputedStyle,
    units: UnitContext,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<[f64; 4]>, SvgImportError> {
    let pieces = shaped_text_pieces(
        xml_node, style, units, sheet, id_index, embedded_fonts, caller_fonts, limits, cancelled, &mut false,
    )?;
    let placed = pieces.iter().filter_map(|piece| Some(piece.placement.map_bounds(piece.letters_box?)));
    Ok(placed.reduce(united))
}

fn letters_box(result: &TextResult) -> Option<[f64; 4]> {
    let cells = result.clusters.iter().filter_map(|cluster| {
        let line = result.fragments.get(cluster.fragment as usize)?;
        let ([x, y], [across, down]) = (cluster.origin, cluster.advance);
        let length = across.hypot(down);
        let [ux, uy] = (length > 0.0).then_some([across / length, down / length])?;
        let corner = |along: f64, up: f64| {
            let [x, y] = [x + ux * along + uy * up, y + uy * along - ux * up];
            [x, y, x, y]
        };
        let corners = [corner(0.0, line.ascent), corner(length, line.ascent), corner(0.0, -line.descent), corner(length, -line.descent)];
        corners.into_iter().reduce(united)
    });
    cells.reduce(united)
}

fn face_display_name(descriptor: &FontDescriptor) -> Option<String> {
    if let Some(id) = descriptor.catalog.as_deref()
        && let Some(font) = font_library::library().font(id)
    {
        return Some(font.name.clone());
    }
    descriptor
        .families
        .first()
        .or(descriptor.postscript.as_ref())
        .map(|s| s.to_string())
}

fn collect_font_report_notes(
    story: &Story,
    result: &TextResult,
    fonts: &dyn FontSource,
    notes: &mut Vec<ImportReportKind>,
) {
    let is_renamed = |asked: &FontDescriptor, _: &CharStyle, drawn: &FontDescriptor| {
        asked
            .families
            .iter()
            .find(|f| !fonts::is_generic_family(f))
            .or_else(|| asked.postscript.as_ref().filter(|p| !fonts::is_generic_family(p)))
            .and_then(|wanted| font_library::library().find(wanted, font_library::Stated::default()))
            .is_some_and(|f| f.stand_in.is_none() && drawn.catalog.as_deref() == Some(f.font.id.as_str()))
    };
    for used in layer_text::fonts::replaced_font_uses(
        story,
        Some(result),
        (0, story.text.len()),
        fonts,
        is_renamed,
        fonts::is_generic_family,
    ) {
        let note = match used {
            layer_text::fonts::ReplacedFont::Unrendered => {
                ImportReportKind::TextSettingNotKept { setting: ImportTextSetting::Font }
            }
            layer_text::fonts::ReplacedFont::StandIn { wanted, drawn, .. } => {
                let Some(name) = face_display_name(drawn) else { continue };
                if wanted.eq_ignore_ascii_case(&name) {
                    continue;
                }
                ImportReportKind::StandInFont { wanted: wanted.to_string(), used: name }
            }
        };
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
}

fn has_missing_printable_glyphs(story: &Story, result: &TextResult) -> bool {
    layer_text::fonts::drawn_fonts(story, result, (0, story.text.len()))
        .iter()
        .any(|style| style.has_unrendered)
}

fn raster_emoji_clusters(result: &TextResult) -> HashSet<u64> {
    let mut faces = HashSet::new();
    for (fi, face) in result.faces.iter().enumerate() {
        let d = &face.descriptor;
        let is_emoji = d.families.iter().any(|f| f.to_ascii_lowercase().contains("emoji"))
            || d.digest.is_some_and(|dg| {
                let fn_idx = d.face.unwrap_or(0);
                result
                    .hints
                    .iter()
                    .any(|h| h.digest == dg && h.face == fn_idx && h.class == FamilyClass::Emoji)
            });
        if is_emoji {
            faces.insert(fi as u64);
        }
    }
    let mut out = HashSet::new();
    if !faces.is_empty() {
        for (ci, cl) in result.clusters.iter().enumerate() {
            if cl.primary_face.is_some_and(|fi| faces.contains(&fi)) {
                out.insert(ci as u64);
            }
        }
    }
    out
}

fn style_idx_at_byte(story: &Story, byte_offset: usize) -> usize {
    let mut cursor = 0usize;
    for &(len, idx) in story.runs.iter() {
        let end = cursor.saturating_add(len as usize);
        if byte_offset < end {
            return idx as usize;
        }
        cursor = end;
    }
    0
}

fn append_outline_d(d: &mut String, outline: &TextOutline, tx: Affine64) {
    use std::fmt::Write;
    for contour in outline.contours.iter() {
        let s = tx.map([f64::from(contour.start[0]), f64::from(contour.start[1])]);
        let _ = write!(d, "M{:.3} {:.3}", s[0], s[1]);
        for seg in contour.segments.iter() {
            match *seg {
                OutlineSegment::Line(to) => {
                    let p = tx.map([f64::from(to[0]), f64::from(to[1])]);
                    let _ = write!(d, " L{:.3} {:.3}", p[0], p[1]);
                }
                OutlineSegment::Cubic(c0, c1, to) => {
                    let p1 = tx.map([f64::from(c0[0]), f64::from(c0[1])]);
                    let p2 = tx.map([f64::from(c1[0]), f64::from(c1[1])]);
                    let p3 = tx.map([f64::from(to[0]), f64::from(to[1])]);
                    let _ = write!(
                        d,
                        " C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}",
                        p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]
                    );
                }
            }
        }
        d.push_str(" Z ");
    }
}

fn format_raster_pieces_as_svg_group(
    xml_node: roxmltree::Node<'_, '_>,
    style: &ComputedStyle,
    pieces: &[ComposedPiece],
) -> String {
    use crate::raster::push_escaped_attr;
    use std::fmt::Write;
    let mut out = String::from("<g");
    if let Some(id) = xml_node.attribute("id") {
        push_escaped_attr(&mut out, "id", id);
    }
    if let Some(tx) = xml_node.attribute("transform") {
        push_escaped_attr(&mut out, "transform", tx);
    }
    if style.opacity < 0.9999 {
        let _ = write!(out, " opacity=\"{:.4}\"", style.opacity.clamp(0.0, 1.0));
    }
    for prop in ["filter", "mask", "clip-path", "mix-blend-mode"] {
        if let Some(val) = style.get(prop).map(str::trim).filter(|s| !s.is_empty()) {
            push_escaped_attr(&mut out, prop, val);
        }
    }
    out.push('>');

    for piece in pieces {
        let (placement, story, result, paint_attrs) =
            (piece.placement, &piece.walked.story, &piece.result, &piece.walked.char_paint_attrs);
        let skipped_clusters: HashSet<u64> = if let Some((lo, hi)) = piece.clip_station
            && let Some(sp) = piece.frame.curve.as_ref().and_then(|c| c.subpaths().first())
        {
            let reversed = piece.frame.path_flags == Some(1);
            result
                .clusters
                .iter()
                .enumerate()
                .filter_map(|(ci, cl)| {
                    let mid = [
                        cl.origin[0] + cl.advance[0] * 0.5,
                        cl.origin[1] + cl.advance[1] * 0.5,
                    ];
                    let s = nearest_subpath_station(sp, reversed, mid);
                    (!(lo - 1e-3..=hi + 1e-3).contains(&s)).then_some(ci as u64)
                })
                .collect()
        } else {
            HashSet::new()
        };
        let emoji_clusters = raster_emoji_clusters(result);
        let pb = &result.playback;
        let mut run_buf: Option<(usize, FillRule, String)> = None;
        let flush_run = |out: &mut String, buf: &mut Option<(usize, FillRule, String)>| {
            if let Some((ri, rule, d)) = buf.take()
                && !d.is_empty()
            {
                let rule_s = if rule == FillRule::EvenOdd { "evenodd" } else { "nonzero" };
                let attrs = paint_attrs.get(ri).map(String::as_str).unwrap_or("");
                let _ = write!(out, "<path d=\"{d}\" fill-rule=\"{rule_s}\"{attrs}/>");
            }
        };
        for draw in pb.ink.iter() {
            let ResultDraw::Shape { coverage, paints } = draw else { continue };
            let is_emoji = !emoji_clusters.is_empty()
                && !coverage.is_empty()
                && coverage.iter().all(|cov| match cov {
                    CoverageRef::Instance(ii) => pb.instances.get(*ii as usize).and_then(|inst| inst.cluster).is_some_and(|ci| emoji_clusters.contains(&ci)),
                    CoverageRef::Image(_) => true,
                });
            if is_emoji {
                flush_run(&mut out, &mut run_buf);
                let mut d = String::new();
                let mut rule = "nonzero";
                for cov in coverage.iter() {
                    if let CoverageRef::Instance(ii) = cov
                        && let Some(inst) = pb.instances.get(*ii as usize)
                        && !inst.cluster.is_some_and(|ci| skipped_clusters.contains(&ci))
                        && let Some(outline) = pb.outlines.get(inst.outline as usize)
                    {
                        if outline.rule == FillRule::EvenOdd { rule = "evenodd"; }
                        append_outline_d(&mut d, outline, placement.compose(inst.transform));
                    }
                }
                if !d.is_empty() {
                    for entry in paints.entries.iter() {
                        if let PaintEntry::Fill(f) = entry
                            && let Some(c) = f.paint.rgb()
                        {
                            let [cr, cg, cb, ca] = c.rgba;
                            let (r, g, b) = ((cr.clamp(0.0, 1.0) * 255.0).round() as u8, (cg.clamp(0.0, 1.0) * 255.0).round() as u8, (cb.clamp(0.0, 1.0) * 255.0).round() as u8);
                            let _ = write!(out, "<path d=\"{d}\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{:.4}\" fill-rule=\"{rule}\"/>", ca.clamp(0.0, 1.0));
                        }
                    }
                }
                continue;
            }
            for cov in coverage.iter() {
                let CoverageRef::Instance(ii) = cov else { continue };
                let Some(inst) = pb.instances.get(*ii as usize) else { continue };
                if inst.cluster.is_some_and(|ci| skipped_clusters.contains(&ci)) {
                    continue;
                }
                let Some(outline) = pb.outlines.get(inst.outline as usize) else { continue };
                let ri = inst
                    .cluster
                    .and_then(|ci| result.clusters.get(ci as usize))
                    .map(|cl| style_idx_at_byte(story, cl.source.base.start as usize))
                    .unwrap_or_else(|| run_buf.as_ref().map_or(0, |b| b.0));
                if run_buf.as_ref().is_some_and(|(cur_ri, cur_r, _)| *cur_ri != ri || *cur_r != outline.rule) {
                    flush_run(&mut out, &mut run_buf);
                }
                let entry = run_buf.get_or_insert_with(|| (ri, outline.rule, String::new()));
                append_outline_d(&mut entry.2, outline, placement.compose(inst.transform));
            }
        }
        flush_run(&mut out, &mut run_buf);
    }

    out.push_str("</g>");
    out
}

fn pen_offset(story: &Story, at: usize, len: Option<layer_core::authored::text::Length>) -> f64 {
    let Some(len) = len else { return 0.0 };
    let em = story.base_char_style_at(at).size.unwrap_or(16.0);
    if len.unit == layer_core::authored::text::LengthUnit::Px { len.value } else { len.value * em }
}

fn line_kept_side(story: &Story, line_start: usize, line_end: usize, axis: usize) -> (f64, bool) {
    let line = story.text[..line_start].matches('\n').count();
    let paragraph = story.para_rows.get(line).and_then(|&(at, _)| story.paragraphs.get(at as usize));
    let rtl = axis == 0
        && layer_text::analyze::paragraph_is_rtl(&story.text[line_start..line_end], paragraph.and_then(|p| p.direction));
    let side = match paragraph.and_then(|p| p.alignment) {
        Some(TextAlign::Center) => 0.5,
        Some(TextAlign::End) if !rtl => 1.0,
        Some(TextAlign::Right) => 1.0,
        Some(TextAlign::Start | TextAlign::Justify) | None if rtl => 1.0,
        _ => 0.0,
    };
    (side, rtl)
}

fn apply_cluster_moves(result: &mut TextResult, moves: &[Affine64]) {
    for inst in result.playback.instances.iter_mut() {
        if let Some(by) = inst.cluster.and_then(|at| moves.get(at as usize)) {
            inst.transform = by.compose(inst.transform).canonical();
        }
    }
    move_pictures(&mut result.playback.ink, moves);
    for (cluster, by) in result.clusters.iter_mut().zip(moves) {
        let ([x, y], [ax, ay]) = (cluster.origin, cluster.advance);
        let [ex, ey] = by.map([x + ax, y + ay]);
        cluster.origin = by.map([x, y]);
        cluster.advance = [ex - cluster.origin[0], ey - cluster.origin[1]];
    }
}

fn apply_relative_pens(result: &mut TextResult, story: &Story, pens: &[(usize, &PenSpan)], base: [f64; 2]) -> [f64; 2] {
    if pens.is_empty() { return [0.0, 0.0]; }
    let (mut sx, mut sy) = (0.0, 0.0);
    let mut steps = Vec::with_capacity(pens.len());
    for &(at, p) in pens {
        if let Some(x) = p.x { sx = x - base[0]; }
        if let Some(y) = p.y { sy = y - base[1]; }
        sx += pen_offset(story, at, p.dx);
        sy += pen_offset(story, at, p.dy);
        steps.push((at, [sx, sy]));
    }
    let total = [sx, sy];
    if result.clusters.is_empty() { return total; }
    let axis = usize::from(story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb);
    let mut shifts: Vec<[f64; 2]> = result.clusters.iter().map(|c| {
        let cs = c.source.base.start as usize;
        steps.iter().rev().find(|&&(at, _)| at <= cs).map_or([0.0, 0.0], |&(_, s)| s)
    }).collect();
    let mut line_start = 0usize;
    for line in story.text.split('\n') {
        let line_end = line_start + line.len();
        let kept = line_kept_side(story, line_start, line_end, axis).0;
        if kept != 0.0 {
            let on_line = |c: &ResultCluster| line_start <= c.source.base.start as usize && c.source.base.end().is_some_and(|e| e as usize <= line_end);
            let (before, after) = result.clusters.iter().zip(&shifts).filter(|(c, _)| on_line(c)).fold(
                ((f64::INFINITY, f64::NEG_INFINITY), (f64::INFINITY, f64::NEG_INFINITY)),
                |((b0, b1), (a0, a1)), (c, s)| {
                    let (p, q) = (c.origin[axis], c.origin[axis] + c.advance[axis]);
                    let (lo, hi) = (p.min(q), p.max(q));
                    ((b0.min(lo), b1.max(hi)), (a0.min(lo + s[axis]), a1.max(hi + s[axis])))
                },
            );
            if before.0 < before.1 && after.0 < after.1 {
                let comp = (before.0 + (before.1 - before.0) * kept) - (after.0 + (after.1 - after.0) * kept);
                for (c, s) in result.clusters.iter().zip(&mut shifts) {
                    if on_line(c) { s[axis] += comp; }
                }
            }
        }
        line_start = line_end + 1;
    }
    let moves: Vec<Affine64> = shifts.into_iter().map(|[dx, dy]| affine_translate(dx, dy)).collect();
    apply_cluster_moves(result, &moves);
    total
}

fn compose_source_outlines(
    story: &Story,
    frame: &Frame,
    fonts: &dyn FontSource,
    cancelled: &AtomicBool,
    notes: &mut Vec<ImportReportKind>,
) -> Result<Option<ComposedLetters>, SvgImportError> {
    let text_len = story.text.len();
    let all_pens: Vec<(usize, &PenSpan)> = story.spans.iter().filter_map(|sp| match &sp.body {
        SpanBody::Pen(pen) => Some((sp.range.start as usize, pen)),
        _ => None,
    }).collect();
    let chunk_frame = Arc::new(if all_pens.is_empty() { frame.clone() } else { Frame::point() });
    let is_vert = story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb;
    let crosses_fit = |at: usize| {
        story.spans.iter().any(|sp| {
            matches!(sp.body, SpanBody::Fit(_)) && (sp.range.start as usize) < at && sp.range.end().is_some_and(|e| at < e as usize)
        })
    };
    let mut chunks: Vec<(usize, Option<&PenSpan>)> = all_pens.iter()
        .filter(|&&(at, p)| {
            let inline_abs = if is_vert { p.y.is_some() } else { p.x.is_some() };
            let cross_abs = if is_vert { p.x.is_some() } else { p.y.is_some() };
            inline_abs || ((cross_abs || p.anchor.is_some()) && !crosses_fit(at))
        })
        .map(|&(s, p)| (s, Some(p)))
        .collect();
    if chunks.first().is_none_or(|&(start, _)| start > 0) {
        chunks.insert(0, (0, all_pens.first().filter(|&&(at, _)| at == 0).map(|&(_, p)| p)));
    }

    let mut composer = Composer::new();
    let mut merger = OutlineMerger::default();
    let (mut cur_x, mut cur_y) = (0.0f64, 0.0f64);

    for (idx, &(start, pen)) in chunks.iter().enumerate() {
        let end = chunks.get(idx + 1).map_or(text_len, |next| next.0);
        if let Some(p) = pen {
            cur_x = p.x.unwrap_or(cur_x) + pen_offset(story, start, p.dx);
            cur_y = p.y.unwrap_or(cur_y) + pen_offset(story, start, p.dy);
        }
        let Some(mut sub) = slice_plain_story(story, start, end) else { continue; };
        if let Some(a) = pen.and_then(|p| p.anchor) && let Some(p0) = sub.paragraphs.first_mut() {
            p0.alignment = Some(match a { PenAnchor::Start => TextAlign::Start, PenAnchor::Center => TextAlign::Center, PenAnchor::End => TextAlign::End });
        }
        let chunk_rtl = !is_vert && layer_text::analyze::paragraph_is_rtl(&sub.text, sub.paragraphs.first().and_then(|p| p.direction));
        let sub = Arc::new(sub);
        let input = ComposeInput::new(Arc::clone(&sub), Arc::clone(&chunk_frame)).with_area_sources(Arc::new(AreaSources::empty()));
        match composer.compose(&input, fonts, &mut Work::with_cancel(cancelled)) {
            Outcome::Ready(mut prop) => {
                collect_font_report_notes(&sub, &prop.result, fonts, notes);
                let (adv_x, adv_y) = prop.result.clusters.iter().fold((0.0, 0.0), |(x, y), c| (x + c.advance[0], y + c.advance[1]));
                let interior: Vec<(usize, &PenSpan)> = all_pens.iter().filter(|&&(at, _)| start < at && at < end).map(|&(at, p)| (at - start, p)).collect();
                let [rel_dx, rel_dy] = apply_relative_pens(&mut prop.result, &sub, &interior, [cur_x, cur_y]);
                let (mut growth, mut resolved_fits) = (0.0, Vec::new());
                for span in story.spans.iter().rev() {
                    let (lo, hi) = (span.range.start as usize, span.range.end().unwrap_or(0) as usize);
                    if let SpanBody::Fit(fit) = &span.body && start <= lo && hi <= end {
                        let local = lo - start..hi - start;
                        growth += stretch_to_length(&mut prop.result, &sub, local.clone(), fit, &resolved_fits);
                        resolved_fits.push(local);
                    }
                }
                merger.push_proposal(&prop.result, &prop.media, affine_translate(cur_x, cur_y));
                if is_vert {
                    (cur_x, cur_y) = (cur_x + rel_dx, cur_y + adv_y + rel_dy + growth);
                } else if chunk_rtl {
                    (cur_x, cur_y) = (cur_x - adv_x - growth + rel_dx, cur_y + rel_dy);
                } else {
                    (cur_x, cur_y) = (cur_x + adv_x + rel_dx + growth, cur_y + rel_dy);
                }
            }
            Outcome::NeedAssets(_) => return Err(SvgImportError::PendingFonts),
            Outcome::Cancelled => return Err(SvgImportError::Cancelled),
            _ => return Ok(None),
        }
    }

    Ok(merger.finish(text_len))
}

fn stretch_to_length(
    result: &mut TextResult,
    story: &Story,
    letters: std::ops::Range<usize>,
    fit: &FitSpan,
    resolved: &[std::ops::Range<usize>],
) -> f64 {
    let axis = usize::from(story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb);
    let line_start = story.text[..letters.start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = story.text[letters.end..].find('\n').map_or(story.text.len(), |at| letters.end + at);
    let within = |r: &std::ops::Range<usize>, c: &ResultCluster| {
        r.start <= c.source.base.start as usize && c.source.base.end().is_some_and(|e| e as usize <= r.end)
    };
    let mut fitted: Vec<usize> = (0..result.clusters.len()).filter(|&at| within(&letters, &result.clusters[at])).collect();
    fitted.sort_by(|&a, &b| result.clusters[a].origin[axis].total_cmp(&result.clusters[b].origin[axis]));
    let span_of = |c: &ResultCluster| {
        let (a, b) = (c.origin[axis], c.origin[axis] + c.advance[axis]);
        (a.min(b), a.max(b))
    };
    let (from, to) = fitted.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &at| {
        let (a, b) = span_of(&result.clusters[at]);
        (lo.min(a), hi.max(b))
    });
    let natural = to - from;
    let factor = fit.length / natural;
    if fitted.is_empty() || !(fit.length > 0.0 && natural > 0.0 && natural.is_finite() && factor.is_finite()) {
        return 0.0;
    }
    let (mut unit_ranks, mut unit_count) = (Vec::new(), 0usize);
    if fit.adjust != Some(FitAdjust::Stretch) {
        let mut group_rank: Vec<(usize, usize)> = Vec::new();
        for &at in &fitted {
            let group = resolved.iter().enumerate()
                .filter(|(_, r)| letters.start <= r.start && r.end <= letters.end && within(r, &result.clusters[at]))
                .max_by_key(|(_, r)| r.end - r.start).map(|(i, _)| i);
            let rank = group.and_then(|g| group_rank.iter().find(|&&(k, _)| k == g).map(|&(_, r)| r)).unwrap_or_else(|| {
                let r = unit_count;
                unit_count += 1;
                if let Some(g) = group { group_rank.push((g, r)); }
                r
            });
            unit_ranks.push(rank);
        }
        if unit_count <= 1 { return 0.0; }
    }
    let growth = fit.length - natural;
    let along = |by: f64| if axis == 0 { affine_translate(by, 0.0) } else { affine_translate(0.0, by) };
    let (kept_side, line_rtl) = line_kept_side(story, line_start, line_end, axis);
    let anchor = along(-growth * kept_side);
    let step = if unit_count > 1 { growth / (unit_count - 1) as f64 } else { 0.0 };
    let moves: Vec<Affine64> = result
        .clusters
        .iter()
        .enumerate()
        .map(|(at, cluster)| match fitted.iter().position(|&fit_at| fit_at == at) {
            Some(_) if fit.adjust == Some(FitAdjust::Stretch) => {
                let scale = if axis == 0 { affine_scale(factor, 1.0) } else { affine_scale(1.0, factor) };
                anchor.compose(along(from)).compose(scale).compose(along(-from))
            }
            Some(pos) => anchor.compose(along(step * unit_ranks[pos] as f64)),
            None if !within(&(line_start..line_end), cluster) => Affine64::default(),
            None if (cluster.source.base.start as usize >= letters.end) ^ line_rtl => anchor.compose(along(growth)),
            None => anchor,
        })
        .collect();
    apply_cluster_moves(result, &moves);
    growth
}

fn move_pictures(draws: &mut [ResultDraw], moves: &[Affine64]) {
    for draw in draws {
        match draw {
            ResultDraw::Image { transform, cluster: Some(at), .. } => {
                if let Some(by) = moves.get(*at as usize) {
                    *transform = by.compose(*transform).canonical();
                }
            }
            ResultDraw::Group { children, .. } => move_pictures(children, moves),
            _ => {}
        }
    }
}

#[derive(Default)]
struct OutlineMerger {
    outlines: Vec<TextOutline>,
    instances: Vec<ResultInstance>,
    ink: Vec<ResultDraw>,
    silhouette: Vec<CoverageRef>,
    media: Vec<Image>,
    letters_box: Option<[f64; 4]>,
}

impl OutlineMerger {
    fn push_proposal(&mut self, res: &TextResult, media: &[ProposalMedia], offset: Affine64) {
        let outline_base = self.outlines.len() as u64;
        let inst_base = self.instances.len() as u64;
        let media_base = self.media.len() as u64;
        let image_draw_base = count_draws(&self.ink) as u64;
        let added = letters_box(res).map(|area| offset.map_bounds(area));
        self.letters_box = self.letters_box.into_iter().chain(added).reduce(united);

        for m in media {
            if let Ok(img) = m.to_image() {
                self.media.push(img);
            }
        }
        self.outlines.extend(res.playback.outlines.iter().cloned());
        for inst in res.playback.instances.iter() {
            let tx = offset.compose(inst.transform).canonical();
            if tx.validate().is_ok() {
                self.instances.push(ResultInstance {
                    outline: inst.outline + outline_base,
                    glyph: None,
                    cluster: None,
                    transform: tx,
                });
            }
        }
        for draw in res.playback.ink.iter() {
            self.ink.push(rebase_draw(
                draw,
                inst_base,
                media_base,
                image_draw_base,
                offset,
            ));
        }
        for cov in res.playback.silhouette.iter() {
            self.silhouette.push(match *cov {
                CoverageRef::Instance(i) => CoverageRef::Instance(i + inst_base),
                CoverageRef::Image(i) => CoverageRef::Image(i + image_draw_base),
            });
        }
    }

    fn finish(self, consumed_len: usize) -> Option<ComposedLetters> {
        if self.ink.is_empty() {
            return None;
        }
        let result = TextResult {
            consumed: TextRange::new(0, consumed_len as u64),
            faces: Box::default(),
            fragments: Box::default(),
            clusters: Box::default(),
            playback: TextPlayback {
                stamp: source_outlines_stamp(),
                outlines: self.outlines.into(),
                instances: self.instances.into(),
                ink: self.ink.into(),
                silhouette: self.silhouette.into(),
            },
            fit: 1.0,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        Some(ComposedLetters { result, media: self.media, letters_box: self.letters_box })
    }
}

fn count_draws(draws: &[ResultDraw]) -> usize {
    let mut n = 0usize;
    for d in draws {
        n += 1;
        if let ResultDraw::Group { children, .. } = d {
            n += count_draws(children);
        }
    }
    n
}

fn rebase_draw(
    draw: &ResultDraw,
    inst_base: u64,
    media_base: u64,
    draw_base: u64,
    offset: Affine64,
) -> ResultDraw {
    match draw {
        ResultDraw::Shape { coverage, paints } => ResultDraw::Shape {
            coverage: coverage
                .iter()
                .map(|c| match *c {
                    CoverageRef::Instance(i) => CoverageRef::Instance(i + inst_base),
                    CoverageRef::Image(i) => CoverageRef::Image(i + draw_base),
                })
                .collect(),
            paints: rebase_style(paints, offset),
        },
        ResultDraw::Image {
            media_key,
            transform,
            sampling,
            ..
        } => ResultDraw::Image {
            media_key: media_key + media_base,
            transform: offset.compose(*transform).canonical(),
            sampling: *sampling,
            cluster: None,
            glyph: None,
        },
        ResultDraw::Group { opacity, children } => ResultDraw::Group {
            opacity: *opacity,
            children: children
                .iter()
                .map(|c| rebase_draw(c, inst_base, media_base, draw_base, offset))
                .collect(),
        },
    }
}

fn rebase_draw_gradients(draw: &mut ResultDraw, offset: Affine64) {
    match draw {
        ResultDraw::Shape { paints, .. } => *paints = rebase_style(paints, offset),
        ResultDraw::Group { children, .. } => {
            for child in children.iter_mut() {
                rebase_draw_gradients(child, offset);
            }
        }
        ResultDraw::Image { .. } => {}
    }
}

fn source_outlines_stamp() -> ResultStamp {
    let empty: Arc<str> = Arc::from("");
    ResultStamp {
        mode: ResultMode::SourceOutlines,
        composer: empty.clone(),
        shaper: empty.clone(),
        unicode: empty,
        data_hash: None,
    }
}

fn rebase_style(style: &Arc<Style>, offset: Affine64) -> Arc<Style> {
    if offset.is_identity() {
        return Arc::clone(style);
    }
    let mut changed = false;
    let mut map_paint = |p: &Paint| -> Paint {
        match p {
            Paint::Gradient { gradient, unknown } if gradient.box_mode == GradientBox::Absolute => {
                let mut g = Gradient::clone(gradient);
                let tx = offset.compose(gradient.transform).canonical();
                if tx.validate().is_ok() {
                    g.transform = tx;
                    changed = true;
                }
                Paint::Gradient { gradient: Arc::new(g), unknown: unknown.clone() }
            }
            other => other.clone(),
        }
    };
    let entries: Vec<PaintEntry> = style
        .entries
        .iter()
        .map(|e| match e {
            PaintEntry::Fill(f) => PaintEntry::Fill(Fill { paint: map_paint(&f.paint), unknown: f.unknown.clone() }),
            PaintEntry::Stroke(s) => PaintEntry::Stroke(Stroke { paint: map_paint(&s.paint), ..s.clone() }),
            PaintEntry::Opaque(o) => PaintEntry::Opaque(o.clone()),
        })
        .collect();
    if changed { Arc::new(Style::new(entries)) } else { Arc::clone(style) }
}

fn promote_displaced_wrapped_runs(
    story: &mut Story,
    runs: &[WrappedFallbackRun],
    native_result: &TextResult,
) -> bool {
    if runs.len() < 2 || native_result.clusters.is_empty() {
        return false;
    }
    let is_vert = story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb;
    let has_same_line_pair = runs.windows(2).any(|w| {
        if is_vert {
            matches!((w[0].x, w[1].x), (Some(a), Some(b)) if (a - b).abs() <= 0.5)
                && w[1].y.is_some()
        } else {
            matches!((w[0].y, w[1].y), (Some(a), Some(b)) if (a - b).abs() <= 0.5)
                && w[1].x.is_some()
        }
    });
    if !has_same_line_pair {
        return false;
    }

    let text_str = story.text.as_ref();
    let para_dir_at = |byte_offset: usize| {
        let p_num = text_str
            .get(..byte_offset)
            .map_or(0, |s| s.bytes().filter(|&b| b == b'\n').count());
        let p_idx = story.para_rows.get(p_num).map_or(0, |&(p, _)| p as usize);
        story.paragraphs.get(p_idx).and_then(|p| p.direction)
    };

    let mut displaced = false;
    for w in runs.windows(2) {
        let same_line = if is_vert {
            matches!((w[0].x, w[1].x), (Some(a), Some(b)) if (a - b).abs() <= 0.5)
        } else {
            matches!((w[0].y, w[1].y), (Some(a), Some(b)) if (a - b).abs() <= 0.5)
        };
        if !same_line {
            continue;
        }
        let cur = &w[1];
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        let mut found = false;
        for cl in native_result.clusters.iter() {
            if cl.source.aux.is_some() {
                continue;
            }
            let cs = cl.source.base.start as usize;
            let ce = cl.source.base.end().unwrap_or(0) as usize;
            if cs >= cur.byte_start && ce <= cur.byte_end {
                found = true;
                if is_vert {
                    lo = lo.min(cl.origin[1]);
                    hi = hi.max(cl.origin[1] + cl.advance[1]);
                } else {
                    lo = lo.min(cl.origin[0]);
                    hi = hi.max(cl.origin[0] + cl.advance[0]);
                }
            }
        }
        if !found {
            displaced = true;
            break;
        }
        if is_vert {
            if let Some(target_y) = cur.y {
                let expected = match cur.anchor {
                    Some(PenAnchor::Center) => 0.5 * (lo + hi),
                    Some(PenAnchor::End) => hi,
                    Some(PenAnchor::Start) | None => lo,
                };
                if (target_y - expected).abs() > 0.75 {
                    displaced = true;
                    break;
                }
            }
        } else if let Some(target_x) = cur.x {
            let slice = text_str.get(cur.byte_start..cur.byte_end).unwrap_or("");
            let is_rtl = layer_text::analyze::paragraph_is_rtl(slice, para_dir_at(cur.byte_start));
            let expected = match cur.anchor {
                Some(PenAnchor::Center) => 0.5 * (lo + hi),
                Some(PenAnchor::End) => if is_rtl { lo } else { hi },
                Some(PenAnchor::Start) | None => if is_rtl { hi } else { lo },
            };
            if (target_x - expected).abs() > 0.75 {
                displaced = true;
                break;
            }
        }
    }

    if !displaced {
        return false;
    }

    let mut used_starts: std::collections::HashSet<usize> = story
        .spans
        .iter()
        .filter_map(|sp| matches!(sp.body, SpanBody::Pen(_)).then_some(sp.range.start as usize))
        .collect();
    let mut rebuilt: Vec<(TextRange, SpanBody)> = story
        .spans
        .iter()
        .map(|sp| (sp.range, sp.body.clone()))
        .collect();
    for run in runs {
        if run.x.is_none() && run.y.is_none() {
            continue;
        }
        let Some(ch) = text_str.get(run.byte_start..).and_then(|s| s.chars().next()) else {
            continue;
        };
        if !used_starts.insert(run.byte_start) {
            continue;
        }
        rebuilt.push((
            TextRange::new(run.byte_start as u64, ch.len_utf8() as u64),
            SpanBody::Pen(PenSpan {
                x: run.x.map(canon_f64),
                y: run.y.map(canon_f64),
                dx: None,
                dy: None,
                anchor: run.anchor,
            }),
        ));
    }
    rebuilt.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then_with(|| b.0.len.cmp(&a.0.len))
    });
    let spans: Vec<Span> = rebuilt
        .into_iter()
        .enumerate()
        .map(|(i, (range, body))| Span {
            mark: (i as u64) + 1,
            range,
            body,
        })
        .collect();
    story.next_mark = (!spans.is_empty()).then_some(spans.len() as u64 + 1);
    story.spans = spans.into();
    true
}

fn slice_plain_story(story: &Story, start: usize, end: usize) -> Option<Story> {
    let sub_text = story.text.get(start..end)?;
    if sub_text.is_empty() {
        return None;
    }
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for &(len, c_idx) in story.runs.iter() {
        let run_end = cursor + len as usize;
        let lo = start.max(cursor);
        let hi = end.min(run_end);
        if lo < hi {
            runs.push(((hi - lo) as u64, c_idx));
        }
        cursor = run_end;
    }
    if runs.is_empty() {
        runs.push((sub_text.len() as u64, 0));
    }
    let mut spans = Vec::new();
    let mut next_mark = 1u64;
    for sp in story.spans.iter() {
        if matches!(sp.body, SpanBody::Pen(_) | SpanBody::Fit(_)) {
            continue;
        }
        let s = sp.range.start as usize;
        let e = sp.range.end().unwrap_or(0) as usize;
        let lo = s.max(start);
        let hi = e.min(end);
        if lo < hi {
            let keep = match &sp.body {
                SpanBody::Pair(_) | SpanBody::Upright(_) | SpanBody::Reading(_) => {
                    s >= start && e <= end
                }
                SpanBody::Treatment(_) => true,
                SpanBody::Pen(_) | SpanBody::Fit(_) => false,
            };
            if keep {
                spans.push(Span {
                    mark: next_mark,
                    range: TextRange::new((lo - start) as u64, (hi - lo) as u64),
                    body: sp.body.clone(),
                });
                next_mark += 1;
            }
        }
    }
    let para_count = sub_text.bytes().filter(|&b| b == b'\n').count() + 1;
    let first_c = runs[0].1;
    let start_para_num = story
        .text
        .get(..start)
        .map_or(0, |s| s.bytes().filter(|&b| b == b'\n').count());
    let base_para = story
        .para_rows
        .get(start_para_num)
        .map_or(0, |&(p, _)| p);
    let para_rows: Vec<(u64, u64)> = (0..para_count).map(|_| (base_para, first_c)).collect();
    Some(Story {
        text: Arc::from(sub_text),
        fonts: story.fonts.clone(),
        chars: story.chars.clone(),
        paragraphs: story.paragraphs.clone(),
        runs: runs.into(),
        para_rows: para_rows.into(),
        spans: spans.into(),
        writing: story.writing,
        next_mark: (next_mark > 1).then_some(next_mark),
    })
}
