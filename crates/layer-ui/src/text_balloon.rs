use super::{
    filter_handles::append_handle_marker,
    text_layout_queue::{BalloonPendingEdit, TextChange, TextEditMode},
    text_typing::TextLayout,
    transform_frame::translation,
    vector_points::distance,
    *,
};
use layer_core::{
    Point,
    authored::{
        Affine64, OccurrenceHandle,
        text::{
            BalloonBody, BalloonBodyKind, BalloonRecipe, BalloonTailKind, BlockAlign,
            Exclusion, FitMode, Frame, FrameFit, FrameKind, LineBreaks, Operand,
            Padding, ParagraphStyle, Region, Story, TextAlign, TextState, WritingMode,
        },
        vector::{
            Anchor, AnchorKind, AreaCut, BalloonLinkSpec, Cap, Fill, FillRule, ItemId, Join, Paint,
            PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, TextPlane,
            TextUpdate, VectorObject, baked_body_frame, clip_geometry_for_path,
            map::PlaneMap,
            region::{Ring, flatten_geometry, normalize_shape, point_in_rings, rings_bounds},
        },
    },
    color::RgbColor,
};
use layer_render::CursorSegment;
use layer_text::{AreaSources, ComposeInput, Outcome, Work};
use std::{collections::BTreeSet, sync::Arc};

pub(crate) const BALLOON_MARGIN: &str = "balloon_margin";
pub(crate) const BALLOON_SHAPE: &str = "balloon-shape";
pub(crate) const BALLOON_OUTLINE: &str = "balloon-outline";

pub(super) const MAX_BALLOON_PX: f64 = 1000.0;
const BALLOON_GROW_MAX_RATIO: f64 = 8.0;
const CUT_PLUS_INSET_PT: f64 = 14.0;
const BALLOON_MARGIN_EM: [f64; 7] = [0.0, 0.2, 0.35, 0.5, 0.7, 1.0, 1.4];

pub(super) fn story_em(story: &Story) -> f64 { super::text_letters::char_style_at(story, 0).size.unwrap_or(16.0).max(1.0) }
pub(super) fn default_margin_px_for(em: f64, is_cloud: bool) -> f64 {
    ((if is_cloud { 0.2 } else { 0.5 }) * em).round().clamp(0.0, MAX_BALLOON_PX)
}
pub(super) fn default_margin_px(em: f64) -> f64 { default_margin_px_for(em, false) }
pub(super) fn default_flow_px(em: f64) -> f64 { (0.25 * em).round().clamp(0.0, MAX_BALLOON_PX) }
pub(super) fn default_corner_px(em: f64) -> f64 { (0.6 * em).round().clamp(0.0, MAX_BALLOON_PX) }
pub(super) fn balloon_margin_presets(em: f64) -> Vec<u16> {
    let mut out: Vec<u16> = BALLOON_MARGIN_EM.into_iter().map(|f| (f * em).round().clamp(0.0, MAX_BALLOON_PX) as u16).collect();
    out.dedup();
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalloonShape {
    #[default]
    Oval,
    Rounded,
    Cloud,
    Burst,
    Wavy,
}

impl BalloonShape {
    pub const ALL: [Self; 5] = [Self::Oval, Self::Rounded, Self::Cloud, Self::Burst, Self::Wavy];

    pub const fn label_id(self) -> MessageId {
        match self {
            Self::Oval => MessageId::TOOL_BALLOON_OVAL,
            Self::Rounded => MessageId::TOOL_BALLOON_ROUNDED,
            Self::Cloud => MessageId::TOOL_BALLOON_CLOUD,
            Self::Burst => MessageId::TOOL_BALLOON_BURST,
            Self::Wavy => MessageId::TOOL_BALLOON_WAVY,
        }
    }

    pub const fn variant_label_id(self) -> MessageId {
        match self {
            Self::Oval => MessageId::TOOL_BALLOON_VARIANT_OVAL,
            Self::Rounded => MessageId::TOOL_BALLOON_VARIANT_ROUNDED,
            Self::Cloud => MessageId::TOOL_BALLOON_VARIANT_CLOUD,
            Self::Burst => MessageId::TOOL_BALLOON_VARIANT_BURST,
            Self::Wavy => MessageId::TOOL_BALLOON_VARIANT_WAVY,
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Oval => "balloon",
            Self::Rounded => "balloon-rounded",
            Self::Cloud => "balloon-cloud",
            Self::Burst => "balloon-burst",
            Self::Wavy => "balloon-wavy",
        }
    }

    pub fn body_kind(self, frame: [f64; 4], em: f64) -> BalloonBodyKind {
        match self {
            Self::Oval => BalloonBodyKind::Ellipse,
            Self::Rounded => {
                let r = default_corner_px(em).min(frame[2] * 0.45).min(frame[3] * 0.45).max(0.0);
                BalloonBodyKind::RoundedRect([r; 4])
            }
            Self::Cloud => BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 },
            Self::Burst => BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 },
            Self::Wavy => BalloonBodyKind::Wavy { reps: 8, depth: 0.15, phase: 0.0 },
        }
    }
}

pub(crate) const BALLOON_FIT_CHOICE: &str = "balloon-fit";
pub(crate) const BALLOON_MARGIN_CHOICE: &str = "balloon-margin";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalloonFitChoice {
    Keep,
    Grow,
    Shrink,
}

impl BalloonFitChoice {
    pub const ALL: [Self; 3] = [Self::Keep, Self::Grow, Self::Shrink];

    pub const fn label_id(self) -> MessageId {
        match self {
            Self::Keep => MessageId::BALLOON_FIT_KEEP,
            Self::Grow => MessageId::BALLOON_FIT_GROW,
            Self::Shrink => MessageId::BALLOON_FIT_SHRINK,
        }
    }

    pub fn from_frame(frame: &Frame) -> Self {
        match frame.fit.map(|f| f.mode) {
            Some(FitMode::Grow) => Self::Grow,
            Some(FitMode::Shrink) => Self::Shrink,
            _ => Self::Keep,
        }
    }

    pub fn frame_fit(self) -> Option<FrameFit> {
        match self {
            Self::Keep => None,
            Self::Grow => Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: BALLOON_GROW_MAX_RATIO }),
            Self::Shrink => Some(FrameFit { mode: FitMode::Shrink, min_ratio: 0.4, max_ratio: 1.0 }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BalloonAction {
    SetShape { shape: BalloonShape },
    SetOutline { enabled: bool },
    AddTail,
    RemoveTail,
    MakeBalloon,
    SetFit { mode: BalloonFitChoice },
    SetMargin { px: u16 },
    FlowAround,
    LinkBalloons,
    SeparateBalloons,
    CropAtPanel,
    RemovePanelCrop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BalloonOptions {
    pub(crate) shape: BalloonShape,
    pub(crate) margin: Option<f32>,
    pub(crate) outline: bool,
}

impl Default for BalloonOptions {
    fn default() -> Self {
        Self { shape: BalloonShape::Oval, margin: None, outline: true }
    }
}

impl BalloonOptions {
    pub(crate) fn margin_control(em: f64) -> NumericControl {
        Self::margin_control_for(em, false)
    }

    pub(crate) fn margin_control_for(em: f64, is_cloud: bool) -> NumericControl {
        NumericControl {
            soft_max: 64.0_f64.max(1.5 * em),
            default_value: Some(default_margin_px_for(em, is_cloud)),
            ..NumericControl::number(0.0, MAX_BALLOON_PX, 1.0, 0).unit("px")
        }
    }

    pub(crate) fn settings(&self, em: f64, l: &Localizer) -> Vec<ToolSetting> {
        let is_cloud = self.shape == BalloonShape::Cloud;
        vec![ToolSetting {
            preview: false,
            id: BALLOON_MARGIN,
            label: l.text(MessageId::TOOL_BALLOON_MARGIN),
            label_id: MessageId::TOOL_BALLOON_MARGIN,
            group_id: "",
            group: Arc::from(""),
            numeric: Self::margin_control_for(em, is_cloud),
            value: self.margin.unwrap_or_else(|| default_margin_px_for(em, is_cloud) as f32),
            details: Default::default(),
        }]
    }

    pub(crate) fn options(&self, l: &Localizer) -> Vec<ToolOption> {
        let shape_items = BalloonShape::ALL
            .into_iter()
            .map(|shape| ToolSetItem {
                enabled: true,
                disabled_reason: None,
                tooltip: None,
                label: l.text(shape.label_id()),
                icon: shape.icon(),
                selected: self.shape == shape,
                preview: None,
                changed: false,
                action: UiAction::Balloon { action: BalloonAction::SetShape { shape } },
                tap_action: None,
            })
            .collect();
        let outline_item = ToolSetItem {
            enabled: true,
            disabled_reason: None,
            tooltip: None,
            label: l.text(MessageId::TOOL_BALLOON_OUTLINE),
            icon: "rectangle",
            selected: self.outline,
            preview: None,
            changed: false,
            action: UiAction::Balloon { action: BalloonAction::SetOutline { enabled: !self.outline } },
            tap_action: None,
        };
        vec![
            ToolOption::Choice {
                id: BALLOON_SHAPE,
                label: l.text(MessageId::TOOL_BALLOON_SHAPE),
                segmented: true,
                labeled: false,
                columns: None,
                beside: None,
                before: Some(BALLOON_MARGIN),
                heading: None,
                reset: Some(ChoiceReset::Item(0)),
                items: shape_items,
            },
            ToolOption::Checklist {
                id: BALLOON_OUTLINE,
                label: l.text(MessageId::TOOL_BALLOON_OUTLINE),
                before: None,
                items: vec![outline_item],
            },
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BalloonHandleKind {
    Body { body_key: u64, corner: [i8; 2] },
    TailTip { tail_key: u64 },
    TailMid { tail_key: u64 },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BalloonHandle {
    pub(super) kind: BalloonHandleKind,
    pub(super) canvas_point: [f64; 2],
}

#[derive(Clone, Copy)]
struct BalloonDraw {
    start: [f64; 2],
    end: [f64; 2],
}

struct BalloonHandleDrag {
    layer: OccurrenceHandle,
    path_id: ItemId,
    handle: BalloonHandleKind,
    original_object: VectorObject,
    original_recipe: BalloonRecipe,
    to_canvas: Affine64,
    start_local: [f64; 2],
    baked_frame: [f64; 4],
    baked_rot: f64,
    em: f64,
    latest_recipe: Option<BalloonRecipe>,
    linked_texts: Vec<ItemId>,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BalloonVisit {
    pub(super) layer: OccurrenceHandle,
    pub(super) path_id: ItemId,
    pub(super) body_key: u64,
    pub(super) created_path: bool,
    pub(super) created_layer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BalloonPickMode {
    FlowAround { layer: OccurrenceHandle, text_id: ItemId, source_path: Option<ItemId> },
    Link { layer: OccurrenceHandle, path_id: ItemId, body_key: u64 },
    CropPanel { layer: OccurrenceHandle, path_id: ItemId },
}

impl BalloonPickMode {
    fn layer(self) -> OccurrenceHandle {
        match self { Self::FlowAround { layer, .. } | Self::Link { layer, .. } | Self::CropPanel { layer, .. } => layer }
    }
}

#[derive(Default)]
pub(super) struct BalloonState {
    pub(crate) options: BalloonOptions,
    pub(super) active_body: Option<(OccurrenceHandle, ItemId, u64)>,
    last_tail: Option<(OccurrenceHandle, ItemId, u64)>,
    draw: Option<BalloonDraw>,
    handle_drag: Option<BalloonHandleDrag>,
    pick: Option<BalloonPickMode>,
    pub(super) prop_preview: Option<(OccurrenceHandle, VectorObject)>,
}

impl BalloonState {
    pub(super) fn dragging(&self) -> bool {
        self.draw.is_some() || self.handle_drag.is_some()
    }
    pub(super) fn working_on_object(&self) -> bool { self.handle_drag.is_some() }
    pub(super) fn layer_before_drag(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        self.handle_drag.as_ref().filter(|drag| drag.moved).map(|drag| (drag.layer, drag.original_object.clone())).or_else(|| self.prop_preview.clone())
    }
}

fn open_line_geo(p0: [f64; 2], p1: [f64; 2]) -> Result<Arc<PathGeometry>, &'static str> {
    Ok(Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner(p0), Anchor::corner(p1)], false)])?))
}

fn quadratic_cubic_geo(p0: [f64; 2], mid: [f64; 2], p1: [f64; 2]) -> Result<Arc<PathGeometry>, &'static str> {
    let q = [2.0 * mid[0] - 0.5 * (p0[0] + p1[0]), 2.0 * mid[1] - 0.5 * (p0[1] + p1[1])];
    let c0 = [(q[0] - p0[0]) * (2.0 / 3.0), (q[1] - p0[1]) * (2.0 / 3.0)];
    let c1 = [(q[0] - p1[0]) * (2.0 / 3.0), (q[1] - p1[1]) * (2.0 / 3.0)];
    Ok(Arc::new(PathGeometry::new(vec![Subpath::new(
        &[
            Anchor::new(p0, [0.0; 2], c0, AnchorKind::CORNER),
            Anchor::new(p1, c1, [0.0; 2], AnchorKind::CORNER),
        ],
        false,
    )])?))
}

fn centerline_midpoint(cl: &PathGeometry) -> Option<[f64; 2]> {
    let sp = cl.subpaths().first()?;
    let segs: Vec<_> = sp.segments().collect();
    if segs.is_empty() { return None; }
    let idx = segs.len() / 2;
    let t = if segs.len() % 2 == 1 { 0.5 } else { 0.0 };
    Some(segs[idx].point(t))
}

fn centerline_ends(cl: &PathGeometry) -> Option<([f64; 2], [f64; 2])> {
    let sp = cl.subpaths().first()?;
    if sp.len() < 2 { return None; }
    Some((sp.anchor(0).point(), sp.anchor(sp.len() - 1).point()))
}

fn retarget_tail_centerline(orig_cl: &PathGeometry, new_start: [f64; 2], new_end: [f64; 2]) -> Result<Arc<PathGeometry>, &'static str> {
    let (os, oe) = centerline_ends(orig_cl).ok_or("Balloon tail centerline invalid")?;
    let straight_mid = [0.5 * (os[0] + oe[0]), 0.5 * (os[1] + oe[1])];
    let Some(old_mid) = centerline_midpoint(orig_cl).filter(|&m| distance(m, straight_mid) > 1.0) else {
        return open_line_geo(new_start, new_end);
    };
    let ((odx, ody), (ndx, ndy)) = ((oe[0] - os[0], oe[1] - os[1]), (new_end[0] - new_start[0], new_end[1] - new_start[1]));
    let olen = odx.hypot(ody).max(1e-6);
    if ndx.hypot(ndy) <= 1.0 { return open_line_geo(new_start, new_end); }
    let (omx, omy) = (old_mid[0] - straight_mid[0], old_mid[1] - straight_mid[1]);
    let (along, perp) = ((omx * odx + omy * ody) / (olen * olen), (omx * -ody + omy * odx) / (olen * olen));
    let nmid = [0.5 * (new_start[0] + new_end[0]) + along * ndx - perp * ndy, 0.5 * (new_start[1] + new_end[1]) + along * ndy + perp * ndx];
    quadratic_cubic_geo(new_start, nmid, new_end)
}

fn new_tail_spec(body: &BalloonBody, attach: f64, em: f64, slant: bool) -> Result<(Arc<PathGeometry>, f64, BalloonTailKind), &'static str> {
    let att = body.attachment(attach)?;
    let [_, _, w, h] = baked_body_frame(body);
    let is_cloud = matches!(body.kind, BalloonBodyKind::Cloud { .. });
    let kind = if is_cloud { BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 } } else { BalloonTailKind::Pointed };
    let len = (if is_cloud { 0.60 } else { 0.45 } * h).max(em);
    let dir = if slant {
        let sx: f64 = if is_cloud { 0.25 } else { 0.42 };
        let d = sx.hypot(1.0);
        [sx / d, 1.0 / d]
    } else { att.outward };
    Ok((open_line_geo(att.point, [att.point[0] + dir[0] * len, att.point[1] + dir[1] * len])?, 0.18 * w.min(h), kind))
}

