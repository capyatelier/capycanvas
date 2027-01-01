//! Operation-tool transaction and handles. Hosts paint the shared overlay and
//! render ordinary tool controls; no platform owns transform math or history.
use super::{error, refused};
use crate::*;
use crate::localization::MessageId;
use layer_core::{Affine, Document, ImageTransform, Interpolation, LayerKind, MeshMap, Point, Projective, Rect, Selection, LayerPlacement};
use layer_core::authored::{OccurrenceHandle, SourceTarget, RecordChange};
use std::sync::Arc;
use std::collections::BTreeSet;
use layer_engine::{PenEvent, PenPhase};
use layer_render::{CanvasRenderer, CursorSegment, TransformPreview};
#[path = "operation/placement.rs"]
mod placement;
use placement::Placement;
#[path = "operation/snapping.rs"]
mod snapping;
pub(crate) use snapping::Snapping;

/// Translate, rotate, shear x by y, then scale, all about the box centre.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    offset: Point,
    scale: [f32; 2],
    angle: f32,
    shear: f32,
}
impl Pose {
    fn identity() -> Self {
        Self {
            offset: Point::default(),
            scale: [1.; 2],
            angle: 0.,
            shear: 0.,
        }
    }
    fn linear(self) -> [f32; 4] {
        let (s, c) = self.angle.sin_cos();
        let [sx, sy] = self.scale;
        let k = self.shear;
        [c * sx, s * sx, (c * k - s) * sy, (s * k + c) * sy]
    }
    fn affine(self, pivot: Point) -> Affine {
        let [a, b, c, d] = self.linear();
        Affine::translation(sub(Point::default(), pivot))
            .then(Affine([a, b, c, d, 0., 0.]))
            .then(Affine::translation(add(pivot, self.offset)))
    }
    fn from_affine(affine: Affine, pivot: Point) -> Option<Self> {
        let [a, b, c, d, _, _] = affine.0;
        let sx = a.hypot(b);
        let angle = b.atan2(a);
        let (s, co) = angle.sin_cos();
        let sy = co * d - s * c;
        let pose = Self {
            offset: sub(affine.map(pivot), pivot),
            scale: [sx, sy],
            angle,
            shear: (co * c + s * d) / sy,
        };
        let det = a * d - b * c;
        (det.abs() > 1e-6 * (a * a + b * b + c * c + d * d) && pose.shear.is_finite()).then_some(pose)
    }
    fn map_linear(self, v: Point) -> Point {
        let [a, b, c, d] = self.linear();
        Point {
            x: a * v.x + c * v.y,
            y: b * v.x + d * v.y,
        }
    }
}
pub(super) const OUTLINE_AFFINE: MessageId = MessageId::COMMANDS_REFUSAL_OPERATION_A_SELECTION_OUTLINE_CAN_BE_MOVED_SCALED_ROTATED_AND_SKEWED_USE_TRANSFORM_TO_DISTORT_OR_WARP_THE_PIXELS;
pub(super) const OUTLINE_PIXELS: MessageId = MessageId::COMMANDS_REFUSAL_OPERATION_TRANSFORM_OUTLINE_MOVES_NO_PIXELS;
/// Skew is presented as an angle; its tangent is the pose shear.
const MAX_SKEW: f32 = 85. * std::f32::consts::PI / 180.;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TransformMode {
    Free,
    Distort,
    Warp,
}
#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Move,
    Pivot,
    Scale([f32; 2]),
    Rotate,
    Corner(usize),
    Edge(usize),
    Node(u32),
    Tangent(u32, u8),
    Pair,
}
/// A warp `mesh` maps the source first; `inner` then maps the source, or the
/// mesh's hull, onto a quad before the pose, which acts about the `frame`
/// box: the source rectangle, or the quad's bounds once a distortion has
/// been folded in.
#[derive(Clone)]
struct Geometry {
    pose: Pose,
    exact_affine: Option<(Pose, Projective)>,
    inner: Option<Projective>,
    mesh: Option<Arc<MeshMap>>,
    frame: Rect,
    pivot: Point,
    interpolation: Option<Interpolation>,
    nodes: BTreeSet<u32>,
}
impl Geometry {
    fn outer(&self) -> Option<Projective> {
        if self.inner.is_none() && let Some((pose, exact)) = self.exact_affine
            && self.pose == pose { return Some(exact); }
        if self.pose == Pose::identity() { return Some(self.inner.unwrap_or(Projective::IDENTITY)); }
        let pose = Projective::from_affine(self.pose.affine(center(self.frame)));
        self.inner.map_or(Some(pose), |inner| inner.then(pose))
    }
    fn pivot_doc(&self) -> Point {
        self.pose.affine(center(self.frame)).map(self.pivot)
    }
}
struct WarpSplit {
    axes: [bool; 2],
    surface: layer_core::Tessellation,
    hover: Option<Point>,
}
#[derive(Clone)]
struct Drag {
    handle: Handle,
    press: Point,
    current: Point,
    start: Geometry,
    anchor: Point,
    snapping: Option<Snapping>,
}
/// `bounds` is the source rectangle. An `outline` transaction moves only that
/// document selection's placement, never pixels. A `pixel_move` is a Move-tool
/// drag of the selected pixels by whole layer pixels, applied on release.
#[derive(Default)]
struct ResolvedTransform {
    preview_targets: Vec<SourceTarget>,
    bake_targets: Vec<SourceTarget>,
    roots: Vec<OccurrenceHandle>,
    has_pixels: bool,
}
#[derive(Clone)]
pub(crate) struct TransformStep {
    mode: TransformMode,
    geometry: Geometry,
}

impl TransformStep {
    fn from_geometry(mode: TransformMode, g: &Geometry) -> Self {
        Self { mode, geometry: Geometry { interpolation: None, nodes: BTreeSet::new(), ..g.clone() } }
    }
    fn matches(&self, mode: TransformMode, g: &Geometry) -> bool {
        let eq_p = |a: Point, b: Point| (a.x - b.x).abs() <= 1e-4 && (a.y - b.y).abs() <= 1e-4;
        let eq_proj = |a: Option<Projective>, b: Option<Projective>| match (a, b) {
            (Some(a), Some(b)) => {
                let (sa, sb) = (if a.0[8].abs() > 1e-6 { a.0[8] } else { 1. }, if b.0[8].abs() > 1e-6 { b.0[8] } else { 1. });
                (0..9).all(|i| (a.0[i] / sa - b.0[i] / sb).abs() <= 1e-5)
            }
            (None, None) => true,
            _ => false,
        };
        self.mode == mode
            && eq_p(self.geometry.frame.min, g.frame.min) && eq_p(self.geometry.frame.max, g.frame.max)
            && eq_p(self.geometry.pivot_doc(), g.pivot_doc())
            && eq_proj(self.geometry.outer(), g.outer())
            && match (&self.geometry.mesh, &g.mesh) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || **a == **b,
                _ => false,
            }
    }
}

struct Transaction {
    placement: Option<Placement>,
    previous: LayerCanvasTool,
    serial: u64,
    targets: Vec<SourceTarget>,
    bake_targets: Vec<SourceTarget>,
    roots: Vec<OccurrenceHandle>,
    selection: Option<Selection>,
    transform: ImageTransform,
    moving: bool,
    revision: u64,
    basis: Affine,
    bounds: Rect,
    geometry: Geometry,
    accepted: Geometry,
    node: Option<u32>,
    select_points: bool,
    split: Option<WarpSplit>,
    mode: TransformMode,
    start_mode: TransformMode,
    perspective: bool,
    start: Geometry,
    source: Rect,
    drag: Option<Drag>,
    outline: Option<Selection>,
    pixel_move: bool,
    layer_move: bool,
    keep_source: bool,
    reference: CanvasAnchor,
    steps: super::transform_steps::Steps<TransformStep>,
}
#[derive(Default)]
pub(super) struct Operation {
    pub liquify: Option<super::liquify::Adjustment>,
    current: Option<Transaction>,
    /// An open crop is a canvas operation too, so idle checks wait on it.
    pub crop: Option<super::crop::CropSession>,
    pub edge: Option<super::refine_edge::EdgeSession>,
    pub crop_options: super::crop::CropOptions,
    pub(super) serial: u64,
    pub aspect: bool,
    interpolation: Option<Interpolation>,
    pub snapping: bool,
    nudging: Option<String>,
    pub last_transform: Option<Projective>,
    /// Move drags of selected pixels leave the originals in place.
    pub leave_copy: bool,
    /// The targets and layer-local selections the renderer prepares a Move
    /// drag of.
    moving_pixels: Vec<(SourceTarget, Selection)>,
    pub changed: bool,
}
impl Operation {
    pub(super) const DEFAULT_PERSPECTIVE: bool = false;
    pub(super) fn start_mode(&self) -> Option<TransformMode> { self.current.as_ref().map(|t| t.start_mode) }
    pub(super) fn transform_previous(&self) -> Option<LayerCanvasTool> { self.current.as_ref().map(|t| t.previous) }
    /// A transform or crop session is open. A Move drag of selected pixels
    /// is part of its contact instead.
    pub fn active(&self) -> bool {
        self.transforming() || self.crop.is_some() || self.edge.is_some()
    }
    pub fn transforming(&self) -> bool {
        self.current.as_ref().is_some_and(|t| !t.pixel_move && !t.layer_move)
    }
    pub fn moving_layer(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.layer_move)
    }
    pub fn nudging(&self) -> bool { self.nudging.is_some() }
    pub fn moving_pixels(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.pixel_move)
    }
    pub fn placing(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.placement.is_some())
    }
    pub fn warp_available(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.outline.is_none() && t.placement.as_ref().is_none_or(Placement::single_leaf))
    }
    pub fn outline(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.outline.is_some())
    }
    /// The outline being transformed, placed as it is now.
    pub fn outline_selection(&self) -> Option<Selection> {
        let t = self.current.as_ref()?;
        t.outline.as_ref()?.transformed(t.pose_affine()).ok()
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    #[cfg(test)]
    pub(super) fn quad(&self) -> [Point; 4] {
        self.current.as_ref().unwrap().quad()
    }
    #[cfg(test)]
    pub(super) fn distorted(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.geometry.inner.is_some())
    }
    #[cfg(test)]
    pub(super) fn mesh(&self) -> Option<Arc<MeshMap>> {
        self.current.as_ref().and_then(|t| t.geometry.mesh.clone())
    }
    #[cfg(test)]
    pub(super) fn shear(&self) -> f32 {
        self.current.as_ref().map_or(0., |t| t.geometry.pose.shear)
    }
    #[cfg(test)]
    pub(super) fn pivot(&self) -> Point {
        self.current.as_ref().unwrap().pivot()
    }
    #[cfg(test)]
    pub(super) fn selected_nodes(&self) -> &BTreeSet<u32> {
        &self.current.as_ref().unwrap().geometry.nodes
    }
    pub(super) fn warp_selection(&self) -> Option<(BTreeSet<u32>, Option<u32>)> {
        self.current.as_ref().filter(|t| t.mode == TransformMode::Warp)
            .map(|t| (t.geometry.nodes.clone(), t.node))
    }
    pub(super) fn restore_warp_selection(&mut self, saved: Option<(BTreeSet<u32>, Option<u32>)>) {
        if let (Some(t), Some((nodes, node))) = (self.current.as_mut().filter(|t| t.mode == TransformMode::Warp), saved) {
            t.geometry.nodes = nodes;
            t.node = node;
            self.changed = true;
        }
    }
    pub fn dragging(&self) -> bool {
        self.current.as_ref().is_some_and(|t| t.drag.is_some())
            || self.crop.as_ref().is_some_and(super::crop::CropSession::dragging)
    }
    pub fn placement_count(&self) -> usize {
        self.current
            .as_ref()
            .and_then(|t| t.placement.as_ref())
            .map_or(0, |p| p.count())
    }
    pub(super) fn settle_transform_step(&mut self) -> bool {
        let Some(t) = self.current.as_mut().filter(|t| !t.pixel_move && !t.layer_move) else { return false };
        let (mode, geometry) = (t.mode, &t.geometry);
        t.steps.record_if_changed(|cur| cur.matches(mode, geometry), || TransformStep::from_geometry(mode, geometry))
    }
    pub(super) fn transform_step_state(&self) -> (bool, bool, bool) {
        self.current.as_ref().map_or((false, false, false), |t| t.steps.state(|cur| !cur.matches(t.mode, &t.geometry)))
    }
}
fn center(b: Rect) -> Point {
    Point {
        x: (b.min.x + b.max.x) * 0.5,
        y: (b.min.y + b.max.y) * 0.5,
    }
}
fn add(a: Point, b: Point) -> Point {
    Point {
        x: a.x + b.x,
        y: a.y + b.y,
    }
}
fn sub(a: Point, b: Point) -> Point {
    Point {
        x: a.x - b.x,
        y: a.y - b.y,
    }
}
pub(super) fn local_handle(bounds: Rect, side: [f32; 2]) -> Point {
    let c = center(bounds);
    Point {
        x: c.x + side[0] * (bounds.max.x - c.x),
        y: c.y + side[1] * (bounds.max.y - c.y),
    }
}
/// Half the side of a drawn transform handle, in logical pixels.
pub(super) const HANDLE_HALF_SIZE: f32 = 3.5;
pub(super) const HANDLES: [[f32; 2]; 8] = [
    [-1., -1.],
    [0., -1.],
    [1., -1.],
    [1., 0.],
    [1., 1.],
    [0., 1.],
    [-1., 1.],
    [-1., 0.],
];


