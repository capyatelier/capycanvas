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

pub(super) enum EditInput {
    Action(UiAction),
    Pen { event: PenEvent, camera: Camera, pressure:layer_engine::PressureCurve, tilt:layer_engine::TiltCurve, modifiers: Modifiers, outline_map: Option<Option<layer_render::OutlineMap>> },
}
pub(super) struct DeferredEdit {
    drawing: (u64, u64),
    pub(super) input: EditInput,
    capture: Option<(layer_engine::WetCapture, Option<LayerCanvasTool>)>,
    pub(super) action_seq: Option<u64>,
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
        self.defer_captured(input, None);
    }
    fn defer_captured(&mut self, input: EditInput, capture: Option<(layer_engine::WetCapture, Option<LayerCanvasTool>)>) {
        let is_action = matches!(input, EditInput::Action(_));
        let action_seq = is_action.then(|| self.active_dispatch_seq.take()).flatten();
        if matches!(input, EditInput::Pen { .. }) { self.deferred_pen_count += 1; }
        if let EditInput::Action(UiAction::Control { input }) = &input { self.controls.keep_pressed(input); }
        self.deferred_edits.push_back(DeferredEdit {
            drawing: (self.engine.document().owner, self.state.document_file.epoch),
            input,
            capture,
            action_seq,
        });
    }
    fn pen_edit(&self, event: PenEvent) -> EditInput {
        let outline_map = starts_contact(&event).then(|| self.lasso_snap_distance().and_then(|d| self.lasso_outline_map(d)));
        EditInput::Pen { event, camera: self.state.camera.clone(), pressure: self.engine.configured_pressure_curve().clone(), tilt: self.engine.configured_tilt_curve().clone(), modifiers: self.interaction.modifiers, outline_map }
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
        !self.engine.is_wet() || self.wet_waits.parking.is_some_and(|(capture, generation)|
            generation == self.engine.wet_generation() && capture.is_none_or(|capture| self.engine.wet_capture(capture) == Some(Ok(()))))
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
        self.contact_samples.retain(|(contact, _)| *contact != id);
    }
    fn record_contact_sample(&mut self, event: &PenEvent) -> Option<usize> {
        if !real(event) { return None; }
        match event.phase {
            PenPhase::Down => {
                self.clear_contact_samples(event.device_id);
                self.contact_samples.push((event.device_id, 1));
                Some(1)
            }
            PenPhase::Move => {
                if let Some((_, count)) = self.contact_samples.iter_mut().find(|(contact, _)| *contact == event.device_id) {
                    *count += 1;
                    Some(*count)
                } else {
                    self.contact_samples.push((event.device_id, 1));
                    Some(1)
                }
            }
            PenPhase::Up => {
                let count = self.contact_samples.iter().position(|(contact, _)| *contact == event.device_id)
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
    fn finish_over_limit_held_contact(&mut self, event: PenEvent) {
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
            self.defer_edit(self.pen_edit(PenEvent { phase: PenPhase::Up, ..event }));
            if let Some(position) = position.filter(|position| *position + 1 < self.deferred_edits.len()) {
                let edit = self.deferred_edits.pop_back().unwrap();
                self.deferred_edits.insert(position, edit);
            }
            self.raise_message_notice(MessageId::COMMON_STROKE_INPUT_LIMIT);
            return;
        }
        self.raise_message_notice(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT);
    }
    fn defer_pen(&mut self, event: PenEvent, sample_count: Option<usize>) {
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
            self.finish_over_limit_held_contact(event);
            return;
        }
        let holding = self.holding_input();
        let contact_end = self.contact_end(&event);
        self.defer_edit(self.pen_edit(event));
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
        if self.deferred_edits.is_empty() { self.finger_tool_begin(&event); }
        if starts_contact(&event) {
            if let Some(message) = self.contact_failure(&event)
                .filter(|m| self.deferred_edits.is_empty() || *m == MessageId::COMMON_BRUSH_UNAVAILABLE)
            {
                self.discarded_contacts.push(event.device_id);
                self.raise_message_notice(message);
                return;
            }
            if !self.finger_tool_pending(&event) && self.layer_interaction.tool == LayerCanvasTool::Paint {
                self.pin_active_brush_masks_for_stroke();
            }
        }
        let sample_count = self.record_contact_sample(&event);
        let held = starts_contact(&event) && !self.contact_paint_ready(&event);
        if held && self.deferred_edits.is_empty() && self.contact_assets_pending(&event) {
            self.papers.held_asset_wait = self.frame_clock.map(|(now, _)| (contact_key(&event), now));
        }
        if !held && self.deferred_edits.is_empty() {
            match self.region_tap_capture(&event) {
                Ok(Some(capture)) => {
                    self.defer_captured(self.pen_edit(event), Some((capture, Some(self.layer_interaction.tool))));
                    self.refresh_commands();
                    return;
                }
                Ok(None) => {}
                Err(cause) => { self.notify(cause); return; }
            }
        }
        if !held && (self.deferred_edits.is_empty() || self.contact_end(&event) == Some(0)) {
            if let Err(event) = self.pen_ready(event) { self.defer_pen(event, sample_count); }
            return;
        }
        self.defer_pen(event, sample_count);
    }
    pub(super) fn contact_waits_for_raster_backing(&self, event: &PenEvent) -> bool {
        !event.flags.contains(layer_engine::SampleFlags::CORRECTION)
            && (matches!(event.phase, PenPhase::Down | PenPhase::Up) && self.engine.raster_backing_pending()
                || event.phase==PenPhase::Down && self.fill_waits_for_commit())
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
    pub(super) fn brush_assets_pending(&self, second_tip: bool) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && self.papers.active_assets_pending(second_tip)
    }
    fn contact_assets_pending(&self, event: &PenEvent) -> bool {
        self.brush_assets_pending(self.paints_second_tip(self.contact_stroke_tool(event)))
    }
    fn contact_assets_failed(&self, event: &PenEvent) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && self.papers.active_assets_failed(self.paints_second_tip(self.contact_stroke_tool(event)))
    }
    fn front_held_contact(&self) -> Option<PenEvent> {
        self.deferred_edits.front().and_then(|edit| match edit.input {
            EditInput::Pen { event, .. } if starts_contact(&event) && !self.finger_tool_pending(&event) => Some(event),
            _ => None,
        })
    }
    fn contact_failure(&self, event: &PenEvent) -> Option<MessageId> {
        if self.finger_tool_pending(event) { return None; }
        if self.brush_unavailable() {
            Some(MessageId::COMMON_BRUSH_UNAVAILABLE)
        } else if self.contact_assets_failed(event) {
            Some(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED)
        } else {
            None
        }
    }
    fn front_contact_failure(&self) -> Option<MessageId> {
        self.front_held_contact().and_then(|event| self.contact_failure(&event))
    }
    pub(super) fn brush_asset_hold_deadline(&self) -> Option<Option<u64>> {
        if self.front_contact_failure().is_some() {
            return Some(None);
        }
        let event = self.front_held_contact()?;
        self.contact_assets_pending(&event).then(|| self.papers.held_asset_wait
            .filter(|(key, _)| *key == contact_key(&event))
            .map(|(_, since)| since.saturating_add(BRUSH_ASSET_HOLD_TIMEOUT_NS)))
    }
    fn retire_front_contact(&mut self, message: MessageId) {
        self.retire_contact_at(0, true);
        self.papers.held_asset_wait = None;
        self.release_stroke_pinned_masks_if_idle();
        self.end_unused_finger_tool(false);
        self.raise_message_notice(message);
    }
    pub(super) fn retire_failed_front_contact(&mut self) -> bool {
        let Some(message) = self.front_contact_failure() else { return false };
        self.retire_front_contact(message);
        true
    }
    pub(super) fn poll_brush_asset_hold(&mut self, now_ns: u64) -> u32 {
        self.release_stroke_pinned_masks_if_idle();
        if self.retire_failed_front_contact() {
            return regions::COMMANDS;
        }
        let Some(event) = self.front_held_contact().filter(|event| self.contact_assets_pending(event)) else {
            self.papers.held_asset_wait = None;
            return 0;
        };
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
        self.paint_ready_for(self.paints_second_tip(self.selected_stroke_tool()))
    }
    fn contact_paint_ready(&self, event: &PenEvent) -> bool {
        !self.engine.live_edit_settle_pending() && !self.finger_tool_waits(event)
            && self.paint_ready_for(self.paints_second_tip(self.contact_stroke_tool(event)))
    }
    fn paint_ready_for(&self, second_tip: bool) -> bool {
        if self.brush_assets_pending(second_tip) {
            return false;
        }
        let engine = &self.engine;
        engine.backend().paint_ready(engine.document(), engine.brush(), engine.transform_preview().is_some())
    }
    pub(super) fn brush_unavailable(&self) -> bool {
        let engine = &self.engine;
        engine.backend().brush_unavailable(engine.document(), engine.brush(), engine.transform_preview().is_some())
    }
    pub(super) fn contact_waits_for_brush_images(&self, id: u64) -> bool {
        self.held_contact(id).is_some() && self.brush_assets_pending(true)
    }
    fn held_contact(&self, id: u64) -> Option<usize> {
        let index = self.deferred_edits.iter().rposition(|edit| matches!(&edit.input, EditInput::Pen { event, .. } if starts_contact(event) && event.device_id == id))?;
        let ended = self.deferred_edits.iter().skip(index + 1).any(|edit| matches!(&edit.input, EditInput::Pen { event, .. }
            if event.device_id == id && real(event) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel)));
        (!ended).then_some(index)
    }
    fn contact_end(&self, event: &PenEvent) -> Option<usize> {
        if starts_contact(event) { return None; }
        if let Some(pos) = self.deferred_edits.iter().rposition(|edit| matches!(&edit.input, EditInput::Pen { event: queued, .. } if queued.device_id == event.device_id)) {
            let EditInput::Pen { event: last, .. } = &self.deferred_edits[pos].input else { unreachable!() };
            if !(real(last) && matches!(last.phase, PenPhase::Up | PenPhase::Cancel)) {
                return Some(pos + 1);
            }
            if event.flags.contains(layer_engine::SampleFlags::CORRECTION) && self.held_contact(event.device_id).is_none() {
                return Some(pos + 1);
            }
            return None;
        }
        (self.pen_contact
            || (self.live_pen_device == Some(event.device_id) && self.live_pen_contact())
            || event.flags.contains(layer_engine::SampleFlags::CORRECTION))
            .then_some(0)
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
            if matches!(edit.input, EditInput::Pen { .. }) {
                self.deferred_pen_count = self.deferred_pen_count.saturating_sub(1);
            }
            self.release_deferred(&edit);
        }
        if start == 0 { self.contact_samples.clear(); }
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
        let configures_brush = configures_brush(action);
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

    fn edits_pending(&self, action: &UiAction) -> bool { !self.deferred_edits.is_empty() || self.live_edits_pending(action) }
    fn live_edits_pending(&self, action: &UiAction) -> bool {
        let action = action.unscoped();
        let history = matches!(action, UiAction::Invoke { command: CommandId::Undo | CommandId::Redo });
        let workspace = matches!(action, UiAction::WorkspaceManager { .. });
        let applying = self.applying_mode() && self.applies_open_mode(action);
        applying || self.fill_waits_for_commit() || self.painting_selection()
            || (self.pen_contact && edits_layers(action))
            || ((history || workspace) && (self.region_tools.publishing_edit() || self.files.pending.is_some()))
            || (workspace && self.stroke_lifecycle() == StrokeLifecycle::Committing)
            || (self.engine.raster_backing_pending() && !held_actions::selects_tool(action) && !configures_brush(action)
                && !(configures_transform(action) && self.files.pending.is_none() && !self.region_tools.publishing_edit()))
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
    pub(crate) fn deferred_contact_id(action: &UiAction) -> Option<ContactId> {
        match action {
            UiAction::Control { input } => input.contact_id().or_else(|| match input {
                ControlInput::DoubleTap { fallback, .. } | ControlInput::DoubleTapReset { fallback, .. } => {
                    fallback.as_deref().and_then(ControlInput::contact_id)
                }
                _ => None,
            }),
            UiAction::ToolSettingContact { gesture_id, .. } if *gesture_id != 0 => {
                Some(ContactId::new(u64::MAX - (*gesture_id >> 56), std::num::NonZeroU64::new(*gesture_id).unwrap()))
            }
            UiAction::ScopedColorContact { scope, .. } => scope.contact(),
            UiAction::Bubble {
                action: BubbleAction::Ring { contact, .. }
                    | BubbleAction::Wheel { contact, .. }
                    | BubbleAction::Intensity { contact, .. },
            } => *contact,
            UiAction::Bubble { action: BubbleAction::AfterCancel { contact, .. } } => Some(*contact),
            UiAction::CurveEditor {
                action: CurveEditorAction::Contact { contact, .. } | CurveEditorAction::RemoveAt { contact, .. },
                ..
            } => *contact,
            _ => None,
        }
    }
    pub(crate) fn is_down_contact_action(action: &UiAction) -> bool {
        matches!(
            action,
            UiAction::Control { input: ControlInput::Down { .. } }
                | UiAction::ToolSettingContact { phase: ContactPhase::Down, .. }
                | UiAction::ScopedColorContact { phase: ContactPhase::Down, .. }
                | UiAction::ColorContact { phase: ContactPhase::Down }
                | UiAction::Bubble {
                    action: BubbleAction::Ring { phase: ContactPhase::Down, .. }
                        | BubbleAction::Wheel { phase: ContactPhase::Down, .. }
                        | BubbleAction::Intensity { phase: ContactPhase::Down, .. },
                }
                | UiAction::CurveEditor {
                    action: CurveEditorAction::Contact { phase: ContactPhase::Down, .. }
                        | CurveEditorAction::Gesture { phase: ContactPhase::Down, .. },
                    ..
                }
                | UiAction::Effect {
                    action: EffectAction::Gesture { phase: ContactPhase::Down, .. }
                        | EffectAction::CurveContact { phase: ContactPhase::Down, .. },
                }
        )
    }
    pub(crate) fn down_contact_id(action: &UiAction) -> Option<ContactId> {
        Self::is_down_contact_action(action).then(|| Self::deferred_contact_id(action)).flatten()
    }
    fn is_terminal_contact_action(action: &UiAction) -> bool {
        match action {
            UiAction::Control { input } => matches!(
                input,
                ControlInput::Up { .. }
                    | ControlInput::Cancel { .. }
                    | ControlInput::Lost { .. }
                    | ControlInput::DoubleTap { fallback: Some(_), .. }
                    | ControlInput::DoubleTapReset { fallback: Some(_), .. }
            ),
            UiAction::ToolSettingContact { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
            | UiAction::ScopedColorContact { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
            | UiAction::ColorContact { phase: ContactPhase::Up | ContactPhase::Cancel }
            | UiAction::Bubble {
                action: BubbleAction::Ring { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | BubbleAction::Wheel { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | BubbleAction::Intensity { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | BubbleAction::AfterCancel { .. },
            }
            | UiAction::CurveEditor {
                action: CurveEditorAction::Contact { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | CurveEditorAction::Gesture { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | CurveEditorAction::RemoveAt { .. },
                ..
            }
            | UiAction::Effect {
                action: EffectAction::Gesture { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | EffectAction::CurveContact { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | EffectAction::CurveRemoveAt { .. },
            } => true,
            _ => false,
        }
    }
    pub(crate) fn live_queued_actions(&self) -> impl Iterator<Item = &UiAction> {
        self.deferred_edits.iter()
            .filter(|edit| !self.deferred_edit_retired(edit))
            .filter_map(|edit| match &edit.input {
                EditInput::Action(action) => Some(action),
                EditInput::Pen { .. } => None,
            })
            .chain(self.queued_brush_actions())
    }
    pub(crate) fn has_deferred_contact(&self, id: ContactId) -> bool {
        self.deferred_edits.iter().any(|edit| {
            !self.deferred_edit_retired(edit)
                && matches!(&edit.input, EditInput::Action(action) if Self::deferred_contact_id(action) == Some(id))
        })
    }
    pub(crate) fn has_queued_brush_contact(&self, id: ContactId) -> bool {
        self.queued_brush_actions().any(|action| Self::deferred_contact_id(action) == Some(id))
    }
    pub(crate) fn deferred_contact_ended(&self, id: ContactId) -> bool {
        self.live_queued_actions().any(|action| {
            Self::deferred_contact_id(action) == Some(id) && Self::is_terminal_contact_action(action)
        })
    }
    fn open_queued_downs(&self) -> Vec<(Option<ContactId>, &UiAction)> {
        let mut open = Vec::new();
        for action in self.live_queued_actions() {
            let cid = Self::deferred_contact_id(action);
            if Self::is_down_contact_action(action) {
                open.push((cid, action));
            } else if Self::is_terminal_contact_action(action) {
                open.retain(|(entry_id, _)| *entry_id != cid);
            }
        }
        open
    }
    pub(crate) fn queued_edit_places(&self, ignore_id: Option<ContactId>) -> crate::control_offers::EditPlaces {
        let mut places = crate::control_offers::EditPlaces::NONE;
        for (cid, action) in self.open_queued_downs() {
            if ignore_id.is_some() && cid == ignore_id { continue; }
            let inner = match action {
                UiAction::Control { input: ControlInput::Down { action, .. } } => action.as_ref(),
                other => other,
            };
            places = places.union(self.action_edit_places(inner));
        }
        places
    }
    pub(crate) fn queued_uses_active_setting(&self, ignore_id: Option<ContactId>) -> bool {
        self.open_queued_downs().into_iter().any(|(cid, action)| {
            !(ignore_id.is_some() && cid == ignore_id) && self.action_uses_active_setting(action)
        })
    }
    pub(crate) fn defer_control_tail(&mut self, original: UiAction) {
        self.defer_captured(EditInput::Action(original), None);
        self.sync_stamp_display();
        self.refresh_commands();
    }
    pub(crate) fn defer_control_action(&mut self, original: &UiAction, preview: &UiAction) -> bool {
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
        if let Some(id) = Self::down_contact_id(original) {
            self.controls.record_contact(id);
        }
        self.defer_captured(EditInput::Action(original.clone()), capture.map(|capture| (capture, None)));
        self.sync_stamp_display();
        self.refresh_commands();
        true
    }
    pub(super) fn defer_document_action(&mut self, action: &UiAction) -> bool {
        self.defer_control_action(action, action)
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
    pub(super) fn has_deferred_edits(&self) -> bool { !self.deferred_edits.is_empty() }
    fn deferred_command(&self, edit: &DeferredEdit) -> Option<CommandId> {
        let EditInput::Action(action) = &edit.input else { return None; };
        self.deferred_action_preview(action).and_then(mode_command)
    }
    pub(super) fn deferred_edit_retired(&self, edit: &DeferredEdit) -> bool {
        self.state.document_file.close_ready || self.rendering_suspended
            || edit.drawing != (self.engine.document().owner, self.state.document_file.epoch)
    }
    fn deferred_action_preview<'a>(&'a self, action: &'a UiAction) -> Option<&'a UiAction> {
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
        self.applying_mode() || (self.engine.raster_backing_pending()
            && !matches!(&edit.input, EditInput::Action(_) if preview.is_none_or(|action| configures_transform(action) || configures_brush(action) || held_actions::selects_tool(action)))
            && !matches!(&edit.input, EditInput::Pen { event, .. } if event.flags.contains(layer_engine::SampleFlags::CORRECTION))) || self.files.pending.is_some()
            || matches!(&edit.input, EditInput::Action(_)) && self.fill_waits_for_commit()
            || matches!(&edit.input, EditInput::Pen { event, .. } if starts_contact(event) && (self.engine.live_edit_settle_pending() || !self.contact_paint_ready(event)) || self.contact_waits_for_raster_backing(event))
            || edit.capture.is_some_and(|(capture, _)| self.engine.wet_capture(capture).is_none())
            || matches!(preview, Some(UiAction::Invoke { command: CommandId::Undo | CommandId::Redo }) if self.engine.history_waits_for_wet())
            || (self.engine.live_edit_settle_pending()
                && preview.is_some_and(|action| detaches_live_edit(action, self.edit_last_stroke.enabled)))
            || (preview.is_some_and(|action| !configures_brush(action))
                && (self.live_pen_contact() || self.painting_selection() || self.region_tools.publishing_edit()
                    || self.input_pending || self.engine.has_pending_input() || self.engine.has_active_stroke()))
    }
    pub(super) fn deferred_edits_runnable(&self) -> bool {
        if self.finger_tool_releasing() {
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
        while let Some(edit) = deferred.front() {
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
            if let EditInput::Pen { event, .. } = &edit.input { self.finger_tool_begin(event); }
            if let EditInput::Pen { event, .. } = &edit.input
                && starts_contact(event)
                && let Some(message) = self.contact_failure(event)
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
                    self.controls.resuming_down = Self::down_contact_id(&action);
                    let result = match capture {
                        Some(capture) => self.with_wet_capture(capture, |session| session.dispatch(action)),
                        None => self.dispatch(action),
                    };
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
                EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map } => {
                    let refused = match edit.capture {
                        Some((capture, tool)) if tool != Some(self.layer_interaction.tool) => Some((Some(capture), None)),
                        Some((capture, _)) => self.engine.wet_capture(capture).and_then(Result::err).map(|cause| (Some(capture), Some(self.wet_capture_failure(cause)))),
                        None => match self.region_tap_capture(&event) {
                            Ok(Some(capture)) => {
                                deferred_pen += 1;
                                deferred.push_front(DeferredEdit { input: EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map }, capture: Some((capture, Some(self.layer_interaction.tool))), ..edit });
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
                    let result = self.pen_ready(event);
                    restores.append(&mut self.interaction.restores); self.interaction.restores = restores;
                    self.region_tools.replayed_outline_map = previous_map;
                    self.interaction.modifiers = held;
                    self.engine.set_pressure_curve(current_pressure);self.engine.set_tilt_curve(current_tilt);
                    let camera = std::mem::replace(&mut self.state.camera, current);
                    self.sync_camera();
                    if let Err(event) = result {
                        deferred_pen += 1;
                        deferred.push_front(DeferredEdit { input: EditInput::Pen { event, camera, pressure, tilt, modifiers, outline_map }, ..edit });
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
        self.sync_stamp_display();
        changed
    }
}
