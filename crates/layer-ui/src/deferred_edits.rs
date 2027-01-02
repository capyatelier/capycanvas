use super::*;

#[cfg(test)]
#[path = "held_contact_tests.rs"]
mod tests;

const HELD_SAMPLES: usize = layer_engine::MAX_CONTACT_POINTS;
const HELD_QUEUE_LIMIT: usize = HELD_SAMPLES * 2;
pub(super) const BRUSH_ASSET_HOLD_TIMEOUT_NS: u64 = 1_000_000_000;

fn stopped_copy(cause: &layer_engine::WetCaptureError) -> Option<DocumentHostErrorCopy> {
    (*cause == layer_engine::WetCaptureError::RendererStopped).then(|| {
        eprintln!("Wet capture: {cause}");
        DocumentHostErrorCopy::Document(DocumentHostError::CanvasStopped)
    })
}

pub(super) type GuideStart = (Option<f32>, layer_core::ActiveGuide, f32);
pub(super) type SourceStart = (Option<layer_core::RetouchSource>, layer_core::CloneSource, u64);

#[derive(Clone)]
pub(super) struct CapturedBrushStart {
    pub(super) canvas_tool: LayerCanvasTool, pub(super) selection_mask: bool, pub(super) preset: u32,
    pub(super) brush_tool: Tool, pub(super) brush: layer_core::BrushSnapshot,
    pub(super) selection_meta: Option<StrokeInkMeta>, pub(super) selection_size: Option<f32>,
    pub(super) contact_generation: u64, pub(super) base_settings: layer_engine::ContactSettings,
}
const START_BRUSH: control_offers::StartDeps = control_offers::StartDeps::DESTINATION.union(control_offers::StartDeps::BRUSH);
const START_GUIDE: control_offers::StartDeps = control_offers::StartDeps::DESTINATION.union(control_offers::StartDeps::GUIDE);
const START_SOURCE: control_offers::StartDeps = control_offers::StartDeps::DESTINATION.union(control_offers::StartDeps::SOURCE);

