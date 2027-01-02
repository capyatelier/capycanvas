use super::*;
use super::effects::{PropertyControl, PropertyKind};
use super::text_layout_queue::TextEditMode;
use layer_core::{EffectValue, authored::OccurrenceHandle, authored::vector::{Cap, Fill, FillRule, InkStop, ItemId, Join, LiveShape, Paint, PaintEntry, PathItem, Position, ShapeKind, Stroke, Style, VectorObject, retained}};
use std::{collections::{BTreeSet, HashMap, HashSet}, sync::Arc};

const FILL: &str = "path_fill";
const FILL_COLOR: &str = "path_fill_color";
const OUTLINE: &str = "path_outline";
const OUTLINE_COLOR: &str = "path_outline_color";
const WIDTH: &str = "path_width";
const ENDS: &str = "path_ends";
const CORNERS: &str = "path_corners";
const MITER: &str = "path_miter_limit";
const OVERLAPS: &str = "path_overlaps";
const SHAPE_CORNER_RADIUS: &str = "path_corner_radius";
const SHAPE_CORNERS: &str = "path_shape_corners";
const SHAPE_POINTS: &str = "path_shape_points";
const SHAPE_INNER_RADIUS: &str = "path_inner_radius";
const KEYS: [&str; 13] = [
    FILL, FILL_COLOR, OUTLINE, OUTLINE_COLOR, WIDTH, ENDS, CORNERS, MITER, OVERLAPS,
    SHAPE_CORNER_RADIUS, SHAPE_CORNERS, SHAPE_POINTS, SHAPE_INNER_RADIUS,
];
const RULES: [FillRule; 2] = [FillRule::NonZero, FillRule::EvenOdd];
const CAPS: [Cap; 3] = [Cap::Butt, Cap::Round, Cap::Square];
const JOINS: [Join; 3] = [Join::Miter, Join::Round, Join::Bevel];

#[derive(Clone, Copy)]
pub(super) struct OutlineSpec {
    pub(super) toggle: &'static str,
    pub(super) color: &'static str,
    pub(super) width: &'static str,
    pub(super) ends: Option<&'static str>,
    pub(super) corners: &'static str,
    pub(super) miter: &'static str,
    pub(super) width_scale: f64,
}

const PATH_OUTLINE: OutlineSpec = OutlineSpec {
    toggle: OUTLINE, color: OUTLINE_COLOR, width: WIDTH, ends: Some(ENDS), corners: CORNERS, miter: MITER, width_scale: 1.0,
};

pub(super) fn outline_values(outline: Option<&Stroke>) -> [Option<EffectValue>; 6] {
    [
        Some(EffectValue::Toggle(outline.is_some())),
        outline.and_then(|s| s.paint.rgb()).map(EffectValue::Color),
        outline.map(|s| EffectValue::Number(s.width as f32)),
        outline.map(|s| EffectValue::Choice(CAPS.iter().position(|c| *c == s.cap).unwrap_or(0) as u32)),
        outline.map(|s| EffectValue::Choice(JOINS.iter().position(|j| *j == s.join).unwrap_or(0) as u32)),
        outline.map(|s| EffectValue::Number(s.miter_limit as f32)),
    ]
}

pub(super) fn push_outline_controls(
    out: &mut Vec<PropertyControl>,
    stroke: Option<&Stroke>,
    mixed: [bool; 6],
    toggle_on: bool,
    spec: OutlineSpec,
    section_layer: Option<(&str, u64)>,
    l: &Localizer,
) {
    let mut push = |key: &str, label: MessageId, is_mixed: bool, kind: PropertyKind, value: EffectValue| {
        let mut control = PropertyControl::new(key, &super::text_letter_properties::mixed_label(label, is_mixed, l), kind, value.clone(), value);
        if let Some((section, layer)) = section_layer {
            control.section = Some(section.to_string());
            if matches!(control.kind, PropertyKind::Color { .. }) {
                control.color_action = Some(UiAction::Effect { action: EffectAction::UseCurrentColor { layer, key: key.into() } });
            }
        }
        out.push(control);
    };
    push(spec.toggle, MessageId::RESOURCES_PATH_OUTLINE, mixed[0], PropertyKind::Toggle, EffectValue::Toggle(toggle_on));
    let Some(stroke) = stroke else { return };
    if let Some(color) = stroke.paint.rgb() {
        push(spec.color, MessageId::RESOURCES_PATH_OUTLINE_COLOR, mixed[1], PropertyKind::Color { opaque: false }, EffectValue::Color(color));
    }
    push(spec.width, MessageId::RESOURCES_PATH_WIDTH, mixed[2], PropertyKind::Number { numeric: crate::NumericControl { min: 0.1, max: 4096., ..crate::NumericControl::outline_width() } }, EffectValue::Number((stroke.width * spec.width_scale) as f32));
    if let Some(ends_key) = spec.ends {
        let ends = [MessageId::RESOURCES_PATH_ENDS_FLAT, MessageId::RESOURCES_PATH_ENDS_ROUND, MessageId::RESOURCES_PATH_ENDS_SQUARE].map(|id| l.text(id)).into();
        push(ends_key, MessageId::RESOURCES_PATH_ENDS, mixed[3], PropertyKind::Choice { options: ends }, EffectValue::Choice(CAPS.iter().position(|cap| *cap == stroke.cap).unwrap_or(0) as u32));
    }
    let corners = [MessageId::RESOURCES_PATH_CORNERS_SHARP, MessageId::RESOURCES_PATH_CORNERS_ROUND, MessageId::RESOURCES_PATH_CORNERS_BEVELED].map(|id| l.text(id)).into();
    push(spec.corners, MessageId::RESOURCES_PATH_CORNERS, mixed[4], PropertyKind::Choice { options: corners }, EffectValue::Choice(JOINS.iter().position(|join| *join == stroke.join).unwrap_or(0) as u32));
    if stroke.join == Join::Miter {
        push(spec.miter, MessageId::RESOURCES_PATH_MITER_LIMIT, mixed[5], PropertyKind::Number { numeric: crate::NumericControl { mapping: crate::NumericMapping::Log, ..crate::NumericControl::number(1., 20., 0.5, 1) } }, EffectValue::Number(stroke.miter_limit as f32));
    }
}