fn source_frame(doc: &Document, target: OccurrenceHandle) -> Rect {
    if let Some(object) = doc.scene().object_handle(target) {
        let origin = doc.scene().layer_origin(Some(target)).map(|v| v as f64);
        return doc.object_document_bounds([object]).map_or(Rect::EMPTY, |[min, max]| Rect {
            min: Point { x: (min[0] - origin[0]) as f32, y: (min[1] - origin[1]) as f32 },
            max: Point { x: (max[0] - origin[0]) as f32, y: (max[1] - origin[1]) as f32 },
        });
    }
    doc.scene().paint_source(target).and_then(|paint| paint.base.as_ref()).map_or_else(
        || Rect::from_extent(doc.scene().local_extent(target)),
        |base| Rect { min: Point {x:base.offset[0] as f32,y:base.offset[1] as f32},
            max: Point {x:(base.offset[0]+base.image.extent[0]) as f32,y:(base.offset[1]+base.image.extent[1]) as f32} })
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn applies_open_mode(&self, action: &UiAction) -> bool {
        if self.interaction.applying_hold { return false; }
        match action.unscoped() {
            UiAction::Invoke { command: CommandId::ScaleRotate } | UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Transform } }
                if self.operation.transforming() || self.objects.placing() => false,
            UiAction::Invoke { command: CommandId::Crop } | UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Crop } }
                if self.cropping() => false,
            UiAction::Invoke { command: CommandId::RefineEdge } if self.refining_edge() => false,
            UiAction::Layer { action: LayerAction::Tool { tool } } if *tool == self.layer_interaction.tool => false,
            action if super::held_actions::selects_tool(action) => true,
            UiAction::Invoke { command } if self.typing.open() => super::text_typing::ends_typing(*command),
            UiAction::Invoke { command } => self.command_flags(*command).0 && (super::command_catalog::document_action(*command)
                || matches!(command, CommandId::SaveDocument | CommandId::SaveDocumentAs | CommandId::CloseDocument | CommandId::QuickMask | CommandId::NewSelectionLayer | CommandId::MaskSelection)),
            UiAction::Selection { action } => !matches!(action, SelectionAction::ResizeRadius { .. } | SelectionAction::ApplyResize { .. } | SelectionAction::CancelResize { .. }),
            UiAction::FileDrop { .. } | UiAction::CanvasSize { .. } | UiAction::ImageSize { .. } => true,
            UiAction::SelectLayer { .. } | UiAction::SetLayerVisibility { .. } | UiAction::SetLayerOpacity { .. } => self.layer_mode_open(),
            UiAction::Layer { action } => self.layer_mode_open() && matches!(action, LayerAction::New { .. } | LayerAction::NewVector | LayerAction::NewBelow
                | LayerAction::Select { .. } | LayerAction::SelectContent { .. } | LayerAction::SelectRow { .. } | LayerAction::ToggleSelection { .. } | LayerAction::SelectAllLayers { .. }
                | LayerAction::GroupSelected | LayerAction::Ungroup { .. } | LayerAction::Flatten | LayerAction::DeleteSelected | LayerAction::DuplicateSelected
                | LayerAction::Visibility { .. } | LayerAction::VisibilitySweep { .. } | LayerAction::Solo { .. } | LayerAction::Clear { .. } | LayerAction::RepairSourceProfile { .. } | LayerAction::RasterizeSource { .. }
                | LayerAction::PasteMask { .. } | LayerAction::MaskSelection { .. } | LayerAction::Duplicate { .. } | LayerAction::Delete { .. }
                | LayerAction::Lock { .. } | LayerAction::PositionLock { .. } | LayerAction::PixelsLock { .. }
                | LayerAction::ToggleActivePositionLock | LayerAction::ToggleActivePixelsLock
                | LayerAction::AddMask { .. } | LayerAction::DeleteMask { .. } | LayerAction::ApplyMask { .. }
                | LayerAction::FillSelection | LayerAction::InvertMask { .. } | LayerAction::ClearMask { .. } | LayerAction::MoveLayer { .. }
                | LayerAction::Deselect | LayerAction::InvertSelection | LayerAction::Reparent { .. } | LayerAction::Drop { .. }),
            UiAction::Effect { action } => self.operation.placing() || self.objects.placing() || ((self.operation.transforming() || self.refining_edge())
                && matches!(action, EffectAction::Insert { .. } | EffectAction::InsertAttached { .. } | EffectAction::Set { .. }
                    | EffectAction::LayerOpacity { .. } | EffectAction::Reset { .. } | EffectAction::Number { .. } | EffectAction::UseCurrentColor { .. }
                    | EffectAction::CurvePoint { .. } | EffectAction::CurveNumber { .. } | EffectAction::CurveRemoveAt { .. } | EffectAction::Gesture { .. })),
            _ => false,
        }
    }
    fn layer_mode_open(&self) -> bool {
        self.operation.transforming() || self.refining_edge() || self.objects.placing() || self.vector_paths.drafting() || self.typing.open()
    }
    pub(super) fn applying_mode(&self) -> bool {
        self.content_bounds.baking() || self.region_tools.applying_transform() || self.applying_edge()
    }
    pub(super) fn mode_open(&self) -> bool {
        self.operation.active() || self.objects.placing() || self.vector_paths.drafting()
    }
    pub fn prepare_document_action(&mut self) -> Result<(), String> {
        if self.applying_mode() || !self.deferred_edits.is_empty() || !(self.mode_open() || self.typing.open() || self.text_edits.has_pending()) { return Ok(()); }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |_, e| e.places.overlaps(control_offers::EditPlaces::DRAWING))?;
        if self.operation.active() || self.objects.placing() {
            let apply = UiAction::Invoke { command: CommandId::ApplyTransform };
            if !self.defer_document_action(&apply) {
                if self.objects.placing() { self.finish_object_placement(true)?; }
                else { self.finish_transform(true)?; }
            }
        }
        if self.vector_paths.drafting() { self.apply_vector_path()?; }
        self.finish_text()?;
        self.settle_pending_text_edit()?;
        self.finish_text_paths()?;
        self.refresh_file_state();
        Ok(())
    }
    pub(super) fn layer_transforming(&self) -> bool {
        let doc = self.engine.document();
        !matches!(doc.working.target, Some(SourceTarget::Coverage(_))) && doc.working.selection.is_none()
    }
    fn resolve_transform(&self) -> Result<ResolvedTransform, Arc<str>> {
        let doc = self.engine.document();
        let l = self.localization();
        let scene = doc.scene();
        let roots = doc.selected_roots();
        if roots.len() <= 1 && matches!(doc.working.target, Some(SourceTarget::Coverage(_))) {
            let target = doc.working.target.unwrap();
            let owner = doc.target_owner(target).ok_or_else(|| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK))?;
            let o = scene.occurrence(owner).ok_or_else(|| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK))?;
            let mask = o.mask.as_ref().ok_or_else(|| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK))?;
            let blocker = if mask.linked {
                doc.position_lock_holder(owner)
            } else {
                doc.edit_lock_holder(owner).map(|h| (layer_core::LayerLock::Editing, h))
            };
            if let Some((lock, holder)) = blocker {
                return Err(super::notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l));
            }
            let mut preview_targets = vec![target];
            if mask.linked && let Some(paint @ SourceTarget::Paint(_)) = scene.source_target(owner) { preview_targets.push(paint); }
            return Ok(ResolvedTransform { preview_targets, bake_targets: vec![target], roots, has_pixels: true });
        }
        let leaves = doc.paint_leaves(&roots).map_err(|reason| match reason {
            layer_core::DrawingRefusal::Locked | layer_core::DrawingRefusal::BaseLocked => {
                let fallback = super::notices::locked_layer_message(doc);
                match doc.first_lock_holder(&roots, layer_core::Document::pixels_lock_holder) {
                    Some((lock, holder)) => super::notices::lock_holder_text(doc, lock, holder, fallback, l),
                    None => l.text(fallback),
                }
            }
            layer_core::DrawingRefusal::NoLayer | layer_core::DrawingRefusal::Group => l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK),
            _ => l.text(MessageId::COMMANDS_TRANSFORM_GROUPS_MOVE_ONLY),
        })?;
        if let Some((lock, holder)) = doc.first_lock_holder(&roots, layer_core::Document::position_lock_holder) {
            return Err(super::notices::lock_holder_text(doc, lock, holder, super::notices::locked_layer_message(doc), l));
        }
        let mut preview_targets = Vec::with_capacity(leaves.len());
        let mut bake_targets = Vec::with_capacity(leaves.len());
        let mut has_pixels = false;
        for &h in &leaves {
            let paint = scene.source_target(h).ok_or_else(|| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK))?;
            preview_targets.push(paint);
            bake_targets.push(paint);
            if let Some(mask) = scene.occurrence(h).and_then(|o| o.mask.as_ref()).filter(|m| m.linked) {
                preview_targets.push(SourceTarget::Coverage(mask.source));
            }
            has_pixels |= scene.paint_source(h).is_some_and(|p| p.base.is_some() || !p.raster.is_empty() || !p.operations.is_empty());
        }
        let group_masks: Vec<_> = scene.order().iter().copied()
            .filter(|h| roots.iter().any(|&r| *h == r || layer_core::descends_from(scene, *h, Some(r))))
            .filter_map(|h| scene.occurrence(h).filter(|o| o.kind() == LayerKind::Group).and_then(|o| o.mask.as_ref()).filter(|m| m.linked))
            .map(|m| SourceTarget::Coverage(m.source))
            .collect();
        preview_targets.extend(group_masks.iter().copied());
        bake_targets.extend(group_masks);
        Ok(ResolvedTransform { preview_targets, bake_targets, roots, has_pixels })
    }
    pub(super) fn transform_targets(&self) -> Result<Vec<SourceTarget>, Arc<str>> {
        self.resolve_transform().map(|resolved| resolved.preview_targets)
    }
    fn transform_writes_wet(&self) -> bool {
        let wet = self.engine.wet_washes();
        !self.wet_waits.captured
            && self.transform_targets().unwrap_or_default().into_iter().chain(self.bounds_targets())
                .any(|target| wet.iter().any(|(washed, _)| *washed == target))
    }
    pub(super) fn can_transform(&self) -> bool {
        self.resolve_transform().is_ok_and(|resolved| self.layer_transforming() || resolved.has_pixels)
    }
    pub(super) fn transform_refusal(&self) -> Option<Arc<str>> {
        let l = self.localization();
        match self.resolve_transform() {
            Ok(resolved) if self.layer_transforming() || resolved.has_pixels => None,
            Ok(_) => Some(l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK)),
            Err(reason) => Some(reason),
        }
    }
    pub(super) fn begin_transform(&mut self) -> Result<(), String> {
        self.require_idle()?;
        refused(self.transform_refusal())?;
        if self.operation.active() {
            return Ok(());
        }
        let previous = self.layer_interaction.tool;
        self.retire_for_choice_str()?;
        self.cancel_layer_gesture()?;
        if self.transform_writes_wet() || self.measured_target_bounds().is_none() {
            return self.request_content_bounds(super::image_geometry::ContentUse::Transform);
        }
        let mut t = self.pixel_transaction()?;
        t.previous = previous;
        self.operation.serial = t.serial;
        self.operation.current = Some(t);
        self.layer_interaction.tool = LayerCanvasTool::Transform;
        self.state.layer_tools.tool = LayerCanvasTool::Transform;
        self.layer_interaction.changed = true;
        self.update_transform()?;
        let mut changed_mode = false;
        if let Some(mode) = self.tools.transform_mode.filter(|&m| m != TransformMode::Free) {
            changed_mode = true;
            if self.set_transform_mode(mode).is_err() {
                let _ = self.set_transform_mode(TransformMode::Free);
            }
        }
        if let Some(t) = &mut self.operation.current {
            t.start_mode = t.mode;
            let initial = t.capture_step();
            t.steps.seed(initial);
        }
        if changed_mode { self.refresh_tools(); }
        Ok(())
    }
    /// Why a Move drag cannot move the active layer, or with a selection its
    /// selected pixels.
    pub(super) fn move_refusal(&self) -> Option<Arc<str>> {
        let doc = self.engine.document();
        let l = self.localization();
        if self.layer_transforming() {
            return doc.layer_move_targets(&doc.selected_roots()).err().map(|reason| match reason {
                layer_core::DocumentError::ProtectedOccurrence(h) => super::notices::protected_position_text(doc, h, l),
                _ => l.text(MessageId::COMMANDS_MOVE_LAYERS_NOT_TOGETHER),
            });
        }
        if !self.moves_selected_pixels() {
            let handle = doc.working.occurrence?;
            let linked = doc.scene().occurrence(handle).and_then(|o| o.mask.as_ref()).is_some_and(|m| m.linked);
            let blocker = if linked {
                doc.position_lock_holder(handle)
            } else {
                doc.edit_lock_holder(handle).map(|h| (layer_core::LayerLock::Editing, h))
            };
            return blocker.map(|(lock, holder)| {
                super::notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l)
            });
        }
        match self.resolve_transform() {
            Ok(resolved) if resolved.has_pixels => None,
            Ok(_) => Some(l.text(MessageId::COMMANDS_MOVE_NO_PIXELS)),
            Err(reason) => {
                let locked = doc.first_lock_holder(&doc.selected_roots(), layer_core::Document::transform_lock_holder).is_some();
                Some(if locked { reason } else { l.text(MessageId::COMMANDS_MOVE_PIXELS_NEEDS_PAINT) })
            }
        }
    }
    pub(super) fn move_leaves_copy(&self) -> bool { self.operation.leave_copy != self.interaction.modifiers.alt }
    /// Start dragging the selected pixels with Move from `p`, in document
    /// pixels: a translation by whole layer pixels that keeps the Move tool,
    /// and with `keep_source` leaves the originals in place.
    pub(super) fn begin_move_transform(&mut self, p: Point, keep_source: bool) -> Result<(), String> {
        let snapping = self.transform_snapping();
        if !self.moves_selected_pixels() {
            self.begin_layer_move()?;
            let t = self.operation.current.as_mut().unwrap();
            let press = t.basis.inverse().ok_or("Invalid layer placement")?.map(p);
            t.drag = Some(Drag { handle: Handle::Move, press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping });
            self.layer_interaction.path = vec![press];
            return self.update_transform();
        }
        if self.transform_writes_wet() || self.measured_target_bounds().is_none() {
            self.content_bounds.moving = Some(super::image_geometry::PendingMove { press: p, latest: None, keep_source });
            let result = self.request_content_bounds(super::image_geometry::ContentUse::Move);
            if result.is_err() { self.content_bounds.moving = None; }
            return result;
        }
        let mut t = self.pixel_transaction()?;
        let press = t.basis.inverse().ok_or("Invalid layer placement")?.map(p);
        t.pixel_move = true;
        t.keep_source = keep_source;
        t.drag = Some(Drag { handle: Handle::Move, press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping });
        self.operation.serial = t.serial;
        self.operation.current = Some(t);
        self.layer_interaction.path = vec![press];
        self.update_transform()
    }
    /// A transform of the active target's pixels, bounded by the selection.
    fn pixel_transaction(&self) -> Result<Transaction, String> {
        let doc = self.engine.document();
        let resolved = self.resolve_transform().map_err(|reason| reason.to_string())?;
        let primary = resolved.preview_targets[0];
        let basis = Affine::translation(layer_core::offsets::point(doc.target_offset(primary)));
        let inverse = basis.inverse().ok_or("Invalid layer placement")?;
        let selection = doc.working.selection.as_ref().map(|s| s.transformed(inverse)).transpose().map_err(error)?;
        let serial = self.operation.serial.wrapping_add(1);
        let bounds = self.measured_transform_bounds(primary).ok_or("The content bounds are still being measured")?;
        let mut t = Transaction::new(serial, resolved, selection, doc.revision, basis, bounds, Pose::identity());
        t.geometry.interpolation = self.operation.interpolation;
        t.start = t.geometry.clone();
        t.accepted = t.geometry.clone();
        let bounds = &mut t.bounds;
        if bounds.is_empty() {
            return Err(self.empty_transform_bounds_error(false));
        }
        bounds.max.x = bounds.max.x.max(bounds.min.x + 1.);
        bounds.max.y = bounds.max.y.max(bounds.min.y + 1.);
        t.geometry.frame = t.bounds;
        Ok(t)
    }
    pub(super) fn empty_transform_bounds_error(&self, moving: bool) -> String {
        let id = if self.engine.document().working.selection.is_some() {
            MessageId::COMMANDS_TRANSFORM_SELECTION_NO_OVERLAP
        } else if moving {
            MessageId::COMMANDS_MOVE_NO_PIXELS
        } else {
            MessageId::COMMANDS_TRANSFORM_EMPTY
        };
        self.localization().text(id).to_string()
    }
    pub(super) fn outline_refusal(&self) -> Option<std::sync::Arc<str>> {
        let l = self.localization();
        if self.selection_masks.target().is_some() {
            return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST));
        }
        let empty = |s: &Selection| {
            !s.inverted
                && match &s.shape {
                    layer_core::SelectionShape::Contours(paths) | layer_core::SelectionShape::Repeated(paths, _) => paths.is_empty(),
                    layer_core::SelectionShape::Pixels(pixels) => {
                        let [x0, y0, x1, y1] = pixels.bounds();
                        x0 >= x1 || y0 >= y1
                    }
                }
        };
        match &self.engine.document().working.selection {
            None => Some(l.text(MessageId::COMMANDS_MAKE_A_SELECTION_FIRST)),
            Some(s) if empty(s) => Some(l.text(MessageId::COMMANDS_REFUSAL_OPERATION_THE_SELECTION_IS_EMPTY)),
            Some(_) => None,
        }
    }
    /// Transform the selection's placement only, in document space, as the
    /// selection display previews it.
    pub(super) fn begin_outline_transform(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        refused(self.outline_refusal())?;
        let previous = self.layer_interaction.tool;
        self.retire_for_choice_str()?;
        self.cancel_layer_gesture()?;
        let doc = self.engine.document();
        let selection = doc.working.selection.clone().ok_or("Make a selection first")?;
        let mut bounds = outline_bounds(&selection, doc.composition().size);
        bounds.max.x = bounds.max.x.max(bounds.min.x + 1.);
        bounds.max.y = bounds.max.y.max(bounds.min.y + 1.);
        let serial = self.operation.serial.wrapping_add(1);
        let t = Transaction::new(serial, ResolvedTransform::default(), None, doc.revision, Affine::IDENTITY, bounds, Pose::identity());
        self.operation.serial = serial;
        self.operation.current = Some(Transaction { outline: Some(selection), previous, ..t });
        self.layer_interaction.tool = LayerCanvasTool::Transform;
        self.state.layer_tools.tool = LayerCanvasTool::Transform;
        self.layer_interaction.changed = true;
        self.update_transform()?;
        if let Some(t) = &mut self.operation.current {
            let initial = t.capture_step();
            t.steps.seed(initial);
        }
        Ok(())
    }
    pub(super) fn finish_transform(&mut self, apply: bool) -> Result<(), String> {
        self.require_idle()?;
        if apply && self.content_bounds.baking() {
            return Err(self.localization().text(MessageId::COMMANDS_APPLYING_THE_TRANSFORM).to_string());
        }
        let end = if apply { control_offers::RetireEnd::Finish } else { control_offers::RetireEnd::Cancel };
        self.defer_retire_controls_str(end, Self::holds_step_slider)?;
        if self.cropping() {
            return self.finish_crop(apply);
        }
        if self.refining_edge() {
            return self.finish_refine_edge(apply);
        }
        if self.operation.placing() {
            return self.finish_layer_placement(apply);
        }
        if self.operation.outline() {
            if apply
                && let Some(selection) = self.operation.outline_selection()
                && self.engine.document().working.selection.as_ref() != Some(&selection)
            {
                let mut working = self.engine.document().working.clone();
                working.selection = Some(selection);
                self.layer_edit(layer_core::Edit::Working(working))?;
            }
            self.cancel_transform()?;
            return Ok(());
        }
        if apply {
            if self.operation.current.as_ref().and_then(Transaction::map)
                .is_some_and(|map| map.outer.as_affine() == Some(Affine::IDENTITY) && map.mesh.as_ref().is_none_or(|mesh| mesh.is_identity()))
            {
                self.cancel_transform()?;
                return Ok(());
            }
            if self.queue_transform_selection() {
                return Ok(());
            }
            if self.operation.current.as_ref().is_some_and(|t| !t.pixel_move && t.selection.is_none()) {
                return self.commit_layer_transform();
            }
            self.engine.commit_transform(None).map_err(error)?;
        }
        self.cancel_transform()?;
        Ok(())
    }
    fn commit_layer_transform(&mut self) -> Result<(), String> {
        let t = self.operation.current.as_ref().ok_or("Start a transform first")?;
        let map = t.map().ok_or("Invalid transform")?;
        let primary = *t.targets.first().ok_or("Select a paint layer")?;
        let bake_targets = t.bake_targets.clone();
        let roots = t.roots.clone();
        let source = t.source;
        let world = Projective::from_affine(t.basis.inverse().ok_or("Invalid transform basis")?).then(map.outer)
            .and_then(|map| map.then(Projective::from_affine(t.basis)));
        if map.mesh.is_none() && let Some(delta) = map.as_affine().filter(|a| a.0[..4] == Affine::IDENTITY.0[..4])
            .and_then(|a| layer_core::offsets::exact(Point { x: a.0[4], y: a.0[5] })) {
            if delta != [0; 2] {
                let mut candidate = self.engine.document().clone();
                let (edit, sources) = if matches!(primary, SourceTarget::Coverage(_)) {
                    let edit = candidate.translate_target_edit(primary, delta).map_err(error)?;
                    candidate.apply(edit.clone()).map_err(error)?;
                    let owner = candidate.target_owner(primary).ok_or("The transformed layer was removed")?;
                    let targets: Vec<_> = candidate.scene().source_target(owner).into_iter()
                        .chain(candidate.scene().mask(owner).map(|(mask, _)| SourceTarget::Coverage(mask.source))).collect();
                    (edit, targets)
                } else {
                    let members = candidate.layer_move_targets(&roots).map_err(error)?;
                    let moves: Vec<_> = roots.iter().map(|&h| (h, delta)).collect();
                    let edit = candidate.move_layers_edit(&moves).map_err(error)?;
                    candidate.apply(edit.clone()).map_err(error)?;
                    let sources: Vec<_> = members.iter().flat_map(|h| [
                        candidate.scene().source_target(*h),
                        candidate.scene().occurrence(*h).and_then(|o| o.mask.as_ref()).map(|m| SourceTarget::Coverage(m.source)),
                    ]).flatten().collect();
                    (edit, sources)
                };
                let mut edits = vec![edit];
                edits.extend(candidate.paint_extent_plan(&sources, layer_core::ProjectLimits::default()).map_err(error)?);
                self.layer_edit(layer_core::Edit::Batch(edits))?;
                self.operation.last_transform = world;
            }
            self.cancel_transform()?;
            return Ok(());
        }
        self.operation.last_transform = map.mesh.is_none().then_some(world).flatten();
        if let [target] = bake_targets.as_slice()
            && let Some(started) = self.start_exact_layer_transform(*target, &map)
        {
            return started;
        }
        let plan = self.engine.document().layer_transforms_plan(&bake_targets, &map, Some(source), Default::default())?;
        self.start_layer_transform(plan)
    }
    pub(super) fn apply_transform_selection(
        &mut self,
        pixels: std::sync::Arc<layer_core::SelectionPixels>,
    ) -> Result<u32, String> {
        if let Err(cause) = self.engine.commit_transform(Some(pixels)) { self.discard_mode_actions(); return Err(error(cause)); }
        self.cancel_transform()?;
        Ok(0)
    }
    pub(super) fn cancel_transform(&mut self) -> Result<bool, String> {
        if self.mode_apply_pending() { self.discard_mode_actions(); }
        let cancelled = self.cancel_content_bounds() | self.cancel_conversion();
        if self.cropping() {
            self.finish_crop(false)?;
            return Ok(true);
        }
        if self.refining_edge() {
            self.finish_refine_edge(false)?;
            return Ok(true);
        }
        if self.operation.placing() {
            self.finish_layer_placement(false)?;
            return Ok(true);
        }
        if self.region_tools.applying_transform() {
            self.abandon_region();
        }
        self.operation.nudging = None;
        let Some(transaction) = self.operation.current.take() else {
            return Ok(cancelled);
        };
        if transaction.outline.is_some() {
            self.sync_selection_overlay();
        } else {
            if !transaction.pixel_move {
                self.engine.backend_mut().prepare_moving_layer(None);
            }
            self.engine.set_transform_preview(None).map_err(error)?;
        }
        self.layer_interaction.path.clear();
        self.layer_interaction.tool = transaction.previous;
        self.state.layer_tools.tool = transaction.previous;
        self.layer_interaction.changed = true;
        self.refresh_tools();
        self.operation.changed = true;
        Ok(true)
    }
    pub(super) fn reconcile_transform(&mut self) {
        self.reconcile_crop();
        self.reconcile_refine_edge();
        if self
            .operation
            .current
            .as_ref()
            .is_some_and(|t| t.revision != self.engine.document().revision)
        {
            let _ = self.cancel_transform();
        }
    }
    fn update_transform(&mut self) -> Result<(), String> {
        let request = self.operation.current.as_ref().map(|t| (t.transform.clone(), t.moving));
        let result = self.preview_transform();
        if let Some(t) = &mut self.operation.current {
            if result.is_ok() { t.accepted = t.geometry.clone(); }
            else {
                t.geometry = t.accepted.clone();
                (t.transform, t.moving) = request.unwrap();
            }
        }
        result
    }

    fn preview_transform(&mut self) -> Result<(), String> {
        let moves_only = self.localization().text(MessageId::COMMANDS_TRANSFORM_GROUPS_MOVE_ONLY);
        let Some(t) = &self.operation.current else {
            return Ok(());
        };
        let transform = ImageTransform {
            placement: t.map().ok_or("Invalid transform")?,
            keep_source: t.keep_source,
            source_from_owner: None,
            source_base: None,
        };
        if transform != t.transform {
            if self.applying_mode() { self.discard_mode_actions(); }
            if self.region_tools.applying_transform() { self.abandon_region(); }
            if self.content_bounds.baking() { self.cancel_content_bounds(); }
        }
        let t = self.operation.current.as_mut().unwrap();
        t.transform = transform;
        let moving = t.drag.is_some();
        t.moving = moving;
        let placing = t.placement.is_some();
        if t.outline.is_some() {
            self.sync_selection_overlay();
        } else if let Some(placement) = &t.placement {
            let mut edits = Vec::new();
            for (handle, occurrence) in placement.preview_occurrences(self.engine.document(), &t.transform.placement, &moves_only)? {
                if self.engine.document().is_position_locked(handle) {
                    return Err("The destination layer is locked".into());
                }
                if self.engine.document().scene().occurrence(handle) != Some(&occurrence) {
                    edits.push(layer_core::Edit::Occurrence(RecordChange::replace(&self.engine.document().artwork.occurrences, handle, Some(occurrence))?));
                }
            }
            if !edits.is_empty() {
                let edit = layer_core::Edit::Batch(edits);
                let mut candidate = self.engine.document().clone();
                candidate.apply(edit.clone()).map_err(error)?;
                candidate.validate_paint_extents(&placement.targets(&candidate),
                    layer_core::ProjectLimits::default()).map_err(error)?;
                self.engine.preview_edit(edit).map_err(error)?;
            }
            t.revision = self.engine.document().revision;
        } else {
            let (preview, source) = (t.preview(self.engine.document().scene()), t.source);
            if preview.as_ref().is_some_and(|preview| !self.preview_fits(preview, source)) {
                return Err(self.localization().text(MessageId::COMMANDS_TRANSFORM_TOO_SQUEEZED).to_string());
            }
            self.engine
                .set_transform_preview(preview)
                .map_err(error)?;
        }
        if !moving {
            self.layer_interaction.changed |= placing;
            self.refresh_tools();
            self.operation.changed = true;
        }
        Ok(())
    }
    /// Whether the renderer can draw `preview` and its targets from the pages
    /// around `content`, in the primary target's pixels, and a whole-layer
    /// Apply accepts it.
    fn preview_fits(&self, preview: &TransformPreview, content: Rect) -> bool {
        let doc = self.engine.document();
        let Some(primary) = preview.primary() else { return false; };
        let page = layer_core::raster::TILE_SIZE as f32;
        preview.targets.iter().all(|p| {
            let extent = doc.target_extent(p.target);
            let [from, into] = [primary.target, p.target].map(|t| doc.target_offset(t));
            let local = content.translated(layer_core::offsets::point([from[0] - into[0], from[1] - into[1]]));
            let pages = Rect { min: Point { x: (local.min.x / page).floor() * page, y: (local.min.y / page).floor() * page },
                max: Point { x: (local.max.x / page).ceil() * page, y: (local.max.y / page).ceil() * page } };
            let support = p.transform.placement.interpolation.support() as f32;
            (p.selection.is_some() || p.transform.validate_for(local.intersect(Rect::from_extent(extent)).outset(support)).is_ok())
                && p.transform.fits_source_pages(p.transform.read_source(p.selection.as_ref(), pages, extent), Rect::from_extent(extent))
        })
    }
    pub(super) fn transform_default_value(&self, id: &str) -> Option<f32> {
        let t = self.operation.current.as_ref().filter(|t| t.mode != TransformMode::Warp)?;
        let pose = Pose::identity();
        let position = t.basis.map(t.start_reference_point());
        Some(match id {
            "transform_x" => position.x,
            "transform_y" => position.y,
            "transform_width" => pose.scale[0],
            "transform_height" => pose.scale[1],
            "transform_angle" => pose.angle,
            "transform_skew" => pose.shear.atan(),
            _ => return None,
        })
    }
    pub(super) fn transform_controls(&self) -> Vec<tool_settings::ToolSetting> {
        let localizer = self.localization();
        let Some(t) = self.operation.current.as_ref().filter(|t| t.mode != TransformMode::Warp) else {
            return Vec::new();
        };
        let reach = 2. * f64::from(layer_core::MAX_EXTENT);
        let pixels = |span: f32| NumericControl {
            soft_min: -f64::from(span).clamp(256., reach),
            soft_max: f64::from(span).clamp(256., reach),
            ..NumericControl::number(-reach, reach, 1., 1).unit("px")
        };
        let percent = || NumericControl {
            digits: 0,
            min: -100.,
            max: 100.,
            soft_min: 0.01,
            soft_max: 4.,
            ..NumericControl::percent()
        };
        let degrees = |limit: f64| NumericControl {
            scale: 180. / std::f64::consts::PI,
            step: std::f64::consts::PI / 180.,
            resolution: 0.00001,
            digits: 1,
            ..NumericControl::number(-limit, limit, 0.01, 3).unit("°")
        };
        let pose = t.geometry.pose;
        let position = t.basis.map(t.reference_point());
        [
            (
                "transform_x",
                MessageId::TOOL_CONTROL_TRANSFORM_X,
                MessageId::TOOL_CONTROL_GROUP_POSITION,
                pixels(t.bounds.max.x - t.bounds.min.x),
                position.x,
            ),
            (
                "transform_y",
                MessageId::TOOL_CONTROL_TRANSFORM_Y,
                MessageId::TOOL_CONTROL_GROUP_POSITION,
                pixels(t.bounds.max.y - t.bounds.min.y),
                position.y,
            ),
            (
                "transform_width",
                MessageId::TOOL_CONTROL_TRANSFORM_WIDTH,
                MessageId::TOOL_CONTROL_GROUP_SCALE,
                percent(),
                pose.scale[0],
            ),
            (
                "transform_height",
                MessageId::TOOL_CONTROL_TRANSFORM_HEIGHT,
                MessageId::TOOL_CONTROL_GROUP_SCALE,
                percent(),
                pose.scale[1],
            ),
            (
                "transform_angle",
                MessageId::TOOL_CONTROL_TRANSFORM_ANGLE,
                MessageId::TOOL_CONTROL_GROUP_ROTATION,
                degrees(std::f64::consts::PI),
                pose.angle,
            ),
            (
                "transform_skew",
                MessageId::TOOL_CONTROL_TRANSFORM_SKEW,
                MessageId::TOOL_CONTROL_GROUP_SKEW,
                degrees(f64::from(MAX_SKEW)),
                pose.shear.atan(),
            ),
        ]
        .into_iter()
        .map(
            |(id, label, group, numeric, value)| tool_settings::ToolSetting { preview: false,
                id,
                label: localizer.text(label),
                label_id: label,
                group_id: group.key(),
                group: localizer.text(group),
                numeric,
                value,
                details: Default::default(),
            },
        )
        .collect()
    }
    pub(super) fn set_transform_control(&mut self, id: &str, value: f32) -> Result<(), String> {
        self.require_idle()?;
        let control = self
            .transform_controls()
            .into_iter()
            .find(|c| c.id == id)
            .ok_or("No transform setting")?;
        control.numeric.validate(value, control.label.as_ref()).map_err(|reason| reason.message(self.localization()))?;
        let t = self.operation.current.as_mut().ok_or("No transform")?;
        let mut pose = t.geometry.pose;
        let pivot = t.pivot();
        match id {
            "transform_x" | "transform_y" => {
                let point = t.reference_point();
                let mut document = t.basis.map(point);
                if id == "transform_x" { document.x = value; } else { document.y = value; }
                let local = t.basis.inverse().ok_or("Invalid transform basis")?.map(document);
                pose.offset = add(pose.offset, sub(local, point));
            }
            "transform_angle" => pose.angle = value,
            "transform_skew" => pose.shear = value.tan(),
            "transform_width" | "transform_height" => {
                if value.abs() < 0.001 {
                    return Err("Scale cannot be zero".into());
                }
                let axis = usize::from(id == "transform_height");
                if self.operation.aspect {
                    pose.scale[1 - axis] *= value / pose.scale[axis];
                }
                pose.scale[axis] = value;
            }
            _ => unreachable!(),
        }
        if pose
            .scale
            .iter()
            .any(|v| !v.is_finite() || !(0.001..=100.).contains(&v.abs()))
        {
            return Err("Scale must be between 0.1% and 10000%".into());
        }
        t.geometry.pose = pose;
        if !matches!(id, "transform_x" | "transform_y") { t.keep_pivot(pivot); }
        self.update_transform()
    }
    fn apply_transform_step(&mut self, step: &TransformStep) -> Result<(), String> {
        let Some(t) = &mut self.operation.current else { return Ok(()) };
        let saved = (t.mode, t.geometry.nodes.clone(), t.node, t.split.take());
        let same_topology = matches!((&t.geometry.mesh, &step.geometry.mesh), (Some(a), Some(b)) if a.cells() == b.cells() && a.breakpoints == b.breakpoints);
        let limit = step.geometry.mesh.as_ref().map_or(0, |m| m.node_count());
        let nodes = if same_topology { t.geometry.nodes.iter().copied().filter(|&n| n < limit).collect() } else { BTreeSet::new() };
        t.mode = step.mode;
        t.geometry = Geometry { interpolation: t.geometry.interpolation, nodes, ..step.geometry.clone() };
        t.node = if same_topology { t.node.filter(|&n| n < limit) } else { None };
        t.drag = None;
        if let Err(err) = self.update_transform() {
            if let Some(t) = &mut self.operation.current {
                (t.mode, t.geometry.nodes, t.node, t.split) = saved;
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn step_transform_history(&mut self, redo: bool) -> Result<(), String> {
        let Some(step) = self.operation.current.as_ref().and_then(|t| t.steps.peek(redo)).cloned() else { return Ok(()) };
        self.apply_transform_step(&step)?;
        if let Some(t) = &mut self.operation.current { t.steps.commit(redo); }
        Ok(())
    }

    pub(super) fn restore_transform_cursor(&mut self) -> Result<(), String> {
        let Some(step) = self.operation.current.as_ref().and_then(|t| t.steps.current()).cloned() else { return Ok(()) };
        self.apply_transform_step(&step)
    }

    pub(super) fn finish_transform_nudge(&mut self, apply: bool) -> Result<bool, String> {
        if self.operation.nudging.take().is_none() { return Ok(false); }
        if self.operation.moving_layer() {
            self.finish_layer_placement(apply)?;
        } else {
            let settled = if apply { self.settle_open_step() } else { let _ = self.restore_transform_cursor(); 0 };
            if settled != 0 || self.refresh_commands() {
                self.defer_publication(UiChange { regions: regions::COMMANDS, ..Default::default() });
            }
        }
        Ok(true)
    }
    pub(super) fn transform_nudge(&mut self, key: &str, pressed: bool, allowed: bool, modifiers: Modifiers) -> Result<bool, String> {
        if !pressed {
            return if self.operation.nudging.as_deref() == Some(key) { self.finish_transform_nudge(true) } else { Ok(false) };
        }
        if allowed && key == "escape" && self.operation.nudging.is_some() {
            if self.operation.moving_layer() { return self.finish_transform_nudge(false); }
            self.operation.nudging = None;
            return Ok(false);
        }
        if !allowed || modifiers.command || modifiers.alt || self.operation.dragging() || self.cropping() || self.refining_edge() { return Ok(false); }
        let step = if modifiers.shift { 10. } else { 1. };
        let delta = match key {
            "arrowleft" => Point { x: -step, y: 0. }, "arrowright" => Point { x: step, y: 0. },
            "arrowup" => Point { x: 0., y: -step }, "arrowdown" => Point { x: 0., y: step },
            _ => return Ok(false),
        };
        if self.operation.current.is_none() && (self.layer_interaction.tool != LayerCanvasTool::Move || !self.layer_transforming()) {
            return Ok(false);
        }
        self.require_idle()?;
        if self.operation.nudging.as_deref().is_some_and(|held| held != key) { self.finish_transform_nudge(true)?; }
        if self.operation.current.is_none() {
            if let Some(reason) = self.move_refusal() {
                self.notify(reason.to_string());
                return Ok(true);
            }
            self.begin_layer_move()?;
        }
        let t = self.operation.current.as_mut().unwrap();
        let inverse = t.basis.inverse().ok_or("Invalid transform basis")?;
        let delta = sub(inverse.map(delta), inverse.map(Point::default()));
        t.geometry.pose.offset = add(t.geometry.pose.offset, delta);
        self.operation.nudging = Some(key.into());
        self.update_transform()?;
        Ok(true)
    }
    pub(super) fn transform_again_refusal(&self) -> Option<Arc<str>> {
        let l = self.localization();
        let Some(delta) = self.operation.last_transform else { return Some(l.text(MessageId::COMMANDS_TRANSFORM_AGAIN_EMPTY)); };
        if !self.layer_transforming() { return Some(l.text(MessageId::COMMANDS_TRANSFORM_AGAIN_WHOLE_LAYER)); }
        let doc = self.engine.document();
        let roots = doc.selected_roots();
        let translation = delta.as_affine().filter(|a| a.0[..4] == Affine::IDENTITY.0[..4]).is_some();
        if translation {
            return doc.layer_move_targets(&roots).err().map(|reason| match reason {
                layer_core::DocumentError::ProtectedOccurrence(h) => super::notices::protected_position_text(doc, h, l),
                other => other.to_string().into(),
            });
        }
        self.resolve_transform().err()
    }
    pub(super) fn transform_again(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        refused(self.transform_again_refusal())?;
        let delta = self.operation.last_transform.unwrap();
        let doc = self.engine.document();
        let roots = doc.selected_roots();
        if let Some(offset) = delta.as_affine().filter(|a| a.0[..4] == Affine::IDENTITY.0[..4]).and_then(|a| layer_core::offsets::rounded(Point { x: a.0[4], y: a.0[5] })) {
            let mut candidate = doc.clone();
            let targets = candidate.layer_move_targets(&roots).map_err(error)?;
            let moves: Vec<_> = roots.iter().map(|&h| (h, offset)).collect();
            let edit = candidate.move_layers_edit(&moves).map_err(error)?;
            candidate.apply(edit.clone()).map_err(error)?;
            let mut edits = vec![edit];
            let sources: Vec<_> = targets.iter().flat_map(|h| [candidate.scene().source_target(*h), candidate.scene().occurrence(*h).and_then(|o| o.mask.as_ref()).map(|m| SourceTarget::Coverage(m.source))]).flatten().collect();
            edits.extend(candidate.paint_extent_plan(&sources, layer_core::ProjectLimits::default()).map_err(error)?);
            return self.layer_edit(layer_core::Edit::Batch(edits));
        }
        let resolved = self.resolve_transform().map_err(|reason| reason.to_string())?;
        let primary = resolved.bake_targets[0];
        let basis = Projective::from_affine(Affine::translation(layer_core::offsets::point(doc.target_offset(primary))));
        let local = basis.then(delta).and_then(|map| map.then(basis.inverse()?)).ok_or("Invalid transform")?;
        let map = LayerPlacement { interpolation: self.operation.interpolation.unwrap_or_default(), ..LayerPlacement::from_projective(local) };
        if let [target] = resolved.bake_targets.as_slice()
            && let Some(started) = self.start_exact_layer_transform(*target, &map)
        {
            return started;
        }
        let plan = self.engine.document().layer_transforms_plan(&resolved.bake_targets, &map, None, Default::default())?;
        self.start_layer_transform(plan)
    }
    pub(super) fn set_transform_reference(&mut self, reference: CanvasAnchor) -> Result<(), String> {
        let t = self.operation.current.as_mut().ok_or("Start a transform first")?;
        t.reference = reference;
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn transform_extra(&self) -> Vec<ToolOption> {
        let Some(t) = self.operation.current.as_ref().filter(|t| !t.pixel_move && !t.layer_move && t.mode != TransformMode::Warp) else { return Vec::new(); };
        vec![ToolOption::Choice { id: "transform-reference", label: self.localization().text(MessageId::TOOLS_TRANSFORM_REFERENCE),
            segmented: true, labeled: false, columns: Some(3), beside: Some("transform_x"), before: None, heading: None,
            reset: CanvasAnchor::ALL.iter().position(|&r| r == CanvasAnchor::default()).map(crate::ChoiceReset::Item),
            items: CanvasAnchor::ALL.into_iter().map(|reference| ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
                label: reference.localized_label(self.localization()),
                icon: "ellipse-fill", preview: None, selected: t.reference == reference,
                action: UiAction::TransformReference { reference }, tap_action: None, changed: false,
            }).collect() }]
    }
    pub(super) fn transform_pen(&mut self, event: PenEvent, p: Point) -> Result<(), String> {
        if event.phase == PenPhase::Down { self.finish_transform_nudge(true)?; }
        let unit = self.ruler_unit();
        let reach = self.handle_reach(event.tool);
        let snapping = (event.phase == PenPhase::Down).then(|| self.transform_snapping()).flatten();
        let Some(t) = &mut self.operation.current else {
            return Ok(());
        };
        let pixel_move = t.pixel_move;
        let layer_move = t.layer_move;
        let p = t.basis.inverse().ok_or("Invalid layer placement")?.map(p);
        if t.split.is_some() {
            if event.phase == PenPhase::Cancel {
                if let Some(split) = &mut t.split { split.hover = None; }
            } else {
                t.split_hover(Some(p));
                if event.phase == PenPhase::Up { t.insert_split(); self.update_transform()?; self.refresh_tools(); }
            }
            self.operation.changed = true;
            return Ok(());
        }
        match event.phase {
            PenPhase::Down => {
                if let Some(handle) = t.hit(p, unit, reach) {
                    if let Handle::Node(node) = handle {
                        let toggle = t.select_points || self.interaction.modifiers.shift;
                        if toggle && t.geometry.nodes.remove(&node) {
                            t.node = t.geometry.nodes.last().copied();
                            self.operation.changed = true;
                            return Ok(());
                        }
                        if !toggle && !t.geometry.nodes.contains(&node) { t.geometry.nodes.clear(); }
                        t.geometry.nodes.insert(node);
                        t.node = Some(node);
                    }
                    t.drag = Some(Drag {
                        handle,
                        press: p,
                        current: p,
                        start: t.geometry.clone(),
                        anchor: t.handles(unit).into_iter().find(|(candidate, _)| *candidate == handle).map_or(t.reference_point(), |(_, point)| point),
                        snapping,
                    });
                    self.layer_interaction.path = vec![p];
                }
            }
            PenPhase::Move | PenPhase::Up => {
                let Some(drag) = &mut t.drag else {
                    return Ok(());
                };
                drag.current = p;
                let drag = drag.clone();
                t.apply_drag(drag, p, self.interaction.modifiers, self.operation.aspect, unit);
                if event.phase == PenPhase::Up {
                    t.drag = None;
                    self.layer_interaction.path.clear();
                }
                let update = self.update_transform();
                if layer_move && event.phase == PenPhase::Up {
                    if let Err(cause) = update { self.notify(cause); }
                    return self.finish_layer_placement(true);
                }
                if let Err(cause) = update {
                    self.notify(cause);
                    if event.phase == PenPhase::Up && !pixel_move && !layer_move {
                        let _ = self.update_transform();
                    }
                }
                if pixel_move && event.phase == PenPhase::Up {
                    self.engine.commit_transform(None).map_err(error)?;
                    self.cancel_transform()?;
                }
            }
            PenPhase::Cancel if pixel_move || layer_move => {
                self.cancel_transform()?;
            }
            PenPhase::Cancel => {
                self.cancel_transform_drag()?;
            }
            PenPhase::Hover => (),
        }
        Ok(())
    }
    pub(super) fn reorient_transform(&mut self, command: CommandId) -> Result<(), String> {
        self.require_idle()?;
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_step_slider)?;
        if command == CommandId::ResetTransform && self.refining_edge() {
            self.reset_refine_edge();
            return Ok(());
        }
        if command == CommandId::ResetTransform && self.cropping() {
            return self.reset_crop();
        }
        let t = self.operation.current.as_mut().ok_or("Start a transform first")?;
        let quarter = std::f32::consts::FRAC_PI_2;
        let (flip, turn) = match command {
            CommandId::TransformFlipHorizontal => ([-1., 1.], 0.),
            CommandId::TransformFlipVertical => ([1., -1.], 0.),
            CommandId::TransformRotateLeft => ([1., 1.], -quarter),
            CommandId::TransformRotateRight => ([1., 1.], quarter),
            CommandId::ResetTransform => {
                t.reset();
                return self.update_transform();
            }
            _ => return Err("Not a transform command".into()),
        };
        let pivot = t.pivot();
        let pose = &mut t.geometry.pose;
        if flip != [1., 1.] {
            pose.angle = -pose.angle;
            pose.shear = -pose.shear;
            pose.scale = [pose.scale[0] * flip[0], pose.scale[1] * flip[1]];
        } else {
            let pi = std::f32::consts::PI;
            pose.angle = (pose.angle + turn + pi).rem_euclid(std::f32::consts::TAU) - pi;
        }
        t.keep_pivot(pivot);
        self.update_transform()
    }
    pub(super) fn cancel_transform_drag(&mut self) -> Result<bool, String> {
        if self.cancel_content_bounds() { return Ok(true); }
        if self.cancel_crop_drag() {
            return Ok(true);
        }
        let Some(t) = &mut self.operation.current else {
            return Ok(false);
        };
        let Some(drag) = t.drag.take() else {
            return Ok(false);
        };
        t.geometry = Geometry { nodes: std::mem::take(&mut t.geometry.nodes), ..drag.start };
        self.layer_interaction.path.clear();
        self.update_transform()?;
        Ok(true)
    }
    pub(super) fn active_transform_box(&self) -> Option<(u64, [[f64; 2]; 4])> {
        if self.content_bounds.opening_transform() { return None; }
        let t = self.operation.current.as_ref()?;
        if t.pixel_move || t.layer_move || t.mode == TransformMode::Warp || t.split.is_some() { return None; }
        let corners = t.corners().map(|p| { let q = t.basis.map(p); [f64::from(q.x), f64::from(q.y)] });
        Some((t.serial, corners))
    }
    pub(super) fn transform_body_offset(&self, serial: u64) -> Option<[f64; 2]> {
        let t = self.operation.current.as_ref().filter(|t| t.serial == serial)?;
        let drag = t.drag.as_ref().filter(|d| matches!(d.handle, Handle::Move) && d.current != d.press)?;
        let start = center(Rect::around(t.corners_of(&drag.start).map(|p| t.basis.map(p))));
        let now = center(Rect::around(t.corners_of(&t.accepted).map(|p| t.basis.map(p))));
        Some([f64::from(now.x - start.x), f64::from(now.y - start.y)])
    }
    pub(super) fn transform_scale_limits(&self, serial: u64) -> Option<[f64; 2]> {
        let t = self.operation.current.as_ref().filter(|t| t.serial == serial)?;
        let sx = f64::from(t.geometry.pose.scale[0].abs()).max(0.001);
        let sy = f64::from(t.geometry.pose.scale[1].abs()).max(0.001);
        let min = (0.001 / sx).max(0.001 / sy);
        let max = (100. / sx).min(100. / sy);
        Some([min, max.max(min)])
    }
    pub(super) fn transform_pinch_begin(&mut self, serial: u64, join_move: bool) -> bool {
        let _ = self.finish_transform_nudge(true);
        let snapping = self.transform_snapping();
        let Some(t) = self.operation.current.as_mut().filter(|t| t.serial == serial && !t.pixel_move && !t.layer_move && t.mode != TransformMode::Warp && t.split.is_none()) else {
            return false;
        };
        let press = center(Rect::around(t.corners().map(|p| t.basis.map(p))));
        if join_move {
            let Some(drag) = t.drag.as_mut().filter(|d| matches!(d.handle, Handle::Move)) else {
                return false;
            };
            drag.handle = Handle::Pair;
            drag.press = press;
            if drag.snapping.is_none() { drag.snapping = snapping; }
        } else {
            t.drag = Some(Drag {
                handle: Handle::Pair,
                press,
                current: press,
                start: t.geometry.clone(),
                anchor: t.reference_point(),
                snapping,
            });
        }
        self.layer_interaction.path.clear();
        true
    }
    pub(super) fn transform_pinch_apply(&mut self, serial: u64, sim: layer_core::authored::Affine64) -> Result<bool, String> {
        let units = self.ruler_unit();
        let Some(t) = self.operation.current.as_mut().filter(|t| t.serial == serial) else {
            return Ok(false);
        };
        let Some(drag) = t.drag.as_mut().filter(|d| matches!(d.handle, Handle::Pair)) else {
            return Ok(false);
        };
        let basis = layer_core::authored::Affine64(t.basis.0.map(f64::from));
        let Some(basis_inv) = basis.inverse() else {
            return Ok(false);
        };
        let local_sim = basis_inv.compose(sim).compose(basis);
        let [a, b, ..] = local_sim.0;
        let k = a.hypot(b) as f32;
        let theta = b.atan2(a) as f32;
        if !k.is_finite() || k <= 0. || !theta.is_finite() {
            return Ok(false);
        }
        let mut next = drag.start.clone();
        let frame_center = center(next.frame);
        let base_center = add(frame_center, next.pose.offset);
        let mapped = local_sim.map([f64::from(base_center.x), f64::from(base_center.y)]);
        let next_center = Point { x: mapped[0] as f32, y: mapped[1] as f32 };
        if !next_center.x.is_finite() || !next_center.y.is_finite() {
            return Ok(false);
        }
        next.pose.offset = sub(next_center, frame_center);
        next.pose.scale = [next.pose.scale[0] * k, next.pose.scale[1] * k];
        let pi = std::f32::consts::PI;
        next.pose.angle = (next.pose.angle + theta + pi).rem_euclid(std::f32::consts::TAU) - pi;
        if local_sim != layer_core::authored::Affine64::default() {
            next.exact_affine = None;
        }
        let press_center = drag.press;
        let mut snapping = drag.snapping.take();
        t.geometry = next;
        if let Some(snapping) = snapping.as_mut() {
            let bounds = Rect::around(t.corners().map(|p| t.basis.map(p)));
            let correction = snapping.correction(bounds, press_center, None, None, units);
            if correction != Point::default() && let Some(inv) = t.basis.inverse() {
                let delta = sub(inv.map(correction), inv.map(Point::default()));
                t.geometry.pose.offset = add(t.geometry.pose.offset, delta);
            }
            let actual = Rect::around(t.corners().map(|p| t.basis.map(p)));
            snapping.retain_guides(actual, units);
        }
        if let Some(drag) = t.drag.as_mut() {
            drag.snapping = snapping;
        }
        self.update_transform()?;
        self.operation.changed = true;
        Ok(true)
    }
    pub(super) fn transform_pinch_end(&mut self, serial: u64, apply: bool) -> Result<bool, String> {
        if !self.operation.current.as_ref().is_some_and(|t| t.serial == serial && t.drag.as_ref().is_some_and(|d| matches!(d.handle, Handle::Pair))) {
            return Ok(false);
        }
        if !apply {
            let cancelled = self.cancel_transform_drag()?;
            self.operation.changed |= cancelled;
            return Ok(cancelled);
        }
        if let Some(t) = self.operation.current.as_mut() {
            t.drag = None;
        }
        self.layer_interaction.path.clear();
        if let Err(cause) = self.update_transform() {
            self.notify(cause);
            let _ = self.update_transform();
        }
        self.operation.changed = true;
        Ok(true)
    }
    pub(super) fn hash_operation_hits(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        if let Some(c) = &self.operation.crop {
            (1u8, c.straighten, c.frame.center.x.to_bits(), c.frame.center.y.to_bits(), c.frame.size.map(f32::to_bits), c.frame.angle.to_bits()).hash(h);
        } else if let Some(t) = &self.operation.current {
            (2u8, t.basis.0.map(f32::to_bits), t.mode as u8, t.node, t.corners().map(|p| [p.x.to_bits(), p.y.to_bits()])).hash(h);
            for (_, p) in t.handles(self.ruler_unit()) { [p.x.to_bits(), p.y.to_bits()].hash(h); }
        } else { 0u8.hash(h); }
    }

    pub(super) fn transform_hit_snapshot(&self) -> Option<super::canvas_hits::TransformHit> {
        use super::canvas_hits::TransformHit as Hit;
        if self.choosing_text_path() || self.choosing_balloon_target() { return Some(Hit::All); }
        if self.finger.object.is_some() { return None; }
        if self.rulers.prompt.is_some() { return Some(Hit::All); }
        let reach = self.handle_reach(layer_engine::ToolKind::Finger);
        if let Some(c) = &self.operation.crop {
            return Some(if c.straighten { Hit::All } else { Hit::Active {
                basis: Affine::IDENTITY, inverse: Affine::IDENTITY, handles: c.frame.handles().map(|(_, p)| p).collect(), pivot: None, corners: c.frame.corners(), move_inside: false, reach,
            }});
        }
        if let Some(t) = self.operation.current.as_ref() {
            let (inverse, unit) = (t.basis.inverse()?, self.ruler_unit());
            let handles = t.handles(unit).into_iter().filter(|(h, _)| !matches!(h, Handle::Pivot)).map(|(_, p)| p).collect();
            let pivot = (t.mode != TransformMode::Warp).then(|| t.pivot());
            return Some(Hit::Active { basis: t.basis, inverse, handles, pivot, corners: t.corners(), move_inside: true, reach });
        }
        self.moves_selected_pixels().then(|| self.engine.document().working.selection.as_ref().map(|sel| {
            Hit::Selection { bounds: sel.coverage_bounds(), inverted: sel.inverted }
        })).flatten()
    }
    /// Let the renderer prepare, while the canvas is idle, the Move drag of
    /// the selected pixels that the next press would start.
    pub(super) fn sync_moving_pixels(&mut self) {
        let next: Vec<_> = (self.moves_selected_pixels() && self.move_refusal().is_none())
            .then(|| {
                let doc = self.engine.document();
                let selection = doc.working.selection.as_ref()?;
                let resolved = self.resolve_transform().ok()?;
                Some(resolved.preview_targets.into_iter().map(|target| {
                    (target, selection.translated(layer_core::offsets::point(doc.target_offset(target).map(|v| -v))))
                }).collect())
            })
            .flatten()
            .unwrap_or_default();
        if self.operation.moving_pixels != next {
            self.engine.backend_mut().prepare_moving_pixels(next.clone());
            self.operation.moving_pixels = next;
            if !self.operation.moving_pixels.is_empty() && self.measured_target_bounds().is_none()
                && !self.content_bounds.busy() {
                let _ = self.request_content_bounds(super::image_geometry::ContentUse::PrepareMove);
            }
        }
    }
    /// Move drags the selected pixels rather than the whole layer.
    pub(super) fn moves_selected_pixels(&self) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Move
            && self.engine.document().working.selection.is_some()
            && self.selection_masks.target().is_none()
    }
    pub(super) fn update_transform_drag(&mut self) -> Result<bool, String> {
        let units = self.ruler_unit();
        let Some(t) = &mut self.operation.current else {
            return Ok(false);
        };
        let Some(drag) = t.drag.clone().filter(|d| !matches!(d.handle, Handle::Pair)) else {
            return Ok(false);
        };
        let current = drag.current;
        t.apply_drag(drag, current, self.interaction.modifiers, self.operation.aspect, units);
        self.update_transform()?;
        Ok(true)
    }
    pub(super) fn set_transform_mode(&mut self, mode: TransformMode) -> Result<(), String> {
        self.require_idle()?;
        let t = self.operation.current.as_ref().ok_or("Start a transform first")?;
        if mode != TransformMode::Free && t.outline.is_some() {
            return Err(self.localization().text(OUTLINE_AFFINE).to_string());
        }
        if mode == TransformMode::Warp && t.placement.as_ref().is_some_and(|p| !p.single_leaf()) {
            return Err(self.localization().text(MessageId::COMMANDS_TRANSFORM_SINGLE_WARP).to_string());
        }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_step_slider)?;
        self.operation.current.as_mut().expect("transform").set_mode(mode);
        self.update_transform()
    }
    pub(super) fn toggle_transform_aspect(&mut self) -> Result<(), String> {
        let t = self.operation.current.as_ref().ok_or("Start a transform first")?;
        if t.mode != TransformMode::Free {
            return Err(self.localization().text(MessageId::COMMANDS_CHOOSE_SCALE_FIRST).to_string());
        }
        self.operation.aspect = !self.operation.aspect;
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn toggle_transform_perspective(&mut self) -> Result<(), String> {
        let t = self.operation.current.as_mut().ok_or("Start a transform first")?;
        t.perspective = !t.perspective;
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn transform_mode(&self) -> Option<(TransformMode, bool)> {
        self.operation.current.as_ref().map(|t| (t.mode, t.perspective))
    }
    pub(super) fn warp_cells(&self) -> Option<[u16; 2]> {
        self.operation.current.as_ref().filter(|t| t.mode == TransformMode::Warp)
            .and_then(|t| t.geometry.mesh.as_ref()).map(|mesh| mesh.cells())
    }
    pub(super) fn warp_grid_selected(&self, cells: [u16; 2]) -> bool {
        self.operation.current.as_ref().filter(|t| t.mode == TransformMode::Warp)
            .and_then(|t| t.geometry.mesh.as_ref()).is_some_and(|mesh| mesh.cells() == cells
                && (0..2).all(|axis| mesh.breakpoints[axis].iter().enumerate().all(|(i, value)| *value == i as f32 / f32::from(cells[axis]))))
    }
    pub(super) fn warp_grid_available(&self, cells: [u16; 2]) -> bool {
        self.operation.current.as_ref().filter(|t| t.mode == TransformMode::Warp)
            .and_then(|t| t.geometry.mesh.as_ref())
            .is_some_and(|mesh| mesh.can_refine(cells) || mesh.is_identity())
    }
    pub(super) fn set_warp_cells(&mut self, cells: [u16; 2]) -> Result<(), String> {
        self.require_idle()?;
        if !self.operation.current.as_ref().is_some_and(|t| t.mode == TransformMode::Warp) {
            return Err("Choose Warp first".into());
        }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_step_slider)?;
        let t = self.operation.current.as_mut().unwrap();
        if !t.set_cells(cells) {
            return Err(self.localization().text(MessageId::COMMANDS_WARP_RESET_GRID).to_string());
        }
        self.update_transform()
    }
    pub(super) fn warp_split_axes(command: CommandId) -> Option<[bool; 2]> {
        Some(match command { CommandId::WarpSplitVertical => [true, false],
            CommandId::WarpSplitHorizontal => [false, true], CommandId::WarpSplitCross => [true, true], _ => return None })
    }
    pub(super) fn warp_command_available(&self, command: CommandId) -> bool {
        let Some(cells) = self.warp_cells() else { return false; };
        Self::warp_split_axes(command).is_none_or(|axes| (0..2).all(|i| !axes[i] || cells[i] < MeshMap::MAX_CELLS))
    }
    pub(super) fn warp_command_selected(&self, command: CommandId) -> bool {
        self.operation.current.as_ref().is_some_and(|t| if command == CommandId::WarpSelectPoints { t.select_points }
            else { Self::warp_split_axes(command).is_some_and(|axes| t.split.as_ref().is_some_and(|s| s.axes == axes)) })
    }
    pub(super) fn warp_command(&mut self, command: CommandId) -> Result<(), String> {
        self.require_idle()?;
        if !self.warp_command_available(command) { return Err("Choose a warp grid with room to split".into()); }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_step_slider)?;
        let t = self.operation.current.as_mut().unwrap();
        let mesh = t.geometry.mesh.as_ref().unwrap();
        if let Some(axes) = Self::warp_split_axes(command) {
            let tolerance = 0.5 / t.outer().ok_or("Invalid warp")?.magnification(mesh.drawn_bounds()).max(1e-6);
            t.split = Some(WarpSplit { axes, surface: mesh.tessellate(tolerance), hover: None });
        } else if command == CommandId::WarpSelectPoints { t.select_points = !t.select_points; t.split = None; }
        else if command == CommandId::WarpResetGrid {
            t.geometry.mesh = MeshMap::identity(t.source, mesh.cells()).map(Arc::new);
            t.geometry.nodes.clear(); t.node = None; t.split = None;
            self.update_transform()?;
        }
        self.operation.changed = true;
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn cancel_warp_split(&mut self) -> bool {
        let cancelled = self.operation.current.as_mut().is_some_and(|t| t.split.take().is_some());
        if cancelled { self.operation.changed = true; self.refresh_tools(); }
        cancelled
    }
    pub(super) fn warp_hover(&mut self, point: Option<Point>) {
        if let Some(t) = self.operation.current.as_mut().filter(|t| t.split.is_some()) {
            t.split_hover(point.and_then(|p| t.basis.inverse().map(|map| map.map(p))));
        }
    }
    pub(super) fn transform_interpolation(&self) -> Option<Interpolation> {
        self.operation
            .current
            .as_ref()
            .filter(|t| t.outline.is_none())
            .and_then(|t| if t.placement.as_ref().is_some_and(|p| !p.single_leaf()) { t.geometry.interpolation } else { Some(t.interpolation()) })
    }
    pub(super) fn set_transform_interpolation(&mut self, interpolation: Interpolation) -> Result<(), String> {
        self.require_idle()?;
        let t = self.operation.current.as_ref().ok_or("Start a transform first")?;
        if t.outline.is_some() {
            return Err(self.localization().text(OUTLINE_PIXELS).to_string());
        }
        self.operation.current.as_mut().unwrap().geometry.interpolation = Some(interpolation);
        self.operation.interpolation = Some(interpolation);
        self.update_transform()
    }
    pub(super) fn document_to_logical(&self) -> impl Fn(Point) -> [f32; 2] + use<R> {
        let camera = Affine(self.state.camera.view().document_to_surface);
        let dpi = self
            .logical_viewport
            .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        move |p| {
            let p = camera.map(p);
            [p.x / dpi, p.y / dpi]
        }
    }
    fn transform_surface_map(&self, t: &Transaction) -> impl Fn(Point) -> [f32; 2] + use<R> {
        let (map, basis) = (self.document_to_logical(), t.basis);
        move |p| map(basis.map(p))
    }
    /// Every transform handle centre, in logical surface pixels.
    pub(super) fn transform_handle_points(&self) -> Vec<[f32; 2]> {
        let Some(t) = &self.operation.current else {
            return Vec::new();
        };
        let map = self.transform_surface_map(t);
        t.handles(self.ruler_unit()).into_iter().map(|(_, p)| map(p)).collect()
    }
    pub(super) fn transform_document_bounds(&self) -> Option<[f32; 4]> {
        let t = self.operation.current.as_ref()?;
        let bounds = Rect::around(t.corners().map(|p| t.basis.map(p)));
        Some([bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y])
    }
    /// The transformed box corners, in logical surface pixels.
    pub(super) fn transform_hull(&self) -> Option<[[f32; 2]; 4]> {
        let t = self.operation.current.as_ref()?;
        Some(t.corners().map(self.transform_surface_map(t)))
    }
    pub(super) fn append_transform_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(t) = self.operation.current.as_ref() else { return; };
        if let Some(snapping) = t.drag.as_ref().and_then(|drag| drag.snapping.as_ref()) {
            let map = self.document_to_logical();
            segments.extend(snapping.guides.iter().map(|[from, to]| CursorSegment {
                from: map(*from), to: map(*to), distance: 0., marker: 0., scale: 1.,
            }));
        }
        if t.layer_move || t.pixel_move { return; }
        let map = self.transform_surface_map(t);
        let unit = self.ruler_unit();
        let mut line = |a, b, solid| {
            segments.push(CursorSegment {
                from: a,
                to: b,
                distance: 0.,
                marker: f32::from(solid),
                scale: 1.,
            })
        };
        if let (TransformMode::Warp, Some(mesh)) = (t.mode, t.geometry.mesh.as_deref()) {
            let [columns, rows] = mesh.cells();
            let along = |from: Point, to: Point, cells: u16| -> Vec<[f32; 2]> {
                let steps = 8 * usize::from(cells);
                (0..=steps)
                    .filter_map(|s| {
                        let f = s as f32 / steps as f32;
                        mesh.map(mesh.frame.map(Point { x: from.x + (to.x - from.x) * f, y: from.y + (to.y - from.y) * f }))
                    })
                    .filter_map(|p| t.outer()?.map(p))
                    .map(&map)
                    .collect()
            };
            for &u in mesh.breakpoints[0].iter() {
                for pair in along(Point { x: u, y: 0. }, Point { x: u, y: 1. }, rows).windows(2) {
                    line(pair[0], pair[1], true);
                }
            }
            for &v in mesh.breakpoints[1].iter() {
                for pair in along(Point { x: 0., y: v }, Point { x: 1., y: v }, columns).windows(2) {
                    line(pair[0], pair[1], true);
                }
            }
            if let Some(split) = &t.split && let Some(p) = split.hover {
                let curves = [along(Point { x: p.x, y: 0. }, Point { x: p.x, y: 1. }, rows),
                    along(Point { x: 0., y: p.y }, Point { x: 1., y: p.y }, columns)];
                for (curve, enabled) in curves.iter().zip(split.axes) {
                    if enabled { for pair in curve.windows(2) { line(pair[0], pair[1], false); } }
                }
            }
            if let Some((node, at)) = t.node.and_then(|node| mesh.node(node).map(|p| (node, p))) {
                for side in 0..4 {
                    if let Some(outer) = t.outer()
                        && let Some(a) = outer.map(at)
                        && let Some(b) = mesh.tangent(node, side).and_then(|p| outer.map(p)) {
                        line(map(a), map(b), true);
                    }
                }
            }
        } else {
            let corners = t.corners().map(&map);
            for i in 0..4 {
                line(corners[i], corners[(i + 1) % 4], false);
            }
            if t.mode == TransformMode::Free {
                line(
                    map(t.pose_affine().map(local_handle(t.geometry.frame, [0., -1.]))),
                    map(t.rotate_handle(unit)),
                    true,
                );
            }
        }
        for (handle, p) in t.handles(unit) {
            let [x, y] = map(p);
            let half = HANDLE_HALF_SIZE + f32::from(matches!(handle, Handle::Node(node) if t.geometry.nodes.contains(&node))) * 2.;
            segments.push(CursorSegment {
                from: [x - half, y - half],
                to: [x + half, y + half],
                distance: 0.,
                marker: if matches!(handle, Handle::Pivot) { 5. } else { 2. },
                scale: 1.,
            });
        }
    }
}

