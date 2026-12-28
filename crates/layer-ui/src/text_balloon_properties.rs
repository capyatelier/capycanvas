use super::*;
use super::effects::{PropertyControl, PropertyKind};
use super::text_balloon::{
    BalloonFitChoice, BalloonShape, MAX_BALLOON_PX, baked_body_frame, balloon_for_text,
    default_corner_px, default_flow_px, default_margin_px,
    linked_text_for_body, story_em,
};
use super::text_layout_queue::{BalloonPendingEdit, TextEditMode};
use layer_core::{
    EffectValue,
    authored::{
        OccurrenceHandle,
        text::{
            BalloonBodyKind, BalloonRecipe, BalloonTailKind, BlockAlign, Exclusion, Frame,
            FrameKind, LineBreaks, Padding, TextState, WritingMode, canon_f64,
        },
        vector::{ItemId, Record},
    },
};
use std::sync::Arc;

pub(super) const BALLOON_PROP_MARGIN_MODE: &str = "balloon_margin_mode";
pub(super) const BALLOON_PROP_MARGIN_ALL: &str = "balloon_margin_all";
pub(super) const BALLOON_PROP_MARGIN_TOP: &str = "balloon_margin_top";
pub(super) const BALLOON_PROP_MARGIN_RIGHT: &str = "balloon_margin_right";
pub(super) const BALLOON_PROP_MARGIN_BOTTOM: &str = "balloon_margin_bottom";
pub(super) const BALLOON_PROP_MARGIN_LEFT: &str = "balloon_margin_left";
pub(super) const BALLOON_PROP_SIZE: &str = "balloon_size";
pub(super) const BALLOON_PROP_LINES: &str = "balloon_lines";
pub(super) const BALLOON_PROP_WORDS: &str = "balloon_words";
pub(super) const BALLOON_PROP_BODY_SHAPE: &str = "balloon_body_shape";
pub(super) const BALLOON_PROP_CORNER_RADIUS: &str = "balloon_corner_radius";
pub(super) const BALLOON_PROP_PATTERN_COUNT: &str = "balloon_pattern_count";
pub(super) const BALLOON_PROP_PATTERN_DEPTH: &str = "balloon_pattern_depth";
pub(super) const BALLOON_PROP_TAIL_KIND: &str = "balloon_tail_kind";
pub(super) const BALLOON_PROP_FLOW_DISTANCE: &str = "balloon_flow_distance";
pub(super) const BALLOON_PROP_CLEAR_FLOW: &str = "balloon_clear_flow";

pub(super) const MAX_WAVY_DEPTH: f64 = 0.5;
const WORDS_ALIGNS: [BlockAlign; 3] = [BlockAlign::Start, BlockAlign::Center, BlockAlign::End];

pub(super) fn is_balloon_property(key: &str) -> bool {
    matches!(
        key,
        BALLOON_PROP_MARGIN_MODE
            | BALLOON_PROP_MARGIN_ALL
            | BALLOON_PROP_MARGIN_TOP
            | BALLOON_PROP_MARGIN_RIGHT
            | BALLOON_PROP_MARGIN_BOTTOM
            | BALLOON_PROP_MARGIN_LEFT
            | BALLOON_PROP_SIZE
            | BALLOON_PROP_LINES
            | BALLOON_PROP_WORDS
            | BALLOON_PROP_BODY_SHAPE
            | BALLOON_PROP_CORNER_RADIUS
            | BALLOON_PROP_PATTERN_COUNT
            | BALLOON_PROP_PATTERN_DEPTH
            | BALLOON_PROP_TAIL_KIND
            | BALLOON_PROP_FLOW_DISTANCE
            | BALLOON_PROP_CLEAR_FLOW
    )
}