pub(super) fn edit_stroke_property(stroke: &mut Stroke, key: &str, value: &EffectValue, spec: OutlineSpec) -> Option<()> {
    match (key, value) {
        (k, EffectValue::Color(color)) if k == spec.color => stroke.paint = Paint::color(*color),
        (k, EffectValue::Number(width)) if k == spec.width && width.is_finite() && *width > 0. => stroke.width = f64::from(*width) / spec.width_scale,
        (k, EffectValue::Choice(index)) if spec.ends == Some(k) => stroke.cap = *CAPS.get(*index as usize)?,
        (k, EffectValue::Choice(index)) if k == spec.corners => stroke.join = *JOINS.get(*index as usize)?,
        (k, EffectValue::Number(limit)) if k == spec.miter && limit.is_finite() && *limit >= 1. => stroke.miter_limit = f64::from(*limit),
        _ => return None,
    }
    Some(())
}

pub(super) fn is_path_property(key: &str) -> bool { key.starts_with("path_") }

fn values(style: &Style, fill_rule: FillRule) -> [Option<EffectValue>; 9] {
    let fill = style.entries.iter().find_map(|entry| if let PaintEntry::Fill(fill) = entry { Some(fill) } else { None });
    let [o0, o1, o2, o3, o4, o5] = outline_values(style.strokes().last());
    [
        Some(EffectValue::Toggle(fill.is_some())),
        fill.and_then(|fill| fill.paint.rgb()).map(EffectValue::Color),
        o0, o1, o2, o3, o4, o5,
        Some(EffectValue::Choice(RULES.iter().position(|rule| *rule == fill_rule).unwrap_or(0) as u32)),
    ]
}

fn shape_same_variant(a: ShapeKind, b: ShapeKind) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PathStyles { style: Arc<Style>, fill_rule: FillRule, shape: Option<ShapeKind>, mixed: [bool; 13] }
impl PathStyles {
    pub(super) fn of<'a>(mut paths: impl Iterator<Item = &'a PathItem>) -> Option<Self> {
        let path = paths.next()?;
        let front = values(&path.style, path.fill_rule);
        let mut mixed = [false; 13];
        let mut shape = path.shape.as_deref().map(|s| s.kind);
        if let Some(ShapeKind::Rectangle { radii }) = shape {
            mixed[9] = radii.iter().any(|r| (*r - radii[0]).abs() > 1e-6);
        }
        let mut seen = HashSet::from([Arc::as_ptr(&path.style)]);
        for other in paths {
            mixed[8] |= other.fill_rule != path.fill_rule;
            shape = match (shape, other.shape.as_deref().map(|s| s.kind)) {
                (Some(a), Some(b)) if shape_same_variant(a, b) => {
                    match (a, b) {
                        (ShapeKind::Rectangle { radii: ra }, ShapeKind::Rectangle { radii: rb }) => {
                            mixed[9] |= rb.iter().any(|r| (*r - ra[0]).abs() > 1e-6);
                        }
                        (ShapeKind::Polygon { corners: ca }, ShapeKind::Polygon { corners: cb }) => {
                            mixed[10] |= ca != cb;
                        }
                        (ShapeKind::Star { points: pa, inner: ia }, ShapeKind::Star { points: pb, inner: ib }) => {
                            mixed[11] |= pa != pb;
                            mixed[12] |= (ia - ib).abs() > 1e-6;
                        }
                        _ => {}
                    }
                    Some(a)
                }
                _ => None,
            };
            if mixed[..8].iter().all(|&flag| flag) || !seen.insert(Arc::as_ptr(&other.style)) { continue; }
            for (flag, (a, b)) in mixed.iter_mut().zip(front.iter().zip(values(&other.style, other.fill_rule))).take(8) { *flag |= *a != b; }
        }
        Some(Self { style: path.style.clone(), fill_rule: path.fill_rule, shape, mixed })
    }
    pub(super) fn outline_width(&self) -> Option<f32> {
        self.style.strokes().last().map(|stroke| stroke.width as f32)
    }
}