/// The box a selection outline transforms: its shape's exact bounds, or the
/// canvas for an inverted selection, which covers everything outside them.
fn outline_bounds(selection: &Selection, extent: [u32; 2]) -> Rect {
    if selection.inverted {
        return Rect::from_extent(extent);
    }
    let mut local = Rect::EMPTY;
    match &selection.shape {
        layer_core::SelectionShape::Contours(paths) | layer_core::SelectionShape::Repeated(paths, _) => {
            for p in paths.iter().flat_map(|c| c.iter()) {
                local.include_circle(*p, 0.);
            }
        }
        layer_core::SelectionShape::Pixels(pixels) => {
            let [x0, y0, x1, y1] = pixels.bounds();
            if x0 < x1 && y0 < y1 {
                local = Rect {
                    min: Point { x: x0 as f32, y: y0 as f32 },
                    max: Point { x: x1 as f32, y: y1 as f32 },
                };
            }
        }
    }
    selection.affine.bounds(local)
}
fn quad_of(bounds: Rect, inner: Option<Projective>, outer: Affine) -> [Point; 4] {
    [0, 2, 4, 6].map(|i| {
        let corner = local_handle(bounds, HANDLES[i]);
        outer.map(inner.and_then(|m| m.map(corner)).unwrap_or(corner))
    })
}
fn midpoint(a: Point, b: Point) -> Point {
    Point { x: (a.x + b.x) * 0.5, y: (a.y + b.y) * 0.5 }
}
pub(super) fn nearest_handle_with<H>(handles: impl IntoIterator<Item = (H, Point)>, p: Point, to_world: Affine, reach: impl Fn(&H) -> f32) -> Option<H> {
    let world = to_world.map(p);
    handles.into_iter().map(|(handle, q)| {
        let q = to_world.map(q);
        ((world.x - q.x).hypot(world.y - q.y), handle)
    }).filter(|(d, handle)| *d <= reach(handle)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, handle)| handle)
}
pub(super) fn nearest_handle<H>(handles: impl IntoIterator<Item = (H, Point)>, p: Point, reach: f32, to_world: Affine) -> Option<H> {
    nearest_handle_with(handles, p, to_world, |_| reach)
}
pub(super) fn inside_convex(quad: &[Point; 4], p: Point) -> bool {
    let side = |a: Point, b: Point| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    let sides = [0, 1, 2, 3].map(|i| side(quad[i], quad[(i + 1) % 4]));
    sides.iter().all(|s| *s >= 0.) || sides.iter().all(|s| *s <= 0.)
}
impl Transaction {
    fn preview(&self, scene: layer_core::SceneView<'_>) -> Option<TransformPreview> {
        let primary = *self.targets.first()?;
        TransformPreview::with_targets(
            scene,
            self.serial,
            self.moving,
            layer_render::TransformTarget {
                target: primary,
                selection: self.selection.clone(),
                transform: self.transform.clone(),
            },
            self.targets[1..].iter().copied(),
        )
    }
    fn new(serial: u64, resolved: ResolvedTransform, selection: Option<Selection>, revision: u64, basis: Affine, bounds: Rect, pose: Pose) -> Self {
        let geometry = Geometry { pose, exact_affine: None, inner: None, mesh: None, frame: bounds, pivot: center(bounds), interpolation: None, nodes: BTreeSet::new() };
        let mode = TransformMode::Free;
        Self {
            placement: None,
            previous: LayerCanvasTool::Move,
            serial,
            targets: resolved.preview_targets,
            bake_targets: resolved.bake_targets,
            roots: resolved.roots,
            selection,
            transform: ImageTransform::default(),
            moving: false,
            revision,
            basis,
            bounds,
            geometry: geometry.clone(),
            accepted: geometry.clone(),
            node: None,
            select_points: false,
            split: None,
            mode,
            start_mode: mode,
            perspective: Operation::DEFAULT_PERSPECTIVE,
            start: geometry,
            source: bounds,
            drag: None,
            outline: None,
            pixel_move: false,
            layer_move: false,
            keep_source: false,
            reference: CanvasAnchor::default(),
            steps: super::transform_steps::Steps::default(),
        }
    }
    fn capture_step(&self) -> TransformStep {
        TransformStep::from_geometry(self.mode, &self.geometry)
    }
    fn pose_affine(&self) -> Affine {
        self.geometry.pose.affine(center(self.geometry.frame))
    }
    fn pivot(&self) -> Point { self.geometry.pivot_doc() }
    fn keep_pivot(&mut self, position: Point) {
        self.geometry.pose.offset = add(self.geometry.pose.offset, sub(position, self.pivot()));
    }
    fn reference_point_for(&self, corners: [Point; 4]) -> Point {
        let [x, y] = self.reference.cell().map(|v| v as f32 * 0.5);
        let mix = |a: Point, b: Point, v: f32| Point { x: a.x + (b.x - a.x) * v, y: a.y + (b.y - a.y) * v };
        mix(mix(corners[0], corners[1], x), mix(corners[3], corners[2], x), y)
    }
    fn reference_point(&self) -> Point { self.reference_point_for(self.corners()) }
    fn start_reference_point(&self) -> Point {
        let corners = match self.mode {
            TransformMode::Free => [0, 2, 4, 6].map(|i| local_handle(self.geometry.frame, HANDLES[i])),
            TransformMode::Distort | TransformMode::Warp => quad_of(self.outer_bounds(), self.geometry.inner, Affine::default()),
        };
        self.reference_point_for(corners)
    }
    fn outer_bounds(&self) -> Rect {
        self.mapped_mesh().map_or(self.bounds, |mesh| mesh.bounds())
    }
    fn mapped_mesh(&self) -> Option<&Arc<MeshMap>> {
        self.geometry.mesh.as_ref().filter(|mesh| !(self.start.mesh.is_none() && mesh.cells() == MeshMap::PRESETS[0] && mesh.is_identity()))
    }
    fn outer(&self) -> Option<Projective> { self.geometry.outer() }
    fn map(&self) -> Option<LayerPlacement> {
        let outer = if self.pixel_move {
            let offset = self.geometry.pose.offset;
            Projective::from_affine(Affine::translation(Point { x: offset.x.round(), y: offset.y.round() }))
        } else { self.outer()? };
        Some(LayerPlacement { outer, mesh: self.mapped_mesh().cloned(), interpolation: self.interpolation() })
    }
    /// The source rectangle's corners as displayed, top-left clockwise.
    fn quad(&self) -> [Point; 4] {
        quad_of(self.outer_bounds(), self.geometry.inner, self.pose_affine())
    }
    fn corners_of(&self, g: &Geometry) -> [Point; 4] {
        match self.mode {
            TransformMode::Distort | TransformMode::Warp => quad_of(self.outer_bounds(), g.inner, g.pose.affine(center(g.frame))),
            TransformMode::Free => {
                let affine = g.pose.affine(center(g.frame));
                [0, 2, 4, 6].map(|i| affine.map(local_handle(g.frame, HANDLES[i])))
            }
        }
    }
    fn corners(&self) -> [Point; 4] {
        self.corners_of(&self.geometry)
    }
    fn handles(&self, unit: f32) -> Vec<(Handle, Point)> {
        let mut handles: Vec<(Handle, Point)> = match self.mode {
            TransformMode::Warp => {
                let Some(mesh) = &self.geometry.mesh else {
                    return Vec::new();
                };
                let tangents = self.node.into_iter().flat_map(|node| {
                    (0..4u8).filter_map(move |side| self.outer()?.map(mesh.tangent(node, side)?).map(|p| (Handle::Tangent(node, side), p)))
                });
                tangents
                    .chain((0..mesh.node_count()).filter_map(|node| self.outer()?.map(mesh.node(node)?).map(|p| (Handle::Node(node), p))))
                    .collect()
            }
            TransformMode::Distort => {
                let q = self.quad();
                (0..4)
                    .map(|i| (Handle::Corner(i), q[i]))
                    .chain((0..4).map(|i| (Handle::Edge(i), midpoint(q[i], q[(i + 1) % 4]))))
                    .collect()
            }
            TransformMode::Free => {
                let affine = self.pose_affine();
                HANDLES
                    .into_iter()
                    .map(|h| (Handle::Scale(h), affine.map(local_handle(self.geometry.frame, h))))
                    .chain([(Handle::Rotate, self.rotate_handle(unit))])
                    .collect()
            }
        };
        if self.mode != TransformMode::Warp { handles.push((Handle::Pivot, self.pivot())); }
        handles
    }
    fn fold(&mut self) {
        let pivot = self.pivot();
        let Some(inner) = self.outer() else { return; };
        let bounds = self.outer_bounds();
        if self.mapped_mesh().is_none() && let Some(pose) = inner.as_affine().and_then(|map| Pose::from_affine(map, center(bounds))) {
            self.geometry.frame = bounds;
            self.geometry.pose = pose;
            self.geometry.inner = None;
            self.geometry.exact_affine = Some((pose, inner));
            self.geometry.pivot = self.pose_affine().inverse().map_or(pivot, |map| map.map(pivot));
            return;
        }
        self.geometry.inner = Some(inner);
        self.geometry.exact_affine = None;
        self.geometry.pose = Pose::identity();
        self.geometry.frame = inner.bounds(bounds).unwrap_or(bounds);
        self.geometry.pivot = pivot;
    }
    fn enter_warp(&mut self) {
        if self.geometry.mesh.is_none() {
            self.geometry.mesh = MeshMap::identity(self.source, MeshMap::PRESETS[0]).map(Arc::new);
        }
    }
    fn set_cells(&mut self, cells: [u16; 2]) -> bool {
        let Some(mesh) = self.geometry.mesh.as_deref().and_then(|mesh| mesh.refine(cells).or_else(|| {
            mesh.is_identity().then(|| MeshMap::identity(self.source, cells)).flatten()
        })) else { return false; };
        self.node = None;
        self.geometry.nodes.clear();
        self.geometry.mesh = Some(Arc::new(mesh));
        true
    }
    fn split_hover(&mut self, point: Option<Point>) {
        let Some(inverse) = self.outer().and_then(Projective::inverse) else { return; };
        let Some(mesh) = &self.geometry.mesh else { return; };
        let Some(split) = &mut self.split else { return; };
        split.hover = point.and_then(|p| inverse.map(p)).and_then(|p| split.surface.source_at(p))
            .and_then(|p| mesh.frame.inverse().map(|map| map.map(p)));
    }
    fn insert_split(&mut self) {
        let Some(split) = &self.split else { return; };
        let Some(unit) = split.hover else { return; };
        let Some(original) = &self.geometry.mesh else { return; };
        let mut mesh = (**original).clone();
        let mut nodes = self.geometry.nodes.clone();
        let mut active = self.node;
        for (axis, enabled) in split.axes.into_iter().enumerate() {
            if !enabled { continue; }
            let value = [unit.x, unit.y][axis];
            let at = mesh.breakpoints[axis].partition_point(|p| *p < value) as u32;
            let width = u32::from(mesh.cells()[0]) + 1;
            let Some(next) = mesh.split(axis, value) else { return; };
            let remap = |node: u32| {
                let mut p = [node % width, node / width];
                p[axis] += u32::from(p[axis] >= at);
                p[1] * (u32::from(next.cells()[0]) + 1) + p[0]
            };
            nodes = nodes.into_iter().map(remap).collect();
            active = active.map(remap);
            mesh = next;
        }
        self.geometry.mesh = Some(Arc::new(mesh));
        self.geometry.nodes = nodes; self.node = active; self.split = None;
    }
    fn interpolation(&self) -> Interpolation {
        if self.pixel_move { return Interpolation::Nearest; }
        self.geometry.interpolation.unwrap_or(match self.mode {
            TransformMode::Distort | TransformMode::Warp => Interpolation::Bicubic,
            TransformMode::Free => Interpolation::Linear,
        })
    }
    fn set_mode(&mut self, mode: TransformMode) {
        if mode == self.mode { return; }
        match mode {
            TransformMode::Warp => self.enter_warp(),
            TransformMode::Distort | TransformMode::Free => self.fold(),
        }
        self.mode = mode;
        self.split = None;
    }
    fn reset(&mut self) {
        if self.placement.as_ref().is_some_and(|placement| !placement.single_leaf()) { self.bounds = self.start.frame; }
        let interpolation = self.geometry.interpolation;
        self.geometry = self.start.clone();
        self.geometry.interpolation = interpolation;
        self.node = self.geometry.nodes.last().copied();
        self.split = None;
        self.select_points = false;
        self.mode = TransformMode::Free;
    }
    fn apply_drag(&mut self, mut drag: Drag, p: Point, modifiers: Modifiers, aspect: bool, units: f32) {
        let snapping = drag.snapping.take();
        self.apply_geometry_drag(drag.clone(), p, modifiers, aspect, units);
        if let Some(mut snapping) = snapping {
            if !matches!(drag.handle, Handle::Rotate) {
                let bounds = if matches!(drag.handle, Handle::Move) { Rect::around(self.corners().map(|p| self.basis.map(p))) }
                    else {
                        let point = self.handles(units).into_iter().find(|(handle, _)| *handle == drag.handle)
                            .map_or(p, |(_, point)| point);
                        let point = self.basis.map(point);
                        Rect { min: point, max: point }
                    };
                let direction = match drag.handle {
                    Handle::Move if self.mode != TransformMode::Distort && modifiers.shift => Some(sub(p, drag.press)),
                    Handle::Corner(_) if self.perspective || modifiers.shift => Some(sub(p, drag.press)),
                    _ => None,
                }.map(|delta| if delta.x.abs() >= delta.y.abs() { Point { x: 1., y: 0. } } else { Point { x: 0., y: 1. } })
                    .or_else(|| match drag.handle {
                        Handle::Scale(side) => {
                            let moving = local_handle(drag.start.frame, side);
                            let fixed = if modifiers.alt { drag.start.pivot } else { local_handle(drag.start.frame, side.map(|value| -value)) };
                            let direction = if modifiers.command && (side[0] == 0. || side[1] == 0.) {
                                Some(if side[0] == 0. { Point { x: 1., y: 0. } } else { Point { x: 0., y: 1. } })
                            } else if aspect || modifiers.shift { Some(sub(moving, fixed)) }
                            else if side[0] == 0. { Some(Point { x: 0., y: moving.y - fixed.y }) }
                            else if side[1] == 0. { Some(Point { x: moving.x - fixed.x, y: 0. }) }
                            else { None };
                            direction.map(|direction| drag.start.pose.map_linear(direction))
                        }
                        _ => None,
                    }).map(|direction| sub(self.basis.map(direction), self.basis.map(Point::default())));
                let neighbours = match drag.handle {
                    Handle::Corner(i) if direction.is_none() => {
                        let q = self.quad();
                        Some([self.basis.map(q[(i + 3) % 4]), self.basis.map(q[(i + 1) % 4])])
                    }
                    _ => None,
                };
                let delta = snapping.correction(bounds, self.basis.map(drag.anchor), direction, neighbours, units);
                if delta != Point::default() && let Some(inverse) = self.basis.inverse() {
                    let delta = sub(inverse.map(delta), inverse.map(Point::default()));
                    let pointer = match drag.handle {
                        Handle::Scale(side) => {
                            let start = drag.start.pose.affine(center(drag.start.frame)).map(local_handle(drag.start.frame, side));
                            let current = self.pose_affine().map(local_handle(self.geometry.frame, side));
                            add(drag.press, sub(current, start))
                        }
                        Handle::Move if self.mode != TransformMode::Distort && modifiers.shift => {
                            let delta = sub(p, drag.press);
                            add(drag.press, if delta.x.abs() >= delta.y.abs() { Point { x: delta.x, y: 0. } } else { Point { x: 0., y: delta.y } })
                        }
                        Handle::Corner(_) if self.perspective || modifiers.shift => {
                            let delta = sub(p, drag.press);
                            add(drag.press, if delta.x.abs() >= delta.y.abs() { Point { x: delta.x, y: 0. } } else { Point { x: 0., y: delta.y } })
                        }
                        _ => p,
                    };
                    self.apply_geometry_drag(drag.clone(), add(pointer, delta), modifiers, aspect, units);
                }
                let actual = if matches!(drag.handle, Handle::Move) { Rect::around(self.corners().map(|point| self.basis.map(point))) }
                    else { let point = self.handles(units).into_iter().find(|(handle, _)| *handle == drag.handle)
                        .map_or(p, |(_, point)| point); let point = self.basis.map(point); Rect { min: point, max: point } };
                snapping.retain_guides(actual, units);
            }
            if let Some(drag) = &mut self.drag { drag.snapping = Some(snapping); }
        }
    }
    fn apply_geometry_drag(&mut self, drag: Drag, p: Point, modifiers: Modifiers, aspect: bool, units: f32) {
        if p == drag.press {
            self.geometry = drag.start;
            return;
        }
        if matches!(drag.handle, Handle::Pivot) {
            if let Some(inverse) = drag.start.pose.affine(center(drag.start.frame)).inverse() {
                self.geometry.pivot = add(drag.start.pivot, sub(inverse.map(p), inverse.map(drag.press)));
            }
            return;
        }
        let inner_delta = || {
            let outer = drag.start.inner.unwrap_or(Projective::IDENTITY)
                .then(Projective::from_affine(drag.start.pose.affine(center(drag.start.frame))))?;
            let inverse = outer.inverse()?;
            Some(sub(inverse.map(p)?, inverse.map(drag.press)?))
        };
        let warped = match (drag.handle, drag.start.mesh.as_deref()) {
            (Handle::Node(_), Some(mesh)) => Some(inner_delta().and_then(|delta| mesh.move_nodes(&drag.start.nodes, delta))),
            (Handle::Tangent(node, side), Some(mesh)) => Some(inner_delta().and_then(|delta|
                mesh.tangent(node, side).and_then(|t| mesh.move_tangent(node, side, add(t, delta))))),
            _ => None,
        };
        if let Some(mesh) = warped {
            if let Some(mesh) = mesh.filter(MeshMap::valid) {
                self.geometry.mesh = Some(Arc::new(mesh));
            }
            return;
        }
        let distorts = matches!(drag.handle, Handle::Corner(_) | Handle::Edge(_))
            || (self.mode == TransformMode::Distort && matches!(drag.handle, Handle::Move));
        if distorts {
            self.geometry.pose = drag.start.pose;
            if let Some(inner) = self.drag_quad(&drag, p, modifiers) {
                self.geometry.inner = Some(inner);
            }
        } else {
            self.geometry.pose = self.drag_pose(&drag, p, modifiers, aspect, units);
        }
    }
    fn drag_quad(&self, drag: &Drag, p: Point, modifiers: Modifiers) -> Option<Projective> {
        let outer = drag.start.pose.affine(center(self.geometry.frame));
        let bounds = self.outer_bounds();
        let mut q = quad_of(bounds, drag.start.inner, outer);
        let mut delta = sub(p, drag.press);
        match drag.handle {
            Handle::Corner(i) => {
                if self.perspective || modifiers.shift {
                    let (along_x, along_y) = ([1, 0, 3, 2][i], [3, 2, 1, 0][i]);
                    if delta.x.abs() >= delta.y.abs() {
                        q[along_x].x -= delta.x;
                        delta.y = 0.;
                    } else {
                        q[along_y].y -= delta.y;
                        delta.x = 0.;
                    }
                }
                q[i] = add(q[i], delta);
            }
            Handle::Edge(i) => {
                q[i] = add(q[i], delta);
                q[(i + 1) % 4] = add(q[(i + 1) % 4], delta);
            }
            Handle::Move => q = q.map(|c| add(c, delta)),
            Handle::Scale(_) | Handle::Rotate | Handle::Node(_) | Handle::Tangent(..) | Handle::Pivot | Handle::Pair => return drag.start.inner,
        }
        let inverse = outer.inverse()?;
        Projective::rect_to_quad(bounds, q.map(|c| inverse.map(c)))
    }
    fn rotate_handle(&self, unit: f32) -> Point {
        let top = self
            .pose_affine()
            .map(local_handle(self.geometry.frame, [0., -1.]));
        let (s, c) = self.geometry.pose.angle.sin_cos();
        let [a, b, d, e, _, _] = self.basis.0;
        let length = (a * s - d * c).hypot(b * s - e * c);
        let distance = super::transform_frame::ROTATE_HANDLE_OFFSET_PT as f32 * unit * self.geometry.pose.scale[1].signum() / length;
        add(top, Point { x: s * distance, y: -c * distance })
    }
    fn hit(&self, p: Point, unit: f32, reach: super::transform_frame::HandleReach) -> Option<Handle> {
        let cells = match self.mode {
            TransformMode::Warp => self.geometry.mesh.as_ref().map_or([2., 2.], |mesh| mesh.cells().map(f64::from)),
            TransformMode::Free | TransformMode::Distort => [2., 2.],
        };
        let world = |q: Point| { let q = self.basis.map(q); [f64::from(q.x), f64::from(q.y)] };
        let (edge, other) = reach.scale_reach(self.corners().map(world), cells, world(p));
        let (edge, other, near) = (edge as f32, other as f32, reach.near as f32);
        nearest_handle_with(self.handles(unit), p, self.basis, |h| match h { Handle::Scale(_) => edge, Handle::Pivot => near, _ => other })
            .or_else(|| inside_convex(&self.corners(), p).then_some(Handle::Move))
    }
    fn drag_pose(&self, drag: &Drag, p: Point, modifiers: Modifiers, aspect: bool, units: f32) -> Pose {
        let mut pose = drag.start.pose;
        let pivot = center(self.geometry.frame);
        match drag.handle {
            Handle::Move => {
                let mut delta = sub(p, drag.press);
                if modifiers.shift {
                    if delta.x.abs() > delta.y.abs() {
                        delta.y = 0.;
                    } else {
                        delta.x = 0.;
                    }
                }
                pose.offset = add(pose.offset, delta);
            }
            Handle::Rotate => {
                let c = pose.affine(pivot).map(drag.start.pivot);
                let world = |q: Point| { let q = self.basis.map(q); [f64::from(q.x), f64::from(q.y)] };
                let turn = super::transform_frame::rotate_turn(f64::from(pose.angle), world(c), world(drag.press), world(p), modifiers.shift, f64::from(units)) as f32;
                pose.angle = (pose.angle + turn + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                pose.offset = add(pose.offset, sub(c, pose.affine(pivot).map(drag.start.pivot)));
            }
            Handle::Scale(side) if modifiers.command && (side[0] == 0. || side[1] == 0.) => {
                let start = pose.affine(pivot);
                let moving = local_handle(self.geometry.frame, side);
                let fixed = if modifiers.alt { drag.start.pivot } else { local_handle(self.geometry.frame, side.map(|v| -v)) };
                let top_bottom = side[0] == 0.;
                let along = pose.map_linear(if top_bottom {
                    Point { x: 1., y: 0. }
                } else {
                    Point { x: 0., y: 1. }
                });
                let delta = sub(p, drag.press);
                let travel = (delta.x * along.x + delta.y * along.y) / (along.x * along.x + along.y * along.y);
                let lever = if top_bottom { moving.y - fixed.y } else { moving.x - fixed.x };
                if lever == 0. { return pose; }
                let limit = MAX_SKEW.tan();
                let skew = if top_bottom {
                    (travel / lever).clamp(-limit - pose.shear, limit - pose.shear)
                } else {
                    travel / lever
                };
                let shear = if top_bottom {
                    Affine([1., 0., skew, 1., -skew * fixed.y, 0.])
                } else {
                    Affine([1., skew, 0., 1., 0., -skew * fixed.x])
                };
                if let Some(next) = Pose::from_affine(shear.then(start), pivot)
                    && next.shear.abs() <= limit
                {
                    pose = next;
                }
            }
            Handle::Corner(_) | Handle::Edge(_) | Handle::Node(_) | Handle::Tangent(..) | Handle::Pivot | Handle::Pair => {}
            Handle::Scale(side) => {
                let start = pose.affine(pivot);
                let moving = local_handle(self.geometry.frame, side);
                let fixed = if modifiers.alt {
                    drag.start.pivot
                } else {
                    local_handle(self.geometry.frame, side.map(|v| -v))
                };
                let anchor = start.map(fixed);
                let current = add(start.map(moving), sub(p, drag.press));
                let (s, c) = pose.angle.sin_cos();
                let delta = sub(current, anchor);
                let local = [delta.x * c + delta.y * s, -delta.x * s + delta.y * c];
                let original = pose.scale;
                let span = [moving.x - fixed.x, moving.y - fixed.y];
                let active = [side[0] != 0. && span[0] != 0., side[1] != 0. && span[1] != 0.];
                if !active[0] && !active[1] { return pose; }
                if active[1] {
                    pose.scale[1] = local[1] / span[1];
                }
                if active[0] {
                    pose.scale[0] = (local[0] - pose.shear * pose.scale[1] * span[1]) / span[0];
                }
                if aspect || modifiers.shift {
                    let axis = if !active[0] {
                        1
                    } else if !active[1]
                        || (pose.scale[0] / original[0] - 1.).abs()
                            >= (pose.scale[1] / original[1] - 1.).abs()
                    {
                        0
                    } else {
                        1
                    };
                    let factor = pose.scale[axis] / original[axis];
                    pose.scale = original.map(|v| v * factor);
                }
                pose.scale = pose.scale.map(|v| {
                    if v.abs() < 0.001 {
                        v.signum() * 0.001
                    } else {
                        v.clamp(-100., 100.)
                    }
                });
                pose.offset = sub(sub(anchor, pose.map_linear(sub(fixed, pivot))), pivot);
            }
        }
        pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transaction() -> Transaction {
        let bounds = Rect {
            min: Point { x: 20., y: 40. },
            max: Point { x: 240., y: 190. },
        };
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
        Transaction::new(1, ResolvedTransform { preview_targets: vec![target], bake_targets: vec![target], ..Default::default() }, None, 0, Affine::translation(Point { x: 7., y: 11. }), bounds, Pose::identity())
    }
    fn near(a: Point, b: Point) {
        assert!((a.x - b.x).hypot(a.y - b.y) < 0.001, "{a:?} != {b:?}");
    }
    #[test]
    fn alt_scale_and_skew_keep_custom_pivots_under_rotated_reflected_poses() {
        for scale in [[1.3, 0.7], [-1.3, 0.7], [1.3, -0.7]] {
            let mut t = transaction();
            t.geometry.pose = Pose { offset: Point { x: 12., y: -7. }, angle: 0.63, scale, shear: 0.31 };
            t.geometry.pivot = Point { x: 83., y: 112. };
            let center = center(t.geometry.frame);
            let original = t.geometry.pose.affine(center);
            let pivot = original.map(t.geometry.pivot);
            for side in [[1., 1.], [0., 1.], [1., 0.]] {
                let press = original.map(local_handle(t.geometry.frame, side));
                let drag = Drag { handle: Handle::Scale(side), press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping: None };
                for command in [false, true] {
                    let modifiers = Modifiers { alt: true, command, ..Default::default() };
                    let unchanged = t.drag_pose(&drag, press, modifiers, false, 1.);
                    near(unchanged.affine(center).map(t.geometry.pivot), pivot);
                    let next = t.drag_pose(&drag, add(press, Point { x: 31., y: 19. }), modifiers, false, 1.);
                    near(next.affine(center).map(t.geometry.pivot), pivot);
                    assert!(next.affine(center).inverse().is_some());
                    assert_ne!(next.affine(center), original);
                }
            }
        }
    }
    #[test]
    fn pivot_coincident_with_handle_keeps_zero_span_axes_unchanged() {
        let mut t = transaction();
        t.geometry.pose = Pose { offset: Point { x: 12., y: -7. }, angle: 0.63, scale: [-1.3, 0.7], shear: 0.31 };
        let center = center(t.geometry.frame);
        for (pivot, side) in [(t.geometry.frame.max, [1., 1.]), (local_handle(t.geometry.frame, [1., 0.]), [1., 0.]), (Point { x: t.geometry.frame.max.x, y: 80. }, [1., 1.])] {
            t.geometry.pivot = pivot;
            let original = t.geometry.pose.affine(center);
            let press = original.map(local_handle(t.geometry.frame, side));
            let drag = Drag { handle: Handle::Scale(side), press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping: None };
            for command in [false, true] {
                let next = t.drag_pose(&drag, add(press, Point { x: 31., y: 19. }), Modifiers { alt: true, command, ..Default::default() }, false, 1.);
                near(next.affine(center).map(pivot), original.map(pivot));
                assert!(next.affine(center).inverse().is_some());
                if pivot == local_handle(t.geometry.frame, side) {
                    assert_eq!(next.affine(center), original);
                } else if !command {
                    assert_eq!(next.scale[0], t.geometry.pose.scale[0]);
                    assert_ne!(next.scale[1], t.geometry.pose.scale[1]);
                }
            }
        }
    }
    #[test]
    fn changing_reference_point_preserves_geometry_and_custom_pivot() {
        let mut t = transaction();
        t.geometry.pose = Pose { offset: Point { x: 12., y: -7. }, angle: 0.63, scale: [1.3, 0.7], shear: 0.31 };
        t.geometry.pivot = Point { x: 83., y: 112. };
        let original = t.map().unwrap();
        let pivot = t.pivot();
        for reference in CanvasAnchor::ALL {
            t.reference = reference;
            let _ = t.reference_point();
            assert_eq!(t.map().unwrap(), original);
            near(t.pivot(), pivot);
        }
    }
    #[test]
    fn one_axis_alt_scale_snaps_without_following_the_inactive_pivot_offset() {
        let mut t = transaction();
        t.geometry.pivot = Point { x: 80., y: 60. };
        let side = [1., 0.];
        let press = local_handle(t.geometry.frame, side);
        let target = t.basis.map(add(press, Point { x: 8., y: 0. }));
        let snapping = Snapping::new(vec![(Some(OccurrenceHandle::from_index(2)), Rect { min: target, max: add(target, Point { x: 1000., y: 1000. }) })], vec![]);
        let drag = Drag { handle: Handle::Scale(side), press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping: Some(snapping) };
        t.drag = Some(drag.clone());
        t.apply_drag(drag, add(press, Point { x: 5., y: 0. }), Modifiers { alt: true, ..Default::default() }, false, 1.);
        near(t.pose_affine().map(local_handle(t.geometry.frame, side)), add(press, Point { x: 8., y: 0. }));
        near(t.pose_affine().map(t.geometry.pivot), t.geometry.pivot);
        assert!(!t.drag.as_ref().unwrap().snapping.as_ref().unwrap().guides.is_empty());
    }
    #[test]
    fn distorting_a_warp_follows_the_true_perspective() {
        let mut t = transaction();
        t.set_mode(TransformMode::Warp);
        let warp = Arc::new(t.geometry.mesh.as_ref().unwrap().move_node(5, Point { x: 30., y: -20. }).unwrap());
        t.geometry.mesh = Some(warp.clone());
        t.set_mode(TransformMode::Distort);
        let hull = t.outer_bounds();
        let width = hull.max.x - hull.min.x;
        let keystone = [
            Point { x: hull.min.x + width / 3., y: hull.min.y },
            Point { x: hull.max.x - width / 3., y: hull.min.y },
            hull.max,
            Point { x: hull.min.x, y: hull.max.y },
        ];
        let keystone = Projective::rect_to_quad(hull, keystone).unwrap();
        t.geometry.inner = Some(keystone);
        let fitted = t.map().expect("valid retained geometry");
        assert!(Arc::ptr_eq(fitted.mesh.as_ref().unwrap(), &warp));
        let worst = (0..=20 * 20)
            .map(|n| Point {
                x: t.bounds.min.x + (t.bounds.max.x - t.bounds.min.x) * (n % 21) as f32 / 20.,
                y: t.bounds.min.y + (t.bounds.max.y - t.bounds.min.y) * (n / 21) as f32 / 20.,
            })
            .map(|p| {
                let [a, b] = [fitted.map(p).unwrap(), keystone.map(warp.map(p).unwrap()).unwrap()];
                (a.x - b.x).hypot(a.y - b.y)
            })
            .fold(0f32, f32::max);
        assert!(worst < 0.001, "{worst}px from the perspective of the warp");
    }
    #[test]
    fn poses_decompose_every_invertible_affine_exactly() {
        let pivot = Point { x: 40., y: 25. };
        for pose in [
            Pose::identity(),
            Pose { offset: Point { x: 3., y: -8. }, scale: [1.5, 0.5], angle: 0.8, shear: 0.3 },
            Pose { offset: Point { x: -30., y: 2. }, scale: [0.7, -2.], angle: -2.5, shear: -1.1 },
        ] {
            let affine = pose.affine(pivot);
            let back = Pose::from_affine(affine, pivot).unwrap().affine(pivot);
            for (a, b) in affine.0.iter().zip(back.0) {
                assert!((a - b).abs() < 1e-4, "{affine:?} != {back:?}");
            }
        }
        assert!(Pose::from_affine(Affine([1., 2., 2., 4., 0., 0.]), pivot).is_none());
    }
    #[test]
    fn control_drag_of_an_edge_skews_about_the_opposite_edge() {
        let mut t = transaction();
        let pivot = center(t.bounds);
        let command = Modifiers { command: true, ..Default::default() };
        for (angle, scale) in [(0., [1., 1.]), (0.6, [1.4, -0.8])] {
            t.geometry.pose = Pose { offset: Point { x: 12., y: 5. }, scale, angle, shear: 0. };
            let original = t.geometry.pose.affine(pivot);
            for side in [[0., 1.], [0., -1.], [1., 0.], [-1., 0.]] {
                let press = original.map(local_handle(t.bounds, side));
                let along = t.geometry.pose.map_linear(if side[0] == 0. {
                    Point { x: 1., y: 0. }
                } else {
                    Point { x: 0., y: 1. }
                });
                let drag = Drag { handle: Handle::Scale(side), press, current: press, start: t.geometry.clone(), anchor: t.reference_point(), snapping: None };
                let target = add(press, Point { x: along.x * 0.2, y: along.y * 0.2 });
                let next = t.drag_pose(&drag, target, command, false, 1.);
                let fixed = local_handle(t.bounds, side.map(|v| -v));
                near(original.map(fixed), next.affine(pivot).map(fixed));
                near(next.affine(pivot).map(local_handle(t.bounds, side)), target);
                assert_ne!(next.affine(pivot), original);
            }
        }
    }
    #[test]
    fn every_handle_keeps_its_anchor_and_grab_offset_under_rotation_and_reflection() {
        let mut t = transaction();
        for (angle, shear) in [(0., 0.), (0.7, 0.), (-2.1, 0.), (0.7, 0.45), (-2.1, -0.3)] {
            for scale in [[1., 1.], [-1.5, 0.7], [2., -3.]] {
                t.geometry.pose = Pose {
                    offset: Point { x: 35., y: -17. },
                    angle,
                    scale,
                    shear,
                };
                let pivot = center(t.bounds);
                let original = t.geometry.pose.affine(pivot);
                for side in HANDLES {
                    let press = add(
                        original.map(local_handle(t.bounds, side)),
                        Point { x: 2., y: -3. },
                    );
                    let drag = Drag {
                        handle: Handle::Scale(side),
                        press,
                        current: press,
                        start: t.geometry.clone(),
                        anchor: t.reference_point(),
                        snapping: None,
                    };
                    for alt in [false, true] {
                        for shift in [false, true] {
                            let modifiers = Modifiers {
                                alt,
                                shift,
                                ..Default::default()
                            };
                            let unchanged = t.drag_pose(&drag, press, modifiers, false, 1.);
                            for p in [t.bounds.min, t.bounds.max] {
                                near(unchanged.affine(pivot).map(p), original.map(p));
                            }
                            let next = t.drag_pose(
                                &drag,
                                add(press, Point { x: 50., y: -30. }),
                                modifiers,
                                false,
                                1.,
                            );
                            let fixed = if alt {
                                pivot
                            } else {
                                local_handle(t.bounds, side.map(|v| -v))
                            };
                            near(original.map(fixed), next.affine(pivot).map(fixed));
                            assert!(next.affine(pivot).inverse().is_some());
                            if shift {
                                assert!(
                                    (next.scale[0] / scale[0] - next.scale[1] / scale[1]).abs()
                                        < 0.00001
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn hit_testing_and_zero_crossing_and_rotation_are_stable() {
        let t = transaction();
        let pivot = center(t.bounds);
        let pen = super::super::transform_frame::HandleReach::for_unit(1., layer_engine::ToolKind::Pen);
        assert!(matches!(t.hit(pivot, 1., pen), Some(Handle::Pivot)));
        assert!(matches!(t.hit(add(pivot, Point { x: 30., y: 20. }), 1., pen), Some(Handle::Move)));
        assert!(matches!(
            t.hit(t.rotate_handle(1.), 1., pen),
            Some(Handle::Rotate)
        ));
        assert!(t.hit(Point { x: -100., y: -100. }, 1., pen).is_none());
        let press = t.bounds.max;
        for delta in [-220., -221., -219.99] {
            let next = t.drag_pose(
                &Drag {
                    handle: Handle::Scale([1., 1.]),
                    press,
                    current: press,
                    start: t.geometry.clone(),
                    anchor: t.reference_point(),
                    snapping: None,
                },
                add(press, Point { x: delta, y: -150. }),
                Modifiers::default(),
                false,
                1.,
            );
            assert!(next.affine(pivot).inverse().is_some());
        }
        let press = add(pivot, Point { x: 80., y: 0. });
        let current = add(pivot, Point { x: 30., y: 70. });
        let next = t.drag_pose(
            &Drag {
                handle: Handle::Rotate,
                press,
                current,
                start: t.geometry.clone(),
                anchor: t.reference_point(),
                snapping: None,
            },
            current,
            Modifiers {
                shift: true,
                ..Default::default()
            },
            false,
            1.,
        );
        let units = next.angle / (std::f32::consts::PI / 12.);
        assert!((units - units.round()).abs() < 0.00001);
        near(next.affine(pivot).map(pivot), pivot);
    }

    #[test]
    fn small_frame_scale_handles_clamp_inside_while_preserving_large_frames_and_rotate() {
        use layer_core::authored::Affine64;
        use super::super::transform_frame::{Frame, FrameHandle, HandleReach, about, translation};
        let reach = HandleReach::for_unit(1., layer_engine::ToolKind::Pen);
        let unclamped = |frame: Frame, point: [f64; 2]| -> Option<FrameHandle> {
            frame.handles(1.).into_iter()
                .map(|(h, at)| ((at[0] - point[0]).hypot(at[1] - point[1]), h))
                .filter(|(d, _)| *d <= reach.near)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, h)| h)
        };
        let build_frame = |w: f64, h: f64, kind: &str| -> Frame {
            let base = Affine64([w, 0., 0., h, 100., 100.]);
            let c = base.map([0.5, 0.5]);
            match kind {
                "upright" => Frame { unit: base, pivot: c, corners: None },
                "rotated" => {
                    let (s, cs) = (std::f64::consts::FRAC_PI_6).sin_cos();
                    let m = about(c, [cs, s, -s, cs]).compose(base);
                    Frame { unit: m, pivot: m.map([0.5, 0.5]), corners: None }
                }
                "mirrored" => {
                    let m = translation([c[0], 0.]).compose(Affine64([-1., 0., 0., 1., 0., 0.])).compose(translation([-c[0], 0.])).compose(base);
                    Frame { unit: m, pivot: m.map([0.5, 0.5]), corners: None }
                }
                "bent" => {
                    let inset = (w * 0.08).min(8.);
                    let corners = [[100., 100.], [100. + w, 100.], [100. + w - inset, 100. + h], [100. + inset, 100. + h]];
                    Frame { unit: base, pivot: c, corners: Some(corners) }
                }
                _ => unreachable!(),
            }
        };
        let unit_dir = |a: [f64; 2], b: [f64; 2]| -> [f64; 2] {
            let d = [b[0] - a[0], b[1] - a[1]];
            let l = d[0].hypot(d[1]);
            [d[0] / l, d[1] / l]
        };
        let is_scale = |h: Option<FrameHandle>| matches!(h, Some(FrameHandle::Scale(_)));

        for kind in ["upright", "rotated", "mirrored", "bent"] {
            for h in [16.0_f64, 25.0, 48.0, 200.0] {
                let w = 200.0_f64.max(h);
                let frame = build_frame(w, h, kind);
                let top_mid = frame.at([0.5, 0.]);
                let bot_mid = frame.at([0.5, 1.]);
                let centre = frame.at([0.5, 0.5]);
                let corner = frame.at([0., 0.]);
                let down = unit_dir(top_mid, bot_mid);
                let right = unit_dir(frame.at([0., 0.5]), frame.at([1., 0.5]));
                let step = |p: [f64; 2], dir: [f64; 2], d: f64| [p[0] + dir[0] * d, p[1] + dir[1] * d];

                assert!(!is_scale(frame.hit(centre, 1., reach)), "{kind}/{h}: centre must not scale");
                assert!(is_scale(frame.hit(corner, 1., reach)), "{kind}/{h}: corner itself scales");
                assert!(is_scale(frame.hit(step(top_mid, down, -8.), 1., reach)), "{kind}/{h}: 8 px outside top handle scales");
                assert!(is_scale(frame.hit(step(bot_mid, down, 8.), 1., reach)), "{kind}/{h}: 8 px outside bottom handle scales");
                let rot = frame.handles(1.).into_iter().find(|(k, _)| *k == FrameHandle::Rotate).unwrap().1;
                assert_eq!(frame.hit(rot, 1., reach), Some(FrameHandle::Rotate), "{kind}/{h}: rotate stays as before");
                assert_eq!(frame.hit(step(rot, down, 8.), 1., reach), Some(FrameHandle::Rotate), "{kind}/{h}: 8 px inside rotate stays as before");

                for (edge, pt, inward) in [("top", top_mid, down), ("bottom", bot_mid, [-down[0], -down[1]])] {
                    let in5 = step(pt, inward, 5.0);
                    assert_eq!(is_scale(frame.hit(in5, 1., reach)), h >= 20.0, "{kind}/{h}/{edge}: 5 px straight inside");
                    let in5_along10 = step(in5, right, 10.0);
                    assert_eq!(is_scale(frame.hit(in5_along10, 1., reach)), h >= 48.0, "{kind}/{h}/{edge}: 10 px right & 5 px inside");
                    let in7 = step(pt, inward, 7.0);
                    assert_eq!(is_scale(frame.hit(in7, 1., reach)), h >= 48.0, "{kind}/{h}/{edge}: 7 px straight inside");
                }

                if h >= 48.0 {
                    let xs: Vec<f64> = (0..=40).map(|i| 80. + (w + 40.) * (i as f64) / 40.).collect();
                    let ys: Vec<f64> = (0..=40).map(|j| 60. + (h + 80.) * (j as f64) / 40.).collect();
                    for &x in &xs {
                        for &y in &ys {
                            assert_eq!(frame.hit([x, y], 1., reach), unclamped(frame, [x, y]), "{kind}/{h}: grid ({x:.1},{y:.1}) matches unclamped");
                        }
                    }
                }
            }

            if kind == "bent" {
                let frame = build_frame(100., 25., "bent");
                let bl_corner = frame.at([0., 1.]);
                let outside_quad_inside_aabb = [bl_corner[0] - 7.0, bl_corner[1] - 2.0];
                assert!(is_scale(frame.hit(outside_quad_inside_aabb, 1., reach)), "bent: outside quad but inside AABB keeps full reach");
            }
        }

        for (h, angle, scale_x) in [(25.0_f32, 0.0_f32, 1.0_f32), (25.0, std::f32::consts::FRAC_PI_6, 1.0), (25.0, 0.0, -1.0), (48.0, 0.0, 1.0), (200.0, 0.0, 1.0)] {
            let mut t = transaction();
            t.geometry.frame = Rect { min: Point { x: 100., y: 100. }, max: Point { x: 220., y: 100. + h } };
            t.geometry.pivot = center(t.geometry.frame);
            t.geometry.pose = Pose { offset: Point::default(), angle, scale: [scale_x, 1.], shear: 0. };
            let c = t.corners();
            let top_mid = midpoint(c[0], c[1]);
            let bot_mid = midpoint(c[3], c[2]);
            let dy = Point { x: bot_mid.x - top_mid.x, y: bot_mid.y - top_mid.y };
            let dl = dy.x.hypot(dy.y);
            let down = Point { x: dy.x / dl, y: dy.y / dl };
            let dx = Point { x: c[1].x - c[0].x, y: c[1].y - c[0].y };
            let dxl = dx.x.hypot(dx.y);
            let right = Point { x: dx.x / dxl, y: dx.y / dxl };
            let at = |base: Point, along: f32, inward: f32| Point { x: base.x + right.x * along + down.x * inward, y: base.y + right.y * along + down.y * inward };
            let probe = at(bot_mid, 10., -5.);
            assert_eq!(matches!(t.hit(probe, 1., reach), Some(Handle::Scale(_))), h >= 48., "Transaction Free ({h},{angle},{scale_x}): 10 right & 5 inside");
            assert!(matches!(t.hit(at(top_mid, 0., -8.), 1., reach), Some(Handle::Scale(_))), "Transaction Free ({h},{angle},{scale_x}): 8 outside");
            assert!(matches!(t.hit(c[0], 1., reach), Some(Handle::Scale(_))), "Transaction Free ({h},{angle},{scale_x}): corner");
            assert!(matches!(t.hit(t.rotate_handle(1.), 1., reach), Some(Handle::Rotate)), "Transaction Free ({h},{angle},{scale_x}): rotate");
        }
    }
}