fn shape_of_body(kind: &BalloonBodyKind) -> Option<BalloonShape> {
    match kind {
        BalloonBodyKind::Ellipse => Some(BalloonShape::Oval),
        BalloonBodyKind::RoundedRect(_) => Some(BalloonShape::Rounded),
        BalloonBodyKind::Cloud { .. } => Some(BalloonShape::Cloud),
        BalloonBodyKind::Burst { .. } => Some(BalloonShape::Burst),
        BalloonBodyKind::Wavy { .. } => Some(BalloonShape::Wavy),
        BalloonBodyKind::Drawn { .. } => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct BalloonBodyProps {
    pub(super) path_id: ItemId,
    pub(super) body_key: u64,
    pub(super) shape: Option<BalloonShape>,
    pub(super) corner_radius: Option<f64>,
    pub(super) pattern_count: Option<u64>,
    pub(super) pattern_depth: Option<f64>,
    pub(super) is_wavy: bool,
    pub(super) tail_kind_idx: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct BalloonAreaProps {
    pub(super) writing: WritingMode,
    pub(super) per_side: bool,
    pub(super) margin_all: f64,
    pub(super) margin_edges: [f64; 4],
    pub(super) fit: BalloonFitChoice,
    pub(super) can_grow: bool,
    pub(super) even_lines: bool,
    pub(super) words_align: BlockAlign,
    pub(super) flow_distance: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct BalloonPropertiesSnapshot {
    pub(super) layer: OccurrenceHandle,
    pub(super) em: f64,
    pub(super) area: Option<BalloonAreaProps>,
    pub(super) body: Option<BalloonBodyProps>,
}

fn body_props_from_recipe(path_id: ItemId, body_key: u64, recipe: &BalloonRecipe) -> Option<BalloonBodyProps> {
    let body = recipe.body(body_key)?;
    let shape = shape_of_body(&body.kind);
    let corner_radius = match body.kind {
        BalloonBodyKind::RoundedRect(r) => Some(r[0]),
        _ => None,
    };
    let (pattern_count, pattern_depth, is_wavy) = match body.kind {
        BalloonBodyKind::Cloud { reps, depth, .. } | BalloonBodyKind::Burst { reps, depth, .. } => {
            (Some(reps), Some(depth), false)
        }
        BalloonBodyKind::Wavy { reps, depth, .. } => {
            (Some(reps), Some(depth.min(MAX_WAVY_DEPTH)), true)
        }
        _ => (None, None, false),
    };
    let tail_kind_idx = recipe
        .tails
        .iter()
        .rev()
        .find(|t| t.body_key == body_key && !matches!(t.kind, BalloonTailKind::Link { .. }))
        .map(|t| match t.kind {
            BalloonTailKind::Pointed => 0,
            BalloonTailKind::Round => 1,
            BalloonTailKind::Bubbles { .. } => 2,
            BalloonTailKind::Link { .. } => 0,
        });
    Some(BalloonBodyProps {
        path_id,
        body_key,
        shape,
        corner_radius,
        pattern_count,
        pattern_depth,
        is_wavy,
        tail_kind_idx,
    })
}

pub(super) fn balloon_property_controls(bp: &BalloonPropertiesSnapshot, l: &Localizer) -> Vec<PropertyControl> {
    let mut out = Vec::new();
    let sec = l.text(MessageId::RESOURCES_TEXT_SECTION_BALLOON).to_string();
    let mut push = |key: &str, label: MessageId, kind: PropertyKind, value: EffectValue, default: EffectValue| {
        out.push(PropertyControl {
            section: Some(sec.clone()),
            ..PropertyControl::new(key, &l.text(label), kind, value, default)
        });
    };
    let px_control = |def: f64| NumericControl {
        min: 0.0,
        max: MAX_BALLOON_PX,
        soft_min: 0.0,
        soft_max: 64.0_f64.max(1.5 * bp.em),
        step: 1.0,
        resolution: 0.5,
        digits: 0,
        scale: 1.0,
        unit: "px".into(),
        default_value: Some(def),
        ..NumericControl::number(0.0, MAX_BALLOON_PX, 1.0, 0)
    };
    let margin_def = default_margin_px(bp.em);
    let flow_def = default_flow_px(bp.em);
    let corner_def = default_corner_px(bp.em);

    if let Some(area) = &bp.area {
        push(
            BALLOON_PROP_MARGIN_MODE,
            MessageId::RESOURCES_BALLOON_MARGIN_MODE,
            PropertyKind::Choice {
                options: [MessageId::RESOURCES_BALLOON_MARGIN_ALL, MessageId::RESOURCES_BALLOON_MARGIN_EACH]
                    .map(|id| l.text(id))
                    .into(),
            },
            EffectValue::Choice(u32::from(area.per_side)),
            EffectValue::Choice(0),
        );
        if area.per_side {
            let sides = [
                (BALLOON_PROP_MARGIN_TOP, MessageId::RESOURCES_BALLOON_MARGIN_TOP, area.margin_edges[0]),
                (BALLOON_PROP_MARGIN_RIGHT, MessageId::RESOURCES_BALLOON_MARGIN_RIGHT, area.margin_edges[1]),
                (BALLOON_PROP_MARGIN_BOTTOM, MessageId::RESOURCES_BALLOON_MARGIN_BOTTOM, area.margin_edges[2]),
                (BALLOON_PROP_MARGIN_LEFT, MessageId::RESOURCES_BALLOON_MARGIN_LEFT, area.margin_edges[3]),
            ];
            for (key, label, val) in sides {
                push(
                    key,
                    label,
                    PropertyKind::Number { numeric: px_control(margin_def) },
                    EffectValue::Number(val as f32),
                    EffectValue::Number(margin_def as f32),
                );
            }
        } else {
            push(
                BALLOON_PROP_MARGIN_ALL,
                MessageId::RESOURCES_BALLOON_MARGIN,
                PropertyKind::Number { numeric: px_control(margin_def) },
                EffectValue::Number(area.margin_all as f32),
                EffectValue::Number(margin_def as f32),
            );
        }
        let (size_opts, size_idx) = if area.can_grow {
            let opts = BalloonFitChoice::ALL.map(|c| l.text(c.label_id())).into();
            let idx = match area.fit {
                BalloonFitChoice::Keep => 0,
                BalloonFitChoice::Grow => 1,
                BalloonFitChoice::Shrink => 2,
            };
            (opts, idx)
        } else {
            let opts = [BalloonFitChoice::Keep, BalloonFitChoice::Shrink]
                .map(|c| l.text(c.label_id()))
                .into();
            let idx = u32::from(area.fit == BalloonFitChoice::Shrink);
            (opts, idx)
        };
        push(
            BALLOON_PROP_SIZE,
            MessageId::RESOURCES_BALLOON_SIZE,
            PropertyKind::Choice { options: size_opts },
            EffectValue::Choice(size_idx),
            EffectValue::Choice(u32::from(area.can_grow)),
        );
        push(
            BALLOON_PROP_LINES,
            MessageId::RESOURCES_BALLOON_LINES,
            PropertyKind::Choice {
                options: [
                    MessageId::RESOURCES_TEXT_LINE_BREAKS_ORDINARY,
                    MessageId::RESOURCES_TEXT_LINE_BREAKS_EVEN,
                ]
                .map(|id| l.text(id))
                .into(),
            },
            EffectValue::Choice(u32::from(area.even_lines)),
            EffectValue::Choice(1),
        );
        let words_opts: Arc<[Arc<str>]> = match area.writing {
            WritingMode::HorizontalTb => [
                MessageId::RESOURCES_TEXT_BOX_ALIGN_TOP,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_MIDDLE,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_BOTTOM,
            ],
            WritingMode::VerticalRl => [
                MessageId::RESOURCES_TEXT_BOX_ALIGN_RIGHT,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_MIDDLE,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_LEFT,
            ],
            WritingMode::VerticalLr => [
                MessageId::RESOURCES_TEXT_BOX_ALIGN_LEFT,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_MIDDLE,
                MessageId::RESOURCES_TEXT_BOX_ALIGN_RIGHT,
            ],
        }
        .map(|id| l.text(id))
        .into();
        let words_idx = WORDS_ALIGNS.iter().position(|a| *a == area.words_align).unwrap_or(1) as u32;
        push(
            BALLOON_PROP_WORDS,
            MessageId::RESOURCES_BALLOON_WORDS,
            PropertyKind::Choice { options: words_opts },
            EffectValue::Choice(words_idx),
            EffectValue::Choice(1),
        );
        if let Some(dist) = area.flow_distance {
            push(
                BALLOON_PROP_FLOW_DISTANCE,
                MessageId::RESOURCES_BALLOON_FLOW_DISTANCE,
                PropertyKind::Number { numeric: px_control(flow_def) },
                EffectValue::Number(dist as f32),
                EffectValue::Number(flow_def as f32),
            );
            push(
                BALLOON_PROP_CLEAR_FLOW,
                MessageId::RESOURCES_BALLOON_CLEAR_FLOW,
                PropertyKind::Toggle,
                EffectValue::Toggle(false),
                EffectValue::Toggle(false),
            );
        }
    }

    if let Some(body) = &bp.body {
        let mut shape_opts: Vec<Arc<str>> = BalloonShape::ALL.into_iter().map(|s| l.text(s.label_id())).collect();
        if body.shape.is_none() {
            shape_opts.push(l.text(MessageId::RESOURCES_BALLOON_CUSTOM));
        }
        let shape_idx = body.shape.map_or(BalloonShape::ALL.len() as u32, |s| s as u32);
        push(
            BALLOON_PROP_BODY_SHAPE,
            MessageId::TOOL_BALLOON_SHAPE,
            PropertyKind::Choice { options: shape_opts.into() },
            EffectValue::Choice(shape_idx),
            EffectValue::Choice(0),
        );
        if let Some(rad) = body.corner_radius {
            push(
                BALLOON_PROP_CORNER_RADIUS,
                MessageId::RESOURCES_BALLOON_CORNER_RADIUS,
                PropertyKind::Number { numeric: px_control(corner_def) },
                EffectValue::Number(rad as f32),
                EffectValue::Number(corner_def as f32),
            );
        }
        if let Some(count) = body.pattern_count {
            let count_ctrl = NumericControl {
                min: 3.0,
                max: 64.0,
                soft_min: 3.0,
                soft_max: 32.0,
                step: 1.0,
                resolution: 1.0,
                digits: 0,
                scale: 1.0,
                unit: String::new(),
                default_value: Some(10.0),
                ..NumericControl::number(3.0, 64.0, 1.0, 0)
            };
            push(
                BALLOON_PROP_PATTERN_COUNT,
                MessageId::RESOURCES_BALLOON_PATTERN_COUNT,
                PropertyKind::Number { numeric: count_ctrl },
                EffectValue::Number(count as f32),
                EffectValue::Number(10.0),
            );
        }
        if let Some(depth) = body.pattern_depth {
            let max_depth = if body.is_wavy { MAX_WAVY_DEPTH } else { 1.0 };
            let def_depth = match body.shape {
                Some(BalloonShape::Cloud) => 0.9,
                Some(BalloonShape::Wavy) => 0.15,
                _ => 0.25,
            };
            let depth_ctrl = NumericControl {
                min: 0.05,
                max: max_depth,
                soft_min: 0.05,
                soft_max: max_depth,
                step: 0.05,
                resolution: 0.01,
                digits: 0,
                scale: 100.0,
                unit: "%".into(),
                default_value: Some(def_depth),
                ..NumericControl::percent()
            };
            push(
                BALLOON_PROP_PATTERN_DEPTH,
                MessageId::RESOURCES_BALLOON_PATTERN_DEPTH,
                PropertyKind::Number { numeric: depth_ctrl },
                EffectValue::Number(depth as f32),
                EffectValue::Number(def_depth as f32),
            );
        }
        if let Some(tail_idx) = body.tail_kind_idx {
            push(
                BALLOON_PROP_TAIL_KIND,
                MessageId::RESOURCES_BALLOON_TAIL,
                PropertyKind::Choice {
                    options: [
                        MessageId::RESOURCES_BALLOON_TAIL_POINTED,
                        MessageId::RESOURCES_BALLOON_TAIL_ROUND,
                        MessageId::RESOURCES_BALLOON_TAIL_BUBBLES,
                    ]
                    .map(|id| l.text(id))
                    .into(),
                },
                EffectValue::Choice(tail_idx),
                EffectValue::Choice(0),
            );
        }
    }
    out
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn balloon_properties_for_text(
        &self,
        layer: OccurrenceHandle,
        item: Option<ItemId>,
        story: &layer_core::authored::text::Story,
        frame: &Frame,
    ) -> Option<BalloonPropertiesSnapshot> {
        if frame.kind != FrameKind::Area {
            return None;
        }
        let em = story_em(story);
        let pad = frame.regions.as_deref().and_then(|r| r.first()).map(|r| r.padding).unwrap_or(Padding::Disk(default_margin_px(em)));
        let (per_side, margin_all, margin_edges) = match pad {
            Padding::Disk(d) => (false, d, [d; 4]),
            Padding::Edges(e) => (true, e[0], e),
        };
        let object = self.engine.document().scene().vector_layer(layer);
        let balloon_link = item
            .and_then(|tid| object.and_then(|o| balloon_for_text(o, tid)))
            .or_else(|| self.typing_balloon_visit().filter(|v| v.layer == layer).map(|v| (v.path_id, v.body_key)));
        let body = balloon_link.and_then(|(pid, bkey)| {
            let path = object?.path_item(pid)?;
            body_props_from_recipe(pid, bkey, path.balloon.as_deref()?)
        });
        let can_grow = body.is_some();
        let even_lines = story
            .paragraphs
            .first()
            .is_some_and(|p| p.breaks == Some(LineBreaks::Even));
        let flow_distance = frame
            .exclusions
            .as_deref()
            .and_then(|ex| ex.first())
            .map(|e| e.distance);
        let area = BalloonAreaProps {
            writing: story.writing.unwrap_or(WritingMode::HorizontalTb),
            per_side,
            margin_all,
            margin_edges,
            fit: BalloonFitChoice::from_frame(frame),
            can_grow,
            even_lines,
            words_align: frame.block_align.unwrap_or(BlockAlign::Center),
            flow_distance,
        };
        Some(BalloonPropertiesSnapshot { layer, em, area: Some(area), body })
    }

    pub(super) fn empty_balloon_properties(&self, active: OccurrenceHandle) -> Option<BalloonPropertiesSnapshot> {
        let (layer, pid, path, _) = self.selected_single_balloon()?;
        if layer != active { return None; }
        let recipe = path.balloon.as_deref()?;
        let body_key = self.active_balloon_body_key(layer, pid, recipe);
        let object = self.engine.document().scene().vector_layer(layer)?;
        if linked_text_for_body(object, pid, body_key).is_some() {
            return None;
        }
        let body = body_props_from_recipe(pid, body_key, recipe)?;
        Some(BalloonPropertiesSnapshot { layer, em: self.text_size(), area: None, body: Some(body) })
    }

    fn edit_balloon_recipe_property(
        &mut self,
        layer: OccurrenceHandle,
        pid: ItemId,
        body_key: u64,
        mode: TextEditMode,
        mutate: impl FnOnce(&BalloonRecipe) -> Result<BalloonRecipe, &'static str>,
    ) -> Result<(), String> {
        let base_obj = self
            .balloons
            .prop_preview
            .as_ref()
            .filter(|(l, _)| *l == layer)
            .map(|(_, o)| o.clone())
            .or_else(|| self.engine.document().scene().vector_layer(layer).cloned())
            .ok_or("The vector layer was removed")?;
        let path = base_obj.path_item(pid).ok_or("Balloon missing")?;
        let recipe = path.balloon.as_deref().ok_or("Not a balloon")?;
        let next_recipe = mutate(recipe)?;
        if let Some(tid) = linked_text_for_body(&base_obj, pid, body_key)
            && !self.typing.open()
            && let Some(Record::Text(text)) = base_obj.find(tid).and_then(|at| base_obj.record(at))
            && let TextState::Editable { story, frame, result } = text.state()
        {
            let preview_upd: Vec<layer_core::authored::vector::TextUpdate> = result
                .as_ref()
                .map(|r| layer_core::authored::vector::TextUpdate {
                    id: tid,
                    story: None,
                    frame: None,
                    result: r.clone(),
                    media: None,
                    placement: None,
                })
                .into_iter()
                .collect();
            if let Ok(preview_obj) = base_obj.edit_balloon(pid, next_recipe.clone(), &preview_upd)
                && let Ok(edit) = self.engine.document().vector_object_edit(layer, preview_obj)
            {
                let _ = self.engine.preview_edit(edit);
            }
            let _ = self.queue_text_edit_with_balloon(
                (layer, tid),
                (**story).clone(),
                frame.clone(),
                text.placement,
                mode,
                true,
                Some((BalloonPendingEdit::Recipe(pid, next_recipe), base_obj)),
            )?;
            return Ok(());
        }
        let updated = base_obj.edit_balloon(pid, next_recipe, &[])?;
        match mode {
            TextEditMode::Preview => {
                if self.balloons.prop_preview.is_none() {
                    self.balloons.prop_preview = Some((layer, base_obj));
                }
                let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                self.engine.preview_edit(edit).map_err(error)?;
            }
            TextEditMode::Commit | TextEditMode::Shape(_) => {
                self.cancel_balloon_prop_preview();
                let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                self.layer_edit(edit)?;
                self.reframe_typing_visit();
            }
        }
        Ok(())
    }

    fn balloon_properties_em(&self, layer: OccurrenceHandle) -> f64 {
        if let Some(typed) = self.typing_property_target().filter(|t| t.layer == layer) { return story_em(&typed.story); }
        self.selected_balloon_text()
            .filter(|(l, _, _)| *l == layer)
            .and_then(|(l, tid, _)| self.editable_text_with_transforms(l, tid))
            .map_or_else(|| self.text_size(), |ed| story_em(&ed.story))
    }

    pub(super) fn set_balloon_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Result<(), String> {
        let invalid = || self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string();
        let mode = if self.effect_gesture.is_some() { TextEditMode::Preview } else { TextEditMode::Commit };

        let target_body = self
            .selected_single_balloon()
            .filter(|(l, _, _, _)| *l == layer)
            .and_then(|(_, pid, path, _)| {
                let r = path.balloon.as_deref()?;
                Some((pid, self.active_balloon_body_key(layer, pid, r)))
            })
            .or_else(|| self.typing_balloon_visit().filter(|v| v.layer == layer).map(|v| (v.path_id, v.body_key)))
            .or_else(|| {
                let (l, tid) = self.selected_text().filter(|(l, _)| *l == layer)?;
                let o = self.engine.document().scene().vector_layer(l)?;
                balloon_for_text(o, tid)
            });

        match (key, value) {
            (BALLOON_PROP_BODY_SHAPE, EffectValue::Choice(idx)) => {
                let (pid, bkey) = target_body.ok_or_else(invalid)?;
                let Some(&shape) = BalloonShape::ALL.get(*idx as usize) else { return Ok(()) };
                let em = self.balloon_properties_em(layer);
                return self.edit_balloon_recipe_property(layer, pid, bkey, TextEditMode::Commit, |recipe| {
                    recipe.edit_body(bkey, |b| {
                        let frame = baked_body_frame(b);
                        b.kind = shape.body_kind(frame, em);
                    })
                });
            }
            (BALLOON_PROP_CORNER_RADIUS, EffectValue::Number(rad)) if rad.is_finite() => {
                let (pid, bkey) = target_body.ok_or_else(invalid)?;
                let r = canon_f64(f64::from(*rad).clamp(0.0, MAX_BALLOON_PX));
                return self.edit_balloon_recipe_property(layer, pid, bkey, mode, |recipe| {
                    recipe.edit_body(bkey, |b| {
                        if let BalloonBodyKind::RoundedRect(radii) = &mut b.kind {
                            *radii = layer_core::authored::text::clamp_rounded_radii([r; 4], b.frame[2], b.frame[3]);
                        }
                    })
                });
            }
            (BALLOON_PROP_PATTERN_COUNT, EffectValue::Number(n)) if n.is_finite() => {
                let (pid, bkey) = target_body.ok_or_else(invalid)?;
                let reps = n.round().clamp(3.0, 64.0) as u64;
                return self.edit_balloon_recipe_property(layer, pid, bkey, mode, |recipe| {
                    recipe.edit_body(bkey, |b| match &mut b.kind {
                        BalloonBodyKind::Cloud { reps: r, .. }
                        | BalloonBodyKind::Burst { reps: r, .. }
                        | BalloonBodyKind::Wavy { reps: r, .. } => *r = reps,
                        _ => {}
                    })
                });
            }
            (BALLOON_PROP_PATTERN_DEPTH, EffectValue::Number(d)) if d.is_finite() => {
                let (pid, bkey) = target_body.ok_or_else(invalid)?;
                let raw = f64::from(*d);
                return self.edit_balloon_recipe_property(layer, pid, bkey, mode, |recipe| {
                    recipe.edit_body(bkey, |b| match &mut b.kind {
                        BalloonBodyKind::Cloud { depth, .. } | BalloonBodyKind::Burst { depth, .. } => {
                            *depth = canon_f64(raw.clamp(0.05, 1.0));
                        }
                        BalloonBodyKind::Wavy { depth, .. } => {
                            *depth = canon_f64(raw.clamp(0.05, MAX_WAVY_DEPTH));
                        }
                        _ => {}
                    })
                });
            }
            (BALLOON_PROP_TAIL_KIND, EffectValue::Choice(idx)) => {
                let (pid, bkey) = target_body.ok_or_else(invalid)?;
                let kind = match *idx {
                    0 => BalloonTailKind::Pointed,
                    1 => BalloonTailKind::Round,
                    2 => BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 },
                    _ => return Err(invalid()),
                };
                return self.edit_balloon_recipe_property(layer, pid, bkey, TextEditMode::Commit, |recipe| {
                    let Some(tk) = recipe
                        .tails
                        .iter()
                        .rev()
                        .find(|t| t.body_key == bkey && !matches!(t.kind, BalloonTailKind::Link { .. }))
                        .map(|t| t.key)
                    else {
                        return Ok(recipe.clone());
                    };
                    recipe.edit_tail(tk, |t| t.kind = kind)
                });
            }
            _ => {}
        }

        if key == BALLOON_PROP_CLEAR_FLOW {
            if matches!(value, EffectValue::Toggle(true)) {
                return self.clear_flow_around_for(layer);
            }
            return Ok(());
        }

        if let Some(typed) = self.typing_property_target()
            && typed.layer == layer
            && typed.frame.kind == FrameKind::Area
        {
            let mut next_story = (*typed.story).clone();
            let mut next_frame = (*typed.frame).clone();
            let can_grow = target_body.is_some();
            mutate_area_frame(&mut next_story, &mut next_frame, typed.range, key, value, can_grow).ok_or_else(invalid)?;
            self.apply_typing_property_edit(next_story, next_frame, mode == TextEditMode::Preview);
            return Ok(());
        }

        let Some((s_layer, tid, link)) = self.selected_balloon_text().filter(|(l, _, _)| *l == layer) else {
            return Err(invalid());
        };
        if key == BALLOON_PROP_SIZE {
            let EffectValue::Choice(idx) = *value else { return Err(invalid()) };
            let chosen = if link.is_some() {
                *BalloonFitChoice::ALL.get(idx as usize).ok_or_else(invalid)?
            } else {
                match idx {
                    0 => BalloonFitChoice::Keep,
                    1 => BalloonFitChoice::Shrink,
                    _ => return Err(invalid()),
                }
            };
            return self.apply_fit_mode(s_layer, tid, link, chosen, TextEditMode::Commit);
        }
        let Some(ed) = self.editable_text_with_transforms(s_layer, tid) else { return Err(invalid()) };
        let mut next_story = (*ed.story).clone();
        let mut next_frame = (*ed.frame).clone();
        let range = (0, next_story.text.len());
        mutate_area_frame(&mut next_story, &mut next_frame, range, key, value, link.is_some()).ok_or_else(invalid)?;
        let _ = self.queue_text_edit((s_layer, tid), next_story, Arc::new(next_frame), ed.placement, mode, true)?;
        Ok(())
    }

    pub(super) fn reset_balloon_property(&mut self, layer: OccurrenceHandle, key: &str) -> Result<bool, String> {
        let em = self.balloon_properties_em(layer);
        let value = match key {
            BALLOON_PROP_MARGIN_ALL
            | BALLOON_PROP_MARGIN_TOP
            | BALLOON_PROP_MARGIN_RIGHT
            | BALLOON_PROP_MARGIN_BOTTOM
            | BALLOON_PROP_MARGIN_LEFT => default_margin_px(em),
            BALLOON_PROP_FLOW_DISTANCE => default_flow_px(em),
            BALLOON_PROP_CORNER_RADIUS => default_corner_px(em),
            _ => return Ok(false),
        };
        self.set_balloon_property(layer, key, &EffectValue::Number(value as f32))?;
        Ok(true)
    }
}

fn mutate_area_frame(
    story: &mut layer_core::authored::text::Story,
    frame: &mut Frame,
    range: (usize, usize),
    key: &str,
    value: &EffectValue,
    can_grow: bool,
) -> Option<()> {
    let cur_pad = frame.regions.as_deref().and_then(|r| r.first()).map(|r| r.padding).unwrap_or(Padding::Disk(default_margin_px(story_em(story))));
    let mut set_pad = |p: Padding| {
        if let Some(regs) = frame.regions.as_mut()
            && let Some(first) = regs.first_mut()
        {
            first.padding = p;
        }
    };
    match (key, value) {
        (BALLOON_PROP_MARGIN_MODE, EffectValue::Choice(idx)) => {
            let next = match (*idx, cur_pad) {
                (0, Padding::Edges(e)) => Padding::Disk(e[0]),
                (1, Padding::Disk(d)) => Padding::Edges([d; 4]),
                (0, p) | (1, p) => p,
                _ => return None,
            };
            set_pad(next);
        }
        (BALLOON_PROP_MARGIN_ALL, EffectValue::Number(v)) if v.is_finite() => {
            set_pad(Padding::Disk(canon_f64(f64::from(*v).clamp(0.0, MAX_BALLOON_PX))));
        }
        (
            BALLOON_PROP_MARGIN_TOP
            | BALLOON_PROP_MARGIN_RIGHT
            | BALLOON_PROP_MARGIN_BOTTOM
            | BALLOON_PROP_MARGIN_LEFT,
            EffectValue::Number(v),
        ) if v.is_finite() => {
            let mut edges = match cur_pad {
                Padding::Disk(d) => [d; 4],
                Padding::Edges(e) => e,
            };
            let side = match key {
                BALLOON_PROP_MARGIN_TOP => 0,
                BALLOON_PROP_MARGIN_RIGHT => 1,
                BALLOON_PROP_MARGIN_BOTTOM => 2,
                _ => 3,
            };
            edges[side] = canon_f64(f64::from(*v).clamp(0.0, MAX_BALLOON_PX));
            set_pad(Padding::Edges(edges));
        }
        (BALLOON_PROP_SIZE, EffectValue::Choice(idx)) => {
            let chosen = if can_grow {
                *BalloonFitChoice::ALL.get(*idx as usize)?
            } else {
                match *idx {
                    0 => BalloonFitChoice::Keep,
                    1 => BalloonFitChoice::Shrink,
                    _ => return None,
                }
            };
            frame.fit = chosen.frame_fit();
        }
        (BALLOON_PROP_LINES, EffectValue::Choice(idx)) => {
            let br = match *idx {
                0 => LineBreaks::Ordinary,
                1 => LineBreaks::Even,
                _ => return None,
            };
            *story = story.restyle_paragraphs(range.0, range.1, |p| p.breaks = Some(br)).ok()?;
        }
        (BALLOON_PROP_WORDS, EffectValue::Choice(idx)) => {
            frame.block_align = Some(*WORDS_ALIGNS.get(*idx as usize)?);
        }
        (BALLOON_PROP_FLOW_DISTANCE, EffectValue::Number(v)) if v.is_finite() => {
            let d = canon_f64(f64::from(*v).clamp(0.0, MAX_BALLOON_PX));
            if let Some(exs) = frame.exclusions.as_mut() {
                let updated: Vec<Exclusion> = exs
                    .iter()
                    .map(|e| Exclusion { operand: e.operand.clone(), distance: d })
                    .collect();
                *exs = updated.into();
            }
        }
        _ => return None,
    }
    Some(())
}