#[derive(Clone, Default)]
pub(super) struct CapturedPenStart {
    pub(super) brush: Option<CapturedBrushStart>,
    pub(super) color: Option<ColorState>,
    pub(super) guide: Option<GuideStart>,
    pub(super) source: Option<SourceStart>,
    pub(super) frozen_field: Option<(u32, bool, &'static str, f32)>,
    pub(super) resolved: Option<layer_engine::ContactSettings>,
}
impl CapturedPenStart {
    fn needs_color(&self) -> bool { self.brush.as_ref().is_none_or(|b| b.canvas_tool == LayerCanvasTool::Paint && !b.selection_mask) }
    fn blocked_by(&self, deps: control_offers::StartDeps) -> bool {
        self.resolved.is_none()
            && ((self.brush.is_none() && deps.overlaps(START_BRUSH))
                || (self.needs_color() && self.color.is_none() && deps.overlaps(control_offers::StartDeps::COLOR))
                || (self.guide.is_none() && deps.overlaps(START_GUIDE))
                || (self.source.is_none() && deps.overlaps(START_SOURCE)))
    }
}
pub(super) enum EditInput {
    Action(UiAction),
    Pen {
        event: PenEvent, camera: Camera, pressure: layer_engine::PressureCurve, tilt: layer_engine::TiltCurve,
        modifiers: Modifiers, outline_map: Option<Option<layer_render::OutlineMap>>, start: Option<Box<CapturedPenStart>>,
        ink: Option<Box<InkPatch>>,
    },
}
pub(crate) fn tip_setting_bit(id: &str) -> u8 {
    use layer_core::StrokeInkTip as T;
    match id { "hardness" | "watercolor_edge_softness" => T::HARDNESS, "roundness" | "thickness" => T::ASPECT, "angle" => T::ANGLE, "scatter_along" => T::SCATTER_ALONG, "scatter_across" => T::SCATTER_ACROSS, "shift_along" => T::SHIFT_ALONG, "shift_across" => T::SHIFT_ACROSS, _ => 0 }
}
pub(crate) fn brush_live_tip_bit(brush: &layer_core::BrushSnapshot, id: &str) -> u8 {
    use layer_core::StrokeInkTip as T;
    let wash = brush.execution == layer_core::BrushExecution::Watercolor;
    let bit = tip_setting_bit(id);
    let ok = match bit {
        T::HARDNESS => (id == "watercolor_edge_softness") == wash && brush.supports_live_hardness(),
        T::ASPECT => brush.supports_live_aspect() && (id == "thickness") == (!wash && brush.contact.is_some_and(|c| c.rectangular)),
        T::ANGLE => brush.supports_live_angle(),
        b if b & T::PLACEMENT != 0 => brush.is_stamp(),
        _ => false,
    };
    if ok { bit } else { 0 }
}
pub(crate) fn tip_delta_from(before: [f32; 7], after: &layer_core::BrushSnapshot, mask: u8) -> layer_core::StrokeInkTip {
    use layer_core::StrokeInkTip as T;
    let mut out = T::default();
    if mask & T::HARDNESS != 0 && after.supports_live_hardness() && after.hardness != before[0] { out.mask |= T::HARDNESS; out.hardness = after.hardness; }
    if mask & T::ASPECT != 0 && after.supports_live_aspect() && after.aspect != before[1] { out.mask |= T::ASPECT; out.aspect = after.aspect; }
    if mask & T::ANGLE != 0 && after.supports_live_angle() && after.angle_radians != before[2] { out.mask |= T::ANGLE; out.angle = after.angle_radians; }
    if after.is_stamp() && mask & T::PLACEMENT != 0 {
        for i in 0..2 {
            let (sb, sc, hb, sh) = (T::scatter_bit(i), after.displayed_scatter(i), T::shift_bit(i), after.path.shift[i]);
            if mask & sb != 0 && sc != before[3 + i] { out.mask |= sb; out.scatter[i] = sc; }
            if mask & hb != 0 && sh != before[5 + i] { out.mask |= hb; out.shift[i] = sh; }
        }
    }
    out
}
pub(crate) fn down_tips(b: &layer_core::BrushSnapshot) -> ([f32; 7], Option<[f32; 7]>) { (b.down_tip(), b.active_second_brush().map(|s| s.brush.down_tip())) }
pub(crate) fn tip_pair_delta_from(before: ([f32; 7], Option<[f32; 7]>), after: &layer_core::BrushSnapshot, mask: u8) -> [layer_core::StrokeInkTip; 2] {
    if mask == 0 { Default::default() } else { [tip_delta_from(before.0, after, mask), before.1.zip(after.active_second_brush()).map_or_default(|(b, s)| tip_delta_from(b, &s.resolved_brush(after), mask))] }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct InkPatch {
    pub(crate) diameter: Option<f32>, pub(crate) flow: Option<f32>, pub(crate) color: Option<[f32; 4]>, pub(crate) secondary: Option<[f32; 4]>, pub(crate) tip: layer_core::StrokeInkTip, pub(crate) linked: layer_core::StrokeInkTip,
}
impl InkPatch {
    pub(crate) fn is_empty(self) -> bool { self.diameter.is_none() && self.flow.is_none() && self.color.is_none() && self.secondary.is_none() && self.tip.is_empty() && self.linked.is_empty() }
    pub(crate) fn merge(&mut self, other: Self) {
        if other.diameter.is_some() { self.diameter = other.diameter; }
        if other.flow.is_some() { self.flow = other.flow; }
        if other.color.is_some() { self.color = other.color; }
        if other.secondary.is_some() { self.secondary = other.secondary; }
        (self.tip, self.linked) = (self.tip.merge(other.tip), self.linked.merge(other.linked));
    }
    pub(crate) fn apply_to(self, base: layer_core::StrokeInk) -> layer_core::StrokeInk {
        layer_core::StrokeInk {
            diameter: self.diameter.unwrap_or(base.diameter), flow: self.flow.unwrap_or(base.flow),
            color: self.color.unwrap_or(base.color), secondary: self.secondary.unwrap_or(base.secondary),
            tip: base.tip.merge(self.tip), linked: base.linked.merge(self.linked),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ContactKey {
    Tagged(ContactId), Setting(String), Ring(u32), Wheel(u32), Intensity(u32), Curve(CurveEditorTarget), Effect, Color,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InkEligibility { Unresolved, Excluded, Eligible }
pub(super) fn selection_ink_field(canvas_tool: LayerCanvasTool, selection_mask: bool) -> Option<&'static str> {
    match canvas_tool {
        LayerCanvasTool::RefineEdge => Some(refine_edge::EDGE_SIZE),
        LayerCanvasTool::PaintUnfilled { .. } if !selection_mask => Some("unfilled_size"),
        tool if tool.selection_tool() == Some(SelectionTool::Brush) && !selection_mask => Some("selection_brush_size"),
        _ => None,
    }
}
pub(super) fn paints_selection_mask(canvas_tool: LayerCanvasTool, selection_mask: bool) -> bool { canvas_tool == LayerCanvasTool::Paint && selection_mask }
pub(super) fn selection_seed_ink(size: f32) -> layer_core::StrokeInk {
    layer_core::StrokeInk { diameter: size, flow: 1.0, color: [1.; 4], secondary: [1.; 4], tip: Default::default(), linked: Default::default() }
}
fn mask_seed_ink(brush: &layer_core::BrushSnapshot) -> layer_core::StrokeInk { layer_core::StrokeInk { color: [1.; 4], ..layer_core::StrokeInk::from_brush(brush) } }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VectorInk { Line, RadiusErase }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StrokeInkMeta {
    pub(crate) retouching: bool, pub(crate) panel_secondary: bool, pub(crate) timed: bool,
    pub(crate) selection_field: Option<&'static str>, pub(crate) snap: bool, pub(crate) selection_mask: bool,
    pub(crate) coverage: bool, pub(crate) vector: Option<VectorInk>,
}
impl StrokeInkMeta {
    fn panel_secondary(brush: &layer_core::BrushSnapshot) -> bool { brush.color_dynamics.secondary_color_source == layer_core::SecondColorSource::ColorPanel && brush.uses_second_color() }
    pub(crate) fn for_brush(tool: Tool, brush: &layer_core::BrushSnapshot, coverage: bool) -> Self {
        Self {
            retouching: tools::is_retouching(tool),
            panel_secondary: Self::panel_secondary(brush),
            timed: brush.path.continuous_rate_hz > 0.0 || (!coverage && brush.active_second_brush().is_some_and(|s| s.brush.path.continuous_rate_hz > 0.0)), coverage,
            ..Self::default()
        }
    }
    pub(crate) fn for_selection(field: &'static str, snap: bool) -> Self {
        Self { selection_field: Some(field), snap, ..Self::default() }
    }
    pub(crate) fn for_mask() -> Self { Self { selection_mask: true, ..Self::default() } }
    pub(super) fn for_vector(target: ruler_choosing::RechooseTarget, brush: &layer_core::BrushSnapshot) -> Option<Self> {
        match target {
            ruler_choosing::RechooseTarget::VectorLine => Some(Self { panel_secondary: Self::panel_secondary(brush), vector: Some(VectorInk::Line), ..Self::default() }),
            ruler_choosing::RechooseTarget::VectorErase(e) if e != VectorEraser::ToIntersection => Some(Self { vector: Some(VectorInk::RadiusErase), ..Self::default() }),
            _ => None,
        }
    }
    pub(crate) fn is_selection(self) -> bool { self.selection_field.is_some() || self.selection_mask }
    pub(crate) fn is_vector(self) -> bool { self.vector.is_some() }
    pub(crate) fn no_linked(self) -> bool { self.is_vector() || self.is_selection() || self.coverage }
    pub(crate) fn accepts_place(self, place: control_offers::EditPlaces) -> bool {
        use control_offers::EditPlaces as P;
        match self.vector {
            Some(VectorInk::Line) => matches!(place, P::SIZE | P::STRENGTH | P::COLOR),
            Some(VectorInk::RadiusErase) => place == P::SIZE,
            None => true,
        }
    }
    pub(crate) fn filter_patch(self, patch: InkPatch) -> InkPatch {
        match self.vector {
            Some(VectorInk::Line) => InkPatch { secondary: None, tip: Default::default(), linked: Default::default(), ..patch },
            Some(VectorInk::RadiusErase) => InkPatch { diameter: patch.diameter, ..Default::default() },
            None if self.no_linked() => InkPatch { linked: Default::default(), ..patch },
            None => patch,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StrokeBinding {
    pub(crate) key: (u64, u64), pub(crate) target: Option<(u32, bool)>, pub(crate) eligibility: InkEligibility,
    pub(crate) meta: StrokeInkMeta, pub(crate) observed: Option<layer_core::StrokeInk>, pub(crate) pending: InkPatch,
    pub(crate) physical: InkPatch, pub(crate) held_dirty: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LiveStroke {
    pub(crate) key: (u64, u64), pub(crate) delivered_key: Option<(u64, u64)>, pub(crate) target: Option<(u32, bool)>,
    pub(crate) meta: StrokeInkMeta, pub(crate) effective: layer_core::StrokeInk, pub(crate) delivered: layer_core::StrokeInk,
    pub(crate) ordered_patch: InkPatch, pub(crate) held_pending: bool, pub(crate) observed: layer_core::StrokeInk,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkingWrite { Ordinary, Feeds, SettingsOnly }
pub(crate) type QueuedStroke = (Option<(u64, u64)>, Option<InkPatch>);
pub(crate) type ReplayingStroke = (Option<(u64, u64)>, Option<InkPatch>, [layer_core::StrokeInkTip; 2]);
pub(super) struct DeferredEdit {
    drawing: (u64, u64),
    pub(super) input: EditInput,
    capture: Option<(layer_engine::WetCapture, Option<LayerCanvasTool>)>,
    pub(super) action_seq: Option<u64>,
    pub(super) places: control_offers::EditPlaces,
    pub(super) stroke: Option<(u64, u64)>,
    pub(super) ink: Option<InkPatch>,
}

#[derive(Default)]
pub(super) struct WetWaits {
    pub(super) captured: bool,
    parking: Option<(Option<layer_engine::WetCapture>, u64)>,
    pub(super) closing: Option<layer_engine::WetCapture>,
}

/// Keeps a drawing switch open. Contacts that start while one is open belong
/// to the drawing that is active when it closes, if that drawing can paint.
#[derive(Clone)]
pub struct DocumentSwitch {
    _request: std::sync::Arc<()>,
}
#[derive(Clone)]
enum SwitchInput {
    Pointer(UiInput, TouchCancelReason),
    Pen(PenEvent),
}
#[derive(Clone, Default)]
pub(super) struct SwitchContacts {
    pub(super) request: std::sync::Weak<()>,
    contacts: Vec<(u64, usize)>,
    capped: Vec<u64>,
    carried: Vec<u64>,
    pen_contact: Option<u64>,
    pen_drop: Option<u64>,
    samples: usize,
    held: std::collections::VecDeque<(u64, SwitchInput)>,
}

fn real(event: &PenEvent) -> bool {
    !event.flags.contains(layer_engine::SampleFlags::PREDICTED) && !event.flags.contains(layer_engine::SampleFlags::CORRECTION)
}
struct RetiredContact {
    ended: bool,
    removed: usize,
    end_kept: usize,
    captures: Vec<layer_engine::WetCapture>,
}

fn remove_contact(
    deferred: &mut std::collections::VecDeque<DeferredEdit>,
    start_index: usize,
    device_id: u64,
    mut ended: bool,
) -> RetiredContact {
    let (mut position, mut kept, mut end_kept, mut removed, mut boundary) =
        (0, 0, start_index, 0, false);
    let mut captures = Vec::new();
    deferred.retain(|edit| {
        let mut dropped = false;
        if position >= start_index
            && !boundary
            && let EditInput::Pen { event, .. } = &edit.input
            && event.device_id == device_id
        {
            if !ended {
                dropped = true;
                end_kept = kept;
                ended = real(event) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel);
            } else if event.flags.contains(layer_engine::SampleFlags::CORRECTION) {
                dropped = true;
            } else {
                boundary = true;
            }
        }
        if dropped {
            removed += 1;
            captures.extend(edit.capture.map(|(capture, _)| capture));
        } else {
            kept += 1;
        }
        position += 1;
        !dropped
    });
    RetiredContact { ended, removed, end_kept, captures }
}
fn starts_contact(event: &PenEvent) -> bool {
    event.phase == PenPhase::Down && real(event)
}
fn contact_key(event: &PenEvent) -> (u64, u64) {
    (event.device_id, event.sequence)
}

fn detaches_live_edit(action: &UiAction, live_enabled: bool) -> bool {
    match action.unscoped() {
        action if held_actions::selects_tool(action) => true,
        UiAction::BrushLibrary {
            action: BrushLibraryAction::OpenBrush { .. }
                | BrushLibraryAction::OpenEraserBrush { .. }
                | BrushLibraryAction::DeleteSet { .. }
                | BrushLibraryAction::Each { .. }
                | BrushLibraryAction::ConfirmRestoreBackupSheet { .. }
                | BrushLibraryAction::CommitRestoreBackup { .. },
        } => true,
        UiAction::BrushSettings {
            action: BrushSettingsAction::Duplicate
                | BrushSettingsAction::SaveAsNew
                | BrushSettingsAction::Delete
                | BrushSettingsAction::Menu {
                    action: crate::brush_settings::BrushMenuAction::Edit
                        | crate::brush_settings::BrushMenuAction::Duplicate
                        | crate::brush_settings::BrushMenuAction::SaveAsNew
                        | crate::brush_settings::BrushMenuAction::Rename
                        | crate::brush_settings::BrushMenuAction::Delete,
                    ..
                },
        } => true,
        UiAction::BrushSettings {
            action: BrushSettingsAction::ResetAll
                | BrushSettingsAction::Menu {
                    action: crate::brush_settings::BrushMenuAction::Reset,
                    ..
                }
                | BrushSettingsAction::ResetSetting { .. }
                | BrushSettingsAction::Undo
                | BrushSettingsAction::Redo
                | BrushSettingsAction::SetColor { .. }
                | BrushSettingsAction::SetPenCurve { .. }
                | BrushSettingsAction::UseSharedCurve { .. }
                | BrushSettingsAction::SetPenAmount { .. }
                | BrushSettingsAction::AddPenBinding { .. }
                | BrushSettingsAction::RemovePenBinding { .. }
                | BrushSettingsAction::SetTipShape { .. }
                | BrushSettingsAction::SelectTipImage { .. }
                | BrushSettingsAction::ToggleTipImage { .. }
                | BrushSettingsAction::SetTipOrder { .. }
                | BrushSettingsAction::SelectTextureImage { .. }
                | BrushSettingsAction::SetType { .. }
                | BrushSettingsAction::SetStampStyle { .. },
        } => !live_enabled,
        action if configures_brush(action) => !live_enabled,
        _ => false,
    }
}

pub(super) fn sets_edge_width(action: &UiAction) -> bool {
    matches!(action, UiAction::SetToolSetting { id, .. } | UiAction::StepToolSetting { id, .. } | UiAction::ToolSettingContact { id, .. }
        | UiAction::ResetToolSetting { id } if id == refine_edge::EDGE_WIDTH)
}

pub(super) fn configures_brush(action: &UiAction) -> bool {
    !sets_edge_width(action) && matches!(
        action,
        UiAction::SetBrushSize { .. } | UiAction::SetBrushOpacity { .. } | UiAction::SetBrushStrength { .. }
            | UiAction::SetColor { .. } | UiAction::Color { .. } | UiAction::ColorEdit { .. } | UiAction::ColorContact { .. } | UiAction::ScopedColorContact { .. }
            | UiAction::Bubble {
                action: BubbleAction::Ring { .. }
                    | BubbleAction::Wheel { .. }
                    | BubbleAction::Intensity { .. }
                    | BubbleAction::AfterCancel { .. },
            }
            | UiAction::SetToolSetting { .. } | UiAction::StepToolSetting { .. } | UiAction::ToolSettingContact { .. }
            | UiAction::ResetToolSetting { .. }
            | UiAction::Invoke { command: CommandId::SelectionNew | CommandId::SelectionAdd | CommandId::SelectionSubtract | CommandId::SelectionIntersect
                | CommandId::SelectionSnap | CommandId::SelectionBrushPressure
                | CommandId::EdgeRefine | CommandId::EdgeKeep | CommandId::EdgeRemove | CommandId::EdgeViewOriginal | CommandId::EdgeViewOverlay
                | CommandId::EdgeViewBelow | CommandId::EdgeViewBlack | CommandId::EdgeViewWhite | CommandId::EdgeViewMask }
    )
}

fn configures_selection(action: &UiAction) -> bool {
    configures_brush(action) || held_actions::selects_tool(action)
        || matches!(mode_command(action), Some(CommandId::SelectionVisible | CommandId::SelectionEditing | CommandId::SelectionReference
            | CommandId::SelectionAntialias | CommandId::SelectionConstrainAngles | CommandId::EdgeRemoveFringe))
}

fn edits_layers(action: &UiAction) -> bool {
    let action = action.unscoped();
    matches!(action, UiAction::Layer { .. } | UiAction::SelectLayer { .. } | UiAction::SetLayerVisibility { .. } | UiAction::SetLayerOpacity { .. } | UiAction::Effect { action: EffectAction::LayerOpacity { .. } })
        && !held_actions::selects_tool(action)
}

fn configures_transform(action: &UiAction) -> bool {
    match action {
        UiAction::Invoke { command } => matches!(transform_choice(*command), Some(TransformChoice::Mode(..) | TransformChoice::Cells(_))),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WetUse { Reads, Writes }

fn wet_use(action: &UiAction) -> Option<WetUse> {
    use CommandId::*;
    use WetUse::*;
    match action.unscoped() {
        UiAction::Invoke { command: Copy | CopyMerged | CopyPixels | FlatAllAreas | StampVisible | CopySelectionToLayer } => Some(Reads),
        UiAction::Invoke { command } => (matches!(command, RasterizeLayer | ConvertToObject | Crop | CropFitContent | StraightenToGuide)
            || super::command_catalog::document_action(*command) && !matches!(command, SdrRendition | PreviewSdr | SoftProofSetup | SoftProof
                | DocumentProperties | ImportReport | ImportImage | PasteImage | PasteAsNewImage | PasteInPlace | PasteAtView | PasteAtCursor | PasteInto
                | NewDocument | OpenDocument | ExportDocument | ExportAgain | UseReferenceBelow | SelectAll | Deselect | InvertSelection
                | GrowSelection | ShrinkSelection | FeatherSelection | BorderSelection | SmoothSelection | TransformSelectionOutline | RefineEdge
                | NewDodgeBurnLayer | BlendPerceptual | BlendLinear | LoadSelectionLayer | InvertSelectionLayer | InvertLayerMask
                | LayerMaskEnabled | FrequencySeparation | SimplifyPaths | BendText | DistortText | TextOnPath | FlipTextSide | ConvertToPointText | ConvertToTextBox | ConvertToPaths | CanvasSize | ImageSize)).then_some(Writes),
        UiAction::Layer { action } => match action {
            LayerAction::DuplicateSelected | LayerAction::Duplicate { .. } => Some(Reads),
            LayerAction::Flatten | LayerAction::Clear { .. } | LayerAction::RasterizeSource { .. }
                | LayerAction::ApplyMask { .. } | LayerAction::FillSelection | LayerAction::RepairSourceProfile { .. }
                | LayerAction::DeleteSelected | LayerAction::Delete { .. } => Some(Writes),
            LayerAction::CloseOpacity { .. } | LayerAction::New { .. } | LayerAction::NewVector | LayerAction::NewBelow
                | LayerAction::Select { .. } | LayerAction::SelectContent { .. } | LayerAction::SelectRow { .. } | LayerAction::ToggleSelection { .. } | LayerAction::Context { .. }
                | LayerAction::BeginRename { .. } | LayerAction::CancelRename | LayerAction::SelectAllLayers { .. } | LayerAction::GroupSelected
                | LayerAction::Ungroup { .. } | LayerAction::Visibility { .. } | LayerAction::VisibilitySweep { .. } | LayerAction::ShowParents { .. }
                | LayerAction::ShowAll | LayerAction::SoloSelected | LayerAction::Solo { .. } | LayerAction::CopyMask { .. }
                | LayerAction::PasteMask { .. } | LayerAction::MaskSelection { .. } | LayerAction::ReferenceSelection | LayerAction::Rename { .. }
                | LayerAction::ToggleAlphaLock { .. } | LayerAction::ToggleActiveAlphaLock | LayerAction::AlphaLock { .. }
                | LayerAction::Lock { .. } | LayerAction::PositionLock { .. } | LayerAction::PixelsLock { .. }
                | LayerAction::ToggleActivePositionLock | LayerAction::ToggleActivePixelsLock
                | LayerAction::Clip { .. } | LayerAction::ToggleActiveClip | LayerAction::SelectAdjacent { .. } | LayerAction::AttachEffect { .. } | LayerAction::TogglePassThrough { .. } | LayerAction::Blend { .. }
                | LayerAction::Reference { .. } | LayerAction::AddMask { .. } | LayerAction::DeleteMask { .. } | LayerAction::EnableMask { .. }
                | LayerAction::LinkMask { .. } | LayerAction::ShowMask { .. } | LayerAction::InvertMask { .. } | LayerAction::ClearMask { .. }
                | LayerAction::Tool { .. } | LayerAction::LeaveVectorGroup | LayerAction::MoveLayer { .. } | LayerAction::Deselect | LayerAction::InvertSelection
                | LayerAction::Collapse { .. } | LayerAction::Reparent { .. } | LayerAction::Drop { .. } => None,
        },
        UiAction::Effect { action } => match action {
            EffectAction::AutoLevels { .. } | EffectAction::TargetCurve { .. } | EffectAction::Calibrate { .. } => Some(Reads),
            EffectAction::ImportLookup { .. } | EffectAction::LookupPreset { .. } | EffectAction::SelectPage { .. } | EffectAction::CurveSelectPoint { .. }
                | EffectAction::CurveRemoveAt { .. } | EffectAction::CurveContact { .. } | EffectAction::CurveKey { .. } | EffectAction::CurveNumber { .. }
                | EffectAction::UseCurrentColor { .. } | EffectAction::Gesture { .. } | EffectAction::Insert { .. }
                | EffectAction::InsertAttached { .. } | EffectAction::TryFilter { .. } | EffectAction::TrialScope { .. } | EffectAction::ApplyTrial { .. } | EffectAction::DiscardTrial { .. }
                | EffectAction::LayerOpacity { .. } | EffectAction::Set { .. } | EffectAction::Reset { .. }
                | EffectAction::Number { .. } | EffectAction::CurvePoint { .. } | EffectAction::Gradient { .. } | EffectAction::ImportPaper { .. }
                | EffectAction::AddPaper { .. } | EffectAction::RenamePaper { .. } | EffectAction::DeletePaper { .. } => None,
        },
        UiAction::Selection { action } => match action {
            SelectionAction::BeginRefine { .. } | SelectionAction::LoadLayer { .. } | SelectionAction::LoadThumbnail { .. } => Some(Reads),
            SelectionAction::ResizeRadius { .. } | SelectionAction::ApplyResize { .. } | SelectionAction::CancelResize { .. } | SelectionAction::NewLayer { .. }
                | SelectionAction::LoadCoverage { .. } | SelectionAction::ReplaceLayer { .. } | SelectionAction::InvertLayer { .. }
                | SelectionAction::ClearLayer { .. } | SelectionAction::FillLayer { .. } | SelectionAction::QuickSelection | SelectionAction::MagneticLasso => None,
        },
        UiAction::CanvasSize { action, .. } => matches!(action, CanvasSizeAction::Apply).then_some(Writes),
        UiAction::ImageSize { action, .. } => matches!(action, ImageSizeAction::Apply).then_some(Writes),
        UiAction::FrequencySeparation { action, .. } => matches!(action, FrequencySeparationAction::Apply).then_some(Reads),
        UiAction::SimplifyPaths { action, .. } => matches!(action, SimplifyPathsAction::Apply).then_some(Writes),
        UiAction::TextShape { action, .. } => matches!(action, TextShapeAction::Apply).then_some(Writes),
        UiAction::ChooseSnappedShape { .. } | UiAction::Ruler { .. } => Some(Writes),
        UiAction::Tonal { .. } => Some(Reads),
        UiAction::ImportReport { action } => matches!(action, ImportReportAction::UseFlattenedImage { .. }).then_some(Writes),
        _ => None,
    }
}

fn wet_writes(document: &layer_core::Document, action: &UiAction) -> Option<Vec<SourceTarget>> {
    use CommandId::*;
    let merged = |kind| {
        let mut targets = std::collections::BTreeSet::new();
        if let Ok(plan) = document.merge_plan(kind) { layer_engine::written_paint(&layer_core::Edit::Batch(plan.edits), &mut targets); }
        Some(targets.into_iter().collect())
    };
    let (active, selected) = (document.working.occurrence.into_iter(), document.working.layer_selection.iter().copied());
    let layers: Vec<_> = match action.unscoped() {
        UiAction::Invoke { command: command @ (MergeDown | MergeGroup | MergeVisible | FlattenImage) } => return merged(super::merges::merge_kind(document, *command)?),
        UiAction::Layer { action: LayerAction::Flatten } => return merged(layer_core::MergeKind::Flatten),
        UiAction::Invoke { command: Cut | ClearLayer | ClearSelected | ClearOutside | LiquifyAdjust | LiquifyReset } => active.chain(selected).collect(),
        UiAction::Invoke { command: FillSelection | CutSelectionToLayer | DiscardPaintEdits
            | ApplyLayerMask | RasterizeLayer | ConvertToObject | RasterizeSource | RepairSourceProfile } | UiAction::Layer { action: LayerAction::FillSelection } => active.collect(),
        UiAction::Layer { action: LayerAction::DeleteSelected } => selected.collect(),
        UiAction::Layer { action: LayerAction::Clear { id } } => {
            let handle = occurrence_handle(*id).ok()?;
            if document.working.layer_selection.len() > 1 && document.working.layer_selection.contains(&handle) {
                selected.collect()
            } else {
                vec![handle]
            }
        }
        UiAction::Layer { action: LayerAction::RasterizeSource { id } | LayerAction::ApplyMask { id }
            | LayerAction::RepairSourceProfile { id } | LayerAction::Delete { id } } => vec![occurrence_handle(*id).ok()?],
        _ => return None,
    };
    let scene = document.scene();
    Some(document.layer_subtrees(&layers).into_iter().filter_map(|layer| scene.source_target(layer)).filter(|target| matches!(target, SourceTarget::Paint(_))).collect())
}

fn picks_polygon(action: &UiAction) -> Option<bool> {
    let action = action.unscoped();
    if let UiAction::ChooseToolVariant { variant, .. } = action { return Some(variant.command() == CommandId::PolygonSelect); }
    let polygon = matches!(action, UiAction::Invoke { command: CommandId::PolygonSelect } | UiAction::Selection { action: SelectionAction::MagneticLasso }
        | UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Polygon } } });
    (polygon || held_actions::selects_tool(action) || matches!(action, UiAction::Selection { action: SelectionAction::QuickSelection } | UiAction::Invoke { command: CommandId::RefineEdge })).then_some(polygon)
}

struct WaitingOutline { start: Option<usize>, live: bool, corners: usize }

fn mode_command(action: &UiAction) -> Option<CommandId> {
    match action.unscoped() {
        UiAction::Invoke { command } => Some(*command),
        _ => None,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn open_document_switch(&mut self) -> DocumentSwitch {
        let request = self.switch_contacts.request.upgrade().unwrap_or_else(|| {
            let request = std::sync::Arc::new(());
            self.switch_contacts.request = std::sync::Arc::downgrade(&request);
            request
        });
        DocumentSwitch { _request: request }
    }
    pub fn carries_switch_contact(&self, id: u64) -> bool {
        self.switch_contacts.contacts.iter().any(|(contact, _)| *contact == id)
            || self.switch_contacts.carried.contains(&id)
            || self.switch_contacts.capped.contains(&id)
    }
    pub(super) fn hold_switch_input(&mut self, input: &UiInput, cancel_reason: TouchCancelReason) -> Option<InputReply> {
        let UiInput::Pointer { id, phase, kind, .. } = *input else { return None };
        let open = self.switch_contacts.request.strong_count() > 0;
        let switch = &mut self.switch_contacts;
        if phase != ContactPhase::Move { switch.carried.retain(|contact| *contact != id); }
        if let Some(index) = switch.capped.iter().position(|contact| *contact == id) {
            if phase == ContactPhase::Down {
                switch.capped.swap_remove(index);
            } else {
                if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                    switch.capped.swap_remove(index);
                }
                switch.pen_contact = None;
                switch.pen_drop = Some(id);
                return Some(InputReply { handled: true, paint: false, change: self.changed(0, false), ..Default::default() });
            }
        }
        let starts = phase == ContactPhase::Down && (kind != PointerKind::Touch || self.finger_drawing()) && open;
        let active = self.switch_contacts.contacts.iter().position(|(contact, _)| *contact == id);
        if !(starts || active.is_some()) {
            self.switch_contacts.pen_contact = None;
            self.switch_contacts.pen_drop = None;
            return None;
        }
        if starts {
            if let Some(index) = active { self.switch_contacts.contacts.swap_remove(index); }
            if self.switch_contacts.samples + 2 > HELD_QUEUE_LIMIT {
                self.switch_contacts.capped.push(id);
                self.switch_contacts.pen_contact = None;
                self.switch_contacts.pen_drop = Some(id);
                self.raise_message_notice(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT);
                return Some(InputReply { handled: true, paint: false, change: self.changed(0, false), ..Default::default() });
            }
            self.switch_contacts.contacts.push((id, 1));
            self.switch_contacts.pen_contact = Some(id);
            self.switch_contacts.pen_drop = None;
            self.switch_contacts.samples += 1;
            self.switch_contacts.held.push_back((id, SwitchInput::Pointer(input.clone(), cancel_reason)));
            return Some(InputReply { handled: true, paint: true, change: self.changed(0, false), ..Default::default() });
        }
        let index = active.unwrap();
        let count = self.switch_contacts.contacts[index].1 + 1;
        if count > HELD_SAMPLES || self.switch_contacts.samples >= HELD_QUEUE_LIMIT {
            self.switch_contacts.contacts.swap_remove(index);
            if !matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                self.switch_contacts.capped.push(id);
            }
            self.switch_contacts.pen_contact = None;
            self.switch_contacts.pen_drop = Some(id);
            let kept = self.finish_switch_contact_prefix(id);
            self.raise_message_notice(if kept {
                MessageId::COMMON_STROKE_INPUT_LIMIT
            } else {
                MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT
            });
            return Some(InputReply { handled: true, paint: false, change: self.changed(0, false), ..Default::default() });
        }
        if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
            self.switch_contacts.contacts.swap_remove(index);
        } else {
            self.switch_contacts.contacts[index].1 = count;
        }
        self.switch_contacts.pen_contact = Some(id);
        self.switch_contacts.pen_drop = None;
        self.switch_contacts.samples += 1;
        self.switch_contacts.held.push_back((id, SwitchInput::Pointer(input.clone(), cancel_reason)));
        Some(InputReply { handled: true, paint: true, change: self.changed(0, false), ..Default::default() })
    }
    pub(super) fn hold_switch_pen(&mut self, event: PenEvent) -> bool {
        let predicted = event.flags.contains(layer_engine::SampleFlags::PREDICTED);
        if self.switch_contacts.pen_drop == Some(event.device_id)
            || self.switch_contacts.capped.contains(&event.device_id)
        {
            return true;
        }
        let Some(id) = self.switch_contacts.pen_contact else {
            return predicted && self.switch_contacts.contacts.iter().any(|(contact, _)| *contact == event.device_id);
        };
        if !predicted
            && (!event.flags.contains(layer_engine::SampleFlags::CORRECTION)
                || self.switch_contacts.held.len() < HELD_QUEUE_LIMIT * 2)
        {
            self.switch_contacts.held.push_back((id, SwitchInput::Pen(event)));
        }
        true
    }
    fn finish_switch_contact_prefix(&mut self, id: u64) -> bool {
        let held = &mut self.switch_contacts.held;
        let Some(ptr_pos) = held.iter().rposition(|(contact, input)| *contact == id && matches!(input, SwitchInput::Pointer(_, _))) else {
            return false;
        };
        if let SwitchInput::Pointer(UiInput::Pointer { phase, .. }, _) = &mut held[ptr_pos].1
            && *phase == ContactPhase::Move
        {
            *phase = ContactPhase::Up;
            if let Some(pen_pos) = held.iter().rposition(|(contact, input)| *contact == id && matches!(input, SwitchInput::Pen(event) if real(event)))
                && pen_pos > ptr_pos
                && let SwitchInput::Pen(event) = &mut held[pen_pos].1
                && event.phase == PenPhase::Move
            {
                event.phase = PenPhase::Up;
            }
            return true;
        }
        if let Some(pen_pos) = held.iter().rposition(|(contact, input)| *contact == id && matches!(input, SwitchInput::Pen(_)))
            && pen_pos > ptr_pos
        {
            held.remove(pen_pos);
        }
        held.remove(ptr_pos);
        self.switch_contacts.samples = self.switch_contacts.samples.saturating_sub(1);
        false
    }
    pub fn release_switch_contacts(&mut self) {
        if self.switch_contacts.request.strong_count() > 0 { return; }
        let SwitchContacts { contacts, capped, held, carried, .. } = std::mem::take(&mut self.switch_contacts);
        self.switch_contacts.carried = carried;
        if self.rendering_suspended { return; }
        self.replay_switch_input(held);
        self.switch_contacts.carried.extend(contacts.into_iter().map(|(id, _)| id));
        for id in capped {
            if !self.discarded_contacts.contains(&id) {
                self.discarded_contacts.push(id);
            }
        }
    }
    pub(super) fn adopt_switch_contacts(&mut self, previous: &Self) {
        let open = previous.switch_contacts.request.strong_count() > 0;
        self.switch_contacts = if open { previous.switch_contacts.clone() } else { Default::default() };
    }
    fn replay_switch_input(&mut self, held: std::collections::VecDeque<(u64, SwitchInput)>) {
        let mut painting = false;
        for (_, input) in held {
            match input {
                SwitchInput::Pointer(input, cancel_reason) => painting = match self.input_inner(input, cancel_reason, &[]) {
                    Ok(reply) => reply.paint,
                    Err(error) => { self.notify(error); false }
                },
                SwitchInput::Pen(event) => if painting { self.pen(event) },
            }
        }
    }
    fn defer_edit(&mut self, input: EditInput) {
        self.defer_captured(input, None, control_offers::EditPlaces::NONE, None);
    }
    fn defer_captured(&mut self, input: EditInput, capture: Option<(layer_engine::WetCapture, Option<LayerCanvasTool>)>, places: control_offers::EditPlaces, stroke: Option<(u64, u64)>) {
        let is_action = matches!(input, EditInput::Action(_));
        let action_seq = is_action.then(|| self.active_dispatch_seq.take()).flatten();
        if matches!(input, EditInput::Pen { .. }) { self.deferred_pen_count += 1; }
        if let EditInput::Action(UiAction::Control { input }) = &input { self.controls.keep_pressed(input); }
        let (stroke, ink) = if !is_action { (stroke, None) }
            else if let Some((tag, carried, _)) = self.replaying_deferred_stroke.as_mut() { (*tag, carried.take()) }
            else { (stroke, stroke.and_then(|k| self.take_pending_press_ink(k.0, Some(k)))) };
        self.deferred_edits.push_back(DeferredEdit {
            drawing: (self.engine.document().owner, self.state.document_file.epoch),
            input,
            capture,
            action_seq,
            places,
            stroke,
            ink,
        });
    }
    fn pen_edit_with(&self, event: PenEvent, start: Option<Box<CapturedPenStart>>, ink: Option<InkPatch>) -> EditInput {
        let outline_map = starts_contact(&event).then(|| self.lasso_snap_distance().and_then(|d| self.lasso_outline_map(d)));
        EditInput::Pen { event, camera: self.state.camera.clone(), pressure: self.engine.configured_pressure_curve().clone(), tilt: self.engine.configured_tilt_curve().clone(), modifiers: self.interaction.modifiers, outline_map, start, ink: ink.map(Box::new) }
    }
    fn held_edit_start_deps(&self, held: &control_offers::HeldEdit) -> control_offers::StartDeps {
        self.setting_of(held)
            .map_or_else(|| control_offers::StartDeps::from_places(held.places), |s| self.setting_start_deps(&s.setting_id, held.places))
    }
    fn action_setting<'a>(&'a self, unscoped: &'a UiAction) -> Option<Option<&'a str>> {
        Some(match unscoped {
            UiAction::ToolSettingContact { id, phase: ContactPhase::Down, .. }
            | UiAction::SetToolSetting { id, .. }
            | UiAction::ResetToolSetting { id } => Some(id.as_str()),
            UiAction::StepToolSetting { id, .. } => Some(self.step_tool_setting_target(id)
                .or_else(|| (id != "strength").then(|| self.bound_setting(id)).flatten())
                .map_or(id.as_str(), |f| f.id)),
            UiAction::SetBrushSize { .. } => Some(self.size_setting()),
            UiAction::SetBrushOpacity { .. } => Some(if self.selection_brush_active() { "selection_brush_opacity" } else { "opacity" }),
            UiAction::SetBrushStrength { .. } => Some(ToolbarNumericBinding::BrushStrength.field(&self.state).map_or("strength", |f| f.id)),
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position, .. } } => self.bubble_ring_setting(*id, *position),
            _ => return None,
        })
    }
    fn stored_setting_start_deps(&self, unscoped: &UiAction, places: control_offers::EditPlaces) -> Option<control_offers::StartDeps> {
        Some(self.action_setting(unscoped)?.map_or_else(|| control_offers::StartDeps::from_places(places), |k| self.setting_start_deps(k, places)))
    }
    fn queued_action_start_deps(&self, action: &UiAction, stored_places: control_offers::EditPlaces, from_brush_queue: bool, deps: &mut control_offers::StartDeps) {
        use control_offers::StartDeps as S;
        let classify = |preview: &UiAction, places: control_offers::EditPlaces, deps: &mut S| {
            let unscoped = preview.unscoped();
            if from_brush_queue && matches!(unscoped,
                UiAction::Invoke { command: CommandId::Undo | CommandId::Redo }
                | UiAction::ToolSettingContact { phase: ContactPhase::Up, .. }
                | UiAction::Bubble { action: BubbleAction::Ring { phase: ContactPhase::Up, .. } }
                | UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { .. }, action: CurveEditorAction::Contact { phase: ContactPhase::Up, .. } }
            ) {
                return;
            }
            match unscoped {
                UiAction::ScopedColorContact { scope, .. } if !deps.overlaps(S::COLOR) && !scope.matches(self.color_edit_context()) => return,
                UiAction::ColorEdit { context, action } if !deps.overlaps(S::COLOR)
                    && context != &if matches!(action, ColorAction::PickWheel { .. }) { self.color_wheel_context() } else { self.color_edit_context() } => return,
                _ => {}
            }
            if !places.is_empty() && let Some(start) = self.stored_setting_start_deps(unscoped, places) {
                *deps = deps.union(start);
                return;
            }
            *deps = deps.union(self.edit_action(preview).start);
        };
        let UiAction::Control { input } = action else { classify(action, stored_places, deps); return; };
        match input {
            ControlInput::Cancel { id } | ControlInput::Lost { id } => {
                if !from_brush_queue && let Some(held) = self.held_edits().into_iter().find(|e| e.id == Some(*id)) {
                    *deps = deps.union(self.held_edit_start_deps(&held));
                }
            }
            ControlInput::Move { id, .. } | ControlInput::Up { id, .. } => {
                if from_brush_queue && matches!(input, ControlInput::Up { .. }) { return; }
                if let Some(held) = self.held_edits().into_iter().find(|e| e.id == Some(*id)) {
                    *deps = deps.union(self.held_edit_start_deps(&held));
                    return;
                }
                if let Some(p) = self.preview_deferred_control_action(input) { classify(p, stored_places, deps); }
            }
            ControlInput::DoubleTap { action, fallback, .. } => {
                if !action.is_contact_action() { classify(action, stored_places, deps); }
                if let Some(fb) = fallback { self.queued_action_start_deps(&UiAction::Control { input: (**fb).clone() }, control_offers::EditPlaces::NONE, from_brush_queue, deps); }
            }
            ControlInput::DoubleTapReset { source, fallback } => {
                if let Some(p) = self.reset_preview_action(*source) { classify(p, stored_places, deps); }
                if let Some(fb) = fallback { self.queued_action_start_deps(&UiAction::Control { input: (**fb).clone() }, control_offers::EditPlaces::NONE, from_brush_queue, deps); }
            }
            ControlInput::Down { action, .. } if from_brush_queue => classify(action, stored_places, deps),
            ControlInput::Activate { .. } | ControlInput::Down { .. } | ControlInput::Tap { .. } | ControlInput::OpenEditor { .. } => {
                if let Some(p) = self.preview_deferred_control_action(input) { classify(p, stored_places, deps); }
            }
        }
    }
    fn queued_start_deps(&self, event: Option<&PenEvent>) -> control_offers::StartDeps {
        use crate::brush_library::QueuedBrushInput as Q;
        use control_offers::StartDeps as S;
        let mut deps = S::NONE;
        if self.eyedropper.picking.finishing && !self.eyedropper.editor && self.eyedropper.calibration.is_none() {
            deps = deps.union(S::DESTINATION).union(S::COLOR);
        }
        if let Some(event) = event {
            if self.finger_tool_pending(event) { deps = deps.union(S::DESTINATION).union(S::BRUSH).union(S::SOURCE); }
            if self.eraser_end_changes_tool(event) { deps = deps.union(S::ALL); }
            for edit in self.deferred_edits.iter().filter(|e| !self.deferred_edit_retired(e)) {
                if let EditInput::Action(action) = &edit.input { self.queued_action_start_deps(action, edit.places, false, &mut deps); }
            }
        }
        for (input, places) in self.queued_brush_entries() {
            match input {
                Q::Action(action) => self.queued_action_start_deps(action, places, true, &mut deps),
                Q::TipImported { .. } | Q::TextureImported { .. } | Q::ResetBrushes => deps = deps.union(S::BRUSH),
                Q::CommitSpring | Q::RememberToolSlots | Q::CancelWorkspaceGesture => {}
            }
        }
        deps
    }
    pub(super) fn capture_brush_start(
        &mut self, event: &PenEvent, pressure: &layer_engine::PressureCurve, tilt: &layer_engine::TiltCurve,
        overlay: Option<(u32, bool, &'static str, f32)>,
    ) -> CapturedBrushStart {
        let (canvas_tool, selection_mask) = (self.layer_interaction.tool, self.selection_masks.target().is_some());
        let (brush, selection_meta, selection_size) = if let Some(field) = selection_ink_field(canvas_tool, selection_mask) {
            let snap = field == "selection_brush_size" && self.snap_selection_active();
            let raw_size = overlay.filter(|o| o.2 == field).map_or_else(|| self.selection_size_value(field), |o| o.3);
            let mut brush = self.selection_stroke_brush(field, snap, Some(raw_size));
            if field == "selection_brush_size" && !snap && let Some((_, _, "selection_brush_hardness", h)) = overlay { brush.hardness = h; }
            (brush, Some(StrokeInkMeta::for_selection(field, snap)), Some(raw_size))
        } else {
            let brush = if self.has_active_live_slider() || (paints_selection_mask(canvas_tool, selection_mask) && overlay.is_none()) {
                self.engine.configured_brush().clone()
            } else {
                let mut b = self.build_configured_brush_with(overlay).unwrap_or_else(|_| self.engine.configured_brush().clone());
                b.diameter = b.resolved_diameter();
                b
            };
            (brush, None, None)
        };
        let mut base_settings = self.engine.contact_settings();
        let feedback = self.state.settings.feedback_config_for_input(self.state.platform, self.platform_prediction_available(), *event);
        base_settings.set_input_config(pressure.clone(), tilt.clone(), feedback).expect("stored feedback settings are valid");
        CapturedBrushStart {
            canvas_tool, selection_mask, preset: self.state.brush.preset, brush_tool: self.state.brush.tool, brush,
            selection_meta, selection_size, contact_generation: self.edit_last_stroke.contact_generation, base_settings,
        }
    }
    pub(super) fn build_contact_settings(
        &mut self, brush_start: &CapturedBrushStart, color: Option<&ColorState>, guide: GuideStart, source: SourceStart, raster: bool,
    ) -> layer_engine::ContactSettings {
        let mut settings = brush_start.base_settings.clone();
        settings.set_guide(guide);
        settings.set_source(source);
        if brush_start.canvas_tool == LayerCanvasTool::Paint && !brush_start.selection_mask && let Some(color) = color {
            let mut brush = brush_start.brush.clone();
            let apply = (if raster { self.prepare_brush_tips(&mut brush, false) } else { Ok(()) }).and_then(|()| {
                brush.diameter = brush.resolved_diameter();
                let tool = stroke_paint(brush_start.brush_tool, color, self.engine.document().composition().color.space, &mut brush)?;
                let (paint, meta) = if tools::is_retouching(brush_start.brush_tool) { (None, None) } else {
                    (Some(color.primary_for(&brush)), Some(layer_engine::LiveContactMetadata {
                        preset_id: brush_start.preset, contact_generation: brush_start.contact_generation, primary_color_linear: brush.color_rgba_linear,
                    }))
                };
                settings.replace_ink(brush, tool, paint, meta).map_err(error)
            });
            if let Err(cause) = apply { self.notify(cause); }
        }
        settings
    }
    pub(super) fn request_and_resolve_pen_start(&mut self, event: &PenEvent, captured: &mut CapturedPenStart, had_raster: bool) {
        let raster = captured.brush.is_some() && self.captured_route(event, Some(captured)) == Some(PenRoute::Paint(ruler_choosing::RechooseTarget::Paint));
        if !had_raster && raster && let Some(bs) = &captured.brush { self.request_brush_assets(&bs.brush); }
        if captured.resolved.is_some() || self.contact_assets_status(event, Some(captured)).0 { return; }
        let (Some(b), Some(g), Some(src)) = (&captured.brush, captured.guide, captured.source) else { return; };
        if captured.needs_color() && captured.color.is_none() { return; }
        captured.resolved = Some(self.build_contact_settings(b, captured.color.as_ref(), g, src, raster));
    }
    fn settle_front_eraser_end(&mut self, event: &PenEvent, start: Option<&mut CapturedPenStart>, keep_restores: bool) -> bool {
        if !starts_contact(event) || self.engine.live_edit_settle_pending() || self.finger_tool_waits(event)
            || (!self.pen_contact && self.paint_contact_busy()) || !self.eraser_end_changes_tool(event)
        { return false; }
        let target = self.state.settings.eraser_end.tool.filter(|_| event.tool == layer_engine::ToolKind::Eraser)
            .map(|command| UiAction::Invoke { command })
            .or_else(|| self.interaction.holds.iter().rev().find(|(t, _)| t != held_actions::ERASER_END).map(|(_, a)| a.clone()));
        let mut restores = keep_restores.then(|| std::mem::take(&mut self.interaction.restores));
        let changed = self.holds_ready(target.as_ref(), false, false) && self.settle_eraser_end_with(&mut { *event }, start);
        if let Some(mut r) = restores.take() { r.append(&mut self.interaction.restores); self.interaction.restores = r; }
        changed
    }
    fn eraser_end_waits(&self, event: &PenEvent) -> bool {
        !self.pen_contact && self.paint_contact_busy() && self.eraser_end_changes_tool(event)
    }
    fn fill_pen_start(
        &mut self, captured: &mut CapturedPenStart, event: &PenEvent,
        pressure: &layer_engine::PressureCurve, tilt: &layer_engine::TiltCurve, include_deferred: bool,
    ) {
        use control_offers::StartDeps as S;
        if captured.resolved.is_some() { return; }
        let mut deps = self.queued_start_deps(include_deferred.then_some(event));
        if !include_deferred && self.finger_tool_pending(event) { deps = deps.union(S::DESTINATION); }
        if !include_deferred && self.eraser_end_waits(event) { deps = deps.union(S::ALL); }
        let had_raster = captured.brush.is_some() && self.captured_route(event, Some(captured)) == Some(PenRoute::Paint(ruler_choosing::RechooseTarget::Paint));
        if captured.brush.is_none() && !deps.overlaps(START_BRUSH) {
            captured.brush = Some(self.capture_brush_start(event, pressure, tilt, captured.frozen_field));
        } else if captured.brush.is_none() && captured.frozen_field.is_none()
            && !deps.overlaps(S::DESTINATION) && !deps.overlaps(S::SIZE)
            && let Some(field) = selection_ink_field(self.layer_interaction.tool, self.selection_masks.target().is_some())
        {
            captured.frozen_field = Some((0, false, field, self.selection_size_value(field)));
        } else if captured.brush.is_none() && captured.frozen_field.is_none()
            && !deps.overlaps(S::DESTINATION) && deps.overlaps(S::SIZE) && !deps.overlaps(S::STRENGTH)
            && selection_ink_field(self.layer_interaction.tool, self.selection_masks.target().is_some()) == Some("selection_brush_size")
            && !self.snap_selection_active()
        {
            captured.frozen_field = Some((0, false, "selection_brush_hardness", self.selection_tools.options.brush.hardness));
        } else if captured.brush.is_none() && captured.frozen_field.is_none()
            && self.layer_interaction.tool == LayerCanvasTool::Paint
            && !self.has_active_live_slider() && !deps.overlaps(S::DESTINATION)
        {
            let opposite_narrow = |id: &str, expected: control_offers::EditPlaces| {
                self.controls.active_settings.iter().find(|e| e.setting_id == id
                    && matches!(&e.kind, control_offers::SettingEditKind::Brush(b) if b.preset == self.state.brush.preset && b.erasing == self.is_erasing()))
                    .map_or_else(|| self.setting_places_for(id) == expected, |e| e.places == expected)
            };
            let value_of = |id: &str, shown: Option<f32>| if self.selection_masks.target().is_some() {
                self.prepared_brush_in_for(self.state.brush.preset, self.engine.document().composition().color.space, self.is_erasing()).ok().and_then(|b| tool_settings::value(&b, id))
            } else { shown };
            if deps.overlaps(S::STRENGTH) && !deps.overlaps(S::SIZE)
                && opposite_narrow("size", control_offers::EditPlaces::SIZE)
                && let Some(v) = value_of("size", self.shown_setting_value("size"))
            {
                captured.frozen_field = Some((self.state.brush.preset, self.is_erasing(), "size", v));
            } else if deps.overlaps(S::SIZE) && !deps.overlaps(S::STRENGTH)
                && let Some(f) = ToolbarNumericBinding::BrushStrength.field(&self.state)
                && opposite_narrow(f.id, control_offers::EditPlaces::STRENGTH)
                && let Some(v) = value_of(f.id, Some(f.value))
            {
                captured.frozen_field = Some((self.state.brush.preset, self.is_erasing(), f.id, v));
            }
        }
        if captured.color.is_none() && !deps.overlaps(S::COLOR) { captured.color = Some(self.state.colors.clone()); }
        if captured.guide.is_none() && !deps.overlaps(START_GUIDE) { captured.guide = Some(self.engine.contact_settings_ref().guide()); }
        if captured.source.is_none() && !deps.overlaps(START_SOURCE) { captured.source = Some(self.engine.contact_settings_ref().source()); }
        self.request_and_resolve_pen_start(event, captured, had_raster);
    }
    fn capture_pen_start(&mut self, event: &PenEvent) -> CapturedPenStart {
        let mut captured = CapturedPenStart::default();
        let (pressure, tilt) = (self.engine.configured_pressure_curve().clone(), self.engine.configured_tilt_curve().clone());
        self.fill_pen_start(&mut captured, event, &pressure, &tilt, true);
        captured
    }
    fn release_deferred(&mut self, edit: &DeferredEdit) {
        if let Some((capture, _)) = edit.capture { self.engine.cancel_wet_capture(capture); }
    }
    pub(super) fn wet_capture_for(&mut self, targets: Option<&[SourceTarget]>) -> Result<Option<layer_engine::WetCapture>, String> {
        if self.wet_waits.captured || self.rendering_suspended { return Ok(None); }
        self.engine.request_wet_capture(targets, None).map_err(error)
    }
    pub(super) fn handoff_for(&mut self, writes: Option<&[SourceTarget]>, reads: &[SourceTarget]) -> Result<Option<layer_engine::WetCapture>, String> {
        if self.wet_waits.captured || self.rendering_suspended { return Ok(None); }
        self.engine.request_ending_capture(writes, reads).map_err(error)
    }
    pub(super) fn wet_capture_failure(&self, cause: layer_engine::WetCaptureError) -> String {
        stopped_copy(&cause).map_or_else(|| cause.to_string(), |copy| copy.message(self.localization()))
    }
    pub(super) fn report_wet_capture_failure(&mut self, cause: layer_engine::WetCaptureError) {
        match stopped_copy(&cause) {
            Some(copy) => self.set_host_error_copy(Some(copy)),
            None => self.set_host_error(Some(cause.to_string())),
        }
    }
    pub(super) fn with_wet_capture<T>(&mut self, capture: layer_engine::WetCapture, run: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.engine.take_wet_capture(capture).unwrap_or(Ok(None)).map_err(|cause| self.wet_capture_failure(cause))?;
        let captured = std::mem::replace(&mut self.wet_waits.captured, true);
        let result = run(self);
        self.wet_waits.captured = captured;
        result
    }
    pub(super) fn parking_capture_fresh(&self) -> bool {
        match self.wet_waits.parking {
            Some((capture, generation)) if generation == self.engine.wet_generation() => {
                capture.is_none_or(|capture| self.engine.wet_capture(capture) == Some(Ok(())))
            }
            _ => !self.engine.is_wet() && !self.engine.wet_refresh_pending(),
        }
    }
    pub fn prepare_parking(&mut self) -> Result<(), String> {
        if self.rendering_suspended || self.state.document_file.close_ready { self.finish_parking_capture(); return Ok(()); }
        let current = self.wet_waits.parking.filter(|(_, generation)| *generation == self.engine.wet_generation());
        match current.and_then(|(capture, _)| capture).map(|capture| self.engine.wet_capture(capture)) {
            Some(Some(Err(cause))) => { self.finish_parking_capture(); return Err(self.wet_capture_failure(cause)); }
            Some(None) => return Ok(()),
            _ => {}
        }
        if !self.engine.is_wet() { self.finish_parking_capture(); return Ok(()); }
        if current.is_some() { return Ok(()); }
        self.finish_parking_capture();
        let generation = self.engine.wet_generation();
        self.wet_waits.parking = Some((self.engine.request_ending_capture(None, &[]).map_err(error)?, generation));
        Ok(())
    }
    pub(super) fn poll_parking(&mut self) -> u32 {
        if self.switch_contacts.request.strong_count() == 0 { return 0; }
        let Err(cause) = self.prepare_parking() else { return 0 };
        self.notify(cause);
        regions::COMMANDS
    }
    pub(super) fn poll_wet_refusals(&mut self) -> u32 {
        let refused = self.engine.take_wet_refusals();
        if refused.is_empty() { return 0; }
        let moved = self.transform_targets().unwrap_or_default().into_iter().chain(self.bounds_targets()).any(|target| refused.contains(&target));
        if moved && self.operation.transforming() && let Err(cause) = self.cancel_transform() { self.notify(cause); }
        self.notify(self.localization().text(MessageId::DOCUMENTS_ERROR_STALE_CANDIDATE).to_string());
        regions::DOCUMENT | regions::COMMANDS
    }
    pub(super) fn finish_parking_capture(&mut self) {
        if let Some((Some(capture), _)) = self.wet_waits.parking.take() { self.engine.cancel_wet_capture(capture); }
    }
    pub(super) fn finish_closing_capture(&mut self) {
        if let Some(capture) = self.wet_waits.closing.take() { self.engine.cancel_wet_capture(capture); }
    }
    pub fn capture_waiting(&self) -> bool {
        self.engine.wet_refresh_pending()
    }
    fn region_tap_capture(&mut self, event: &PenEvent) -> Result<Option<layer_engine::WetCapture>, String> {
        let Some((true, source, _)) = self.layer_interaction.tool.region() else { return Ok(None) };
        let doc = self.engine.document();
        let Some(destination) = doc.drawing_content().filter(|_| starts_contact(event) && self.engine.is_wet()) else { return Ok(None) };
        let scene = doc.scene();
        let mut reads = Vec::new();
        reads.extend(doc.drawing_target().or(doc.active_target()));
        reads.extend(self.selection_masks.artwork().and_then(|mask| scene.source_target(mask)));
        match self.lines_from(source) {
            RegionSource::Reference => reads.extend(scene.reference_leaves().into_iter().filter_map(|leaf| scene.source_target(leaf))),
            RegionSource::Editing => {}
            _ => reads.extend(scene.order().iter().filter(|leaf| scene.visible(**leaf)).filter_map(|leaf| scene.source_target(*leaf))),
        }
        self.handoff_for(Some(&[destination]), &reads)
    }
    fn cancel_held_taps(&mut self) {
        while let Some(index) = self.deferred_edits.iter().position(|edit| matches!(edit.capture, Some((_, Some(_))))) {
            self.retire_contact_at(index, true);
        }
    }
    fn clear_contact_samples(&mut self, id: u64) {
        self.contact_samples.retain(|(contact, _, _)| *contact != id);
    }
    pub(crate) fn clear_press_binding(&mut self, key: (u64, u64)) {
        for (_, _, press) in &mut self.contact_samples { if press.is_some_and(|p| p.key == key) { *press = None; } }
    }
    pub(crate) fn end_live_stroke(&mut self, device_id: Option<u64>) {
        let Some(stroke) = self.live_stroke.take_if(|s| device_id.is_none_or(|id| s.key.0 == id)) else { return; };
        self.clear_press_binding(stroke.key);
    }
    pub(crate) fn end_live_stroke_key(&mut self, key: (u64, u64)) {
        if self.live_stroke.is_some_and(|s| s.key == key) { self.live_stroke = None; }
        self.clear_press_binding(key);
    }
    pub(crate) fn clear_selection_live_stroke(&mut self) {
        if let Some(stroke) = self.live_stroke.take_if(|s| s.meta.is_selection()) {
            self.clear_press_binding(stroke.key);
        }
    }
    pub(crate) fn clear_vector_live_stroke(&mut self) {
        if let Some(stroke) = self.live_stroke.take_if(|s| s.meta.is_vector()) {
            self.clear_press_binding(stroke.key);
        }
    }
    pub(crate) fn detach_stroke_controls(&mut self) {
        self.live_stroke = None;
        for (_, _, press) in &mut self.contact_samples { if press.is_some_and(|p| p.eligibility == InkEligibility::Eligible) { *press = None; } }
    }
    fn mark_participating_previews(&mut self, preset: u32, erasing: bool, meta: StrokeInkMeta) {
        for edit in &mut self.controls.active_settings {
            if edit.places.is_live_brush() && meta.accepts_place(edit.places)
                && let control_offers::SettingEditKind::Brush(b) = &mut edit.kind
                && !b.figure_outline && b.preset == preset && b.erasing == erasing
            { b.participated = true; }
        }
    }
    fn may_paint_canvas(&self, event: &PenEvent, canvas_tool: LayerCanvasTool, selection_mask: bool) -> bool {
        canvas_tool == LayerCanvasTool::Paint && !selection_mask
            && !(event.tool == layer_engine::ToolKind::Finger && self.finger.object.is_some() && !self.typing.open())
            && self.eyedropper.picking.previous.is_none() && !self.eyedropper.picking.consumed.contains(&(PointerKind::from(event.tool), event.device_id))
    }
    fn bind_paint_press(
        &self, event: &PenEvent, start: Option<&CapturedPenStart>, bs: Option<&CapturedBrushStart>,
    ) -> (Option<(u32, bool)>, InkEligibility, StrokeInkMeta, layer_core::StrokeInk) {
        let (canvas_tool, selection_mask, brush_tool, preset, brush) = bs.map_or(
            (self.layer_interaction.tool, self.selection_masks.target().is_some(), self.state.brush.tool, self.state.brush.preset, self.engine.configured_brush()),
            |b| (b.canvas_tool, b.selection_mask, b.brush_tool, b.preset, &b.brush),
        );
        let mapped = PenEvent { tool: self.eraser_end_tool(event), ..*event };
        let down = start.and_then(|s| s.resolved.as_ref());
        let owner = Some((preset, brush_tool == Tool::Eraser));
        if !self.may_paint_canvas(&mapped, canvas_tool, selection_mask) {
            let meta = StrokeInkMeta::for_brush(brush_tool, brush, self.paints_coverage());
            return (owner, InkEligibility::Excluded, meta, self.seed_contact_ink(start, brush, meta));
        }
        match self.paint_target_for(&mapped, down, bs.map(|b| (b, start.and_then(|s| s.color.as_ref())))) {
            None => (None, InkEligibility::Unresolved, StrokeInkMeta::default(), self.seed_contact_ink(start, brush, StrokeInkMeta::default())),
            Some(ruler_choosing::RechooseTarget::Paint) => {
                let ok = down.map_or_else(|| self.engine.stroke_refusal(&mapped), |d| self.engine.stroke_refusal_for(&mapped, d)).is_none();
                let meta = StrokeInkMeta::for_brush(brush_tool, brush, self.paints_coverage());
                (owner, if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, meta, self.seed_contact_ink(start, brush, meta))
            }
            Some(target) => match StrokeInkMeta::for_vector(target, brush) {
                Some(meta) => {
                    let ok = self.editing_vector_layer().is_some_and(|l| !self.engine.document().is_locked(l));
                    (owner, if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, meta, self.seed_contact_ink(start, brush, meta))
                }
                None => (owner, InkEligibility::Excluded, StrokeInkMeta::default(), self.seed_contact_ink(start, brush, StrokeInkMeta::default())),
            },
        }
    }
    fn may_selection_paint(&self, event: &PenEvent, canvas_tool: LayerCanvasTool, selection_mask: bool) -> bool {
        (selection_ink_field(canvas_tool, selection_mask).is_some() || paints_selection_mask(canvas_tool, selection_mask))
            && !(event.tool == layer_engine::ToolKind::Finger && self.finger.object.is_some() && !self.typing.open())
            && self.eyedropper.picking.previous.is_none() && !self.eyedropper.picking.consumed.contains(&(PointerKind::from(event.tool), event.device_id))
            && match canvas_tool {
                LayerCanvasTool::RefineEdge => self.refining_edge(),
                LayerCanvasTool::PaintUnfilled { .. } => self.engine.document().drawing_content().is_some() || self.vector_tool_accepts(),
                _ => !self.deferred_edits.is_empty() || self.has_queued_brush_input() || self.mask_brush_reason().is_none(),
            }
    }
    fn eraser_end_changes_tool(&self, event: &PenEvent) -> bool {
        let pending_return = self.state.settings.eraser_end.tool.is_some_and(|command| {
            let configured = UiAction::Invoke { command };
            (self.interaction.held_tool.as_ref() == Some(&configured))
                != (self.interaction.holds.last().map(|(_, a)| a) == Some(&configured))
        });
        ((event.tool == layer_engine::ToolKind::Eraser && self.state.settings.eraser_end.tool.is_some())
            != self.interaction.eraser_end)
            || pending_return
    }
    fn seed_contact_ink(&self, start: Option<&CapturedPenStart>, brush: &layer_core::BrushSnapshot, meta: StrokeInkMeta) -> layer_core::StrokeInk {
        let Some(start) = start else { return layer_core::StrokeInk::from_brush(brush); };
        if let Some(resolved) = start.resolved.as_ref() { return layer_core::StrokeInk::from_brush(resolved.brush()); }
        self.composed_ink(None, meta, start.color.as_ref().unwrap_or(&self.state.colors), layer_core::StrokeInk::from_brush(brush))
    }
    fn bind_press_at_down(&mut self, event: &PenEvent, start: Option<&CapturedPenStart>, existing_only: bool) {
        if event.tool == layer_engine::ToolKind::Finger && (self.finger_tool_borrowing() || (!existing_only && !self.deferred_edits.is_empty() && self.finger_tool_wanted(event).is_some())) { return; }
        let key = contact_key(event);
        let (target, eligibility, meta, seed) = if self.eraser_end_changes_tool(event) {
            if existing_only { return; }
            (None, InkEligibility::Unresolved, StrokeInkMeta::default(), self.seed_contact_ink(start, self.engine.configured_brush(), StrokeInkMeta::default()))
        } else if let Some(bs) = start.and_then(|s| s.brush.as_ref()) {
            if let Some(meta) = bs.selection_meta {
                let ok = self.may_selection_paint(event, bs.canvas_tool, bs.selection_mask);
                let size = bs.selection_size.unwrap_or_else(|| self.selection_size_value(meta.selection_field.unwrap()));
                (None, if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, meta, selection_seed_ink(size))
            } else if paints_selection_mask(bs.canvas_tool, bs.selection_mask) {
                let ok = self.may_selection_paint(event, bs.canvas_tool, bs.selection_mask);
                (Some((bs.preset, bs.brush_tool == Tool::Eraser)), if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, StrokeInkMeta::for_mask(), mask_seed_ink(&bs.brush))
            } else {
                self.bind_paint_press(event, start, Some(bs))
            }
        } else if let Some((field, raw_size)) = start.and_then(|s| s.frozen_field).and_then(|(_, _, f, v)| {
            let active = selection_ink_field(self.layer_interaction.tool, self.selection_masks.target().is_some())?;
            (f == active).then_some((active, v)).or_else(|| (f == "selection_brush_hardness" && active == "selection_brush_size").then(|| (active, self.selection_size_value(active))))
        }) {
            let ok = self.may_selection_paint(event, self.layer_interaction.tool, self.selection_masks.target().is_some());
            let snap = field == "selection_brush_size" && self.snap_selection_active();
            (None, if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, StrokeInkMeta::for_selection(field, snap), selection_seed_ink(raw_size))
        } else if let Some(ov) = start.and_then(|s| s.frozen_field)
            .filter(|o| paints_selection_mask(self.layer_interaction.tool, self.selection_masks.target().is_some()) && (o.0, o.1) == (self.state.brush.preset, self.is_erasing()))
        {
            let ok = self.may_selection_paint(event, self.layer_interaction.tool, true);
            let b = self.build_configured_brush_with(Some(ov)).unwrap_or_else(|_| self.engine.configured_brush().clone());
            (Some((ov.0, ov.1)), if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, StrokeInkMeta::for_mask(), mask_seed_ink(&b))
        } else if start.is_some() && (existing_only || self.queued_start_deps(Some(event)).overlaps(control_offers::StartDeps::DESTINATION)) {
            (None, InkEligibility::Unresolved, StrokeInkMeta::default(), self.seed_contact_ink(start, self.engine.configured_brush(), StrokeInkMeta::default()))
        } else if let Some(field) = selection_ink_field(self.layer_interaction.tool, self.selection_masks.target().is_some()) {
            let ok = self.may_selection_paint(event, self.layer_interaction.tool, self.selection_masks.target().is_some());
            let snap = field == "selection_brush_size" && self.snap_selection_active();
            (None, if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, StrokeInkMeta::for_selection(field, snap), selection_seed_ink(self.selection_size_value(field)))
        } else if paints_selection_mask(self.layer_interaction.tool, self.selection_masks.target().is_some()) {
            let ok = self.may_selection_paint(event, self.layer_interaction.tool, true);
            (Some((self.state.brush.preset, self.is_erasing())), if ok { InkEligibility::Unresolved } else { InkEligibility::Excluded }, StrokeInkMeta::for_mask(), mask_seed_ink(self.engine.configured_brush()))
        } else {
            self.bind_paint_press(event, start, None)
        };
        let Some((_, _, press)) = self.contact_samples.iter_mut().find(|(c, _, p)| *c == event.device_id && (!existing_only || p.is_some_and(|p| p.key == key))) else { return; };
        let (pending, physical, held_dirty, observed) = if existing_only && let Some(prev) = *press {
            let (pending, physical) = (meta.filter_patch(prev.pending), meta.filter_patch(prev.physical));
            (pending, physical, prev.held_dirty, Some(physical.apply_to(seed)))
        } else { (InkPatch::default(), InkPatch::default(), false, Some(seed)) };
        *press = Some(StrokeBinding { key, target, eligibility, meta, observed, pending, physical, held_dirty });
        if eligibility != InkEligibility::Excluded && let Some((preset, erasing)) = target { self.mark_participating_previews(preset, erasing, meta); }
    }
    pub(crate) fn confirm_raster_paint(&mut self, event: &PenEvent, delivered_key: Option<(u64, u64)>) {
        if !(event.tool == layer_engine::ToolKind::Finger && self.finger_tool_borrowing()) {
            let zero = layer_core::StrokeInk::from_brush(self.engine.configured_brush());
            self.live_stroke = Some(LiveStroke {
                key: contact_key(event), delivered_key, target: None, meta: StrokeInkMeta::default(),
                effective: zero, delivered: zero, ordered_patch: InkPatch::default(), held_pending: false, observed: zero,
            });
        }
    }
    pub(crate) fn confirm_selection_paint(&mut self, event: &PenEvent, target: Option<(u32, bool)>, meta: StrokeInkMeta, ink: layer_core::StrokeInk) {
        if !(event.tool == layer_engine::ToolKind::Finger && self.finger_tool_borrowing()) {
            self.live_stroke = Some(LiveStroke {
                key: contact_key(event), delivered_key: None, target, meta,
                effective: ink, delivered: ink, ordered_patch: InkPatch::default(), held_pending: false, observed: ink,
            });
        }
    }
    pub(crate) fn finish_confirmed_stroke(&mut self, target: Option<(u32, bool)>, meta: StrokeInkMeta, down_ink: layer_core::StrokeInk, immediate: bool) {
        let Some(stroke) = self.live_stroke.as_mut() else { return; };
        (stroke.target, stroke.meta, stroke.effective, stroke.delivered, stroke.observed, stroke.ordered_patch) = (target, meta, down_ink, down_ink, down_ink, InkPatch::default());
        let key = stroke.key;
        if let Some((_, _, Some(press))) = self.contact_samples.iter_mut().find(|(c, _, p)| *c == key.0 && p.is_some_and(|p| p.key == key)) {
            let reset_pending = immediate || (press.target.is_none() && !press.meta.is_selection());
            (press.target, press.eligibility, press.meta) = (target, InkEligibility::Eligible, meta);
            if reset_pending { (press.observed, press.pending, press.physical, press.held_dirty) = (Some(down_ink), InkPatch::default(), InkPatch::default(), false); }
            else { (press.pending, press.physical) = (meta.filter_patch(press.pending), meta.filter_patch(press.physical)); press.observed = Some(press.physical.apply_to(down_ink)); }
        }
        if let Some((preset, erasing)) = target { self.mark_participating_previews(preset, erasing, meta); }
    }
    fn composed_ink(&self, target: Option<(u32, bool)>, meta: StrokeInkMeta, colors: &ColorState, base: layer_core::StrokeInk) -> layer_core::StrokeInk {
        if let Some(field) = meta.selection_field {
            return layer_core::StrokeInk { diameter: self.selection_size_value(field), ..base };
        }
        let space = self.engine.document().composition().color.space;
        let (color, secondary) = if meta.selection_mask || meta.vector == Some(VectorInk::RadiusErase) { (base.color, base.secondary) }
            else if meta.retouching { ([0., 0., 0., 1.], base.secondary) }
            else if meta.panel_secondary {
                let primary = if colors.paint_slot() == ColorSlot::Temporary { colors.temporary } else { colors.foreground };
                primary.linear_in(space).ok().zip(colors.background.linear_in(space).ok()).unwrap_or((base.color, base.secondary))
            } else { (colors.definition().linear_in(space).unwrap_or(base.color), base.secondary) };
        let (diameter, flow) = if target == Some((self.state.brush.preset, self.is_erasing())) {
            let ink = layer_core::StrokeInk::from_brush(self.engine.configured_brush());
            (ink.diameter, if meta.vector == Some(VectorInk::RadiusErase) { base.flow } else { ink.flow })
        } else { (base.diameter, base.flow) };
        layer_core::StrokeInk { diameter, flow, color, secondary, tip: if meta.is_vector() { Default::default() } else { base.tip }, linked: if meta.no_linked() { Default::default() } else { base.linked } }
    }
    fn diff_composed_ink(&self, target: Option<(u32, bool)>, meta: StrokeInkMeta, obs: &mut layer_core::StrokeInk) -> InkPatch {
        let next = self.composed_ink(target, meta, &self.state.colors, *obs);
        let mut patch = InkPatch::default();
        if next.diameter != obs.diameter { patch.diameter = Some(next.diameter); obs.diameter = next.diameter; }
        if next.flow != obs.flow { patch.flow = Some(next.flow); obs.flow = next.flow; }
        if next.color != obs.color { patch.color = Some(next.color); obs.color = next.color; }
        if next.secondary != obs.secondary { patch.secondary = Some(next.secondary); obs.secondary = next.secondary; }
        patch
    }
    fn has_waiting_stroke_items(&self, key: (u64, u64)) -> bool {
        self.deferred_edits.iter().any(|e| match &e.input { EditInput::Pen { event, .. } => event.device_id == key.0, EditInput::Action(_) => e.stroke == Some(key) })
    }
    pub(crate) fn has_queued_pen_end(&self, device_id: u64) -> bool { self.deferred_edits.iter().any(|e| matches!(&e.input, EditInput::Pen { event, .. } if event.device_id == device_id && real(event) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel))) }
    pub(crate) fn gate_live_ink_color(
        &mut self,
        mut next: layer_core::StrokeInk,
        delivered: layer_core::StrokeInk,
    ) -> (layer_core::StrokeInk, bool) {
        if (next.color != delivered.color || next.secondary != delivered.secondary)
            && !self.engine.backend_mut().live_colors_ready()
        {
            next.color = delivered.color;
            next.secondary = delivered.secondary;
            return (next, true);
        }
        (next, false)
    }
    fn push_held_ink(&mut self, key: (u64, u64), pending: InkPatch) -> bool {
        let Some(s) = self.live_stroke.filter(|s| s.key == key && s.meta.timed) else { return false; };
        let Some(dk) = s.delivered_key else { return false; };
        if self.has_waiting_stroke_items(key) { return false; }
        let raw = pending.apply_to(s.ordered_patch.apply_to(s.effective));
        let (next, held_color) = self.gate_live_ink_color(raw, s.delivered);
        self.engine.set_held_ink(dk, next);
        if let Some(s) = self.live_stroke.as_mut() { s.held_pending = true; }
        !held_color
    }
    pub(crate) fn replay_with_stroke_ink<T>(&mut self, stroke: Option<(u64, u64)>, carried: Option<InkPatch>, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = stroke.and_then(|k| self.live_stroke.filter(|s| s.key == k)).map(|s| self.composed_ink(s.target, s.meta, &self.state.colors, s.observed));
        let handoff = if let (Some(k), Some(patch)) = (stroke, carried) && let Some(s) = self.live_stroke.as_mut().filter(|s| s.key == k) {
            let patch = s.meta.filter_patch(patch);
            if !patch.is_empty() { s.observed = patch.apply_to(s.observed); s.ordered_patch.merge(patch); }
            None
        } else { carried };
        let previous = self.replaying_deferred_stroke.replace((stroke, handoff, Default::default()));
        let result = run(self);
        let [tip, linked] = self.replaying_deferred_stroke.take().map_or_default(|(_, _, t)| t);
        self.replaying_deferred_stroke = previous;
        let mut changed = before.is_some() && carried.is_some();
        if !self.finger_tool_borrowing() && !self.finger_tool_swapped() && !self.interaction.applying_hold && !self.has_active_live_slider()
            && let (Some(mut before), Some(k)) = (before, stroke) && let Some(s) = self.live_stroke.filter(|s| s.key == k)
        {
            let mut patch = self.diff_composed_ink(s.target, s.meta, &mut before);
            (patch.tip, patch.linked) = (patch.tip.merge(tip), patch.linked.merge(linked));
            if !patch.is_empty() {
                if let Some(s) = self.live_stroke.as_mut() { s.observed = patch.apply_to(s.observed); s.ordered_patch.merge(patch); }
                if self.live_stroke.is_some_and(|s| s.meta.vector == Some(VectorInk::Line) && !s.meta.filter_patch(patch).is_empty()) { self.restart_vector_line_hold(); }
                if let Some((_, _, Some(p))) = self.contact_samples.iter_mut().find(|(c, _, p)| *c == k.0 && p.is_some_and(|p| p.key == k)) { p.observed = p.observed.map(|o| patch.apply_to(o)); }
                changed = true;
            }
        }
        if changed && let Some(k) = stroke && self.live_stroke.is_some_and(|s| s.key == k) {
            let pending = self.contact_samples.iter().find_map(|(c, _, p)| (*c == k.0).then_some(p.filter(|p| p.key == k).map(|p| p.pending)).flatten()).unwrap_or_default();
            if !self.push_held_ink(k, pending) && let Some((_, _, Some(p))) = self.contact_samples.iter_mut().find(|(c, _, p)| *c == k.0 && p.is_some_and(|p| p.key == k)) { p.held_dirty = true; }
        }
        result
    }
    pub(crate) fn record_composed_ink(&mut self) { self.record_composed_ink_with(Default::default(), false); }
    pub(crate) fn record_composed_ink_with(&mut self, tips: [layer_core::StrokeInkTip; 2], selection_hardness: bool) {
        if self.finger_tool_borrowing() || self.finger_tool_swapped() || self.interaction.applying_hold || self.has_active_live_slider() { return; }
        let brush_target = (self.state.brush.preset, self.is_erasing());
        let keep = |t, m: StrokeInkMeta| (
            if if selection_hardness { m.selection_field == Some("selection_brush_size") && !m.snap } else { t == Some(brush_target) && !m.is_vector() } { tips[0] } else { Default::default() },
            if !selection_hardness && t == Some(brush_target) && !m.no_linked() { tips[1] } else { Default::default() },
        );
        if let Some((tag, _, rep)) = self.replaying_deferred_stroke.as_mut() {
            if let Some(k) = *tag && let Some(s) = self.live_stroke.filter(|s| s.key == k) { let (t, l) = keep(s.target, s.meta); (rep[0], rep[1]) = (rep[0].merge(t), rep[1].merge(l)); }
            return;
        }
        let Some(idx) = self.contact_samples.iter().rposition(|(_, _, p)| p.is_some_and(|p| p.eligibility != InkEligibility::Excluded)) else { return; };
        let press = self.contact_samples[idx].2.unwrap();
        let Some(mut obs) = press.observed else { return; };
        let mut patch = self.diff_composed_ink(press.target, press.meta, &mut obs);
        let (t, l) = keep(press.target, press.meta);
        (patch.tip, patch.linked, obs.tip, obs.linked) = (patch.tip.merge(t), patch.linked.merge(l), obs.tip.merge(t), obs.linked.merge(l));
        if patch.is_empty() { return; }
        let (key, pending) = { let p = self.contact_samples[idx].2.as_mut().unwrap(); p.observed = Some(obs); p.pending.merge(patch); p.physical.merge(patch); (p.key, p.pending) };
        if let Some(s) = self.live_stroke.as_mut().filter(|s| s.key == key) { s.observed = patch.apply_to(s.observed); }
        if self.live_stroke.is_some_and(|s| s.key == key && s.meta.vector == Some(VectorInk::Line) && !s.meta.filter_patch(patch).is_empty()) { self.restart_vector_line_hold(); }
        self.contact_samples[idx].2.as_mut().unwrap().held_dirty = !self.push_held_ink(key, pending);
    }
    fn flush_deferred_held_ink(&mut self) {
        let Some(key) = self.live_stroke.filter(|s| s.meta.timed && s.delivered_key.is_some()).map(|s| s.key) else { return; };
        let Some(idx) = self.contact_samples.iter().position(|(c, _, p)| *c == key.0 && p.is_some_and(|p| p.key == key && p.held_dirty)) else { return; };
        let pending = self.contact_samples[idx].2.unwrap().pending;
        if self.push_held_ink(key, pending) { self.contact_samples[idx].2.as_mut().unwrap().held_dirty = false; }
    }
    pub(crate) fn take_pending_press_ink(&mut self, device_id: u64, key: Option<(u64, u64)>) -> Option<InkPatch> {
        let (_, _, Some(press)) = self.contact_samples.iter_mut().find(|(c, _, p)| *c == device_id && key.is_none_or(|k| p.is_some_and(|p| p.key == k)))? else { return None; };
        let pending = std::mem::take(&mut press.pending);
        press.held_dirty = false;
        (!pending.is_empty()).then_some(pending)
    }
    pub(crate) fn effective_stroke_ink(&self, device_id: u64, patch: Option<InkPatch>) -> Option<layer_core::StrokeInk> {
        let s = self.live_stroke.filter(|s| s.key.0 == device_id)?;
        let mut merged = s.ordered_patch;
        if let Some(p) = patch { merged.merge(s.meta.filter_patch(p)); }
        Some(merged.apply_to(s.effective))
    }
    fn open_press(&self) -> Option<StrokeBinding> {
        (!self.finger_tool_swapped()).then(|| self.contact_samples.iter().rev().find_map(|(_, _, p)| p.filter(|p| p.eligibility != InkEligibility::Excluded))).flatten()
    }
    pub(crate) fn working_write(&self, id: Option<&str>, preset: u32, erasing: bool) -> WorkingWrite {
        let place = id.map(|id| self.live_brush_setting_place(id, preset, erasing));
        if place == Some(None) || self.finger_tool_swapped() {
            return WorkingWrite::Ordinary;
        }
        let accepts = |meta: StrokeInkMeta| place.flatten().is_none_or(|p| meta.accepts_place(p));
        if let Some((tag, _, _)) = self.replaying_deferred_stroke {
            return match tag {
                None => WorkingWrite::Ordinary,
                Some(k) if self.live_stroke.is_some_and(|s| s.key == k && s.target == Some((preset, erasing)) && accepts(s.meta)) => WorkingWrite::Feeds,
                Some(_) => WorkingWrite::SettingsOnly,
            };
        }
        if self.contact_samples.iter().any(|(_, _, p)| p.is_some_and(|p| p.eligibility != InkEligibility::Excluded && p.target == Some((preset, erasing)) && accepts(p.meta))) {
            WorkingWrite::Feeds
        } else {
            WorkingWrite::Ordinary
        }
    }
    fn record_contact_sample(&mut self, event: &PenEvent) -> Option<usize> {
        if !real(event) { return None; }
        match event.phase {
            PenPhase::Down => {
                self.clear_contact_samples(event.device_id);
                self.contact_samples.push((event.device_id, 1, None));
                Some(1)
            }
            PenPhase::Move => {
                if let Some((_, count, _)) = self.contact_samples.iter_mut().find(|(contact, _, _)| *contact == event.device_id) {
                    *count += 1;
                    Some(*count)
                } else {
                    self.contact_samples.push((event.device_id, 1, None));
                    Some(1)
                }
            }
            PenPhase::Up => {
                let count = self.contact_samples.iter().position(|(contact, _, _)| *contact == event.device_id)
                    .map_or(1, |index| self.contact_samples.swap_remove(index).1 + 1);
                Some(count)
            }
            PenPhase::Cancel => {
                self.clear_contact_samples(event.device_id);
                None
            }
            PenPhase::Hover => None,
        }
    }
    fn finish_over_limit_held_contact(&mut self, event: PenEvent, ink: Option<InkPatch>) {
        let id = event.device_id;
        self.clear_contact_samples(id);
        if !matches!(event.phase, PenPhase::Up | PenPhase::Cancel) {
            self.discarded_contacts.push(id);
        }
        if let Some(pos) = self.deferred_edits.iter().rposition(|edit| {
            matches!(&edit.input, EditInput::Pen { event: queued, .. } if queued.device_id == id && real(queued))
        }) {
            if let EditInput::Pen { event: queued, .. } = &mut self.deferred_edits[pos].input {
                if queued.phase == PenPhase::Move {
                    queued.phase = PenPhase::Up;
                    let boundary = self.advance_contact_boundary(pos + 1, id);
                    if boundary > pos + 1 { let up = self.deferred_edits.remove(pos).unwrap(); self.deferred_edits.insert(boundary - 1, up); }
                    self.raise_message_notice(MessageId::COMMON_STROKE_INPUT_LIMIT);
                    return;
                }
                if queued.phase == PenPhase::Down {
                    self.retire_contact_at(pos, false);
                    self.raise_message_notice(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT);
                    return;
                }
            }
        } else if self.pen_contact || (self.live_pen_device == Some(id) && self.live_pen_contact()) {
            let position = self.contact_end(&event);
            self.defer_edit(self.pen_edit_with(PenEvent { phase: PenPhase::Up, ..event }, None, ink));
            if let Some(position) = position.filter(|position| *position + 1 < self.deferred_edits.len()) {
                let edit = self.deferred_edits.pop_back().unwrap();
                self.deferred_edits.insert(position, edit);
            }
            self.raise_message_notice(MessageId::COMMON_STROKE_INPUT_LIMIT);
            return;
        }
        self.raise_message_notice(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT);
    }
    fn defer_pen_with(&mut self, event: PenEvent, sample_count: Option<usize>, start: Option<Box<CapturedPenStart>>, ink: Option<InkPatch>) {
        if event.flags.contains(layer_engine::SampleFlags::PREDICTED) { return; }
        if event.phase == PenPhase::Cancel && real(&event)
            && let Some(index) = self.held_contact(event.device_id) {
            self.retire_contact_at(index, false);
            return;
        }
        if !real(&event) {
            if self.deferred_pen_count >= HELD_QUEUE_LIMIT { return; }
        } else if starts_contact(&event) {
            if self.deferred_pen_count + 2 > HELD_QUEUE_LIMIT {
                self.clear_contact_samples(event.device_id);
                self.discarded_contacts.push(event.device_id);
                self.raise_message_notice(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT);
                return;
            }
        } else if sample_count.is_some_and(|count| count > HELD_SAMPLES)
            || self.deferred_pen_count >= HELD_QUEUE_LIMIT
        {
            self.finish_over_limit_held_contact(event, ink);
            return;
        }
        let holding = self.holding_input();
        let contact_end = self.contact_end(&event);
        self.defer_edit(self.pen_edit_with(event, start, ink));
        if let Some(position) = contact_end.filter(|position| *position + 1 < self.deferred_edits.len()) {
            let edit = self.deferred_edits.pop_back().unwrap();
            self.deferred_edits.insert(position, edit);
        }
        if holding != self.holding_input() { self.refresh_commands(); }
    }
    pub(super) fn admit_pen(&mut self, event: PenEvent) {
        if let Some(index) = self.discarded_contacts.iter().position(|id| *id == event.device_id) {
            if real(&event) && matches!(event.phase, PenPhase::Down | PenPhase::Up | PenPhase::Cancel) {
                self.discarded_contacts.swap_remove(index);
            }
            if event.phase != PenPhase::Down || !real(&event) { return; }
        }
        if starts_contact(&event) && (self.state.document_file.close_ready || self.edge_apply_pending()) {
            self.discarded_contacts.push(event.device_id);
            return;
        }
        if self.deferred_edits.is_empty() { self.finger_tool_begin(&event); self.settle_front_eraser_end(&event, None, false); }
        let starts = starts_contact(&event);
        let immediate = starts && self.deferred_edits.is_empty() && self.queued_brush_inputs().next().is_none()
            && !self.finger_tool_pending(&event) && !self.has_held_edit()
            && !(self.eyedropper.picking.finishing && !self.eyedropper.editor && self.eyedropper.calibration.is_none());
        let mut start = (starts && !immediate).then(|| Box::new(self.capture_pen_start(&event)));
        if starts && self.deferred_edits.is_empty() && let Some(message) = self.contact_failure_for(&event, start.as_deref()) {
            self.discarded_contacts.push(event.device_id);
            self.raise_message_notice(message);
            return;
        }
        let ink = (real(&event) && matches!(event.phase, PenPhase::Move | PenPhase::Up))
            .then(|| self.take_pending_press_ink(event.device_id, None)).flatten();
        let sample_count = self.record_contact_sample(&event);
        let held = starts
            && (start.as_deref().is_some_and(|s| s.resolved.is_none()) || !self.contact_paint_ready_for(&event, start.as_deref()));
        if held && start.is_none() { start = Some(Box::new(self.capture_pen_start(&event))); }
        if starts { self.bind_press_at_down(&event, start.as_deref(), false); }
        if held && self.deferred_edits.is_empty() && self.contact_assets_status(&event, start.as_deref()).0 {
            self.papers.held_asset_wait = self.frame_clock.map(|(now, _)| (contact_key(&event), now));
        }
        if !held && self.deferred_edits.is_empty() {
            match self.region_tap_capture(&event) {
                Ok(Some(capture)) => {
                    let start = start.or_else(|| starts.then(|| Box::new(self.capture_pen_start(&event))));
                    self.defer_captured(self.pen_edit_with(event, start, ink), Some((capture, Some(self.layer_interaction.tool))), control_offers::EditPlaces::NONE, None);
                    if starts { self.sync_stroke_pinned_masks(); }
                    self.refresh_commands();
                    return;
                }
                Ok(None) => {}
                Err(cause) => { self.notify(cause); return; }
            }
        }
        if !held && (self.deferred_edits.is_empty() || self.contact_end(&event) == Some(0)) {
            if let Err(event) = self.pen_ready(event, &mut start, ink, true) {
                let start = start.or_else(|| starts.then(|| Box::new(self.capture_pen_start(&event))));
                if starts { self.bind_press_at_down(&event, start.as_deref(), false); }
                self.defer_pen_with(event, sample_count, start, ink);
            }
            if starts { self.sync_stroke_pinned_masks(); }
            return;
        }
        self.defer_pen_with(event, sample_count, start, ink);
        if starts { self.sync_stroke_pinned_masks(); }
    }
    pub(super) fn contact_waits_for_raster_backing(&self, event: &PenEvent) -> bool {
        !event.flags.contains(layer_engine::SampleFlags::CORRECTION)
            && (matches!(event.phase, PenPhase::Down | PenPhase::Up) && self.engine.raster_backing_pending()
                || event.phase==PenPhase::Down && self.fill_waits_for_commit())
    }
    pub(super) fn paper_arrives(&self) -> bool {
        self.papers.pending.as_ref().is_some_and(|pending| pending.image.is_some() || self.state.requests.iter().any(|request| matches!(&request.kind,
            HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Load { id } } if *id == pending.id)))
    }
    pub(super) fn apply_loaded_paper(&mut self) -> u32 {
        if self.rendering_suspended || !self.deferred_edits.is_empty() || !self.canvas_idle() || self.engine.raster_backing_pending() { return 0; }
        let Some(crate::paper_library::PendingPaper { layer, epoch, trial_serial, image: Some(image), .. }) = self.papers.pending.take_if(|pending| pending.image.is_some()) else { return 0 };
        if epoch != self.state.document_file.epoch { return 0; }
        let trial_ok = match trial_serial {
            Some(serial) => self.filter_trial_serial_for(layer) == Some(serial),
            None => !self.is_filter_trial_target(layer),
        };
        if !trial_ok { return 0; }
        if let Err(error) = self.apply_paper_texture(layer, Some(layer_core::TextureSource::Image(image))) {
            self.notify(error);
        }
        if trial_serial.is_some() { regions::SETTINGS_BAR } else { regions::DOCUMENT }
    }
    pub(super) fn finger_stroke_waits(&self) -> bool {
        self.deferred_edits.iter().any(|edit| matches!(&edit.input, EditInput::Pen { event, .. } if event.tool == layer_engine::ToolKind::Finger))
    }
    pub(super) fn retire_finger_contact(&mut self, device_id: u64) -> bool {
        let mut removed_any = false;
        while let Some(index) = self.held_contact(device_id) {
            self.retire_contact_at(index, false);
            removed_any = true;
        }
        let mut removed = 0usize;
        let mut captures = Vec::new();
        self.deferred_edits.retain(|edit| {
            let drop_it = matches!(&edit.input, EditInput::Pen { event, .. }
                if event.tool == layer_engine::ToolKind::Finger && event.device_id == device_id);
            if drop_it {
                removed += 1;
                captures.extend(edit.capture.map(|(capture, _)| capture));
            }
            !drop_it
        });
        for capture in captures { self.engine.cancel_wet_capture(capture); }
        if removed > 0 {
            self.deferred_pen_count = self.deferred_pen_count.saturating_sub(removed);
            self.clear_contact_samples(device_id);
            self.refresh_commands();
            removed_any = true;
        }
        if removed_any { self.sync_stroke_pinned_masks(); }
        removed_any
    }
    pub fn holding_input(&self) -> bool {
        self.deferred_pen_count > 0
    }
    pub(super) fn edge_width_waits(&self) -> bool {
        self.deferred_edits.iter().any(|edit| matches!(&edit.input, EditInput::Action(action)
            if self.deferred_action_preview(action).is_some_and(sets_edge_width)))
    }
    pub fn held_input_waits(&self) -> bool {
        self.holding_input() && !self.deferred_edits_runnable()
    }
    pub(super) fn queued_start_brushes(&self) -> impl Iterator<Item = &layer_core::BrushSnapshot> {
        self.deferred_edits.iter()
            .filter(|edit| !self.deferred_edit_retired(edit))
            .filter_map(|edit| match &edit.input {
                EditInput::Pen { start: Some(s), .. } => s.brush.as_ref()
                    .filter(|b| b.canvas_tool == LayerCanvasTool::Paint && !b.selection_mask)
                    .map(|b| &b.brush),
                _ => None,
            })
    }
    pub(super) fn brush_assets_pending(&self, second_tip: bool) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && self.papers.active_assets_pending(second_tip)
    }
    fn captured_route(&self, event: &PenEvent, start: Option<&CapturedPenStart>) -> Option<PenRoute> {
        if self.finger_tool_pending(event) || self.eraser_end_waits(event) { return None; }
        let mapped = PenEvent { tool: self.eraser_end_tool(event), ..*event };
        let Some(start) = start else { return Some(self.pen_route(&mapped, None)); };
        if let Some(down) = start.resolved.as_ref() { return Some(self.pen_route(&mapped, Some(down))); }
        let bs = start.brush.as_ref()?;
        let route = self.pen_route(&mapped, None);
        if !matches!(route, PenRoute::Paint(_)) || bs.canvas_tool != LayerCanvasTool::Paint || bs.selection_mask { return Some(route); }
        self.paint_target_for(&mapped, None, Some((bs, start.color.as_ref()))).map(PenRoute::Paint)
    }
    fn route_waits_for_brush(&self, route: PenRoute) -> bool {
        matches!(route, PenRoute::Paint(ruler_choosing::RechooseTarget::Paint))
            || (route == PenRoute::SelectionBrush
                && paints_selection_mask(self.layer_interaction.tool, self.selection_masks.target().is_some())
                && self.mask_brush_reason().is_none())
    }
    fn contact_assets_status(&self, event: &PenEvent, start: Option<&CapturedPenStart>) -> (bool, bool) {
        if !self.captured_route(event, start).is_some_and(|r| self.route_waits_for_brush(r)) { return (false, false); }
        let Some(start) = start else {
            let second = self.paints_second_tip(self.contact_stroke_tool(event));
            return (self.brush_assets_pending(second), self.layer_interaction.tool == LayerCanvasTool::Paint && self.papers.active_assets_failed(second));
        };
        let Some(bs) = &start.brush else { return (false, false); };
        if bs.canvas_tool != LayerCanvasTool::Paint || bs.selection_mask { return (false, false); }
        let tool = if self.eraser_end_tool(event) == layer_engine::ToolKind::Eraser || event.flags.contains(layer_engine::SampleFlags::INVERTED) {
            StrokeTool::Eraser
        } else if let Some(color) = &start.color {
            stroke_tool(bs.brush_tool, color)
        } else {
            self.selected_stroke_tool()
        };
        let coverage = self.paints_coverage();
        let second = bs.brush.second_brush_for(tool, coverage).is_some() || bs.brush.second_color_for(tool, coverage).is_some();
        self.brush_asset_status(&bs.brush, second)
    }
    fn brush_for_check<'a>(&'a self, start: Option<&'a CapturedPenStart>) -> &'a layer_core::BrushSnapshot {
        if start.is_some_and(|s| s.brush.as_ref().is_some_and(|b| b.selection_meta.is_some())) {
            return self.engine.brush();
        }
        start.and_then(|s| s.resolved.as_ref().map(|d| d.brush()).or_else(|| s.brush.as_ref().map(|b| &b.brush)))
            .unwrap_or_else(|| self.engine.brush())
    }
    fn front_held_contact(&self) -> Option<(PenEvent, Option<&CapturedPenStart>)> {
        self.deferred_edits.front().and_then(|edit| match &edit.input {
            EditInput::Pen { event, start, .. } if starts_contact(event) && !self.finger_tool_pending(event) => Some((*event, start.as_deref())),
            _ => None,
        })
    }
    fn front_waiting_asset_contact(&self) -> Option<PenEvent> {
        let (event, start) = self.front_held_contact()?;
        self.contact_assets_status(&event, start).0.then_some(event)
    }
    pub(super) fn front_contact_assets_pending(&self) -> bool { self.front_waiting_asset_contact().is_some() }
    fn contact_failure_for(&self, event: &PenEvent, start: Option<&CapturedPenStart>) -> Option<MessageId> {
        let route = self.captured_route(event, start)?;
        if !self.route_waits_for_brush(route) { return None; }
        let engine = &self.engine;
        if engine.backend().brush_unavailable(engine.document(), self.brush_for_check(start), engine.transform_preview().is_some()) {
            Some(MessageId::COMMON_BRUSH_UNAVAILABLE)
        } else if self.contact_assets_status(event, start).1 {
            Some(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED)
        } else {
            None
        }
    }
    fn front_contact_failure(&self) -> Option<MessageId> { self.front_held_contact().and_then(|(e, s)| self.contact_failure_for(&e, s)) }
    pub(super) fn brush_asset_hold_deadline(&self) -> Option<Option<u64>> {
        if self.front_contact_failure().is_some() { return Some(None); }
        let event = self.front_waiting_asset_contact()?;
        Some(self.papers.held_asset_wait.filter(|(key, _)| *key == contact_key(&event)).map(|(_, since)| since.saturating_add(BRUSH_ASSET_HOLD_TIMEOUT_NS)))
    }
    fn retire_front_contact(&mut self, message: MessageId) {
        self.retire_contact_at(0, true);
        self.papers.held_asset_wait = None;
        self.end_unused_finger_tool(false);
        self.raise_message_notice(message);
    }
    pub(super) fn retire_failed_front_contact(&mut self) -> bool {
        let Some(message) = self.front_contact_failure() else { return false };
        self.retire_front_contact(message);
        true
    }
    pub(super) fn poll_brush_asset_hold(&mut self, now_ns: u64) -> u32 {
        self.sync_stroke_pinned_masks();
        if self.retire_failed_front_contact() { return regions::COMMANDS; }
        let Some(event) = self.front_waiting_asset_contact() else { self.papers.held_asset_wait = None; return 0; };
        let key = contact_key(&event);
        let since = match self.papers.held_asset_wait {
            Some((waiting, since)) if waiting == key => since,
            _ => { self.papers.held_asset_wait = Some((key, now_ns)); now_ns }
        };
        if now_ns.saturating_sub(since) >= BRUSH_ASSET_HOLD_TIMEOUT_NS {
            self.retire_front_contact(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED);
            return regions::COMMANDS;
        }
        0
    }
    pub fn paint_ready(&self) -> bool {
        !self.brush_assets_pending(self.paints_second_tip(self.selected_stroke_tool()))
            && self.engine.backend().paint_ready(self.engine.document(), self.engine.brush(), self.engine.transform_preview().is_some())
    }
    fn contact_paint_ready_for(&self, event: &PenEvent, start: Option<&CapturedPenStart>) -> bool {
        !self.engine.live_edit_settle_pending() && !self.finger_tool_waits(event) && !self.contact_assets_status(event, start).0
            && self.captured_route(event, start).is_some_and(|r| !self.route_waits_for_brush(r)
                || self.engine.backend().paint_ready(self.engine.document(), self.brush_for_check(start), self.engine.transform_preview().is_some()))
    }
    pub(super) fn brush_unavailable(&self) -> bool {
        let engine = &self.engine;
        engine.backend().brush_unavailable(engine.document(), engine.brush(), engine.transform_preview().is_some())
    }
    pub(super) fn contact_waits_for_brush_images(&self, id: u64) -> bool {
        let Some(index) = self.held_contact(id) else { return false; };
        match &self.deferred_edits[index].input {
            EditInput::Pen { event, start, .. } => self.captured_route(event, start.as_deref()).is_none() || self.contact_assets_status(event, start.as_deref()).0,
            EditInput::Action(_) => false,
        }
    }
    fn held_contact(&self, id: u64) -> Option<usize> {
        let index = self.deferred_edits.iter().rposition(|edit| matches!(&edit.input, EditInput::Pen { event, .. } if starts_contact(event) && event.device_id == id))?;
        let ended = self.deferred_edits.iter().skip(index + 1).any(|edit| matches!(&edit.input, EditInput::Pen { event, .. }
            if event.device_id == id && real(event) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel)));
        (!ended).then_some(index)
    }
    fn contact_boundary_key(&self, device_id: u64, up_to: usize) -> Option<(u64, u64)> {
        self.deferred_edits.iter().take(up_to).rev().find_map(|edit| match &edit.input {
            EditInput::Pen { event, .. } if event.device_id == device_id && starts_contact(event) => Some(contact_key(event)),
            _ => None,
        }).or_else(|| self.live_stroke.filter(|s| s.key.0 == device_id).map(|s| s.key))
    }
    fn advance_contact_boundary(&self, mut pos: usize, device_id: u64) -> usize {
        if !self.deferred_edits.get(pos).is_some_and(|e| matches!(e.input, EditInput::Action(_)) && e.stroke.is_some_and(|k| k.0 == device_id)) {
            return pos;
        }
        let Some(key) = self.contact_samples.iter().find_map(|(c, _, p)| (*c == device_id).then_some(p.map(|p| p.key)).flatten())
            .or_else(|| self.contact_boundary_key(device_id, pos)) else { return pos; };
        while self.deferred_edits.get(pos).is_some_and(|e| matches!(e.input, EditInput::Action(_)) && e.stroke == Some(key)) { pos += 1; }
        pos
    }
    fn contact_end(&self, event: &PenEvent) -> Option<usize> {
        if starts_contact(event) { return None; }
        let correction = event.flags.contains(layer_engine::SampleFlags::CORRECTION);
        if let Some(pos) = self.deferred_edits.iter().rposition(|edit| matches!(&edit.input, EditInput::Pen { event: queued, .. } if queued.device_id == event.device_id)) {
            let EditInput::Pen { event: last, .. } = &self.deferred_edits[pos].input else { unreachable!() };
            if !(real(last) && matches!(last.phase, PenPhase::Up | PenPhase::Cancel)) {
                return Some(if correction { pos + 1 } else { self.advance_contact_boundary(pos + 1, event.device_id) });
            }
            if correction && self.held_contact(event.device_id).is_none() { return Some(pos + 1); }
            return None;
        }
        (self.pen_contact || (self.live_pen_device == Some(event.device_id) && self.live_pen_contact()) || correction)
            .then(|| if correction { 0 } else { self.advance_contact_boundary(0, event.device_id) })
    }
    fn finish_retired_contact(&mut self, device_id: u64, retired: RetiredContact, track_discard: bool, spend_undo: bool) {
        self.deferred_pen_count = self.deferred_pen_count.saturating_sub(retired.removed);
        if !retired.ended {
            self.clear_contact_samples(device_id);
            if track_discard {
                self.discarded_contacts.push(device_id);
            }
        }
        for capture in retired.captures {
            self.engine.cancel_wet_capture(capture);
        }
        if spend_undo {
            self.spend_undo_from(retired.end_kept, 0);
        }
        self.sync_stroke_pinned_masks();
        self.refresh_commands();
    }
    fn retire_contact_at(&mut self, index: usize, track_discard: bool) {
        let EditInput::Pen { event, .. } = &self.deferred_edits[index].input else { return };
        let device_id = event.device_id;
        let retired = remove_contact(&mut self.deferred_edits, index, device_id, false);
        self.finish_retired_contact(device_id, retired, track_discard, true);
    }
    pub(super) fn deferred_contact(&self) -> Option<bool> {
        self.deferred_edits.iter().rev().find_map(|edit| match edit.input {
            EditInput::Pen { event, .. } if !event.flags.contains(layer_engine::SampleFlags::PREDICTED)
                && !event.flags.contains(layer_engine::SampleFlags::CORRECTION) => match event.phase {
                    PenPhase::Down => Some(true),
                    PenPhase::Up | PenPhase::Cancel => Some(false),
                    _ => None,
                },
            _ => None,
        })
    }
    pub fn file_drop_pending(&self, id: u32) -> bool {
        self.state.requests.iter().any(|request| request.id == id)
            || self.deferred_edits.iter().any(|edit| matches!(&edit.input, EditInput::Action(UiAction::FileDrop { id: pending, .. }) if *pending == id))
    }
    pub(super) fn mode_apply_pending(&self) -> bool {
        self.applying_mode()
            || self.deferred_edits.iter().any(|edit| matches!(&edit.input, EditInput::Action(action)
                if self.deferred_action_preview(action).and_then(mode_command) == Some(CommandId::ApplyTransform)))
    }
    pub(super) fn queued_edge_apply(&self) -> Option<usize> {
        let mut open = self.refining_edge();
        self.deferred_edits.iter().position(|edit| {
            let command = self.deferred_command(edit);
            open |= command == Some(CommandId::RefineEdge);
            open && command == Some(CommandId::ApplyTransform)
        })
    }
    pub(super) fn discard_mode_actions(&mut self) {
        self.discard_deferred_from(0);
    }
    pub(super) fn discard_deferred_from(&mut self, start: usize) {
        for edit in self.deferred_edits.split_off(start) {
            if let EditInput::Pen { event, .. } = &edit.input {
                self.deferred_pen_count = self.deferred_pen_count.saturating_sub(1);
                if starts_contact(event) { for (_, _, p) in &mut self.contact_samples { if p.is_some_and(|b| b.key == contact_key(event)) { *p = None; } } }
            }
            self.release_deferred(&edit);
        }
        if start == 0 { self.contact_samples.clear(); }
        self.sync_stroke_pinned_masks();
    }
    pub(super) fn has_pending_preview_input(&self) -> bool {
        self.deferred_edits.iter().any(|edit| {
            !self.deferred_edit_retired(edit)
                && match &edit.input {
                    EditInput::Pen { .. } => true,
                    EditInput::Action(action) => self.deferred_action_preview(action).is_some_and(|a| {
                        let a = a.unscoped();
                        configures_transform(a)
                            || matches!(a, UiAction::TransformReference { .. } | UiAction::ToolSettingContact { .. } | UiAction::SetToolSetting { .. } | UiAction::ResetToolSetting { .. })
                            || mode_command(a).is_some()
                    }),
                }
        })
    }
    fn deferrable(&self, action: &UiAction) -> bool {
        if let Some(cmd @ (CommandId::Undo | CommandId::Redo)) = self.deferred_action_preview(action).and_then(mode_command)
            && !self.edge_history_waits()
            && self.local_transform_history(cmd == CommandId::Redo).is_some()
        {
            return false;
        }
        if let Some(cmd @ (CommandId::Undo | CommandId::Redo)) = mode_command(action)
            && (self.brush_op_pending_here() || self.library_step(cmd == CommandId::Redo).is_some()) { return false; }
        let action = action.unscoped();
        if self.mode_apply_pending() && matches!(mode_command(action), Some(CommandId::CancelTransform | CommandId::ResetTransform | CommandId::Undo)) { return false; }
        if self.refining_edge() && mode_command(action) == Some(CommandId::CancelTransform) { return false; }
        if self.edge_apply_pending() && (sets_edge_width(action) || mode_command(action) == Some(CommandId::ApplyTransform)) { return false; }
        let configures_brush = configures_brush(action)
            || matches!(action, UiAction::Invoke { command } if vector_eraser(*command).is_some());
        let detaches_live = self.engine.live_edit_settle_pending()
            && detaches_live_edit(action, self.edit_last_stroke.enabled);
        let waits_workspace = matches!(
            action,
            UiAction::WorkspaceManager { command }
                if self.managed_workspace.as_ref().is_some_and(|w| w.waits_for_idle(command))
        );
        !(self.rendering_suspended || self.workspace_read_only() || self.workspace_transition
            || (self.deferred_contact().unwrap_or(self.pen_contact) && !configures_brush
                && !(self.deferred_contact() == Some(true) && held_actions::selects_tool(action))
                && !edits_layers(action))
            || self.state.document_file.close_ready
            || matches!(action, UiAction::Invoke { command } if Self::command_without_document(*command) || NAVIGATOR_COMMANDS.contains(command) || matches!(command, CommandId::FitCanvas | CommandId::ActualPixels | CommandId::EditLastStroke))
            || !(configures_brush || sets_edge_width(action) || held_actions::selects_tool(action) || detaches_live || waits_workspace || matches!(action, UiAction::Invoke { .. } | UiAction::FileDrop { .. } | UiAction::Selection { .. }
                | UiAction::Layer { .. } | UiAction::SelectLayer { .. }
                | UiAction::SetLayerVisibility { .. } | UiAction::SetLayerOpacity { .. }
                | UiAction::Effect { .. } | UiAction::FilterPicker { .. }
                | UiAction::CanvasSize { .. } | UiAction::ImageSize { .. }
                | UiAction::FrequencySeparation { .. } | UiAction::SimplifyPaths { .. } | UiAction::TextShape { .. } | UiAction::ChooseSnappedShape { .. } | UiAction::Ruler { .. } | UiAction::Tonal { .. }
                | UiAction::TransformReference { .. })))
            && !(self.deferred_edits.is_empty() && configures_brush && !detaches_live && !self.fill_waits_for_commit())
    }
    pub(super) fn waiting_undo_steps(&self) -> (usize, usize) {
        let publishing = self.painted_selections.busy() || self.region_tools.publishing_edit();
        (usize::from(self.engine.stamp_display_chain().1.is_some()), usize::from(publishing || self.engine.has_pending_stroke()))
    }
    pub(super) fn provisional_history_state(&self) -> (bool, bool, layer_render::StampDisplay) {
        let (recent, pending) = self.engine.stamp_display_chain();
        let tracked = pending.or(recent);
        let publishing = self.painted_selections.busy() || self.region_tools.publishing_edit();
        let (pending_count, extra_undo) = self.waiting_undo_steps();
        let base_undo = self
            .engine
            .undo_len()
            .saturating_add(pending_count)
            .saturating_add(extra_undo);
        let base_redo = if pending_count > 0 || extra_undo > 0 {
            0
        } else {
            self.engine.redo_len()
        };
        let mut undo_depth = base_undo;
        let mut redo_depth = base_redo;
        let mut done = vec![tracked];
        done.extend((extra_undo > 0).then_some(None));
        let mut undone = Vec::new();
        let mut predictable = !publishing;
        let mut unsure_undo = false;

        for edit in &self.deferred_edits {
            if self.deferred_edit_retired(edit) {
                continue;
            }
            match &edit.input {
                EditInput::Action(UiAction::Invoke { command: CommandId::Undo }) => {
                    predictable &= undo_depth != self.engine.undo_len() || !self.library_step_at_drawn_state();
                    unsure_undo |= !predictable;
                    if predictable && undo_depth > 0 {
                        undo_depth -= 1;
                        redo_depth += 1;
                        undone.push(done.pop().flatten());
                    }
                }
                EditInput::Action(UiAction::Invoke { command: CommandId::Redo }) if predictable => {
                    if redo_depth > 0 {
                        undo_depth += 1;
                        redo_depth -= 1;
                        done.push(undone.pop().flatten());
                    }
                }
                EditInput::Pen { event, .. } if predictable && self.layer_interaction.tool == LayerCanvasTool::Paint => {
                    if real(event) && event.phase == PenPhase::Up {
                        undo_depth += 1;
                        redo_depth = 0;
                        done.push(None);
                        undone.clear();
                    }
                }
                _ => predictable = false,
            }
        }

        let hidden = if done.contains(&tracked) { pending.filter(|_| unsure_undo) } else { tracked };
        if !predictable {
            return (base_undo > 0, base_redo > 0, layer_render::StampDisplay { hidden });
        }
        (
            undo_depth > 0,
            redo_depth > 0,
            layer_render::StampDisplay { hidden },
        )
    }