fn body_frame_transform(body: &BalloonBody) -> Affine64 {
    let [x, y, w, h] = body.frame;
    let (cx, cy) = (x + w * 0.5, y + h * 0.5);
    let (s, k) = body.rotation.sin_cos();
    let rot = Affine64([k, s, -s, k, cx - k * cx + s * cy, cy - s * cx - k * cy]);
    let scl = Affine64([
        body.scale, 0.0, 0.0, body.scale,
        body.pin[0] * (1.0 - body.scale),
        body.pin[1] * (1.0 - body.scale),
    ]);
    scl.compose(rot)
}

fn rings_overlap(a: &[Ring], b: &[Ring]) -> bool {
    if a.is_empty() || b.is_empty() { return false; }
    if a.iter().any(|r| r.points.iter().any(|&p| point_in_rings(p, b)))
        || b.iter().any(|r| r.points.iter().any(|&p| point_in_rings(p, a)))
    {
        return true;
    }
    let ccw = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    for ra in a {
        let na = ra.points.len();
        for i in 0..na {
            let (p0, p1) = (ra.points[i], ra.points[(i + 1) % na]);
            for rb in b {
                let nb = rb.points.len();
                for j in 0..nb {
                    let (q0, q1) = (rb.points[j], rb.points[(j + 1) % nb]);
                    let (c1, c2, c3, c4) = (ccw(p0, p1, q0), ccw(p0, p1, q1), ccw(q0, q1, p0), ccw(q0, q1, p1));
                    if c1 * c2 < 0.0 && c3 * c4 < 0.0 { return true; }
                }
            }
        }
    }
    false
}

fn hulls_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn path_rings_in_layer(object: &VectorObject, id: ItemId, path: &PathItem) -> Option<([f64; 4], Vec<Ring>)> {
    let to_layer = object.outer_placement(id)?;
    let mut edge = 1u32;
    let flat = flatten_geometry(&path.geometry, path.fill_rule, |p| to_layer.map(p), 1.0, &mut edge);
    let rings = normalize_shape(&flat.rings, flat.rule);
    Some((rings_bounds(&rings)?, rings))
}

pub(super) fn balloon_for_text(object: &VectorObject, text_id: ItemId) -> Option<(ItemId, u64)> {
    let text = object.text_item(text_id)?;
    let TextState::Editable { frame, .. } = text.state() else { return None };
    if frame.kind != FrameKind::Area { return None; }
    for (link, part_key, in_regions) in frame.linked_operands() {
        if !in_regions { continue; }
        let pid = *text.links.get(usize::try_from(link).ok()?)?;
        let path = object.path_item(pid)?;
        if path.balloon.is_some() {
            let key = if part_key > 0 { part_key } else { path.balloon.as_ref()?.bodies.first()?.key };
            return Some((pid, key));
        }
    }
    None
}

pub(super) fn linked_texts_for_balloon(object: &VectorObject, path_id: ItemId) -> Vec<(ItemId, u64)> {
    let mut out = Vec::new();
    for text in object.texts() {
        if !text.links.contains(&path_id) { continue; }
        let TextState::Editable { frame, .. } = text.state() else { continue };
        for (link, key, in_reg) in frame.linked_operands() {
            if in_reg
                && usize::try_from(link).ok().and_then(|i| text.links.get(i)) == Some(&path_id)
                && !out.contains(&(text.id, key))
            {
                out.push((text.id, key));
            }
        }
    }
    out
}

pub(super) fn linked_text_for_body(object: &VectorObject, path_id: ItemId, body_key: u64) -> Option<ItemId> {
    linked_texts_for_balloon(object, path_id)
        .into_iter()
        .find(|&(_, k)| k == body_key)
        .map(|(tid, _)| tid)
}

fn only_item_beside_linked_texts(object: &VectorObject, items: &BTreeSet<ItemId>) -> Option<ItemId> {
    if !object.has_links() { return (items.len() == 1).then(|| *items.first().unwrap()); }
    let mut unlinked = items
        .iter()
        .copied()
        .filter(|&id| !balloon_for_text(object, id).is_some_and(|(bid, _)| items.contains(&bid) && object.same_parent(id, bid)));
    unlinked.next().filter(|_| unlinked.next().is_none())
}

fn linked_texts_for_balloons(object: &VectorObject, balloons: &BTreeSet<ItemId>, same_parent: bool) -> Vec<ItemId> {
    if balloons.is_empty() { return Vec::new(); }
    object.texts()
        .filter(|text| text.region_links().any(|(id, _)| balloons.contains(&id) && (!same_parent || object.same_parent(text.id, id))))
        .map(|text| text.id)
        .collect()
}

fn linked_texts_for_items(object: &VectorObject, items: &BTreeSet<ItemId>) -> Vec<ItemId> {
    if !object.has_links() { return Vec::new(); }
    let balloons: BTreeSet<ItemId> = object
        .selected_paths(items)
        .into_iter()
        .filter(|(_, p)| p.balloon.is_some())
        .map(|(_, p)| p.id)
        .collect();
    linked_texts_for_balloons(object, &balloons, false)
}

pub(super) fn balloons_have_words(object: &VectorObject, balloons: &BTreeSet<ItemId>) -> bool {
    !linked_texts_for_balloons(object, balloons, false).is_empty()
}

pub(super) fn balloons_keep_room(original: &VectorObject, moved: &VectorObject) -> bool {
    let sides = |object: &VectorObject, path: ItemId, key: u64| {
        let recipe = object.path_item(path)?.balloon.as_deref()?;
        let (body, placed) = (recipe.body(key)?, object.effective_placement(path)?);
        let ([_, _, w, h], (sin, cos)) = (baked_body_frame(body), body.rotation.sin_cos());
        let (u, v) = (placed.map_vector([w * cos, w * sin]), placed.map_vector([-h * sin, h * cos]));
        let area = (u[0] * v[1] - u[1] * v[0]).abs();
        Some([area / v[0].hypot(v[1]), area / u[0].hypot(u[1])])
    };
    moved.texts_to_lay_out(original).into_iter().filter_map(|id| moved.text_item(id)).all(|text| {
        let TextState::Editable { story, .. } = text.state() else { return true };
        let em = story_em(story) * moved.effective_placement(text.id).map_or(1., Affine64::max_scale);
        text.region_links().filter_map(|(path, key)| sides(original, path, key).zip(sides(moved, path, key)))
            .all(|(before, after)| (0..2).all(|i| after[i] >= ([1.5 * em, em][i]).min(before[i]) * (1. - 1e-6)))
    })
}

pub(super) fn motion_items_with_balloon_texts(object: &VectorObject, items: &Arc<BTreeSet<ItemId>>) -> Arc<BTreeSet<ItemId>> {
    if !object.has_links() { return items.clone(); }
    let balloons = object.subtree_balloon_ids(items);
    let extra = linked_texts_for_balloons(object, &balloons, false);
    if extra.iter().all(|id| items.contains(id)) { return items.clone(); }
    let mut out = (**items).clone();
    out.extend(extra);
    Arc::new(out)
}

pub(super) fn with_linked_balloon_texts(object: &VectorObject, items: &BTreeSet<ItemId>) -> BTreeSet<ItemId> {
    if !object.has_links() { return items.clone(); }
    let (mut all_balloons, mut selected_balloons, mut texts) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for (_, rec) in object.records() {
        match rec {
            Record::Path(p) if p.balloon.is_some() => {
                all_balloons.insert(p.id);
                if items.contains(&p.id) { selected_balloons.insert(p.id); }
            }
            Record::Text(t) if !t.links.is_empty() => texts.push(t),
            _ => {}
        }
    }
    let mut out = items.clone();
    for t in &texts {
        if !items.contains(&t.id) { continue; }
        let TextState::Editable { frame, .. } = t.state() else { continue };
        for (link, _, in_reg) in frame.linked_operands() {
            if in_reg
                && let Some(&bid) = usize::try_from(link).ok().and_then(|i| t.links.get(i))
                && all_balloons.contains(&bid)
                && object.same_parent(t.id, bid)
            {
                out.insert(bid);
                selected_balloons.insert(bid);
            }
        }
    }
    if !selected_balloons.is_empty() {
        for t in &texts {
            let TextState::Editable { frame, .. } = t.state() else { continue };
            if frame.linked_operands().any(|(link, _, in_reg)| {
                in_reg && usize::try_from(link).ok().and_then(|i| t.links.get(i))
                    .is_some_and(|id| selected_balloons.contains(id) && object.same_parent(t.id, *id))
            }) {
                out.insert(t.id);
            }
        }
    }
    out
}

pub(super) fn without_linked_balloon_texts(object: &VectorObject, mut items: BTreeSet<ItemId>) -> BTreeSet<ItemId> {
    for tid in linked_texts_for_items(object, &items) { items.remove(&tid); }
    items
}

pub(super) fn can_group_selection(object: &VectorObject, items: &BTreeSet<ItemId>) -> bool {
    if items.len() < 2 { return false; }
    if !object.has_links() {
        return !object.has_groups() || object.topmost_items(items).len() >= 2;
    }
    let mut first = None;
    let take = |id: ItemId| {
        let canon = balloon_for_text(object, id)
            .filter(|&(bid, _)| object.same_parent(id, bid))
            .map_or(id, |(bid, _)| bid);
        match first {
            None => { first = Some(canon); false }
            Some(prev) => prev != canon,
        }
    };
    if !object.has_groups() {
        items.iter().copied().any(take)
    } else {
        object.topmost_items(items).into_iter().any(take)
    }
}