pub(super) fn controls(paths: &PathStyles, l: &Localizer) -> Vec<PropertyControl> {
    let PathStyles { style, fill_rule, shape, mixed } = paths;
    let fill = style.entries.iter().find_map(|entry| if let PaintEntry::Fill(fill) = entry { fill.paint.rgb() } else { None });
    let outline = style.strokes().last();
    let unchanged = |key: &str, label: MessageId, kind: PropertyKind, value: EffectValue| {
        let at = KEYS.iter().position(|k| *k == key).unwrap();
        PropertyControl::new(key, &super::text_letter_properties::mixed_label(label, mixed[at], l), kind, value.clone(), value)
    };
    let mut controls = vec![unchanged(FILL, MessageId::RESOURCES_PATH_FILL, PropertyKind::Toggle, EffectValue::Toggle(fill.is_some()))];
    controls.extend(fill.map(|color| unchanged(FILL_COLOR, MessageId::RESOURCES_PATH_FILL_COLOR, PropertyKind::Color { opaque: false }, EffectValue::Color(color))));
    if fill.is_some() {
        let rules = [MessageId::RESOURCES_PATH_OVERLAPS_FILLED, MessageId::RESOURCES_PATH_OVERLAPS_HOLES].map(|id| l.text(id)).into();
        controls.push(unchanged(OVERLAPS, MessageId::RESOURCES_PATH_OVERLAPS, PropertyKind::Choice { options: rules }, EffectValue::Choice(RULES.iter().position(|rule| rule == fill_rule).unwrap_or(0) as u32)));
    }
    push_outline_controls(&mut controls, outline, [mixed[2], mixed[3], mixed[4], mixed[5], mixed[6], mixed[7]], outline.is_some(), PATH_OUTLINE, None, l);
    match shape {
        Some(ShapeKind::Rectangle { radii }) => {
            controls.push(unchanged(
                SHAPE_CORNER_RADIUS,
                MessageId::TOOL_CONTROL_CORNER_RADIUS,
                PropertyKind::Number { numeric: crate::session::figures::FigureOptions::corner_radius_control() },
                EffectValue::Number(radii[0] as f32),
            ));
        }
        Some(ShapeKind::Polygon { corners }) => {
            controls.push(unchanged(
                SHAPE_CORNERS,
                MessageId::TOOL_CONTROL_CORNERS,
                PropertyKind::Number { numeric: crate::session::figures::FigureOptions::corner_count_control() },
                EffectValue::Number(*corners as f32),
            ));
        }
        Some(ShapeKind::Star { points, inner }) => {
            controls.push(unchanged(
                SHAPE_POINTS,
                MessageId::TOOL_CONTROL_POINTS,
                PropertyKind::Number { numeric: crate::session::figures::FigureOptions::corner_count_control() },
                EffectValue::Number(*points as f32),
            ));
            controls.push(unchanged(
                SHAPE_INNER_RADIUS,
                MessageId::TOOL_CONTROL_INNER_RADIUS,
                PropertyKind::Number { numeric: crate::NumericControl { min: 0.05, soft_min: 0.05, ..crate::NumericControl::percent() } },
                EffectValue::Number(*inner as f32),
            ));
        }
        _ => {}
    }
    controls
}

fn reshaped(shape: &LiveShape, key: &str, value: &EffectValue) -> Option<LiveShape> {
    let EffectValue::Number(number) = *value else { return None };
    if !number.is_finite() { return None; }
    let kind = match (shape.kind, key) {
        (ShapeKind::Rectangle { .. }, SHAPE_CORNER_RADIUS) if number >= 0. => {
            ShapeKind::Rectangle { radii: [f64::from(number); 4] }
        }
        (ShapeKind::Polygon { .. }, SHAPE_CORNERS) if number >= 3. => {
            ShapeKind::Polygon { corners: number.round().clamp(3., 100.) as u32 }
        }
        (ShapeKind::Star { inner, .. }, SHAPE_POINTS) if number >= 3. => {
            ShapeKind::Star { points: number.round().clamp(3., 100.) as u32, inner }
        }
        (ShapeKind::Star { points, .. }, SHAPE_INNER_RADIUS) if (0.05..=1.).contains(&number) => {
            ShapeKind::Star { points, inner: f64::from(number) }
        }
        _ => return None,
    };
    let updated = LiveShape { kind, ..*shape };
    (updated != *shape && updated.kind.valid()).then_some(updated)
}