    pub(super) fn sync_stamp_display(&mut self) {
        let (_, _, display) = self.provisional_history_state();
        self.engine.set_stamp_display(display);
    }

    fn selects_paint_layer(&self, action: &UiAction) -> bool {
        if self.selection_masks.quick()
            || self.selection_masks.target().is_some()
            || self.operation.active()
            || self.objects.placing()
            || self.trying()
            || self.typing.open()
            || self.engine.document().working.inspect_mask.is_some()
        {
            return false;
        }
        let id = match action.unscoped() {
            UiAction::SelectLayer { id }
            | UiAction::Layer {
                action:
                    LayerAction::Select { id, mask: false }
                    | LayerAction::SelectContent { id }
                    | LayerAction::SelectRow {
                        id,
                        extend: false,
                        toggle: false,
                    },
            } => *id,
            UiAction::Layer {
                action: LayerAction::SelectAdjacent { above },
            } => {
                let Some(id) = self.adjacent_layer_row(*above) else {
                    return false;
                };
                id
            }
            _ => return false,
        };
        let Ok(handle) = occurrence_handle(id) else {
            return false;
        };
        let doc = self.engine.document();
        let scene = doc.scene();
        scene
            .occurrence(handle)
            .is_some_and(|o| o.kind() == LayerKind::Paint)
            && matches!(scene.source_target(handle), Some(SourceTarget::Paint(_)))
            && !layer_core::paper::is_paper_layer(scene, handle)
            && !self.layer_interaction.hidden_by_group(doc, handle)
    }