#[cfg(test)]
std::thread_local! { static SHAPE_UNDER_FLATTENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(super) fn take_shape_under_flattens() -> usize { SHAPE_UNDER_FLATTENS.with(|c| c.replace(0)) }

fn flatten_for_hit(geo: &PathGeometry, rule: FillRule) -> Vec<Ring> {
    #[cfg(test)]
    SHAPE_UNDER_FLATTENS.with(|c| c.set(c.get() + 1));
    let mut edge = 1u32;
    let flat = flatten_geometry(geo, rule, |p| p, 0.5, &mut edge);
    normalize_shape(&flat.rings, flat.rule)
}

pub(super) fn balloon_body_containing_local(path: &PathItem, local: [f64; 2]) -> Option<u64> {
    for body in path.balloon.as_ref()?.bodies.iter().rev() {
        let [x, y, w, h] = body.frame;
        let raw = match &body.kind { BalloonBodyKind::Drawn { geometry, .. } => geometry.hull(), _ => [x, y, x + w, y + h] };
        let b = body_frame_transform(body).map_bounds(raw);
        if local[0] < b[0] - 2.0 || local[0] > b[2] + 2.0 || local[1] < b[1] - 2.0 || local[1] > b[3] + 2.0 { continue; }
        if let Ok((geo, rule)) = body.outline() && point_in_rings(local, &flatten_for_hit(&geo, rule)) { return Some(body.key); }
    }
    None
}

pub(super) fn balloon_body_at_local(path: &PathItem, local: [f64; 2]) -> Option<u64> {
    if let Some(key) = balloon_body_containing_local(path, local) {
        return Some(key);
    }
    let recipe = path.balloon.as_ref()?;
    recipe
        .bodies
        .iter()
        .min_by(|a, b| {
            let da = a.nearest_attachment(local).map_or_else(
                |_| {
                    let f = baked_body_frame(a);
                    distance(local, [f[0] + f[2] * 0.5, f[1] + f[3] * 0.5])
                },
                |(_, att)| distance(local, att.point),
            );
            let db = b.nearest_attachment(local).map_or_else(
                |_| {
                    let f = baked_body_frame(b);
                    distance(local, [f[0] + f[2] * 0.5, f[1] + f[3] * 0.5])
                },
                |(_, att)| distance(local, att.point),
            );
            da.total_cmp(&db)
        })
        .map(|b| b.key)
}

pub(super) fn area_sources_for(
    object: &VectorObject,
    text_id: ItemId,
    frame: &Frame,
    placement: Affine64,
    links: &[ItemId],
    balloon_override: Option<&BalloonPendingEdit>,
) -> Option<Arc<AreaSources>> {
    if frame.kind != FrameKind::Area && frame.exclusions.is_none() {
        return None;
    }
    let resolved_placement = if object.find(text_id).is_none()
        && let Some(&first_link) = links.first()
        && let Some(parent_outer) = object.outer_placement(first_link)
        && let Some(inv_obj) = object.transform().inverse()
    {
        inv_obj.compose(parent_outer).compose(placement)
    } else {
        placement
    };
    let mut sources = AreaSources::from_object(object, text_id, frame, resolved_placement, links).ok()?;
    match balloon_override {
        Some(BalloonPendingEdit::Recipe(pid, recipe)) => {
            for (&(link_idx, part_key), shape) in &mut sources.context.linked {
                if part_key > 0
                    && usize::try_from(link_idx).ok().and_then(|i| links.get(i)) == Some(pid)
                    && let Some(body) = recipe.body(part_key)
                    && let Ok((geo, rule)) = body.outline()
                {
                    shape.geometry = Arc::new(geo);
                    shape.rule = rule;
                    shape.body = Some(body.clone());
                }
            }
        }
        Some(BalloonPendingEdit::Clip(pid, clip)) => {
            let had_clip = object.path_item(*pid).is_some_and(|p| p.clip.is_some());
            for (&(link_idx, _), shape) in &mut sources.context.linked {
                if usize::try_from(link_idx).ok().and_then(|i| links.get(i)) != Some(pid) {
                    continue;
                }
                if had_clip && !shape.own_cuts.is_empty() {
                    shape.own_cuts.remove(0);
                }
                if let Some((geo, rule)) = clip
                    && let Some(inv) = shape.transform.inverse()
                {
                    shape.own_cuts.insert(
                        0,
                        AreaCut {
                            geometry: Arc::new(geo.clone()),
                            rule: *rule,
                            forward_maps: vec![PlaneMap::Affine(inv)],
                            inverse_affine: Some(shape.transform),
                        },
                    );
                }
            }
        }
        Some(BalloonPendingEdit::Moved(_)) | None => {}
    }
    Some(Arc::new(sources))
}

pub(super) fn compose_with_area(
    layout: &dyn TextLayout,
    story: &Arc<Story>,
    frame: &mut Arc<Frame>,
    area_sources: Option<&Arc<AreaSources>>,
    placement: Affine64,
    revision: u64,
    at_once: bool,
) -> Outcome {
    let compose = |frame: &Arc<Frame>| {
        let mut input = ComposeInput::new(story.clone(), frame.clone()).with_placement(placement);
        input.revision = revision;
        if let Some(sources) = area_sources {
            input = input.with_area_sources(sources.clone());
        }
        layout.compose(&input, &mut Work::default(), at_once)
    };
    let with_fit = |frame: &Frame, fit| Arc::new(Frame { fit, ..frame.clone() });
    let growing = BalloonFitChoice::Grow.frame_fit();
    if frame.fit.is_some_and(|fit| fit.mode == FitMode::Grow && fit.min_ratio == fit.max_ratio) { *frame = with_fit(frame, growing); }
    let outcome = compose(frame);
    let overflows = frame.fit == growing && matches!(&outcome, Outcome::Ready(proposal) if proposal.edit_map.overset.len > 0);
    let cropped = area_sources.filter(|_| overflows).into_iter().flat_map(|sources| sources.context.linked.values()).filter(|shape| !shape.own_cuts.is_empty());
    let Some(size) = cropped.filter_map(|shape| Some(shape.body.as_ref()?.scale.max(1.))).reduce(f64::max) else { return outcome };
    *frame = with_fit(frame, Some(FrameFit { mode: FitMode::Grow, min_ratio: size, max_ratio: size }));
    compose(frame)
}

pub(super) fn balloon_handles(path: &PathItem, active_body_key: u64, to_canvas: Affine64) -> Vec<BalloonHandle> {
    let Some(recipe) = path.balloon.as_deref() else { return Vec::new() };
    let mut handles = Vec::new();
    for tail in recipe.tails.iter() {
        let Ok(cl) = recipe.resolve_tail_centerline(tail) else { continue };
        if !matches!(tail.kind, BalloonTailKind::Link { .. })
            && let Some((_, end)) = centerline_ends(&cl)
        {
            handles.push(BalloonHandle {
                kind: BalloonHandleKind::TailTip { tail_key: tail.key },
                canvas_point: to_canvas.map(end),
            });
        }
        if let Some(mid) = centerline_midpoint(&cl) {
            handles.push(BalloonHandle {
                kind: BalloonHandleKind::TailMid { tail_key: tail.key },
                canvas_point: to_canvas.map(mid),
            });
        }
    }
    if let Some(body) = recipe.body(active_body_key).or_else(|| recipe.bodies.first()) {
        let m = to_canvas.compose(body_frame_transform(body));
        let [x, y, w, h] = body.frame;
        for corner in [[-1, -1], [0, -1], [1, -1], [1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0]] {
            let fx = x + w * (0.5 + 0.5 * f64::from(corner[0]));
            let fy = y + h * (0.5 + 0.5 * f64::from(corner[1]));
            handles.push(BalloonHandle {
                kind: BalloonHandleKind::Body { body_key: body.key, corner },
                canvas_point: m.map([fx, fy]),
            });
        }
    }
    handles
}

pub(super) type SelectedBalloonText = (OccurrenceHandle, ItemId, Option<(ItemId, u64)>);

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn balloon_margin_px_for(&self, is_cloud: bool) -> f64 {
        self.balloons.options.margin.map(f64::from).unwrap_or_else(|| default_margin_px_for(self.text_size(), is_cloud))
    }

    pub(super) fn balloon_margin_px(&self) -> f64 {
        self.balloon_margin_px_for(self.balloons.options.shape == BalloonShape::Cloud)
    }

    pub(super) fn balloon_em(&self, object: &VectorObject, path_id: ItemId, body_key: u64) -> f64 {
        linked_text_for_body(object, path_id, body_key)
            .or_else(|| linked_texts_for_balloon(object, path_id).first().map(|t| t.0))
            .and_then(|tid| object.text_item(tid))
            .and_then(|t| match t.state() { TextState::Editable { story, .. } => Some(story_em(story)), _ => None })
            .unwrap_or_else(|| self.text_size())
    }

    pub(super) fn balloon_settings(&mut self) -> Vec<ToolSetting> {
        let mut settings = self.balloons.options.settings(self.text_size(), self.localization());
        settings.extend(self.text_settings());
        settings
    }

    pub(super) fn balloon_options(&self) -> Vec<ToolOption> {
        self.balloons.options.options(self.localization())
    }

    pub(super) fn set_balloon_margin_setting(&mut self, value: f32) -> Result<(), String> {
        BalloonOptions::margin_control(self.text_size())
            .validate(value, MessageId::TOOL_BALLOON_MARGIN)
            .map_err(|reason| crate::WorkspaceValidationError::from(reason).message(self.localization()))?;
        self.balloons.options.margin = Some(value.round());
        Ok(())
    }

    pub(super) fn balloon_action(&mut self, action: BalloonAction) -> Result<UiChange, String> {
        match action {
            BalloonAction::SetShape { shape } => {
                let prev = self.balloons.options.shape;
                self.balloons.options.shape = shape;
                self.state.layer_tools.balloon_shape = shape;
                if self.layer_interaction.tool != LayerCanvasTool::Balloon {
                    return match self.dispatch(UiAction::Invoke { command: CommandId::Balloon }) {
                        Ok(change) => Ok(change),
                        Err(err) => {
                            self.balloons.options.shape = prev;
                            self.state.layer_tools.balloon_shape = prev;
                            Err(err)
                        }
                    };
                }
                if let Err(crate::session_gate::GateError::Deferred) = self.remember_tool_slots() {
                    self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::RememberToolSlots);
                }
                let mut changed = regions::BRUSH | regions::CANVAS_BAR | regions::COMMANDS | regions::LAYOUT;
                if self.update_slot_drawer() {
                    changed |= regions::CUSTOMIZATION;
                }
                self.refresh_tools();
                self.refresh_commands();
                return Ok(self.changed(changed, false));
            }
            BalloonAction::SetOutline { enabled } => {
                self.balloons.options.outline = enabled;
                self.refresh_tools();
                return Ok(self.changed(regions::BRUSH | regions::CANVAS_BAR, false));
            }
            BalloonAction::AddTail => self.add_balloon_tail()?,
            BalloonAction::RemoveTail => self.remove_balloon_tail()?,
            BalloonAction::MakeBalloon => self.make_balloon_from_path()?,
            BalloonAction::SetFit { mode } => self.set_selected_balloon_fit(mode)?,
            BalloonAction::SetMargin { px } => self.set_selected_balloon_margin(f64::from(px))?,
            BalloonAction::FlowAround => self.start_flow_around()?,
            BalloonAction::LinkBalloons => self.start_link_balloons()?,
            BalloonAction::SeparateBalloons => self.separate_selected_balloon()?,
            BalloonAction::CropAtPanel => self.start_crop_at_panel()?,
            BalloonAction::RemovePanelCrop => self.remove_selected_panel_crop()?,
        }
        self.layer_interaction.changed = true;
        self.refresh_tools();
        self.refresh_document();
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR, true))
    }

    pub(super) fn set_active_balloon_body(&mut self, layer: OccurrenceHandle, path_id: ItemId, body_key: u64) {
        self.balloons.active_body = Some((layer, path_id, body_key));
    }

    pub(super) fn active_balloon_body_key(&self, layer: OccurrenceHandle, path_id: ItemId, recipe: &BalloonRecipe) -> u64 {
        self.balloons
            .active_body
            .filter(|&(l, p, k)| l == layer && p == path_id && recipe.body(k).is_some())
            .map(|(_, _, k)| k)
            .unwrap_or_else(|| recipe.bodies[0].key)
    }

    fn selected_only_item(&self, layer: OccurrenceHandle) -> Option<(&VectorObject, ItemId)> {
        let sel = self.selected_vector_items().filter(|s| s.layer == layer)?;
        let object = self.engine.document().scene().vector_layer(layer)?;
        Some((object, only_item_beside_linked_texts(object, &sel.items)?))
    }

    fn selected_balloons_and_closed_shapes(&self) -> Option<(OccurrenceHandle, &VectorObject, Vec<ItemId>, Vec<ItemId>)> {
        let layer = self.vector_move_layer()?;
        let sel = self.selected_vector_items().filter(|s| s.layer == layer)?;
        let object = self.engine.document().scene().vector_layer(layer)?;
        let (mut balloons, mut shapes) = (Vec::new(), Vec::new());
        for (_, path) in object.selected_paths(&sel.items) {
            if path.balloon.is_some() {
                balloons.push(path.id);
            } else if path.geometry.subpaths().iter().any(|s| s.closed) {
                shapes.push(path.id);
            }
        }
        balloons.sort_unstable();
        Some((layer, object, balloons, shapes))
    }

    pub(super) fn selected_single_balloon(&self) -> Option<(OccurrenceHandle, ItemId, PathItem, Affine64)> {
        let layer = self.vector_move_layer()?;
        let (object, id) = self.selected_only_item(layer)?;
        let path = object.path_item(id)?;
        path.balloon.as_ref()?;
        let to_canvas = translation(self.engine.document().scene().occurrence_offset64(layer)).compose(object.outer_placement(id)?);
        Some((layer, id, path.clone(), to_canvas))
    }

    pub(super) fn balloon_active_body_corners(&self) -> Option<(OccurrenceHandle, ItemId, [[f64; 2]; 4])> {
        let (layer, id, path, to_canvas) = self.selected_single_balloon()?;
        let recipe = path.balloon.as_deref()?;
        let key = self.active_balloon_body_key(layer, id, recipe);
        let body = recipe.body(key).or_else(|| recipe.bodies.first())?;
        let m = to_canvas.compose(body_frame_transform(body));
        let [x, y, w, h] = body.frame;
        Some((layer, id, [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| m.map(p))))
    }

    pub(super) fn balloon_style_for_new(&self, em: f64) -> Arc<Style> {
        let mut entries = vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::WHITE), unknown: None })];
        if self.balloons.options.outline {
            let mut stroke = Stroke::new(Paint::color(RgbColor::BLACK), (em / 20.0).max(1.0));
            stroke.cap = Cap::Round;
            stroke.join = Join::Round;
            entries.push(PaintEntry::Stroke(stroke));
        }
        Arc::new(Style::new(entries))
    }

    pub(super) fn balloon_area_frame(&self, part_key: u64, grow: bool, is_cloud: bool) -> Arc<Frame> {
        Arc::new(Frame {
            block_align: Some(BlockAlign::Center),
            fit: grow.then(|| BalloonFitChoice::Grow.frame_fit()).flatten(),
            ..Frame::area(vec![Region {
                operands: Box::from([Operand::Linked { link: 0, part_key }]),
                padding: Padding::Disk(self.balloon_margin_px_for(is_cloud)),
            }])
        })
    }

    pub(super) fn balloon_paragraph_style() -> ParagraphStyle {
        ParagraphStyle {
            alignment: Some(TextAlign::Center),
            breaks: Some(LineBreaks::Even),
            ..ParagraphStyle::default()
        }
    }

    fn build_new_balloon_recipe(&self, local_frame: [f64; 4], em: f64) -> Result<BalloonRecipe, &'static str> {
        let kind = self.balloons.options.shape.body_kind(local_frame, em);
        let base = BalloonRecipe::single(kind, local_frame, 0.0, None)?;
        let body = base.body(1).ok_or("Balloon body missing")?;
        let (cl, base_w, tail_kind) = new_tail_spec(body, 0.5, em, true)?;
        Ok(base.add_tail(1, 0.5, cl, base_w, tail_kind)?.0)
    }

    fn create_balloon_at(&mut self, canvas_rect: [f64; 4]) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        self.finish_text()?;
        let em = self.text_size();
        let existing_layer = self
            .editing_vector_layer()
            .filter(|&layer| !self.engine.document().is_locked(layer));
        let (layer, path_id, created_layer) = if let Some(layer) = existing_layer {
            let doc = self.engine.document();
            let offset = doc.scene().occurrence_offset64(layer);
            let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
            let inv = object.inverse_transform();
            let local_em = em * inv.max_scale();
            let p0 = inv.map([canvas_rect[0] - offset[0], canvas_rect[1] - offset[1]]);
            let p1 = inv.map([canvas_rect[0] + canvas_rect[2] - offset[0], canvas_rect[1] + canvas_rect[3] - offset[1]]);
            let local_frame = [
                p0[0].min(p1[0]),
                p0[1].min(p1[1]),
                (p1[0] - p0[0]).abs().max(1.5 * local_em),
                (p1[1] - p0[1]).abs().max(local_em),
            ];
            let recipe = self.build_new_balloon_recipe(local_frame, local_em)?;
            let style = self.balloon_style_for_new(local_em);
            let (updated, pid) = object.with_balloon(recipe, style, None)?;
            let edit = doc.vector_object_edit(layer, updated).map_err(error)?;
            self.layer_edit(edit)?;
            (layer, pid, false)
        } else {
            let (_, _, _, shift) = self.new_layer_insertion(art_layers::NewPlacement::Above)?;
            let origin = shift.map(|v| -(v as f64));
            let local_frame = [
                canvas_rect[0] - origin[0],
                canvas_rect[1] - origin[1],
                canvas_rect[2].max(1.5 * em),
                canvas_rect[3].max(em),
            ];
            let recipe = self.build_new_balloon_recipe(local_frame, em)?;
            let style = self.balloon_style_for_new(em);
            let (object, pid) = VectorObject::default().with_balloon(recipe, style, None)?;
            let name = self.localization().text(MessageId::DOCUMENTS_BALLOON_LAYER_NAME).to_string();
            let layer = self.new_vector_layer(object, name)?;
            (layer, pid, true)
        };
        self.select_vector_items(layer, BTreeSet::from([path_id]))?;
        self.set_active_balloon_body(layer, path_id, 1);
        self.open_text_in_balloon(layer, path_id, 1, true, created_layer)
    }

    pub(super) fn balloon_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.layer_interaction.tool != LayerCanvasTool::Balloon { return Ok(false); }
        let point = [f64::from(p.x), f64::from(p.y)];
        match event.phase {
            PenPhase::Down => {
                self.balloons.draw = Some(BalloonDraw { start: point, end: point });
            }
            PenPhase::Move => {
                if let Some(draw) = &mut self.balloons.draw {
                    draw.end = point;
                }
            }
            PenPhase::Up => {
                let Some(draw) = self.balloons.draw.take() else { return Ok(true) };
                let (mut dx, mut dy) = (point[0] - draw.start[0], point[1] - draw.start[1]);
                if self.interaction.modifiers.shift {
                    let side = dx.abs().max(dy.abs());
                    dx = side.copysign(dx);
                    dy = side.copysign(dy);
                }
                let threshold = self.vector_drag_threshold();
                let em = self.text_size();
                if dx.abs().max(dy.abs()) <= threshold {
                    if let Some((layer, path_id, body_key)) = self.balloon_body_under(draw.start) {
                        self.open_or_edit_balloon_body(layer, path_id, body_key, Some(draw.start))?;
                    } else {
                        let (w, h) = (5.5 * em, 3.2 * em);
                        self.create_balloon_at([draw.start[0] - w * 0.5, draw.start[1] - h * 0.5, w, h])?;
                    }
                } else {
                    let x0 = draw.start[0].min(draw.start[0] + dx);
                    let y0 = draw.start[1].min(draw.start[1] + dy);
                    self.create_balloon_at([x0, y0, dx.abs().max(1.5 * em), dy.abs().max(em)])?;
                }
            }
            PenPhase::Cancel => {
                self.balloons.draw = None;
            }
            PenPhase::Hover => {}
        }
        self.layer_interaction.changed = true;
        Ok(true)
    }

    fn search_layers(&self) -> Vec<OccurrenceHandle> {
        let doc = self.engine.document();
        let working = doc.working.occurrence;
        working.into_iter().chain(doc.scene().order().iter().copied().filter(|&l| Some(l) != working)).collect()
    }

    fn shape_under(
        &self,
        layers: impl IntoIterator<Item = OccurrenceHandle>,
        point: [f64; 2],
        reach: f64,
        mut accepts: impl FnMut(&PathItem) -> bool,
    ) -> Option<(OccurrenceHandle, ItemId, u64, Affine64)> {
        let (doc, scene) = (self.engine.document(), self.engine.document().scene());
        for layer in layers {
            let Some(object) = scene.vector_layer(layer).filter(|_| doc.layer_is_visible(layer) && !doc.is_locked(layer)) else { continue };
            let [ox, oy] = scene.occurrence_offset64(layer);
            let query = object.inverse_transform().map_bounds([point[0] - ox - reach, point[1] - oy - reach, point[0] - ox + reach, point[1] - oy + reach]);
            for pos in self.with_vector_index(layer, |idx| idx.near(object, query)) {
                let Some(Record::Path(path)) = object.record(pos) else { continue };
                if !accepts(path) { continue; }
                let Some(to_canvas) = object.outer_placement(path.id).map(|m| translation([ox, oy]).compose(m)) else { continue };
                let Some(inv) = to_canvas.inverse() else { continue };
                let local = inv.map(point);
                if reach == 0.0 && path.balloon.is_some() {
                    if let Some(body_key) = balloon_body_containing_local(path, local) { return Some((layer, path.id, body_key, to_canvas)); }
                } else if point_in_rings(local, &flatten_for_hit(&path.geometry, path.fill_rule))
                    || (reach > 0.0 && path.nearest_segment(local, (reach * inv.max_scale()).max(1e-3)).is_some_and(|hit| {
                        distance(to_canvas.map(path.geometry.subpaths()[hit.subpath as usize].segment(hit.segment as usize).point(hit.t)), point) <= reach
                    }))
                {
                    return Some((layer, path.id, 0, to_canvas));
                }
            }
        }
        None
    }

    pub(super) fn balloon_body_in_layer(&self, layer: OccurrenceHandle, point: [f64; 2]) -> Option<(ItemId, u64)> {
        self.shape_under([layer], point, 0.0, |p| !p.hidden && !p.locked && p.balloon.is_some())
            .map(|(_, id, k, _)| (id, k))
    }

    pub(super) fn balloon_body_under(&self, point: [f64; 2]) -> Option<(OccurrenceHandle, ItemId, u64)> {
        self.shape_under(self.search_layers(), point, 0.0, |p| !p.hidden && !p.locked && p.balloon.is_some())
            .map(|(l, id, k, _)| (l, id, k))
    }

    pub(super) fn closed_shape_under(&self, point: [f64; 2]) -> Option<(OccurrenceHandle, ItemId, u64, bool)> {
        self.balloon_body_under(point)
            .map(|(l, id, k)| (l, id, k, true))
            .or_else(|| {
                self.shape_under(self.search_layers(), point, 0.0, |p| {
                    !p.hidden && !p.locked && p.balloon.is_none() && p.geometry.subpaths().iter().any(|s| s.closed)
                })
                .map(|(l, id, k, _)| (l, id, k, false))
            })
    }

    pub(super) fn open_or_edit_balloon_body(
        &mut self,
        layer: OccurrenceHandle,
        path_id: ItemId,
        body_key: u64,
        at: Option<[f64; 2]>,
    ) -> Result<(), String> {
        let existing = self
            .engine
            .document()
            .scene()
            .vector_layer(layer)
            .and_then(|obj| linked_text_for_body(obj, path_id, body_key));
        self.set_active_balloon_body(layer, path_id, body_key);
        if let Some(tid) = existing {
            self.edit_text(layer, tid, at)
        } else {
            self.open_text_in_balloon(layer, path_id, body_key, false, false)
        }
    }

    pub(super) fn begin_text_in_closed_shape(&mut self, point: [f64; 2]) -> Result<bool, String> {
        let Some((layer, path_id, part_key, is_balloon)) = self.closed_shape_under(point) else {
            return Ok(false);
        };
        if is_balloon {
            self.open_or_edit_balloon_body(layer, path_id, part_key, Some(point))?;
        } else {
            let existing = self
                .engine
                .document()
                .scene()
                .vector_layer(layer)
                .and_then(|obj| linked_text_for_body(obj, path_id, 0));
            if let Some(tid) = existing {
                self.edit_text(layer, tid, Some(point))?;
            } else {
                self.open_text_in_balloon(layer, path_id, 0, false, false)?;
            }
        }
        Ok(true)
    }

    pub(super) fn hit_balloon_handle(&self, point: [f64; 2], reach: super::transform_frame::HandleReach) -> Option<(OccurrenceHandle, ItemId, PathItem, Affine64, BalloonHandle)> {
        let (layer, path_id, path, to_canvas) = self.selected_single_balloon()?;
        let recipe = path.balloon.as_deref()?;
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        let handles = balloon_handles(&path, body_key, to_canvas);
        let (edge, other) = recipe.body(body_key).or_else(|| recipe.bodies.first()).map_or((reach.full, reach.full), |body| {
            let m = to_canvas.compose(body_frame_transform(body));
            let [x, y, w, h] = body.frame;
            reach.scale_reach([[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|q| m.map(q)), [2., 2.], point)
        });
        let priority = |kind: BalloonHandleKind| match kind {
            BalloonHandleKind::TailTip { .. } => 0u8,
            BalloonHandleKind::TailMid { .. } => 1u8,
            BalloonHandleKind::Body { .. } => 2u8,
        };
        let hit = handles
            .into_iter()
            .map(|h| (h, distance(h.canvas_point, point)))
            .filter(|(h, d)| *d <= if matches!(h.kind, BalloonHandleKind::Body { .. }) { edge } else { other })
            .min_by(|(a, da), (b, db)| {
                let (a_near, b_near) = (*da <= reach.near, *db <= reach.near);
                b_near.cmp(&a_near)
                    .then_with(|| if a_near { priority(a.kind).cmp(&priority(b.kind)) } else { std::cmp::Ordering::Equal })
                    .then_with(|| da.total_cmp(db))
                    .then_with(|| priority(a.kind).cmp(&priority(b.kind)))
            })
            .map(|(h, _)| h)?;
        Some((layer, path_id, path, to_canvas, hit))
    }

    pub(super) fn balloon_handle_hit_data(&self) -> Option<super::canvas_hits::BalloonHandlesHit> {
        let (layer, path_id, path, to_canvas) = self.selected_single_balloon()?;
        let recipe = path.balloon.as_deref()?;
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        let body = recipe.body(body_key).or_else(|| recipe.bodies.first())?;
        let m = to_canvas.compose(body_frame_transform(body));
        let [x, y, w, h] = body.frame;
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|q| m.map(q));
        let handles = balloon_handles(&path, body_key, to_canvas)
            .into_iter()
            .map(|h| (h.canvas_point, matches!(h.kind, BalloonHandleKind::Body { .. })))
            .collect();
        Some((corners, handles))
    }

    #[cfg(test)]
    pub(super) fn balloon_handle_grips(&self) -> Vec<[f64; 2]> {
        let Some((layer, path_id, path, to_canvas)) = self.selected_single_balloon() else {
            return Vec::new();
        };
        let Some(recipe) = path.balloon.as_deref() else { return Vec::new() };
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        balloon_handles(&path, body_key, to_canvas).into_iter().map(|h| h.canvas_point).collect()
    }

    pub(super) fn balloon_handle_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        let point = [f64::from(p.x), f64::from(p.y)];
        match event.phase {
            PenPhase::Down => {
                let reach = self.handle_reach(event.tool);
                let Some((layer, path_id, path, to_canvas, handle)) = self.hit_balloon_handle(point, reach) else {
                    return Ok(false);
                };
                if let Some((lock, holder)) = self.engine.document().position_lock_holder(layer) {
                    return Err(super::notices::lock_holder_text(
                        self.engine.document(), lock, holder,
                        MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization(),
                    ).to_string());
                }
                let Some(inv) = to_canvas.inverse() else { return Ok(false) };
                let Some(original_object) = self.engine.document().scene().vector_layer(layer).cloned() else {
                    return Ok(false);
                };
                let Some(original_recipe) = path.balloon.as_deref().cloned() else { return Ok(false) };
                let (baked_frame, baked_rot, linked_texts, em) = match handle.kind {
                    BalloonHandleKind::Body { body_key, .. } => {
                        let body = original_recipe.body(body_key).ok_or("Balloon body missing")?;
                        let linked = linked_texts_for_balloon(&original_object, path_id)
                            .into_iter()
                            .filter(|&(_, k)| k == body_key || k == 0)
                            .map(|(tid, _)| tid)
                            .collect();
                        (baked_body_frame(body), body.rotation, linked, self.balloon_em(&original_object, path_id, body_key))
                    }
                    _ => ([0.0; 4], 0.0, Vec::new(), self.text_size()),
                };
                if let BalloonHandleKind::TailTip { tail_key } | BalloonHandleKind::TailMid { tail_key } = handle.kind
                    && original_recipe.tail(tail_key).is_some_and(|t| !matches!(t.kind, BalloonTailKind::Link { .. }))
                {
                    self.balloons.last_tail = Some((layer, path_id, tail_key));
                }
                self.vector_taps.clear_sequence();
                if !linked_texts.is_empty() {
                    self.preload_text_fonts(layer, &linked_texts);
                }
                self.balloons.handle_drag = Some(BalloonHandleDrag {
                    layer,
                    path_id,
                    handle: handle.kind,
                    original_object,
                    original_recipe,
                    to_canvas,
                    start_local: inv.map(point),
                    baked_frame,
                    baked_rot,
                    em,
                    latest_recipe: None,
                    linked_texts,
                    moved: false,
                });
                Ok(true)
            }
            PenPhase::Move => {
                if self.balloons.handle_drag.is_none() { return Ok(false); }
                self.update_balloon_handle_drag(point)?;
                Ok(true)
            }
            PenPhase::Up => {
                if self.balloons.handle_drag.is_none() { return Ok(false); }
                self.update_balloon_handle_drag(point)?;
                self.finish_balloon_handle_drag()?;
                Ok(true)
            }
            PenPhase::Cancel => Ok(self.cancel_balloon_handle_drag()),
            PenPhase::Hover => Ok(self.balloons.handle_drag.is_some()),
        }
    }

    fn update_balloon_handle_drag(&mut self, canvas_point: [f64; 2]) -> Result<(), String> {
        let shift = self.interaction.modifiers.shift;
        let alt = self.interaction.modifiers.alt;
        let threshold = self.vector_drag_threshold();
        let Some(drag) = self.balloons.handle_drag.as_mut() else { return Ok(()) };
        let Some(inv) = drag.to_canvas.inverse() else { return Ok(()) };
        let local = inv.map(canvas_point);
        if !drag.moved && distance(local, drag.start_local) * drag.to_canvas.max_scale() <= threshold {
            return Ok(());
        }
        drag.moved = true;
        let next_recipe = match drag.handle {
            BalloonHandleKind::TailTip { tail_key } => {
                let tail = drag.original_recipe.tail(tail_key).ok_or("Balloon tail missing")?;
                let orig_cl = drag.original_recipe.resolve_tail_centerline(tail)?;
                let body = drag.original_recipe.body(tail.body_key).ok_or("Balloon body missing")?;
                let (attach, att) = body.nearest_attachment(local)?;
                let cl = retarget_tail_centerline(&orig_cl, att.point, local)?;
                drag.original_recipe.edit_tail(tail_key, |t| {
                    t.attach = attach;
                    t.centerline = cl;
                })?
            }
            BalloonHandleKind::TailMid { tail_key } => {
                let tail = drag.original_recipe.tail(tail_key).ok_or("Balloon tail missing")?;
                let cl = drag.original_recipe.resolve_tail_centerline(tail)?;
                let (start, end) = centerline_ends(&cl).ok_or("Balloon tail centerline invalid")?;
                let bent = quadratic_cubic_geo(start, local, end)?;
                drag.original_recipe.edit_tail(tail_key, |t| {
                    t.centerline = bent;
                })?
            }
            BalloonHandleKind::Body { body_key, corner } => {
                let [ox, oy, ow, oh] = drag.baked_frame;
                let (cx, cy) = (ox + ow * 0.5, oy + oh * 0.5);
                let (s, k) = (-drag.baked_rot).sin_cos();
                let unrot = |p: [f64; 2]| {
                    let (dx, dy) = (p[0] - cx, p[1] - cy);
                    [cx + k * dx - s * dy, cy + s * dx + k * dy]
                };
                let (p0, p1) = (unrot(drag.start_local), unrot(local));
                let (mut dx, mut dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let (mut nx0, mut ny0, mut nx1, mut ny1) = (ox, oy, ox + ow, oy + oh);
                if corner[0] < 0 { nx0 += dx; if alt { nx1 -= dx; } }
                if corner[0] > 0 { nx1 += dx; if alt { nx0 -= dx; } }
                if corner[1] < 0 { ny0 += dy; if alt { ny1 -= dy; } }
                if corner[1] > 0 { ny1 += dy; if alt { ny0 -= dy; } }
                let (min_w, min_h) = (1.5 * drag.em, drag.em);
                if nx1 - nx0 < min_w {
                    if corner[0] < 0 { nx0 = nx1 - min_w; } else { nx1 = nx0 + min_w; }
                }
                if ny1 - ny0 < min_h {
                    if corner[1] < 0 { ny0 = ny1 - min_h; } else { ny1 = ny0 + min_h; }
                }
                if shift && corner[0] != 0 && corner[1] != 0 {
                    let aspect = ow / oh.max(1e-6);
                    let (w, h) = (nx1 - nx0, ny1 - ny0);
                    let (tw, th) = if w / h > aspect { (w, (w / aspect).max(min_h)) } else { ((h * aspect).max(min_w), h) };
                    dx = tw - w;
                    dy = th - h;
                    if corner[0] < 0 { nx0 -= dx; } else { nx1 += dx; }
                    if corner[1] < 0 { ny0 -= dy; } else { ny1 += dy; }
                }
                let next_frame = [nx0, ny0, nx1 - nx0, ny1 - ny0];
                let ncx = nx0 + next_frame[2] * 0.5;
                let ncy = ny0 + next_frame[3] * 0.5;
                let (sr, kr) = drag.baked_rot.sin_cos();
                let (dcx, dcy) = (ncx - cx, ncy - cy);
                let world_cx = cx + kr * dcx - sr * dcy;
                let world_cy = cy + sr * dcx + kr * dcy;
                let final_frame = [world_cx - next_frame[2] * 0.5, world_cy - next_frame[3] * 0.5, next_frame[2], next_frame[3]];
                drag.original_recipe.resize_body(body_key, final_frame)?
            }
        };
        if drag.latest_recipe.as_ref().unwrap_or(&drag.original_recipe) == &next_recipe {
            return Ok(());
        }
        let layer = drag.layer;
        let path_id = drag.path_id;
        let linked = drag.linked_texts.clone();
        let preview_base = drag.original_object.clone();
        drag.latest_recipe = Some(next_recipe.clone());
        if !self.queue_balloon_recipe_edit(layer, path_id, &linked, next_recipe.clone(), preview_base.clone(), TextEditMode::Preview, true, false)?
            && let Ok(preview_obj) = preview_base.edit_balloon(path_id, next_recipe, &[])
        {
            let edit = self.engine.document().vector_object_edit(layer, preview_obj).map_err(error)?;
            self.engine.preview_edit(edit).map_err(error)?;
        }
        self.layer_interaction.changed = true;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_balloon_recipe_edit(
        &mut self,
        layer: OccurrenceHandle,
        path_id: ItemId,
        linked: &[ItemId],
        next_recipe: BalloonRecipe,
        base_obj: VectorObject,
        mode: TextEditMode,
        clear_grow: bool,
        refresh_tools: bool,
    ) -> Result<bool, String> {
        if self.text_layout_ref().is_none() { return Ok(false); }
        let changes: Vec<_> = linked.iter().filter_map(|&tid| {
            let text = base_obj.text_item(tid)?;
            let TextState::Editable { story, frame, result: Some(_) } = text.state() else { return None };
            let next_frame = if clear_grow && frame.fit.is_some_and(|f| f.mode == FitMode::Grow) {
                Arc::new(Frame { fit: None, ..(**frame).clone() })
            } else {
                frame.clone()
            };
            Some(TextChange {
                item: tid,
                story: story.clone(),
                frame: next_frame,
                placement: text.placement,
                first_baseline: None,
            })
        }).collect();
        if changes.is_empty() { return Ok(false); }
        self.queue_text_edits_with_balloon(
            layer,
            changes,
            mode,
            refresh_tools,
            Some((BalloonPendingEdit::Recipe(path_id, next_recipe), base_obj)),
        )?;
        Ok(true)
    }

    fn finish_balloon_handle_drag(&mut self) -> Result<(), String> {
        let Some(drag) = self.balloons.handle_drag.take() else { return Ok(()) };
        let Some(final_recipe) = drag.latest_recipe.filter(|_| drag.moved) else {
            return Ok(());
        };
        if let Some(&tid) = drag.linked_texts.first()
            && self.text_edits.pending_for(drag.layer, tid).is_some()
        {
            if final_recipe == drag.original_recipe {
                self.cancel_pending_text_edit();
            } else {
                self.commit_pending_text_edit()?;
            }
            self.layer_interaction.changed = true;
            return Ok(());
        }
        let restore = self.engine.document().vector_object_edit(drag.layer, drag.original_object.clone()).map_err(error)?;
        self.engine.preview_edit(restore).map_err(error)?;
        if final_recipe != drag.original_recipe {
            let updated = drag.original_object.edit_balloon(drag.path_id, final_recipe, &[])?;
            if updated != drag.original_object {
                let edit = self.engine.document().vector_object_edit(drag.layer, updated).map_err(error)?;
                self.layer_edit(edit)?;
            }
        }
        self.layer_interaction.changed = true;
        Ok(())
    }

    pub(super) fn cancel_balloon_handle_drag(&mut self) -> bool {
        let drew = self.balloons.draw.take().is_some();
        let Some(drag) = self.balloons.handle_drag.take() else {
            if drew { self.layer_interaction.changed = true; }
            return drew;
        };
        self.cancel_pending_text_edit();
        if let Ok(restore) = self.engine.document().vector_object_edit(drag.layer, drag.original_object) {
            let _ = self.engine.preview_edit(restore);
        }
        self.layer_interaction.changed = true;
        true
    }

    pub(super) fn try_join_dropped_balloon(
        &self,
        moved: &VectorObject,
        items: &BTreeSet<ItemId>,
    ) -> Option<(VectorObject, ItemId, u64)> {
        let src_id = only_item_beside_linked_texts(moved, items)?;
        let src_path = moved.path_item(src_id)?;
        if src_path.balloon.is_none() || src_path.locked { return None; }
        let src_parent = moved.parent_of(src_id)?;
        let (src_bounds, src_rings) = path_rings_in_layer(moved, src_id, src_path)?;
        for (_, rec) in moved.records() {
            let Record::Path(dst_path) = rec else { continue };
            if dst_path.id == src_id || dst_path.balloon.is_none() || dst_path.hidden || dst_path.locked {
                continue;
            }
            if moved.parent_of(dst_path.id) != Some(src_parent) {
                continue;
            }
            let Some((dst_bounds, dst_rings)) = path_rings_in_layer(moved, dst_path.id, dst_path) else {
                continue;
            };
            if !hulls_overlap(src_bounds, dst_bounds) || !rings_overlap(&src_rings, &dst_rings) {
                continue;
            }
            if let Ok((joined, key_map, _)) = moved.join_balloons(dst_path.id, src_id, None, &[]) {
                let first_mapped = key_map.values().next().copied().unwrap_or(1);
                return Some((joined, dst_path.id, first_mapped));
            }
        }
        None
    }

    pub(super) fn cancel_balloon_prop_preview(&mut self) -> bool {
        let Some((layer, original)) = self.balloons.prop_preview.take() else { return false };
        let doc = self.engine.document();
        if let Some(handle) = doc.scene().vector_handle(layer)
            && let Ok(change) = layer_core::RecordChange::replace(&doc.artwork.vectors, handle, Some(original))
        {
            let _ = self.engine.preview_edit(layer_core::Edit::Vector(change));
        }
        self.layer_interaction.changed = true;
        true
    }

    pub(super) fn choosing_balloon_target(&self) -> bool {
        self.balloons.pick.is_some()
    }

    pub(super) fn balloon_pick_caption(&self) -> Option<MessageId> {
        match self.balloons.pick? {
            BalloonPickMode::FlowAround { .. } => Some(MessageId::BALLOON_CHOOSE_FLOW_SHAPE),
            BalloonPickMode::Link { .. } => Some(MessageId::BALLOON_CHOOSE_LINK_BALLOON),
            BalloonPickMode::CropPanel { .. } => Some(MessageId::BALLOON_CHOOSE_PANEL_SHAPE),
        }
    }

    pub(super) fn cancel_balloon_pick(&mut self) -> bool {
        let was = self.balloons.pick.take().is_some();
        if was { self.layer_interaction.changed = true; }
        was
    }

    pub(super) fn reconcile_balloon_pick(&mut self) -> u32 {
        let stays = match self.balloons.pick {
            None => return 0,
            Some(BalloonPickMode::FlowAround { layer, text_id, source_path }) => {
                self.vector_move_layer() == Some(layer)
                    && !self.typing.open()
                    && (self.selected_text() == Some((layer, text_id))
                        || source_path.is_some_and(|pid| {
                            self.selected_single_balloon().is_some_and(|(l, p, _, _)| l == layer && p == pid)
                        }))
            }
            Some(BalloonPickMode::Link { layer, path_id, .. } | BalloonPickMode::CropPanel { layer, path_id }) => {
                self.vector_move_layer() == Some(layer)
                    && !self.typing.open()
                    && self.selected_single_balloon().is_some_and(|(l, p, _, _)| l == layer && p == path_id)
            }
        };
        if stays || !self.cancel_balloon_pick() { 0 } else { regions::CANVAS_BAR }
    }

    fn pick_candidate_under(&self, mode: BalloonPickMode, point: [f64; 2], reach: f64) -> Option<(ItemId, Affine64)> {
        let object = self.engine.document().scene().vector_layer(mode.layer())?;
        let anchor_parent = match mode {
            BalloonPickMode::FlowAround { text_id, source_path, .. } => object.parent_of(source_path.unwrap_or(text_id))?,
            BalloonPickMode::Link { path_id, .. } | BalloonPickMode::CropPanel { path_id, .. } => object.parent_of(path_id)?,
        };
        self.shape_under([mode.layer()], point, reach, |path| {
            if path.hidden || path.locked || object.parent_of(path.id) != Some(anchor_parent) { return false; }
            match mode {
                BalloonPickMode::FlowAround { source_path, .. } => {
                    Some(path.id) != source_path && path.geometry.subpaths().iter().any(|s| s.closed)
                }
                BalloonPickMode::Link { path_id, .. } => path.id != path_id && path.balloon.is_some(),
                BalloonPickMode::CropPanel { path_id, .. } => {
                    path.id != path_id && path.balloon.is_none() && path.geometry.subpaths().iter().any(|s| s.closed)
                }
            }
        })
        .map(|(_, id, _, plane)| (id, plane))
    }

    pub(super) fn choose_balloon_target(&mut self, point: [f64; 2], reach: f64) -> Result<bool, String> {
        let Some(mode) = self.balloons.pick else { return Ok(false) };
        let Some((picked_id, to_canvas)) = self.pick_candidate_under(mode, point, reach) else {
            return Ok(true);
        };
        self.cancel_balloon_pick();
        match mode {
            BalloonPickMode::FlowAround { layer, text_id, .. } => {
                self.add_flow_around_shapes(layer, text_id, &[picked_id])?;
            }
            BalloonPickMode::Link { layer, path_id, body_key } => {
                let picked_body = to_canvas.inverse().and_then(|inv| {
                    let object = self.engine.document().scene().vector_layer(layer)?;
                    let path = object.path_item(picked_id)?;
                    balloon_body_at_local(path, inv.map(point))
                });
                self.link_two_balloons(layer, path_id, picked_id, Some(body_key), picked_body)?;
            }
            BalloonPickMode::CropPanel { layer, path_id } => {
                self.crop_balloon_to_panel(layer, path_id, picked_id)?;
            }
        }
        self.refresh_tools();
        self.refresh_document();
        self.refresh_commands();
        Ok(true)
    }

    pub(super) fn selected_balloon_text(&self) -> Option<SelectedBalloonText> {
        if let Some((layer, pid, path, _)) = self.selected_single_balloon() {
            let recipe = path.balloon.as_deref()?;
            let body_key = self.active_balloon_body_key(layer, pid, recipe);
            let object = self.engine.document().scene().vector_layer(layer)?;
            let tid = linked_text_for_body(object, pid, body_key)?;
            return Some((layer, tid, Some((pid, body_key))));
        }
        let (layer, tid) = self.selected_text()?;
        let object = self.engine.document().scene().vector_layer(layer)?;
        let text = object.text_item(tid)?;
        let TextState::Editable { frame, .. } = text.state() else { return None };
        if frame.kind != FrameKind::Area { return None; }
        let link = balloon_for_text(object, tid);
        Some((layer, tid, link))
    }

    pub(super) fn selected_balloon_bar_values(&self) -> Option<(BalloonFitChoice, f64, f64, bool, bool)> {
        let (layer, pid, path, _) = self.selected_single_balloon()?;
        let recipe = path.balloon.as_deref()?;
        let body_key = self.active_balloon_body_key(layer, pid, recipe);
        let object = self.engine.document().scene().vector_layer(layer)?;
        let tid = linked_text_for_body(object, pid, body_key);
        let is_cloud = recipe.body(body_key).is_some_and(|b| matches!(b.kind, BalloonBodyKind::Cloud { .. }));
        let (fit, margin, em) = if let Some(tid) = tid
            && let Some(ed) = self.editable_text_with_transforms(layer, tid)
        {
            let em = story_em(&ed.story);
            let pad = ed.frame.regions.as_deref().and_then(|r| r.first()).map(|r| r.padding);
            let m = match pad {
                Some(Padding::Disk(d)) => d,
                Some(Padding::Edges(e)) => e[0],
                None => default_margin_px_for(em, is_cloud),
            };
            (BalloonFitChoice::from_frame(&ed.frame), m, em)
        } else {
            (BalloonFitChoice::Grow, self.balloon_margin_px_for(is_cloud), self.text_size())
        };
        Some((fit, margin, em, recipe.bodies.len() > 1, path.clip.is_some()))
    }

    pub(super) fn selected_two_balloons(&self) -> Option<(OccurrenceHandle, ItemId, ItemId)> {
        let (layer, object, balloons, _) = self.selected_balloons_and_closed_shapes()?;
        let [a, b] = balloons[..] else { return None };
        object.same_parent(a, b).then_some((layer, a, b))
    }

    pub(super) fn balloon_more_state(&self) -> Option<(bool, bool, bool, bool, bool)> {
        if let Some((_, _, _, _)) = self.selected_single_balloon() {
            let (_, _, _, can_separate, has_clip) = self.selected_balloon_bar_values()?;
            let has_text = self.selected_balloon_text().is_some();
            return Some((has_text, true, can_separate, true, has_clip));
        }
        let (_, object, balloons, shapes) = self.selected_balloons_and_closed_shapes()?;
        match balloons[..] {
            [a, b] if object.same_parent(a, b) => return Some((false, true, false, false, false)),
            [bid] => {
                let count = if !object.has_groups() {
                    shapes.len()
                } else {
                    shapes.iter().filter(|&&id| object.same_parent(bid, id)).take(2).count()
                };
                if count > 0 {
                    let has_text = !linked_texts_for_balloon(object, bid).is_empty();
                    let has_clip = object.path_item(bid).is_some_and(|p| p.clip.is_some());
                    return Some((has_text, false, false, count == 1, has_clip));
                }
            }
            _ => {}
        }
        if self.selected_balloon_text().is_some() {
            return Some((true, false, false, false, false));
        }
        None
    }

    fn add_balloon_tail(&mut self) -> Result<(), String> {
        let Some((layer, path_id, path, _)) = self.selected_single_balloon() else {
            return Ok(());
        };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(recipe) = path.balloon.as_deref() else { return Ok(()) };
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        let body = recipe.body(body_key).ok_or("Balloon body missing")?;
        let existing: Vec<f64> = recipe
            .tails
            .iter()
            .filter(|t| t.body_key == body_key)
            .map(|t| t.attach)
            .collect();
        let attach = [0.5, 0.35, 0.65, 0.2, 0.8, 0.0]
            .into_iter()
            .find(|&cand| existing.iter().all(|&e| (e - cand).abs().min(1.0 - (e - cand).abs()) > 0.08))
            .unwrap_or(0.5);
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let em = self.balloon_em(object, path_id, body_key);
        let (cl, base_w, tail_kind) = new_tail_spec(body, attach, em, false)?;
        let (next_recipe, new_key) = recipe.add_tail(body_key, attach, cl, base_w, tail_kind)?;
        let updated = object.edit_balloon(path_id, next_recipe, &[])?;
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)?;
        self.balloons.last_tail = Some((layer, path_id, new_key));
        Ok(())
    }

    fn balloon_tail_to_remove(&self) -> Option<(OccurrenceHandle, ItemId, u64)> {
        let (layer, path_id, path, _) = self.selected_single_balloon()?;
        let recipe = path.balloon.as_deref()?;
        let is_tail = |key| recipe.tail(key).is_some_and(|t| !matches!(t.kind, BalloonTailKind::Link { .. }));
        if let Some((l, p, key)) = self.balloons.last_tail && l == layer && p == path_id && is_tail(key) {
            return Some((layer, path_id, key));
        }
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        let key = recipe.tails.iter().rev()
            .find(|t| t.body_key == body_key && !matches!(t.kind, BalloonTailKind::Link { .. }))
            .or_else(|| recipe.tails.iter().rev().find(|t| !matches!(t.kind, BalloonTailKind::Link { .. })))
            .map(|t| t.key)?;
        Some((layer, path_id, key))
    }

    pub(super) fn balloon_remove_tail_enabled(&self) -> bool {
        self.vector_paths_editable() && self.balloon_tail_to_remove().is_some()
    }

    fn remove_balloon_tail(&mut self) -> Result<(), String> {
        let Some((layer, path_id, tail_key)) = self.balloon_tail_to_remove() else { return Ok(()); };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let Some(recipe) = object.path_item(path_id).and_then(|p| p.balloon.as_deref()) else { return Ok(()); };
        let next_recipe = recipe.remove_tail(tail_key)?;
        let updated = object.edit_balloon(path_id, next_recipe, &[])?;
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)?;
        if self.balloons.last_tail == Some((layer, path_id, tail_key)) {
            self.balloons.last_tail = None;
        }
        Ok(())
    }

    pub(super) fn selected_plain_closed_path(&self) -> Option<(OccurrenceHandle, ItemId)> {
        let layer = self.vector_move_layer()?;
        let (object, id) = self.selected_only_item(layer)?;
        let is_plain_closed = |path: &PathItem| {
            path.balloon.is_none()
                && !path.hidden
                && !path.locked
                && !path.geometry.subpaths().is_empty()
                && path.geometry.subpaths().iter().all(|s| s.closed)
        };
        if let Some(path) = object.path_item(id) {
            return is_plain_closed(path).then_some((layer, id));
        }
        let text = object.text_item(id)?;
        let TextState::Editable { frame, .. } = text.state() else { return None };
        if frame.kind != FrameKind::Area { return None; }
        let mut linked = None;
        for (link, _, in_reg) in frame.linked_operands() {
            if !in_reg { continue; }
            let pid = usize::try_from(link).ok().and_then(|i| text.links.get(i).copied())?;
            match linked {
                None => linked = Some(pid),
                Some(prev) if prev == pid => {}
                Some(_) => return None,
            }
        }
        let pid = linked?;
        let path = object.path_item(pid)?;
        is_plain_closed(path).then_some((layer, pid))
    }

    pub(super) fn balloon_make_balloon_enabled(&self) -> bool {
        self.vector_paths_editable() && self.selected_plain_closed_path().is_some()
    }

    fn make_balloon_from_path(&mut self) -> Result<(), String> {
        let Some((layer, path_id)) = self.selected_plain_closed_path() else { return Ok(()); };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let path = object.path_item(path_id).ok_or("Path missing")?;
        let recipe = BalloonRecipe::from_closed_path(path.geometry.clone(), path.fill_rule)?;
        let body = recipe.body(1).ok_or("Balloon body missing")?;
        let em = self.balloon_em(object, path_id, 1);
        let (cl, base_w, tail_kind) = new_tail_spec(body, 0.5, em, false)?;
        let (next_recipe, tail_key) = recipe.add_tail(1, 0.5, cl, base_w, tail_kind)?;
        let updates: Vec<TextUpdate> = linked_texts_for_balloon(object, path_id).into_iter().filter(|&(_, k)| k == 0).filter_map(|(tid, _)| {
            let text = object.text_item(tid)?;
            let TextState::Editable { frame, result: Some(res), .. } = text.state() else { return None };
            let mut nf = (**frame).clone();
            if let Some(regs) = nf.regions.as_mut() {
                for op in regs.iter_mut().flat_map(|r| r.operands.iter_mut()) {
                    if let Operand::Linked { link, part_key } = op
                        && *part_key == 0 && usize::try_from(*link).ok().and_then(|i| text.links.get(i)) == Some(&path_id)
                    {
                        *part_key = 1;
                    }
                }
            }
            Some(TextUpdate { id: tid, story: None, frame: Some(Arc::new(nf)), result: res.clone(), media: None, placement: None })
        }).collect();
        let updated = object.edit_balloon(path_id, next_recipe, &updates)?;
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)?;
        self.set_active_balloon_body(layer, path_id, 1);
        self.balloons.last_tail = Some((layer, path_id, tail_key));
        Ok(())
    }

    pub(super) fn apply_fit_mode(
        &mut self,
        layer: OccurrenceHandle,
        tid: ItemId,
        balloon_link: Option<(ItemId, u64)>,
        mode: BalloonFitChoice,
        edit_mode: TextEditMode,
    ) -> Result<(), String> {
        let Some(ed) = self.editable_text_with_transforms(layer, tid) else { return Ok(()) };
        if mode == BalloonFitChoice::Grow && balloon_link.is_none() {
            return Ok(());
        }
        let next_frame = Arc::new(Frame { fit: mode.frame_fit(), ..(*ed.frame).clone() });
        let leaving_grow = ed.frame.fit.is_some_and(|f| f.mode == FitMode::Grow) && mode != BalloonFitChoice::Grow;
        if leaving_grow
            && let Some((pid, body_key)) = balloon_link
            && let Some(object) = self.engine.document().scene().vector_layer(layer).cloned()
            && let Some(path) = object.path_item(pid)
            && let Some(recipe) = path.balloon.as_deref()
            && let Some(body) = recipe.body(body_key)
            && (body.scale - 1.0).abs() > 1e-6
        {
            let baked = baked_body_frame(body);
            let next_recipe = recipe.resize_body(body_key, baked)?;
            let change = TextChange { item: tid, story: ed.story, frame: next_frame, placement: ed.placement, first_baseline: None };
            self.queue_text_edits_with_balloon(layer, vec![change], edit_mode, true, Some((BalloonPendingEdit::Recipe(pid, next_recipe), object)))?;
            return Ok(());
        }
        let _ = self.queue_text_edit((layer, tid), (*ed.story).clone(), next_frame, ed.placement, edit_mode, true)?;
        Ok(())
    }

    fn set_selected_balloon_fit(&mut self, mode: BalloonFitChoice) -> Result<(), String> {
        let Some((layer, tid, link)) = self.selected_balloon_text() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        self.apply_fit_mode(layer, tid, link, mode, TextEditMode::Commit)
    }

    fn set_selected_balloon_margin(&mut self, px: f64) -> Result<(), String> {
        let px = px.clamp(0.0, MAX_BALLOON_PX);
        self.balloons.options.margin = Some((px as f32).round());
        let Some((layer, tid, _)) = self.selected_balloon_text() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(ed) = self.editable_text_with_transforms(layer, tid) else { return Ok(()) };
        let mut next = (*ed.frame).clone();
        if let Some(regions) = next.regions.as_mut()
            && let Some(first) = regions.first_mut()
        {
            first.padding = Padding::Disk(px);
        }
        let _ = self.queue_text_edit((layer, tid), (*ed.story).clone(), Arc::new(next), ed.placement, TextEditMode::Commit, true)?;
        Ok(())
    }

    fn start_flow_around(&mut self) -> Result<(), String> {
        if let Some((layer, object, balloons, shapes)) = self.selected_balloons_and_closed_shapes()
            && let [bid] = balloons[..]
        {
            let shapes: Vec<ItemId> = if !object.has_groups() {
                shapes
            } else {
                shapes.into_iter().filter(|&id| object.same_parent(bid, id)).collect()
            };
            if !shapes.is_empty() {
                let recipe = object.path_item(bid).and_then(|p| p.balloon.as_deref());
                let bkey = recipe.map_or(1, |r| self.active_balloon_body_key(layer, bid, r));
                if let Some(tid) = linked_text_for_body(object, bid, bkey).or_else(|| linked_texts_for_balloon(object, bid).first().map(|t| t.0)) {
                    return self.add_flow_around_shapes(layer, tid, &shapes);
                }
            }
        }
        let Some((layer, tid, link)) = self.selected_balloon_text() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        self.object_tool(LayerCanvasTool::Move)?;
        self.preload_text_fonts(layer, &[tid]);
        self.balloons.pick = Some(BalloonPickMode::FlowAround {
            layer,
            text_id: tid,
            source_path: link.map(|(p, _)| p),
        });
        Ok(())
    }

    pub(super) fn add_flow_around_shapes(&mut self, layer: OccurrenceHandle, tid: ItemId, shapes: &[ItemId]) -> Result<(), String> {
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(ed) = self.editable_text_with_transforms(layer, tid) else { return Ok(()) };
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let text = object.text_item(tid).ok_or("The text was removed")?;
        let text_parent = object.parent_of(tid);
        let distance = default_flow_px(story_em(&ed.story));
        let mut links: Vec<ItemId> = text.links.to_vec();
        let mut exclusions: Vec<Exclusion> = ed.frame.exclusions.as_deref().map(<[Exclusion]>::to_vec).unwrap_or_default();
        let mut changed = false;
        for &shape_id in shapes {
            if object.parent_of(shape_id) != text_parent { continue; }
            let link_idx = if let Some(pos) = links.iter().position(|&id| id == shape_id) {
                pos as u64
            } else {
                let idx = links.len() as u64;
                links.push(shape_id);
                idx
            };
            let already = exclusions.iter().any(|e| matches!(e.operand, Operand::Linked { link, part_key: 0 } if link == link_idx));
            if !already {
                exclusions.push(Exclusion {
                    operand: Operand::Linked { link: link_idx, part_key: 0 },
                    distance,
                });
                changed = true;
            }
        }
        if !changed { return Ok(()); }
        let next_frame = Arc::new(Frame { exclusions: Some(exclusions.into()), ..(*ed.frame).clone() });
        let _ = self.queue_text_edit_with_links((layer, tid), (*ed.story).clone(), next_frame, ed.placement, TextEditMode::Commit, true, links.into())?;
        Ok(())
    }

    pub(super) fn clear_flow_around_for(&mut self, layer: OccurrenceHandle) -> Result<(), String> {
        let strip = |frame: &Frame, links: &[ItemId]| -> Option<(Frame, Box<[ItemId]>)> {
            frame.exclusions.as_ref()?;
            let mut next_frame = frame.clone();
            next_frame.exclusions = None;
            let mut used = vec![false; links.len()];
            for (link, _, _) in next_frame.linked_operands() {
                if let Ok(i) = usize::try_from(link) && i < used.len() { used[i] = true; }
            }
            let (mut remap, mut kept) = (vec![None; links.len()], Vec::new());
            for (i, &id) in links.iter().enumerate() {
                if used[i] { remap[i] = Some(kept.len() as u64); kept.push(id); }
            }
            if let Some(regs) = next_frame.regions.as_mut() {
                for r in regs.iter_mut() {
                    for op in r.operands.iter_mut() {
                        if let Operand::Linked { link, .. } = op
                            && let Ok(i) = usize::try_from(*link)
                            && let Some(Some(ni)) = remap.get(i)
                        { *link = *ni; }
                    }
                }
            }
            Some((next_frame, kept.into()))
        };
        if let Some((frame, links)) = self.typing_flow_target(layer) {
            if let Some((next_frame, kept)) = strip(&frame, &links) { self.apply_typing_links(next_frame, kept); }
            return Ok(());
        }
        let Some((s_layer, tid, _)) = self.selected_balloon_text().filter(|(l, _, _)| *l == layer) else { return Ok(()) };
        let Some(ed) = self.editable_text_with_transforms(s_layer, tid) else { return Ok(()) };
        let object = self.engine.document().scene().vector_layer(s_layer).ok_or("The vector layer was removed")?;
        let text = object.text_item(tid).ok_or("The text was removed")?;
        let Some((next_frame, kept)) = strip(&ed.frame, &text.links) else { return Ok(()) };
        let _ = self.queue_text_edit_with_links((s_layer, tid), (*ed.story).clone(), Arc::new(next_frame), ed.placement, TextEditMode::Commit, true, kept)?;
        Ok(())
    }

    fn start_link_balloons(&mut self) -> Result<(), String> {
        if let Some((layer, a, b)) = self.selected_two_balloons() {
            return self.link_two_balloons(layer, a, b, None, None);
        }
        let Some((layer, path_id, path, _)) = self.selected_single_balloon() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let body_key = path.balloon.as_deref().map_or(1, |r| self.active_balloon_body_key(layer, path_id, r));
        self.object_tool(LayerCanvasTool::Move)?;
        self.balloons.pick = Some(BalloonPickMode::Link { layer, path_id, body_key });
        Ok(())
    }

    fn link_two_balloons(
        &mut self,
        layer: OccurrenceHandle,
        dst_id: ItemId,
        src_id: ItemId,
        dst_body: Option<u64>,
        src_body: Option<u64>,
    ) -> Result<(), String> {
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        if object.parent_of(dst_id) != object.parent_of(src_id) {
            return Ok(());
        }
        let dst_path = object.path_item(dst_id).ok_or("Balloon missing")?;
        let src_path = object.path_item(src_id).ok_or("Balloon missing")?;
        let dst_recipe = dst_path.balloon.as_deref().ok_or("Not a balloon")?;
        let src_recipe = src_path.balloon.as_deref().ok_or("Not a balloon")?;
        let from_body = dst_body
            .filter(|&k| dst_recipe.body(k).is_some())
            .unwrap_or_else(|| self.active_balloon_body_key(layer, dst_id, dst_recipe));
        let to_source_body = src_body
            .filter(|&k| src_recipe.body(k).is_some())
            .unwrap_or_else(|| self.active_balloon_body_key(layer, src_id, src_recipe));
        let link_w = 0.8 * self.balloon_em(object, dst_id, from_body);
        let spec = BalloonLinkSpec {
            from_body,
            to_source_body,
            from_attach: None,
            to_attach: None,
            from_width: link_w,
            to_width: link_w,
            bend: None,
        };
        let (joined, key_map, _) = object.join_balloons(dst_id, src_id, Some(spec), &[])?;
        let edit = self.engine.document().vector_object_edit(layer, joined).map_err(error)?;
        self.layer_edit(edit)?;
        let active_key = key_map.get(&to_source_body).copied().unwrap_or(from_body);
        self.set_active_balloon_body(layer, dst_id, active_key);
        self.select_vector_items(layer, BTreeSet::from([dst_id]))?;
        Ok(())
    }

    fn separate_selected_balloon(&mut self) -> Result<(), String> {
        let Some((layer, path_id, path, _)) = self.selected_single_balloon() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(recipe) = path.balloon.as_deref() else { return Ok(()) };
        if recipe.bodies.len() < 2 { return Ok(()); }
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let (separated, extracted_id, _) = object.separate_balloon_bodies(path_id, &BTreeSet::from([body_key]), &[])?;
        let edit = self.engine.document().vector_object_edit(layer, separated).map_err(error)?;
        self.layer_edit(edit)?;
        self.set_active_balloon_body(layer, extracted_id, body_key);
        self.select_vector_items(layer, BTreeSet::from([extracted_id]))?;
        Ok(())
    }

    fn start_crop_at_panel(&mut self) -> Result<(), String> {
        if let Some((layer, object, balloons, shapes)) = self.selected_balloons_and_closed_shapes()
            && let [bid] = balloons[..]
        {
            let same: Vec<ItemId> = if !object.has_groups() {
                shapes
            } else {
                shapes.into_iter().filter(|&id| object.same_parent(bid, id)).take(2).collect()
            };
            if let [pid] = same[..] {
                return self.crop_balloon_to_panel(layer, bid, pid);
            }
        }
        let Some((layer, path_id, _, _)) = self.selected_single_balloon() else { return Ok(()) };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        self.object_tool(LayerCanvasTool::Move)?;
        self.balloons.pick = Some(BalloonPickMode::CropPanel { layer, path_id });
        Ok(())
    }

    fn crop_balloon_to_panel(&mut self, layer: OccurrenceHandle, balloon_id: ItemId, panel_id: ItemId) -> Result<(), String> {
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        if object.parent_of(balloon_id) != object.parent_of(panel_id) {
            return Ok(());
        }
        let panel = object.path_item(panel_id).ok_or("Panel path missing")?;
        let panel_to_layer = object.outer_placement(panel_id).ok_or("Panel placement missing")?;
        let balloon_to_layer = object.outer_placement(balloon_id).ok_or("Balloon placement missing")?;
        let clip = clip_geometry_for_path(&panel.geometry, panel.fill_rule, panel_to_layer, balloon_to_layer)?;
        let recipe = object.path_item(balloon_id).and_then(|path| path.balloon.as_ref()).ok_or("Balloon missing")?;
        if !recipe.every_body_touches(&clip)? {
            self.raise_message_notice(MessageId::BALLOON_NOT_OVER_PANEL);
            return Ok(());
        }
        self.apply_balloon_clip(layer, balloon_id, Some(clip))
    }

    fn remove_selected_panel_crop(&mut self) -> Result<(), String> {
        let Some((layer, path_id, path, _)) = self.selected_single_balloon() else { return Ok(()) };
        if path.clip.is_none() { return Ok(()); }
        self.apply_balloon_clip(layer, path_id, None)
    }

    pub(super) fn apply_balloon_clip(&mut self, layer: OccurrenceHandle, path_id: ItemId, clip: Option<(PathGeometry, FillRule)>) -> Result<(), String> {
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
        let texts: BTreeSet<ItemId> = linked_texts_for_balloon(&object, path_id).into_iter().map(|(item, _)| item).collect();
        let changes: Vec<_> = texts.into_iter().filter_map(|item| {
            let text = self.editable_text_with_transforms(layer, item)?;
            Some(TextChange { item, story: text.story, frame: text.frame, placement: text.placement, first_baseline: None })
        }).collect();
        if !changes.is_empty() {
            self.queue_text_edits_with_balloon(layer, changes, TextEditMode::Commit, true, Some((BalloonPendingEdit::Clip(path_id, clip), object)))?;
            return Ok(());
        }
        let updated = object.set_balloon_clip(path_id, clip, &[])?;
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)
    }

    pub(super) fn balloon_body_curve(&self, layer: OccurrenceHandle) -> Option<VectorObject> {
        let (object, pid) = self.selected_only_item(layer)?;
        let path = object.path_item(pid)?;
        let recipe = path.balloon.as_deref()?;
        let body_key = self.active_balloon_body_key(layer, pid, recipe);
        let body = recipe.body(body_key)?;
        let (geo, rule) = body.outline().ok()?;
        let mut p = PathItem::new(pid, Arc::new(geo), path.style.clone());
        p.fill_rule = rule;
        VectorObject::from_records(vec![Record::Path(p)]).with_transform(object.outer_placement(pid)?).ok()
    }

    pub(super) fn reshape_balloon_body(&mut self, curve: &VectorObject, mode: TextEditMode) -> Result<(), String> {
        let Some(layer) = self.points_layer() else { return Ok(()) };
        let Some((_, pid)) = self.selected_only_item(layer) else { return Ok(()); };
        let Some(edited_path) = curve.path_item(pid) else {
            return Ok(());
        };
        let base_obj = self
            .text_edits
            .pending_balloon_base(layer)
            .cloned()
            .or_else(|| self.balloons.prop_preview.as_ref().filter(|(l, _)| *l == layer).map(|(_, o)| o.clone()))
            .or_else(|| self.engine.document().scene().vector_layer(layer).cloned())
            .ok_or("The vector layer was removed")?;
        let orig_path = base_obj.path_item(pid).ok_or("Balloon missing")?;
        let orig_recipe = orig_path.balloon.as_deref().ok_or("Not a balloon")?;
        let body_key = self.active_balloon_body_key(layer, pid, orig_recipe);
        let [x0, y0, x1, y1] = edited_path.geometry.hull();
        let hull = [x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)];
        let center = [x0 + hull[2] * 0.5, y0 + hull[3] * 0.5];
        let mut next_recipe = orig_recipe.edit_body(body_key, |b| {
            b.frame = hull;
            b.rotation = 0.0;
            b.pin = center;
            b.scale = 1.0;
            b.kind = BalloonBodyKind::Drawn { geometry: edited_path.geometry.clone(), rule: edited_path.fill_rule };
        })?;
        let tail_keys: Vec<u64> = orig_recipe
            .tails
            .iter()
            .filter(|t| t.body_key == body_key || matches!(t.kind, BalloonTailKind::Link { other_body, .. } if other_body == body_key))
            .map(|t| t.key)
            .collect();
        for tk in tail_keys {
            if let Some(orig_tail) = orig_recipe.tail(tk)
                && let Ok(orig_cl) = orig_recipe.resolve_tail_centerline(orig_tail)
                && let Some((old_start, old_end)) = centerline_ends(&orig_cl)
                && let Some(body) = next_recipe.body(body_key)
            {
                let res = if orig_tail.body_key == body_key {
                    body.nearest_attachment(old_start).and_then(|(attach, att)| {
                        let new_cl = retarget_tail_centerline(&orig_cl, att.point, old_end)?;
                        next_recipe.edit_tail(tk, |t| { t.attach = attach; t.centerline = new_cl; })
                    })
                } else {
                    body.nearest_attachment(old_end).and_then(|(attach, att)| {
                        let new_cl = retarget_tail_centerline(&orig_cl, old_start, att.point)?;
                        next_recipe.edit_tail(tk, |t| {
                            if let BalloonTailKind::Link { other_attach, .. } = &mut t.kind { *other_attach = attach; }
                            t.centerline = new_cl;
                        })
                    })
                };
                if let Ok(r) = res { next_recipe = r; }
            }
        }
        let linked: Vec<_> = linked_text_for_body(&base_obj, pid, body_key).into_iter().collect();
        if self.queue_balloon_recipe_edit(layer, pid, &linked, next_recipe.clone(), base_obj.clone(), mode, true, false)? {
            return Ok(());
        }
        let updated = base_obj.edit_balloon(pid, next_recipe, &[])?;
        match mode {
            TextEditMode::Preview => {
                if self.balloons.prop_preview.as_ref().is_some_and(|(l, _)| *l != layer) { self.cancel_balloon_prop_preview(); }
                let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                self.engine.preview_edit(edit).map_err(error)?;
                if self.balloons.prop_preview.is_none() { self.balloons.prop_preview = Some((layer, base_obj)); }
            }
            TextEditMode::Commit | TextEditMode::Shape(_) => {
                self.cancel_balloon_prop_preview();
                let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                self.layer_edit(edit)?;
            }
        }
        Ok(())
    }

    pub(super) fn append_balloon_overlay(&self, segments: &mut Vec<CursorSegment>) {
        if let Some(mode) = self.balloons.pick {
            if let Some(event) = self.cursor.event.filter(|event| event.phase == PenPhase::Hover && event.tool != layer_engine::ToolKind::Finger) {
                let at = self.state.camera.input_transform().map(event.surface_position);
                let (point, reach) = ([f64::from(at.x), f64::from(at.y)], self.vector_pick_reach(event.tool));
                if let Some((pid, plane)) = self.pick_candidate_under(mode, point, reach)
                    && let Some(path) = self.engine.document().scene().vector_layer(mode.layer()).and_then(|o| o.path_item(pid))
                {
                    self.append_lit_path(&path.geometry, plane, segments);
                }
            }
            return;
        }
        let to_logical = self.document_to_logical();
        let place = |[x, y]: [f64; 2]| to_logical(Point { x: x as f32, y: y as f32 });
        if let Some(draw) = self.balloons.draw
            && draw.start != draw.end
        {
            let (mut dx, mut dy) = (draw.end[0] - draw.start[0], draw.end[1] - draw.start[1]);
            if self.interaction.modifiers.shift {
                let side = dx.abs().max(dy.abs());
                dx = side.copysign(dx);
                dy = side.copysign(dy);
            }
            let em = self.text_size();
            let rect = [
                draw.start[0].min(draw.start[0] + dx),
                draw.start[1].min(draw.start[1] + dy),
                dx.abs().max(1.5 * em),
                dy.abs().max(em),
            ];
            let body = BalloonBody {
                key: 1,
                frame: rect,
                rotation: 0.0,
                pin: [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5],
                scale: 1.0,
                kind: self.balloons.options.shape.body_kind(rect, em),
            };
            if let Ok((geo, _)) = body.outline() {
                let tol = 0.5 / f64::from(self.state.camera.zoom.max(1e-3));
                let mut dist = 0.0;
                for seg in geo.segments() {
                    let mut last = place(seg.from);
                    seg.flatten(tol, |q, _| {
                        let next = place(q);
                        segments.push(CursorSegment { from: last, to: next, distance: dist, marker: 0.0, scale: 1.0 });
                        dist += (next[0] - last[0]).hypot(next[1] - last[1]);
                        last = next;
                    });
                }
            }
            return;
        }
        if !self.vector_selection_idle() { return; }
        self.append_area_cut_plus(segments);
        let Some((layer, path_id, path, to_canvas)) = self.selected_single_balloon() else {
            return;
        };
        let Some(recipe) = path.balloon.as_deref() else { return };
        let body_key = self.active_balloon_body_key(layer, path_id, recipe);
        if let Some(body) = recipe.body(body_key) {
            let m = to_canvas.compose(body_frame_transform(body));
            let [x, y, w, h] = body.frame;
            let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|q| place(m.map(q)));
            let mut dist = 0.0;
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                segments.push(CursorSegment { from: a, to: b, distance: dist, marker: 0.0, scale: 1.0 });
                dist += (b[0] - a[0]).hypot(b[1] - a[1]);
            }
        }
        if self.vector_paths_editable() {
            for handle in balloon_handles(&path, body_key, to_canvas) {
                let active = self.balloons.handle_drag.as_ref().is_some_and(|d| d.handle == handle.kind);
                append_handle_marker(segments, place(handle.canvas_point), active);
            }
        }
    }

    fn last_area_target(
        &self,
        layer: Option<OccurrenceHandle>,
        frame: &Frame,
        links: &[ItemId],
        text_plane: impl FnOnce() -> Option<TextPlane>,
        box_rect: Option<[f64; 4]>,
    ) -> Option<([f64; 4], TextPlane)> {
        let scene = self.engine.document().scene();
        match frame.kind {
            FrameKind::Box => Some((box_rect.or_else(|| frame.size.map(|[w, h]| [0.0, 0.0, w, h]))?, text_plane()?)),
            FrameKind::Area => {
                let region = frame.regions.as_deref()?.last()?;
                let (mut owned, mut linked): (Option<[f64; 4]>, Option<(ItemId, u64)>) = (None, None);
                for op in region.operands.iter() {
                    match *op {
                        Operand::Linked { link, part_key } => {
                            if let Some(&pid) = usize::try_from(link).ok().and_then(|i| links.get(i)) {
                                linked = Some((pid, part_key));
                            }
                        }
                        Operand::Owned { ref geometry, transform, .. } => {
                            let [x0, y0, x1, y1] = transform.map_bounds(geometry.hull());
                            owned = Some(match owned {
                                Some([ax0, ay0, ax1, ay1]) => [ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1)],
                                None => [x0, y0, x1, y1],
                            });
                        }
                    }
                }
                if let Some((pid, part_key)) = linked {
                    let layer = layer?;
                    let object = scene.vector_layer(layer)?;
                    let path = object.path_item(pid)?;
                    let outer = object.outer_placement(pid)?;
                    let to_canvas = translation(scene.occurrence_offset64(layer)).compose(outer);
                    let (rect, m) = if let Some(body) = path.balloon.as_deref().and_then(|r| r.body(part_key)) {
                        (body.frame, to_canvas.compose(body_frame_transform(body)))
                    } else {
                        let [x0, y0, x1, y1] = path.geometry.hull();
                        ([x0, y0, x1 - x0, y1 - y0], to_canvas)
                    };
                    return Some((rect, TextPlane::new(Vec::new(), [0.0; 4], m)));
                }
                let [x0, y0, x1, y1] = owned?;
                Some(([x0, y0, x1 - x0, y1 - y0], text_plane()?))
            }
            _ => None,
        }
    }

    fn append_area_cut_plus(&self, segments: &mut Vec<CursorSegment>) {
        let to_logical = self.document_to_logical();
        let place = |[x, y]: [f64; 2]| to_logical(Point { x: x as f32, y: y as f32 });
        let unit = self.document_per_logical_point();
        let scene = self.engine.document().scene();
        let draw_plus = |segments: &mut Vec<CursorSegment>, [x, y, w, h]: [f64; 4], plane: &TextPlane, vertical: bool| {
            if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) { return; }
            let (edge, a0, a1, inside) = if vertical {
                ([x, y + h * 0.5], [x, y + h * 0.45], [x, y + h * 0.55], [x + w * 0.05, y + h * 0.5])
            } else {
                ([x + w * 0.5, y + h], [x + w * 0.45, y + h], [x + w * 0.55, y + h], [x + w * 0.5, y + h * 0.95])
            };
            let (Some(edge_p), Some(p0), Some(p1), Some(in_p)) = (plane.map(edge), plane.map(a0), plane.map(a1), plane.map(inside)) else { return };
            let axis_a = super::text_path::toward(p0, p1);
            let inward = super::text_path::toward(edge_p, in_p);
            let middle = [edge_p[0] + inward[0] * CUT_PLUS_INSET_PT * unit, edge_p[1] + inward[1] * CUT_PLUS_INSET_PT * unit];
            super::text_path::append_cut_plus(segments, place, middle, axis_a, inward, unit);
        };

        if self.typing.open() {
            if let Some(t) = self.typing_cut_target()
                && let Some((rect, target_plane)) = self.last_area_target(t.layer, &t.frame, &t.links, || Some(t.plane), t.box_rect)
            {
                draw_plus(segments, rect, &target_plane, t.vertical);
            }
            return;
        }

        let Some(sel) = self.selected_vector_items() else { return };
        let Some(object) = scene.vector_layer(sel.layer) else { return };
        let mut has_groups = None;
        let mut is_selected = |mut id: ItemId| -> bool {
            if sel.items.contains(&id) { return true; }
            if !*has_groups.get_or_insert_with(|| object.has_groups()) { return false; }
            while let Some(Some(parent)) = object.parent_of(id) {
                if sel.items.contains(&parent) { return true; }
                id = parent;
            }
            false
        };
        let layer_offset = translation(scene.occurrence_offset64(sel.layer));
        for text in object.texts() {
            if text.hidden { continue; }
            let direct = is_selected(text.id);
            if !direct && !text.links.iter().any(|&pid| is_selected(pid)) { continue; }
            let TextState::Editable { story, frame, result: Some(result) } = text.state() else { continue };
            if !matches!(frame.kind, FrameKind::Area | FrameKind::Box) { continue; }
            if !direct && !frame.linked_operands().any(|(link, _, in_reg)| {
                in_reg && usize::try_from(link).ok().and_then(|i| text.links.get(i)).is_some_and(|&pid| is_selected(pid))
            }) {
                continue;
            }
            if !super::text_path::cut_off(result, &story.text) { continue; }
            let vertical = story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb;
            let text_plane = || {
                let to_canvas = layer_offset.compose(object.transform()).compose(object.effective_placement(text.id)?);
                let maps = text.maps();
                let room = if maps.is_empty() { [0.0; 4] } else { object.text_room(text.id)? };
                Some(TextPlane::new(maps, room, to_canvas))
            };
            if let Some((rect, plane)) = self.last_area_target(Some(sel.layer), frame, &text.links, text_plane, None) {
                draw_plus(segments, rect, &plane, vertical);
            }
        }
    }
}