fn assign_stroke_paint(stroke: &mut Stroke, paint: &Paint, segments: usize) -> Result<(), &'static str> {
    let (Some(ip), Paint::Color { color, .. }) = (stroke.ink_profile.as_deref(), paint) else { stroke.paint = paint.clone(); return Ok(()); };
    let rgba = color.linear_in(color.space).map_err(|_| "Ink color exceeds supported color range")?;
    let stops: Vec<_> = ip.stops().iter().map(|s| InkStop { rgba, ..*s }).collect();
    let base_changed = !matches!(&stroke.paint, Paint::Color { color: cur, .. } if cur == color);
    if !base_changed && stops == ip.stops() { return stroke.set_ink(stops, segments); }
    if let Paint::Color { color: cur, unknown } = &mut stroke.paint { if base_changed { (*cur, *unknown) = (*color, retained(unknown, true)); } } else { stroke.paint = paint.clone(); }
    let had = stroke.ink_profile.as_ref().map(Arc::as_ptr);
    stroke.set_ink(stops, segments)?;
    if base_changed && stroke.ink_profile.as_ref().map(Arc::as_ptr) == had { stroke.unknown = retained(&stroke.unknown, true); }
    Ok(())
}

fn cached_style(styles: &mut HashMap<usize, (Option<Arc<Style>>, usize)>, path: &PathItem, mut edit: impl FnMut(&Style, usize) -> Result<Option<Style>, &'static str>) -> Result<Option<Arc<Style>>, &'static str> {
    let (key, segs) = (Arc::as_ptr(&path.style) as usize, path.geometry.segment_count());
    if let Some((cached, checked)) = styles.get(&key) {
        if segs < *checked && path.style.strokes().any(|s| s.ink_profile.is_some()) { edit(&path.style, segs)?; }
        return Ok(cached.clone());
    }
    let edited = edit(&path.style, segs)?.map(Arc::new);
    styles.insert(key, (edited.clone(), segs));
    Ok(edited)
}

fn restyled(style: &Style, key: &str, value: &EffectValue, defaults: (&Paint, &Paint, f64), segments: usize) -> Result<Option<Style>, &'static str> {
    let (fill_paint, outline_paint, width) = defaults;
    let mut entries = style.entries.to_vec();
    let first_fill = entries.iter().position(|entry| matches!(entry, PaintEntry::Fill(_)));
    let last_stroke = entries.iter().rposition(|entry| matches!(entry, PaintEntry::Stroke(_)));
    let new_fill = |paint: Paint| PaintEntry::Fill(Fill { paint, unknown: None });
    let new_stroke = |paint: Paint| PaintEntry::Stroke(Stroke::new(paint, width));
    match (key, value) {
        (FILL, EffectValue::Toggle(true)) if first_fill.is_none() => entries.insert(0, new_fill(fill_paint.clone())),
        (FILL, EffectValue::Toggle(false)) => entries.retain(|entry| !matches!(entry, PaintEntry::Fill(_))),
        (FILL_COLOR, EffectValue::Color(color)) => match first_fill {
            Some(at) => if let PaintEntry::Fill(fill) = &mut entries[at] { fill.paint = Paint::color(*color); },
            None => entries.insert(0, new_fill(Paint::color(*color))),
        },
        (OUTLINE, EffectValue::Toggle(true)) if last_stroke.is_none() => entries.push(new_stroke(outline_paint.clone())),
        (OUTLINE, EffectValue::Toggle(false)) => entries.retain(|entry| !matches!(entry, PaintEntry::Stroke(_))),
        (OUTLINE_COLOR, EffectValue::Color(color)) => match last_stroke {
            Some(at) => if let PaintEntry::Stroke(stroke) = &mut entries[at] { assign_stroke_paint(stroke, &Paint::color(*color), segments)?; },
            None => entries.push(new_stroke(Paint::color(*color))),
        },
        (WIDTH | ENDS | CORNERS | MITER, _) => {
            let Some(PaintEntry::Stroke(stroke)) = last_stroke.and_then(|at| entries.get_mut(at)) else { return Ok(None) };
            if edit_stroke_property(stroke, key, value, PATH_OUTLINE).is_none() { return Ok(None); }
        }
        _ => return Ok(None),
    }
    let edited = Style::new(entries);
    Ok((edited != *style).then_some(edited))
}