    fn action_passes_raster_backing(&self, action: &UiAction) -> bool {
        let action = action.unscoped();
        held_actions::selects_tool(action)
            || configures_brush(action)
            || (self.files.pending.is_none()
                && !self.region_tools.publishing_edit()
                && (configures_transform(action)
                    || (self.selects_paint_layer(action)
                        && self.engine.settled_stamp_copy_pending())))
    }

    fn contact_passes_stamp_copy(
        &self,
        event: &PenEvent,
        start: Option<&CapturedPenStart>,
    ) -> bool {
        if self.files.pending.is_some()
            || self.file_boundary_pending()
            || self.region_tools.publishing_edit()
            || self.fill_waits_for_commit()
            || self.finger_tool_pending(event)
        {
            return false;
        }
        if starts_contact(event) {
            if start.is_some_and(|s| s.resolved.is_none()) {
                return false;
            }
            let resolved = start.and_then(|s| s.resolved.as_ref());
            if !self.engine.settled_stamp_copy_open()
                || !self.contact_paints_current_layer(event, resolved)
                || !self.engine.down_uses_stamp_storage_for(event, resolved)
            {
                return false;
            }
            return self.engine.settled_stamp_copy_pending();
        }
        matches!(event.phase, PenPhase::Move | PenPhase::Cancel)
            && self.pen_contact
            && self.live_pen_device == Some(event.device_id)
            && self.contact_paints_current_layer(event, None)
    }