fn recolored_style(style: &Style, fg: &Paint, bg: &Paint, fg_changed: bool, bg_changed: bool, segments: usize) -> Result<Option<Style>, &'static str> {
    if !fg_changed && !bg_changed { return Ok(None); }
    let mut entries = style.entries.to_vec();
    let first_fill = entries.iter().position(|entry| matches!(entry, PaintEntry::Fill(_)));
    let last_stroke = entries.iter().rposition(|entry| matches!(entry, PaintEntry::Stroke(_)));
    let single = if fg_changed { fg } else { bg };
    match (first_fill, last_stroke) {
        (None, Some(at)) => {
            if let PaintEntry::Stroke(stroke) = &mut entries[at] { assign_stroke_paint(stroke, single, segments)?; }
        }
        (Some(at), None) => {
            if let PaintEntry::Fill(fill) = &mut entries[at] { fill.paint = single.clone(); }
        }
        (Some(fill_at), Some(stroke_at)) => {
            if fg_changed && let PaintEntry::Stroke(stroke) = &mut entries[stroke_at] { assign_stroke_paint(stroke, fg, segments)?; }
            if bg_changed && let PaintEntry::Fill(fill) = &mut entries[fill_at] { fill.paint = bg.clone(); }
        }
        (None, None) => return Ok(None),
    }
    let edited = Style::new(entries);
    Ok((edited != *style).then_some(edited))
}

fn resized_style(style: &Style, width: f64) -> Option<Style> {
    if !width.is_finite() || width <= 0. { return None; }
    let mut entries = style.entries.to_vec();
    let last_stroke = entries.iter().rposition(|entry| matches!(entry, PaintEntry::Stroke(_)))?;
    let PaintEntry::Stroke(stroke) = &mut entries[last_stroke] else { return None };
    if (stroke.width - width).abs() <= 1e-6 { return None; }
    stroke.width = width;
    Some(Style::new(entries))
}

#[derive(Clone, Copy)]
pub(super) struct VectorColorSnapshot {
    pub(super) picked: Option<ColorSlot>,
    fg: layer_core::color::RgbColor,
    bg: layer_core::color::RgbColor,
    space: layer_core::color::RgbSpace,
    depth: layer_core::color::SampleDepth,
    epoch: u64,
    revision: u64,
    scrubbing: bool,
}

pub(super) struct VectorRestyleScrub {
    layer: OccurrenceHandle,
    items: Arc<BTreeSet<ItemId>>,
    original: VectorObject,
    positions: Vec<Position>,
    latest: Option<Vec<(Position, PathItem)>>,
    pub(super) width: Option<f32>,
    pub(super) gesture_id: u64,
    fg_changed: bool,
    bg_changed: bool,
    with_texts: bool,
    last_colors: Option<(layer_core::color::RgbColor, layer_core::color::RgbColor)>,
}