    fn edits_pending(&self, action: &UiAction) -> bool {
        let brush_replay = self.replaying_brush_input()
            && (configures_brush(action.unscoped()) || held_actions::selects_tool(action.unscoped()));
        (!brush_replay && !self.deferred_edits.is_empty()) || self.live_edits_pending(action)
    }
    fn live_edits_pending(&self, action: &UiAction) -> bool {
        let action = action.unscoped();
        let history = matches!(action, UiAction::Invoke { command: CommandId::Undo | CommandId::Redo });
        let workspace = matches!(action, UiAction::WorkspaceManager { .. });
        let applying = self.applying_mode() && self.applies_open_mode(action);
        applying || self.fill_waits_for_commit() || self.painting_selection()
            || (self.pen_contact && edits_layers(action))
            || ((history || workspace) && (self.region_tools.publishing_edit() || self.files.pending.is_some()))
            || (workspace && self.stroke_lifecycle() == StrokeLifecycle::Committing)
            || (self.engine.raster_backing_pending() && !self.action_passes_raster_backing(action))
            || ((self.engine.has_pending_stroke() || self.engine.has_active_stroke())
                && !held_actions::selects_tool(action) && !configures_brush(action))
            || (history && self.engine.history_waits_for_wet())
            || (self.engine.live_edit_settle_pending() && detaches_live_edit(action, self.edit_last_stroke.enabled))
            || (self.file_boundary_pending() && !held_actions::selects_tool(action) && !configures_brush(action))
    }
    pub(super) fn live_defers(&self, action: &UiAction) -> bool { self.deferrable(action) && self.live_edits_pending(action) }
    pub fn defers(&self, action: &UiAction) -> bool {
        if let UiAction::Control { input } = action {
            return self
                .preview_control_action(input)
                .is_some_and(|preview| self.deferrable(preview) && self.edits_pending(preview));
        }
        self.deferrable(action) && self.edits_pending(action)
    }
    pub(crate) fn live_queued_actions_with_places(&self) -> impl Iterator<Item = (&UiAction, control_offers::EditPlaces)> {
        self.deferred_edits.iter()
            .filter(|edit| !self.deferred_edit_retired(edit))
            .filter_map(|edit| match &edit.input { EditInput::Action(action) => Some((action, edit.places)), EditInput::Pen { .. } => None })
            .chain(self.queued_brush_actions_with_places())
    }
    pub(crate) fn live_queued_actions(&self) -> impl Iterator<Item = &UiAction> {
        self.live_queued_actions_with_places().map(|(action, _)| action)
    }
    pub(crate) fn has_deferred_contact(&self, id: ContactId) -> bool {
        self.deferred_edits.iter().any(|edit| !self.deferred_edit_retired(edit)
            && matches!(&edit.input, EditInput::Action(action) if Self::action_contact(action).and_then(|(cid, _)| cid) == Some(id)))
    }
    pub(crate) fn has_queued_brush_contact(&self, id: ContactId) -> bool {
        self.queued_brush_actions().any(|action| Self::action_contact(action).and_then(|(cid, _)| cid) == Some(id))
    }
    pub(crate) fn action_contact_key(action: &UiAction) -> Option<(ContactKey, control_offers::EditContactPhase)> {
        let (id, phase) = Self::action_contact(action)?;
        if let Some(cid) = id { return Some((ContactKey::Tagged(cid), phase)); }
        let key = match action.unscoped() {
            UiAction::ToolSettingContact { id, .. } => ContactKey::Setting(id.clone()),
            UiAction::Bubble { action: crate::BubbleAction::Ring { id, .. } } => ContactKey::Ring(*id),
            UiAction::Bubble { action: crate::BubbleAction::Wheel { id, .. } } => ContactKey::Wheel(*id),
            UiAction::Bubble { action: crate::BubbleAction::Intensity { id, .. } } => ContactKey::Intensity(*id),
            UiAction::CurveEditor { target, .. } => ContactKey::Curve(target.clone()),
            UiAction::Effect { .. } => ContactKey::Effect,
            UiAction::ColorContact { .. } | UiAction::ScopedColorContact { .. } => ContactKey::Color,
            _ => return None,
        };
        Some((key, phase))
    }
    pub(crate) fn contact_key_ended(&self, key: &ContactKey) -> bool {
        let mut last = None;
        for action in self.live_queued_actions() {
            if let Some((k, p @ (control_offers::EditContactPhase::Down | control_offers::EditContactPhase::End))) = Self::action_contact_key(action) && &k == key { last = Some(p); }
        }
        last == Some(control_offers::EditContactPhase::End)
    }
    pub(crate) fn deferred_contact_ended(&self, id: ContactId) -> bool {
        self.contact_key_ended(&ContactKey::Tagged(id))
    }
    pub(crate) fn open_queued_downs(&self) -> Vec<(&UiAction, Option<ContactId>, control_offers::EditPlaces)> {
        let mut open = Vec::new();
        for (action, places) in self.live_queued_actions_with_places() {
            let Some((k, phase)) = Self::action_contact_key(action) else { continue; };
            match phase {
                control_offers::EditContactPhase::Down => open.push((k, action, Self::action_contact(action).and_then(|(id, _)| id), places)),
                control_offers::EditContactPhase::End => open.retain(|(ek, _, _, _)| *ek != k),
                control_offers::EditContactPhase::Move => {}
            }
        }
        open.into_iter().map(|(_, action, id, places)| (action, id, places)).collect()
    }
    pub(crate) fn queued_edit_places(&self, ignore_id: Option<ContactId>) -> control_offers::EditPlaces {
        self.open_queued_downs().into_iter()
            .filter(|(_, id, _)| !(ignore_id.is_some() && *id == ignore_id))
            .fold(control_offers::EditPlaces::NONE, |acc, (_, _, places)| acc.union(places))
    }
    pub(crate) fn deferred_stroke_tag(&self, original: &UiAction, preview: Option<&UiAction>, places: control_offers::EditPlaces) -> Option<(u64, u64)> {
        let press = self.open_press()?;
        let key = press.key;
        if self.typing.open() || self.restyling_vector_paths().is_some() { return None; }
        let mask = !self.refining_edge() && (self.selection_masks.target().is_some() || press.meta.selection_mask);
        let ok_place = |p: control_offers::EditPlaces| press.meta.accepts_place(p) && (p.is_live_brush() || (!mask && p == control_offers::EditPlaces::COLOR));
        if let Some((ck, phase)) = Self::action_contact_key(original) && phase != control_offers::EditContactPhase::Down {
            if let UiAction::Bubble { action: BubbleAction::AfterCancel { then, .. } } = original.unscoped()
                && held_actions::selects_tool(&UiAction::Bubble { action: (**then).clone() }) { return None; }
            let (down_places, owner_ok) = self.live_queued_actions_with_places()
                .filter(|(a, _)| Self::action_contact_key(a) == Some((ck.clone(), control_offers::EditContactPhase::Down)))
                .last().map(|(_, p)| (p, true))
                .or_else(|| self.held_edits().into_iter().find_map(|h| match &ck {
                ContactKey::Tagged(id) => h.id == Some(*id),
                ContactKey::Setting(name) => self.setting_of(&h).is_some_and(|s| s.setting_id == *name),
                ContactKey::Ring(bid) => matches!(h.owner, control_offers::Owner::Ring(_)) && h.id.is_none()
                    && self.setting_of(&h).and_then(|s| s.ring.as_ref()).is_some_and(|r| r.bubble == *bid),
                ContactKey::Wheel(bid) | ContactKey::Intensity(bid) => h.owner == control_offers::Owner::Wheel && self.color_history.bubble_id() == Some(*bid),
                ContactKey::Color => matches!(h.owner, control_offers::Owner::Color | control_offers::Owner::Wheel),
                ContactKey::Curve(_) | ContactKey::Effect => false,
            }.then(|| (h.places, !mask || self.setting_of(&h).is_some_and(|s| matches!(&s.kind, control_offers::SettingEditKind::Brush(b) if !b.figure_outline && press.target.is_none_or(|t| t == (b.preset, b.erasing))))))))?;
            return (ok_place(down_places) && owner_ok).then_some(key);
        }
        let preview = preview?;
        if mask {
            return (ok_place(places) && self.action_setting(preview.unscoped()).flatten().is_some_and(|id| self.setting_route(id) == crate::session::SettingRoute::Brush)).then_some(key);
        }
        match preview.unscoped() {
            UiAction::Invoke { command: CommandId::ResetMaskColors | CommandId::SwapMaskColors } => None,
            UiAction::ScopedColorContact { scope, .. } if !scope.matches(self.color_edit_context()) => None,
            UiAction::ColorEdit { context, .. } if context.mask.is_some() => None,
            _ => ok_place(places).then_some(key),
        }
    }
    pub(crate) fn defer_control_tail(&mut self, original: UiAction) {
        let stroke = self.deferred_stroke_tag(&original, None, control_offers::EditPlaces::NONE);
        self.defer_captured(EditInput::Action(original), None, control_offers::EditPlaces::NONE, stroke);
        self.sync_stamp_display();
        self.refresh_commands();
    }
    pub(crate) fn defer_control_action(&mut self, original: &UiAction, preview: &UiAction, places: control_offers::EditPlaces) -> bool {
        if held_actions::selects_tool(preview) { self.cancel_held_taps(); }
        if !self.deferrable(preview) { return false; }
        if !configures_brush(preview) { self.cancel_selection_contact(); }
        let pending = self.edits_pending(preview);
        if pending
            && (self.painting_selection() || (self.deferred_pen_count > 0 && self.paints_selection()))
            && mode_command(preview) == Some(CommandId::Redo)
            && !self.command_flags(CommandId::Redo).0
        {
            return true;
        }
        let capture = match if pending { Ok(None) } else { self.action_capture(preview) } {
            Ok(capture) => capture,
            Err(cause) => { self.notify(cause); return true; }
        };
        if !pending && capture.is_none() { return false; }
        if let Some((Some(id), control_offers::EditContactPhase::Down)) = Self::action_contact(original) {
            self.controls.record_contact(id);
        }
        let stroke = self.deferred_stroke_tag(original, Some(preview), places);
        let stored = match Self::action_contact(original) {
            Some((_, control_offers::EditContactPhase::Move | control_offers::EditContactPhase::End)) => control_offers::EditPlaces::NONE,
            _ => places,
        };
        self.defer_captured(EditInput::Action(original.clone()), capture.map(|capture| (capture, None)), stored, stroke);
        self.sync_stamp_display();
        self.refresh_commands();
        true
    }
    pub(super) fn defer_document_action(&mut self, action: &UiAction) -> bool {
        self.defer_control_action(action, action, control_offers::EditPlaces::NONE)
    }
    pub(super) fn defer_document_action_with(&mut self, action: &UiAction, places: control_offers::EditPlaces) -> bool {
        self.defer_control_action(action, action, places)
    }
    fn action_capture(&mut self, action: &UiAction) -> Result<Option<layer_engine::WetCapture>, String> {
        if let Some(command @ (CommandId::Undo | CommandId::Redo)) = mode_command(action) {
            let targets = self.engine.history_handoff(command == CommandId::Redo);
            return if targets.is_empty() { Ok(None) } else { self.handoff_for(Some(&targets), &[]) };
        }
        match wet_use(action) {
            None => Ok(None),
            Some(WetUse::Reads) => self.wet_capture_for(None),
            Some(WetUse::Writes) => self.handoff_for(wet_writes(self.engine.document(), action).as_deref(), &[]),
        }
    }
    pub(super) fn spend_stroke_undo(&mut self, strokes_before: usize) {
        self.spend_undo_from(0, strokes_before);
    }
    fn spend_undo_from(&mut self, start: usize, strokes_before: usize) {
        let undos: Vec<usize> = self.deferred_edits.iter().enumerate().skip(start)
            .take_while(|(_, edit)| matches!(edit.input, EditInput::Action(_)))
            .filter_map(|(index, edit)| match &edit.input {
                EditInput::Action(action) => Some((index, self.deferred_action_preview(action)?)),
                EditInput::Pen { .. } => None,
            })
            .filter(|(_, action)| !configures_selection(action))
            .map_while(|(index, action)| (mode_command(action) == Some(CommandId::Undo)).then_some(index))
            .collect();
        if undos.len() > strokes_before && let Some(edit) = self.deferred_edits.remove(undos[0]) {
            self.release_deferred(&edit);
            self.sync_stamp_display();
        }
    }
    pub(super) fn withdraw_waiting_contact(&mut self) -> bool {
        let WaitingOutline { start: Some(start), live, .. } = self.waiting_outline() else { return false; };
        let mut outline = self.deferred_edits.split_off(start);
        outline.retain(|edit| !matches!(self.deferred_command(edit), Some(CommandId::CompleteSelection | CommandId::RemoveSelectionPoint)));
        while let Some((index, device_id)) = outline.iter().enumerate().find_map(|(i, edit)| match &edit.input {
            EditInput::Pen { event, .. } if starts_contact(event) => Some((i, event.device_id)),
            _ => None,
        }) {
            let retired = remove_contact(&mut outline, index, device_id, false);
            self.finish_retired_contact(device_id, retired, true, false);
        }
        self.deferred_edits.append(&mut outline);
        self.spend_undo_from(start, 0);
        self.sync_stamp_display();
        !live
    }
    fn waiting_outline(&self) -> WaitingOutline {
        let mut polygon = self.layer_interaction.tool.selection_tool() == Some(SelectionTool::Polygon);
        let mut corners = if polygon { self.layer_interaction.path.clone() } else { Vec::new() };
        let mut live = !corners.is_empty();
        let mut start = None;
        for (index, edit) in self.deferred_edits.iter().enumerate() {
            match &edit.input {
                EditInput::Action(action) => match self.deferred_command(edit) {
                    Some(CommandId::CompleteSelection) if corners.len() >= 3 => {
                        start = start.or(Some(index));
                        corners.clear();
                    }
                    Some(CommandId::RemoveSelectionPoint) if !corners.is_empty() => {
                        start = start.or(Some(index));
                        corners.pop();
                    }
                    _ => if let Some(tool) = self.deferred_action_preview(action).and_then(picks_polygon) {
                        polygon = tool;
                        corners.clear();
                    },
                },
                EditInput::Pen { event, .. } if starts_contact(event) && corners.is_empty() => (start, live) = (Some(index), false),
                EditInput::Pen { event, .. } if starts_contact(event) => start = start.or(Some(index)),
                EditInput::Pen { event, camera, .. } if polygon && real(event) && event.phase == PenPhase::Up => {
                    let [x, y] = camera.surface_to_document64([event.surface_position.x.into(), event.surface_position.y.into()]).map(|v| v as f32);
                    let near = |corner: &layer_core::Point| (x - corner.x).hypot(y - corner.y) * camera.zoom <= 6.;
                    if corners.len() >= 3 && near(&corners[0]) { corners.clear(); }
                    else if !corners.last().is_some_and(near) { corners.push(layer_core::Point { x, y }); }
                }
                _ => (),
            }
        }
        WaitingOutline { start, live, corners: corners.len() }
    }
    pub(super) fn open_polygon_corners(&self) -> usize { self.waiting_outline().corners }
    pub(crate) fn has_deferred_edits(&self) -> bool { !self.deferred_edits.is_empty() }
    fn deferred_command(&self, edit: &DeferredEdit) -> Option<CommandId> {
        let EditInput::Action(action) = &edit.input else { return None; };
        self.deferred_action_preview(action).and_then(mode_command)
    }
    pub(super) fn deferred_edit_retired(&self, edit: &DeferredEdit) -> bool {
        self.state.document_file.close_ready || self.rendering_suspended
            || edit.drawing != (self.engine.document().owner, self.state.document_file.epoch)
    }
    pub(crate) fn deferred_action_preview<'a>(&'a self, action: &'a UiAction) -> Option<&'a UiAction> {
        match action {
            UiAction::Control { input } => self.preview_deferred_control_action(input),
            other => Some(other),
        }
    }
    fn deferred_edit_waits(&self, edit: &DeferredEdit) -> bool {
        if matches!(
            &edit.input,
            EditInput::Action(UiAction::Control { input })
                if !matches!(input, ControlInput::Down { .. })
                    && input.contact_id().is_some_and(|id| self.has_active_contact(id))
        ) {
            return false;
        }
        let preview = match &edit.input {
            EditInput::Action(action) => self.deferred_action_preview(action),
            EditInput::Pen { .. } => None,
        };
        let passes_backing = match &edit.input {
            EditInput::Action(_) => preview.is_none_or(|action| self.action_passes_raster_backing(action)),
            EditInput::Pen { event, start, .. } => {
                event.flags.contains(layer_engine::SampleFlags::CORRECTION)
                    || self.contact_passes_stamp_copy(event, start.as_deref())
            }
        };
        self.applying_mode() || (self.engine.raster_backing_pending() && !passes_backing) || self.files.pending.is_some()
            || matches!(&edit.input, EditInput::Action(_)) && self.fill_waits_for_commit()
            || matches!(&edit.input, EditInput::Pen { event, start, .. } if starts_contact(event) && (self.engine.live_edit_settle_pending() || start.as_deref().is_some_and(|s| s.blocked_by(self.queued_start_deps(None))) || !self.contact_paint_ready_for(event, start.as_deref())) || (!passes_backing && self.contact_waits_for_raster_backing(event)))
            || edit.capture.is_some_and(|(capture, _)| self.engine.wet_capture(capture).is_none())
            || matches!(preview, Some(UiAction::Invoke { command: CommandId::Undo | CommandId::Redo }) if self.engine.history_waits_for_wet())
            || (self.engine.live_edit_settle_pending()
                && preview.is_some_and(|action| detaches_live_edit(action, self.edit_last_stroke.enabled)))
            || (preview.is_some_and(|action| !configures_brush(action))
                && (self.live_pen_contact() || self.painting_selection() || self.region_tools.publishing_edit()
                    || self.input_pending || self.engine.has_pending_input() || self.engine.has_active_stroke()))
    }
    pub(super) fn deferred_edits_runnable(&self) -> bool {
        if self.finger_tool_releasing() || self.picker_hold_releasing() {
            return self.deferred_edits.front().is_some_and(|edit| self.deferred_edit_retired(edit)
                || self.holds_ready(self.interaction.holds.last().map(|(_, a)| a), false, true));
        }
        self.front_contact_failure().is_some()
            || self.deferred_edits.front().is_some_and(|edit| self.deferred_edit_retired(edit) || !self.deferred_edit_waits(edit))
    }
    pub(super) fn poll_deferred_edits(&mut self, admit_pen: bool) -> u32 {
        let mut changed = 0;
        let mut deferred = std::mem::take(&mut self.deferred_edits);
        let mut deferred_pen = std::mem::take(&mut self.deferred_pen_count);
        while let Some(edit) = deferred.front_mut() {
            if self.deferred_edit_retired(edit) {
                if let Some(edit) = deferred.pop_front() {
                    if matches!(edit.input, EditInput::Pen { .. }) {
                        deferred_pen = deferred_pen.saturating_sub(1);
                    }
                    self.release_deferred(&edit);
                }
                continue;
            }
            if self.finger_tool_releasing() {
                self.settle_finger_tool(); changed |= self.finish_finger_tool();
                if self.finger_tool_releasing() { break; }
            }
            if self.picker_hold_releasing() {
                if let Ok(Some(change)) = self.settle_holds_with(true) { changed |= change.regions; }
                if self.picker_hold_releasing() { break; }
            }
            let mut recaptured = false;
            if let EditInput::Pen { event, start, .. } = &mut edit.input {
                let event = *event;
                self.finger_tool_begin(&event);
                recaptured = self.settle_front_eraser_end(&event, start.as_deref_mut(), true);
            }
            if let EditInput::Pen { event, pressure, tilt, start, .. } = &mut edit.input
                && starts_contact(event)
                && let Some(captured) = start.as_deref_mut()
                && (recaptured || captured.resolved.is_none())
            {
                let (event, pressure, tilt) = (*event, pressure.clone(), tilt.clone());
                let had = (captured.brush.is_some(), captured.color.is_some(), captured.frozen_field.is_some(), captured.resolved.is_some());
                self.fill_pen_start(captured, &event, &pressure, &tilt, false);
                if recaptured || had != (captured.brush.is_some(), captured.color.is_some(), captured.frozen_field.is_some(), captured.resolved.is_some()) { self.bind_press_at_down(&event, Some(captured), true); }
                if self.contact_assets_status(&event, Some(captured)).0
                    && self.papers.held_asset_wait.is_none_or(|(key, _)| key != contact_key(&event))
                {
                    self.papers.held_asset_wait = self.frame_clock.map(|(now, _)| (contact_key(&event), now));
                }
            }
            let edit = deferred.front().unwrap();
            if let EditInput::Pen { event, start, .. } = &edit.input
                && starts_contact(event)
                && let Some(message) = self.contact_failure_for(event, start.as_deref())
            {
                self.deferred_edits = deferred;
                self.deferred_pen_count = deferred_pen;
                self.retire_front_contact(message);
                deferred = std::mem::take(&mut self.deferred_edits);
                deferred_pen = std::mem::take(&mut self.deferred_pen_count);
                changed |= regions::COMMANDS;
                continue;
            }
            if (!admit_pen && matches!(edit.input, EditInput::Pen { .. })) || self.deferred_edit_waits(edit) {
                break;
            }
            let edit = deferred.pop_front().unwrap();
            if matches!(edit.input, EditInput::Pen { .. }) {
                deferred_pen = deferred_pen.saturating_sub(1);
            }
            match edit.input {
                EditInput::Action(action) => {
                    if let Some(cmd @ (CommandId::Undo | CommandId::Redo)) = self.deferred_action_preview(&action).and_then(mode_command)
                        && !self.refining_edge()
                        && self.local_transform_history(cmd == CommandId::Redo).is_some()
                    {
                        if let Some((capture, _)) = edit.capture { self.engine.cancel_wet_capture(capture); }
                        continue;
                    }
                    let capture = match edit.capture {
                        Some((capture, _)) => Some(capture),
                        None => match self.action_capture(&action) {
                            Ok(Some(capture)) => {
                                deferred.push_front(DeferredEdit { input: EditInput::Action(action), capture: Some((capture, None)), ..edit });
                                break;
                            }
                            Ok(None) => None,
                            Err(cause) => { self.notify(cause); changed |= regions::COMMANDS; continue; }
                        },
                    };
                    let applying = mode_command(&action) == Some(CommandId::ApplyTransform);
                    let previous_seq = self.active_dispatch_seq;
                    let previous_resuming = self.controls.resuming_down;
                    self.active_dispatch_seq = edit.action_seq;
                    self.controls.resuming_down = match Self::action_contact(&action) {
                        Some((id, control_offers::EditContactPhase::Down)) => id,
                        Some((_, control_offers::EditContactPhase::Move | control_offers::EditContactPhase::End)) | None => None,
                    };
                    let result = self.replay_with_stroke_ink(edit.stroke, edit.ink, |session| match capture {
                        Some(capture) => session.with_wet_capture(capture, |session| session.dispatch(action)),
                        None => session.dispatch(action),
                    });
                    self.controls.resuming_down = previous_resuming;
                    self.active_dispatch_seq = previous_seq;
                    match result {
                        Ok(change) => changed |= change.regions,
                        Err(error) => {
                            if applying {
                                self.deferred_edits.append(&mut deferred);
                                self.deferred_pen_count += std::mem::take(&mut deferred_pen);
                                self.discard_mode_actions();
                            }
                            self.notify(error);
                            changed |= regions::COMMANDS;
                        }
                    }
                },
                EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map, mut start, ink } => {
                    let refused = match edit.capture {
                        Some((capture, tool)) if tool != Some(self.layer_interaction.tool) => Some((Some(capture), None)),
                        Some((capture, _)) => self.engine.wet_capture(capture).and_then(Result::err).map(|cause| (Some(capture), Some(self.wet_capture_failure(cause)))),
                        None => match self.region_tap_capture(&event) {
                            Ok(Some(capture)) => {
                                deferred_pen += 1;
                                deferred.push_front(DeferredEdit { input: EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map, start, ink }, capture: Some((capture, Some(self.layer_interaction.tool))), ..edit });
                                break;
                            }
                            Ok(None) => None,
                            Err(cause) => Some((None, Some(cause))),
                        },
                    };
                    if let Some((capture, cause)) = refused {
                        if let Some(capture) = capture { self.engine.cancel_wet_capture(capture); }
                        if let Some(cause) = cause { self.notify(cause); changed |= regions::COMMANDS; }
                        let ended = real(&event) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel);
                        let retired = remove_contact(&mut deferred, 0, event.device_id, ended);
                        self.deferred_edits = deferred;
                        self.deferred_pen_count = deferred_pen;
                        self.finish_retired_contact(event.device_id, retired, true, true);
                        deferred = std::mem::take(&mut self.deferred_edits);
                        deferred_pen = std::mem::take(&mut self.deferred_pen_count);
                        continue;
                    }
                    let current_pressure=self.engine.configured_pressure_curve().clone();
                    let current_tilt=self.engine.configured_tilt_curve().clone();
                    self.engine.set_pressure_curve(pressure.clone());self.engine.set_tilt_curve(tilt.clone());
                    let current = std::mem::replace(&mut self.state.camera, camera);
                    let held = std::mem::replace(&mut self.interaction.modifiers, modifiers);
                    let previous_map = std::mem::replace(&mut self.region_tools.replayed_outline_map, outline_map.clone());
                    self.sync_camera();
                    let mut restores = std::mem::take(&mut self.interaction.restores);
                    let result = self.pen_ready(event, &mut start, ink.as_deref().copied(), false);
                    restores.append(&mut self.interaction.restores); self.interaction.restores = restores;
                    self.region_tools.replayed_outline_map = previous_map;
                    self.interaction.modifiers = held;
                    self.engine.set_pressure_curve(current_pressure);self.engine.set_tilt_curve(current_tilt);
                    let camera = std::mem::replace(&mut self.state.camera, current);
                    self.sync_camera();
                    if let Err(event) = result {
                        deferred_pen += 1;
                        deferred.push_front(DeferredEdit { input: EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map, start, ink }, ..edit });
                        break;
                    }
                    if let Some((capture, _)) = edit.capture { self.engine.cancel_wet_capture(capture); }
                }
            }
            if !self.deferred_edits.is_empty() { break; }
        }
        if self.deferred_edits.is_empty() {
            self.deferred_edits = deferred;
            self.deferred_pen_count = deferred_pen;
        } else {
            self.deferred_edits.append(&mut deferred);
            self.deferred_pen_count += deferred_pen;
        }
        self.flush_deferred_held_ink();
        self.sync_stroke_pinned_masks();
        self.sync_stamp_display();
        changed
    }
}