impl VectorRestyleScrub {
    pub(super) fn recolors_texts(&self) -> bool { self.with_texts }
    pub(super) fn has_changes(&self, document: &layer_core::Document) -> bool {
        if document.is_locked(self.layer) { return false; }
        let Some(current) = document.scene().vector_layer(self.layer) else { return false; };
        if !current.same_root(&self.original) { return false; }
        self.with_texts || self.latest.as_ref().is_some_and(|changes| !changes.is_empty())
    }
    fn new(layer: OccurrenceHandle, items: Arc<BTreeSet<ItemId>>, original: VectorObject) -> Self {
        let positions = original.selected_paths(&items).into_iter().map(|(position, _)| position).collect();
        Self { layer, items, original, positions, latest: None, width: None, gesture_id: 0, fg_changed: false, bg_changed: false, with_texts: false, last_colors: None }
    }
    fn apply(&mut self, mut transform: impl FnMut(&Style, usize) -> Result<Option<Style>, &'static str>) -> Result<Arc<[PathItem]>, String> {
        let mut styles = HashMap::new();
        let mut preview = Vec::with_capacity(self.positions.len());
        let mut changes = Vec::new();
        for &position in &self.positions {
            let Some(path) = self.original.record(position).and_then(layer_core::authored::vector::Record::path) else { continue };
            if let Some(style) = cached_style(&mut styles, path, &mut transform).map_err(str::to_string)? {
                let edited = path.with_style(style);
                edited.validate().map_err(str::to_string)?;
                preview.push(edited.clone());
                changes.push((position, edited));
            } else {
                preview.push(path.clone());
            }
        }
        self.latest = Some(changes);
        Ok(preview.into())
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn picked_slot(&self, action: &UiAction) -> Option<ColorSlot> {
        match action {
            _ if self.selection_masks.target().is_some() => None,
            UiAction::Color { action: ColorAction::SetSlot { slot, .. } | ColorAction::SetSlotIntensity { slot, .. } } => Some(*slot),
            UiAction::Color { action: ColorAction::Definition { .. } | ColorAction::QuickColor { .. } | ColorAction::PickWheel { .. } | ColorAction::Library { action: ColorLibraryAction::Use { .. } } } => Some(self.state.colors.slot),
            _ => None,
        }
    }
    pub(super) fn vector_color_snapshot(&self, picked: Option<ColorSlot>) -> VectorColorSnapshot {
        VectorColorSnapshot {
            picked,
            fg: self.state.colors.foreground,
            bg: self.state.colors.background,
            space: self.state.colors.rgb_space(),
            depth: self.state.colors.hdr_depth(),
            epoch: self.state.document_file.epoch,
            revision: self.engine.document().revision,
            scrubbing: self.vector_moves.color_scrub.is_some(),
        }
    }
    pub(super) fn restyling_vector_paths(&self) -> Option<(OccurrenceHandle, Arc<BTreeSet<ItemId>>)> {
        let layer = self.editing_vector_layer()?;
        let tool = if self.layer_interaction.tool.picks_color() {
            self.interaction.hold_base.map(|choice| choice.canvas).unwrap_or(self.layer_interaction.tool)
        } else {
            self.finger_object_tool()
        };
        if !matches!(tool, LayerCanvasTool::Move | LayerCanvasTool::EditPoints)
            || self.engine.document().is_locked(layer)
        {
            return None;
        }
        let selection = self.selected_vector_items().filter(|s| s.layer == layer)?;
        Some((layer, selection.items.clone()))
    }
    pub(super) fn selected_vector_outline_width(&self) -> Option<f32> {
        if self.finger.object.is_some() { return None; }
        self.restyling_vector_paths()?;
        if let Some(width) = self.vector_moves.width_scrub.as_ref().and_then(|s| s.width) {
            return Some(width);
        }
        self.path_styles()?.outline_width()
    }
    fn selected_vector_has_outline(&self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>) -> bool {
        self.engine.document().scene().vector_layer(layer)
            .is_some_and(|object| object.selected_paths(items).into_iter().any(|(_, path)| path.style.strokes().next().is_some()))
    }
    pub(super) fn begin_vector_color_scrub(&mut self) {
        self.cancel_vector_color_scrub();
        self.vector_moves.color_scrub = self.selected_restyle();
    }
    fn selected_restyle(&self) -> Option<VectorRestyleScrub> {
        let (layer, items) = self.restyling_vector_paths()?;
        Some(VectorRestyleScrub::new(layer, items, self.engine.document().scene().vector_layer(layer)?.clone()))
    }
    pub(super) fn recolors_texts(&self) -> bool {
        self.restyling_vector_paths().is_some_and(|(layer, items)| items.iter().any(|item| self.is_text(layer, *item)))
    }
    pub(super) fn commit_vector_color_scrub(&mut self) -> Result<bool, String> {
        let Some(scrub) = self.vector_moves.color_scrub.take() else { return Ok(false) };
        if scrub.with_texts { return self.commit_pending_text_edit(); }
        self.end_path_preview();
        self.commit_vector_restyle(scrub)
    }
    pub(super) fn cancel_vector_color_scrub(&mut self) -> bool {
        let Some(scrub) = self.vector_moves.color_scrub.take() else { return false };
        if scrub.with_texts { self.cancel_pending_text_edit(); }
        self.end_path_preview();
        true
    }
    pub(super) fn begin_vector_width_scrub(&mut self, gesture_id: u64) {
        self.cancel_vector_width_scrub();
        let Some(mut scrub) = self.selected_restyle() else { return };
        if !self.selected_vector_has_outline(scrub.layer, &scrub.items) { return; }
        scrub.gesture_id = gesture_id;
        self.vector_moves.width_scrub = Some(scrub);
    }
    pub(super) fn commit_vector_width_scrub(&mut self) -> Result<bool, String> {
        let Some(scrub) = self.vector_moves.width_scrub.take() else { return Ok(false) };
        self.end_path_preview();
        let committed = self.commit_vector_restyle(scrub)?;
        self.refresh_file_state();
        self.refresh_tools();
        Ok(committed)
    }
    pub(super) fn cancel_vector_width_scrub(&mut self) -> bool {
        let Some(_) = self.vector_moves.width_scrub.take() else { return false };
        self.end_path_preview();
        self.refresh_file_state();
        self.refresh_tools();
        true
    }
    pub(super) fn cancel_vector_width_scrub_for(&mut self, gesture_id: u64) -> bool {
        if !self.vector_moves.width_scrub.as_ref().is_some_and(|s| s.gesture_id == gesture_id) {
            return false;
        }
        self.cancel_vector_width_scrub()
    }
    fn commit_vector_restyle(&mut self, scrub: VectorRestyleScrub) -> Result<bool, String> {
        let Some(changes) = scrub.latest.filter(|changes| !changes.is_empty()) else { return Ok(false) };
        let document = self.engine.document();
        if document.is_locked(scrub.layer) { return Ok(false); }
        let Some(current) = document.scene().vector_layer(scrub.layer) else { return Ok(false) };
        if !current.same_root(&scrub.original) { return Ok(false); }
        let updated = scrub.original.with_paths(changes).map_err(str::to_string)?;
        if updated == scrub.original { return Ok(false); }
        let edit = document.vector_object_edit(scrub.layer, updated).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        self.refresh_document();
        self.refresh_commands();
        Ok(true)
    }
    fn recolor_texts(&mut self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>, paths: Arc<[PathItem]>, mode: TextEditMode) -> Result<bool, String> {
        let Some(texts) = self.recolored_texts(layer, items) else { return Ok(false) };
        self.end_path_preview();
        self.queue_text_edits_with_paths(layer, texts, paths, mode)?;
        Ok(true)
    }
    pub(super) fn recolor_selected_vector_paths(&mut self, before: VectorColorSnapshot) -> Result<(u32, bool), String> {
        let fg_changed = self.state.colors.foreground != before.fg || before.picked == Some(ColorSlot::Foreground);
        let bg_changed = self.state.colors.background != before.bg || before.picked == Some(ColorSlot::Background);
        if (!fg_changed && !bg_changed)
            || self.state.document_file.epoch != before.epoch
            || self.engine.document().revision != before.revision
            || self.state.colors.rgb_space() != before.space
            || self.state.colors.hdr_depth() != before.depth
            || (before.scrubbing && self.vector_moves.color_scrub.is_none())
        {
            return Ok((0, false));
        }
        if self.typing.open() {
            if fg_changed { self.recolor_text()?; }
            return Ok((0, fg_changed));
        }
        let Some((layer, items)) = self.restyling_vector_paths() else { return Ok((0, false)) };
        let fg = Paint::color(self.state.colors.foreground);
        let bg = Paint::color(self.state.colors.background);
        let scrubbing = self.vector_moves.color_scrub.as_ref()
            .is_some_and(|s| s.layer == layer && s.items == items);
        if scrubbing {
            let colors_now = (self.state.colors.foreground, self.state.colors.background);
            let scrub = self.vector_moves.color_scrub.as_mut().unwrap();
            if scrub.last_colors == Some(colors_now) {
                return Ok((0, false));
            }
            let (use_fg, use_bg, texts_shown) = (scrub.fg_changed || fg_changed, scrub.bg_changed || bg_changed, scrub.with_texts);
            let preview = scrub.apply(|style, segs| recolored_style(style, &fg, &bg, use_fg, use_bg, segs))?;
            (scrub.last_colors, scrub.fg_changed, scrub.bg_changed) = (Some(colors_now), use_fg, use_bg);
            if use_fg && self.recolors_texts() {
                if !texts_shown { self.settle_pending_text_edit()?; }
                if self.recolor_texts(layer, &items, preview.clone(), TextEditMode::Preview)? {
                    if let Some(scrub) = &mut self.vector_moves.color_scrub { scrub.with_texts = true; }
                    let doc = if self.refresh_file_modified() { regions::DOCUMENT } else { 0 };
                    return Ok((doc, true));
                }
            }
            self.preview_vector_paths(layer, items, preview);
            let doc = if self.refresh_file_modified() { regions::DOCUMENT } else { 0 };
            return Ok((doc, true));
        }
        let Some(mut restyle) = self.selected_restyle() else { return Ok((0, false)) };
        let paths = restyle.apply(|style, segs| recolored_style(style, &fg, &bg, fg_changed, bg_changed, segs))?;
        let committed = fg_changed && self.recolor_texts(layer, &items, paths, TextEditMode::Commit)? || self.commit_vector_restyle(restyle)?;
        Ok((if committed { regions::DOCUMENT } else { 0 }, committed))
    }
    pub(super) fn edit_selected_vector_width(&mut self, value: Option<f32>, phase: Option<ContactPhase>, gesture_id: u64) -> Result<Option<(u32, bool)>, String> {
        if self.selected_vector_outline_width().is_none() && self.vector_moves.width_scrub.is_none() {
            return Ok(None);
        }
        let mut doc_changed = false;
        match phase {
            Some(ContactPhase::Down) => self.begin_vector_width_scrub(gesture_id),
            Some(ContactPhase::Cancel) => {
                let cancelled = if gesture_id == 0 {
                    self.cancel_vector_width_scrub()
                } else {
                    self.cancel_vector_width_scrub_for(gesture_id)
                };
                return Ok(Some((regions::BRUSH | if cancelled { regions::DOCUMENT } else { 0 }, cancelled)));
            }
            Some(ContactPhase::Move | ContactPhase::Up) if gesture_id != 0 => {
                if self.vector_moves.width_scrub.as_ref().is_some_and(|s| s.gesture_id != 0 && s.gesture_id != gesture_id) {
                    return Ok(Some((0, false)));
                }
            }
            Some(ContactPhase::Move | ContactPhase::Up) | None => {}
        }
        if let Some(value) = value {
            NumericControl::outline_width()
                .validate(value, MessageId::RESOURCES_PATH_WIDTH)
                .map_err(|reason| reason.message(&self.state.localization))?;
            doc_changed |= self.set_selected_vector_outline_width(value)?;
        }
        if phase == Some(ContactPhase::Up) {
            doc_changed |= self.commit_vector_width_scrub()?;
        }
        let wake = doc_changed || value.is_some();
        Ok(Some((regions::BRUSH | if doc_changed { regions::DOCUMENT } else { 0 }, wake)))
    }
    fn set_selected_vector_outline_width(&mut self, value: f32) -> Result<bool, String> {
        let Some((layer, items)) = self.restyling_vector_paths() else { return Ok(false) };
        let width = f64::from(value);
        let scrubbing = self.vector_moves.width_scrub.as_ref()
            .is_some_and(|s| s.layer == layer && s.items == items);
        if scrubbing {
            let scrub = self.vector_moves.width_scrub.as_mut().unwrap();
            scrub.width = Some(value);
            let preview = scrub.apply(|style, _| Ok(resized_style(style, width)))?;
            self.preview_vector_paths(layer, items, preview);
            let doc = self.refresh_file_modified();
            self.refresh_tools();
            return Ok(doc);
        }
        let Some(mut restyle) = self.selected_restyle() else { return Ok(false) };
        restyle.apply(|style, _| Ok(resized_style(style, width)))?;
        let committed = self.commit_vector_restyle(restyle)?;
        self.refresh_tools();
        Ok(committed)
    }
    pub(super) fn set_path_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Result<(), String> {
        let document = self.engine.document();
        if document.is_locked(layer) { return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_LAYER_LOCKED).to_string()); }
        let selection = document.working.vector_items.clone().filter(|selection| selection.layer == layer).ok_or("Select paths first")?;
        let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let defaults = (Paint::color(self.state.colors.background), Paint::color(self.state.colors.foreground), f64::from(self.vector_figure_width()));
        let rule = match (key, value) { (OVERLAPS, EffectValue::Choice(index)) => Some(*RULES.get(*index as usize).ok_or("Unknown choice")?), (OVERLAPS, _) => return Err("Unknown choice".into()), _ => None };
        let shape_key = matches!(key, SHAPE_CORNER_RADIUS | SHAPE_CORNERS | SHAPE_POINTS | SHAPE_INNER_RADIUS);
        let mut styles = HashMap::new();
        let mut restyle = |path: &PathItem| -> Result<Option<PathItem>, &'static str> {
            if let Some(rule) = rule { return Ok((path.fill_rule != rule).then(|| PathItem { fill_rule: rule, ..path.clone() })); }
            if shape_key {
                let Some(updated) = path.shape.as_deref().and_then(|s| reshaped(s, key, value)) else { return Ok(None) };
                return Ok(Some(path.with_shape(updated)?));
            }
            let edited = cached_style(&mut styles, path, |s, segs| restyled(s, key, value, (&defaults.0, &defaults.1, defaults.2), segs))?.map(|style| path.with_style(style));
            if let Some(p) = &edited { p.validate()?; }
            Ok(edited)
        };
        if let Some(gesture) = &self.effect_gesture {
            let paths: Vec<_> = gesture.paths.iter().filter_map(|position| object.record(*position)?.path()).map(|path| restyle(path).map(|e| e.unwrap_or_else(|| path.clone()))).collect::<Result<_, _>>().map_err(str::to_string)?;
            self.preview_vector_paths(layer, selection.items, paths.into());
            return Ok(());
        }
        let changes: Vec<_> = object.selected_paths(&selection.items).into_iter().filter_map(|(position, path)| restyle(path).transpose().map(|r| r.map(|path| (position, path)))).collect::<Result<_, _>>().map_err(str::to_string)?;
        if changes.is_empty() { return Ok(()); }
        let edit = document.vector_object_edit(layer, object.with_paths(changes).map_err(str::to_string)?).map_err(|e| e.to_string())?;
        self.layer_edit(edit)
    }
    pub(super) fn preview_vector_paths(&mut self, owner: OccurrenceHandle, items: Arc<BTreeSet<ItemId>>, paths: Arc<[PathItem]>) {
        self.discard_item_trial();
        self.show_path_preview(owner, items, paths);
    }
    pub(super) fn end_path_preview(&mut self) {
        self.discard_item_trial();
        self.clear_path_preview();
    }
    pub(super) fn show_path_preview(&mut self, owner: OccurrenceHandle, items: Arc<BTreeSet<ItemId>>, paths: Arc<[PathItem]>) {
        let backend = self.engine.backend_mut();
        backend.set_vector_motion(Some(layer_render::VectorMotion { owner, items, transform: layer_core::authored::Affine64([1., 0., 0., 1., 0., 0.]) }));
        backend.set_vector_motion_paths(Some(paths));
    }
    pub(super) fn clear_path_preview(&mut self) {
        let backend = self.engine.backend_mut();
        backend.set_vector_motion_paths(None);
        backend.set_vector_motion(None);
    }
}
