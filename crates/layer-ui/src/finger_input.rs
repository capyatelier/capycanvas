use super::*;
use std::collections::BTreeSet;

struct Draft {
    working: layer_core::WorkingState,
    tool: LayerCanvasTool,
    path: Vec<layer_core::Point>,
    paths: vector_paths::VectorPaths,
    points: vector_points::VectorPoints,
    selection: selection_tools::SelectionTools,
    warp_nodes: Option<(BTreeSet<u32>, Option<u32>)>,
    text: Option<text_typing::TextDraft>,
}
struct Contact {
    id: u64,
    time_ns: u64,
    camera: Camera,
    draft: Option<Draft>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum FingerObjectKind { Vector, Image, Ruler }

#[derive(Clone, Debug)]
pub(super) struct FingerObjectHold {
    pub tool: crate::interaction::ToolChoice, pub working: layer_core::WorkingState,
    pub selection_mask: Option<layer_core::SelectionTarget>, pub ruler: Option<layer_core::authored::PortableId>, pub kind: FingerObjectKind,
}

enum PickedFingerObject {
    Canvas(super::vector_moves::CanvasObjectPick),
    Ruler(layer_core::authored::PortableId),
}

#[derive(Clone, Debug)]
pub(super) struct FingerToolHold {
    pub brush: BrushState,
    pub engine_brush: layer_core::BrushSnapshot,
    pub canvas_tool: LayerCanvasTool,
    pub swapped: bool,
}

#[derive(Default)]
pub(super) struct FingerInput {
    pub(super) device: DeviceClass,
    rejected: BTreeSet<u64>,
    pub(super) pen: Option<u64>,
    contact: Option<Contact>,
    pub raw: Option<u64>,
    pub withdrawn: bool,
    pub admitted_pen: bool,
    pub(super) object: Option<FingerObjectHold>,
    pub(super) object_applying: bool,
    pub(super) tool_hold: Option<FingerToolHold>,
    pub(super) withdrawing: bool,
}
impl FingerInput {
    pub fn new(platform: Platform) -> Self {
        Self { device: if matches!(platform, Platform::Android | Platform::Ios) { DeviceClass::Tablet } else { DeviceClass::Desktop }, ..Self::default() }
    }
    pub fn owns(&self, id: u64) -> bool { self.contact.as_ref().is_some_and(|contact| contact.id == id) }
    pub fn has_contact(&self) -> bool { self.contact.is_some() }
    pub fn recognizing(&self) -> bool { self.contact.is_some() || self.withdrawn }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub fn has_live_content_touch(&self) -> bool {
        self.finger.has_contact()
            || self.finger.raw.is_some()
            || self.touch.contacts.active()
            || self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch)
            || self.interaction.gesture_camera.as_ref().is_some_and(|g| !g.members.is_empty())
    }
    pub fn live_touch_contacts(&self) -> Vec<(u64, [f32; 2])> {
        let mut contacts: Vec<(u64, [f32; 2])> = Vec::new();
        let mut push = |id: u64, pos: [f32; 2]| {
            if !contacts.iter().any(|(existing, _)| *existing == id) {
                contacts.push((id, pos));
            }
        };
        for id in self.touch.contacts.ids() {
            push(id, self.touch.contacts.contact_position(id).unwrap_or([0.0, 0.0]));
        }
        if let Some(pointer) = self.interaction.pointer.filter(|p| p.kind == PointerKind::Touch) {
            push(pointer.id, pointer.position);
        }
        if let Some(contact) = self.finger.contact.as_ref() {
            push(contact.id, [0.0, 0.0]);
        }
        if let Some(gesture) = self.interaction.gesture_camera.as_ref() {
            for &(id, pos) in &gesture.members {
                push(id, pos);
            }
        }
        contacts
    }
    pub(super) fn abandon_touch_contacts(&mut self) -> Result<InputReply, String> {
        let mut merged = InputReply::default();
        for (id, position) in self.live_touch_contacts() {
            let r = self.input(UiInput::Pointer { id, phase: ContactPhase::Cancel, kind: PointerKind::Touch, button: PointerButton::Primary, position, time_ns: 0 })?;
            merged.change = merged.change.merged(r.change);
            merged.cancel_paint |= r.cancel_paint;
            merged.paint_cancelled |= r.paint_cancelled;
        }
        let change = self.pinch_cancel(true)?;
        merged.change = merged.change.merged(change);
        if self.finger.raw.is_some() || self.finger.has_contact() { self.withdraw_finger(&mut merged)?; }
        if self.touch.contacts.active() { self.touch.clear(); }
        Ok(merged)
    }
    pub fn set_device_class(&mut self, device: DeviceClass) -> UiChange {
        self.finger.device = device;
        self.state.phone.device_class = device;
        let (bounds_changed, followed) = self.sync_work_area();
        let props_changed = self.text_properties() != self.typing.shown_properties;
        if props_changed {
            self.refresh_document();
        }
        self.changed(
            regions::CUSTOMIZATION | regions::SETTINGS | regions::LAYOUT
                | if props_changed { regions::DOCUMENT } else { 0 }
                | if bounds_changed || followed { regions::CAMERA } else { 0 },
            followed,
        )
    }
    pub fn device_class(&self) -> DeviceClass {
        self.finger.device
    }
    pub fn finger_mode(&self) -> FingerDrawing {
        self.state.settings.finger_drawing.effective(self.finger.device, self.state.settings.pen_seen)
    }
    pub(super) fn finger_waits_for_answer(&self) -> bool {
        self.typing.open() || self.operation.active() || self.cropping() || self.refining_edge()
            || self.trying() || self.rulers.matching.is_some() || self.rulers.prompt.is_some()
            || self.objects.placing() || self.choosing_text_path()
            || self.choosing_balloon_target() || self.targeted_curve.is_some() || self.eyedropper.calibration.is_some()
    }
    pub(super) fn finger_tool_command(&self) -> Option<CommandId> {
        self.finger_mode().tool_command().filter(|_| !self.finger_waits_for_answer() && self.navigation_mode().is_none())
    }
    pub(super) fn finger_effective_mode(&self) -> FingerDrawing {
        let mode = self.finger_mode();
        if mode.tool_command().is_some() && self.finger_tool_command().is_none() { FingerDrawing::Object } else { mode }
    }
    pub fn finger_drawing(&self) -> bool {
        matches!(self.finger_effective_mode(), FingerDrawing::On | FingerDrawing::Eraser | FingerDrawing::Lasso | FingerDrawing::Blend)
    }
    pub(super) fn finger_tool_borrowing(&self) -> bool {
        self.finger.tool_hold.as_ref().is_some_and(|h| !h.swapped)
    }
    pub(super) fn finger_tool_swapped(&self) -> bool { self.finger.tool_hold.as_ref().is_some_and(|h| h.swapped) }
    pub(super) fn finger_tool_wanted(&self, event: &PenEvent) -> Option<CommandId> {
        if event.tool != layer_engine::ToolKind::Finger || event.phase != PenPhase::Down
            || event.flags.contains(layer_engine::SampleFlags::PREDICTED) || self.finger.tool_hold.is_some() { return None; }
        self.finger_tool_command()
    }
    pub(super) fn finger_tool_releasing(&self) -> bool {
        self.finger.tool_hold.is_some() && !self.interaction.holds.iter().any(|(t, _)| t == held_actions::FINGER_TOOL)
            && self.interaction.held_tool.as_ref() != self.interaction.holds.last().map(|(_, a)| a)
    }
    pub(super) fn finger_tool_pending(&self, event: &PenEvent) -> bool { self.finger_tool_releasing() || self.finger_tool_wanted(event).is_some() }
    pub(super) fn finger_tool_waits(&self, event: &PenEvent) -> bool {
        self.finger_tool_releasing()
            || self.finger_tool_wanted(event).is_some_and(|command| !self.holds_ready(Some(&UiAction::Invoke { command }), false, true))
    }
    pub(super) fn finger_tool_begin(&mut self, event: &PenEvent) {
        let Some(command) = self.finger_tool_wanted(event) else { return; };
        if self.finger_tool_waits(event) { return; }
        self.capture_finger_draft(event);
        self.finger.tool_hold = Some(FingerToolHold {
            brush: self.state.brush.clone(),
            engine_brush: self.engine.configured_brush().clone(),
            canvas_tool: self.layer_interaction.tool,
            swapped: false,
        });
        let action = UiAction::Invoke { command };
        self.press_hold(held_actions::FINGER_TOOL.into(), action.clone());
        self.settle_finger_tool();
        if self.interaction.held_tool.as_ref() != Some(&action) {
            self.release_hold(held_actions::FINGER_TOOL);
            self.finger.tool_hold = None;
        }
    }
    pub(super) fn settle_finger_tool(&mut self) {
        let earlier = std::mem::take(&mut self.deferred_change);
        let mut restores = std::mem::take(&mut self.interaction.restores);
        let settled = self.settle_holds().ok().flatten().unwrap_or_default();
        restores.append(&mut self.interaction.restores); self.interaction.restores = restores;
        self.deferred_change = earlier.merged(UiChange { regions: settled.regions & regions::HOST, ..settled });
    }
    pub(super) fn set_canvas_tool(&mut self, tool: LayerCanvasTool) {
        let prev = self.layer_interaction.tool;
        self.layer_interaction.tool = tool;
        if !self.finger_tool_borrowing() {
            self.state.layer_tools.tool = tool;
            if tool != prev && !self.finger_tool_swapped() { self.detach_stroke_controls(); }
        }
    }
    pub(crate) fn finger_tool_held(&self) -> bool { self.finger_tool_borrowing() }
    pub(crate) fn swap_held_finger_brush(&mut self) {
        if let Some(hold) = self.finger.tool_hold.as_mut().filter(|h| !h.swapped) {
            std::mem::swap(&mut self.state.brush, &mut hold.brush);
        }
    }
    pub(super) fn swap_finger_tool_for_dispatch(&mut self, enter: bool) -> bool {
        let Some(hold) = self.finger.tool_hold.as_mut() else { return false; };
        if enter && (self.interaction.applying_hold || hold.swapped) { return false; }
        if !enter && !hold.swapped { return false; }
        let color = self.state.brush.color;
        std::mem::swap(&mut self.state.brush, &mut hold.brush);
        if !enter { self.state.brush.color = color; }
        std::mem::swap(&mut self.layer_interaction.tool, &mut hold.canvas_tool);
        let next_brush = std::mem::replace(&mut hold.engine_brush, self.engine.configured_brush().clone());
        hold.swapped = enter;
        let next_tool = stroke_tool(self.state.brush.tool, &self.state.colors);
        if self.engine.configured_brush() != &next_brush {
            let _ = self.engine.set_brush(next_brush);
        }
        self.engine.set_tool(next_tool);
        true
    }
    pub(super) fn finish_finger_tool(&mut self) -> u32 {
        if self.finger.tool_hold.is_none() || self.interaction.holds.iter().any(|(t, _)| t == held_actions::FINGER_TOOL)
            || self.finger_tool_releasing() { return 0; }
        self.finger.tool_hold = None;
        let gen_changed = self.state.layer_tools.working_generation != self.engine.document().working.generation;
        self.refresh_document();
        let mut regions = if gen_changed { regions::DOCUMENT } else { 0 };
        if self.refresh_commands() { regions |= regions::DOCUMENT | regions::COMMANDS; }
        regions
    }
    pub(super) fn end_unused_finger_tool(&mut self, finished: bool) {
        if self.finger.raw.is_none() && !self.finger_stroke_waits() { self.finger_tool_end(finished); }
    }
    pub(super) fn finger_tool_end(&mut self, finished: bool) {
        if self.finger.tool_hold.is_none() { return; }
        self.release_hold(held_actions::FINGER_TOOL);
        self.settle_finger_tool();
        if !finished { if !self.finger_tool_releasing() { self.finger.tool_hold = None; } return; }
        let refreshed = self.finish_finger_tool();
        if refreshed != 0 {
            let change = self.changed(refreshed, true);
            if change.regions != 0 { self.defer_publication(change); }
        }
    }
    pub(crate) fn one_finger_drag_menu(&self) -> ContextMenu {
        let localization = self.localization();
        let items = FingerDrawing::ALL.iter().enumerate().map(|(index, mode)| {
            ContextMenuItem::command(mode.localized_label(localization).to_string(), UiAction::Preferences {
                action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, value: PreferenceValue::Choice(index as u32) } })
                .radio(*mode == self.state.settings.finger_drawing).as_filled_icon_choice(mode.icon())
        }).collect();
        let settings = ContextMenuItem { icon: Some("layer-settings-symbolic".into()), ..ContextMenuItem::command(
            localization.text(MessageId::SETTINGS_MORE_TOUCH_SETTINGS).to_string(), UiAction::OpenSettings { page: SettingsPage::Touch }) };
        ContextMenu { title: localization.text(MessageId::SETTINGS_FINGER_TOOL).to_string(), sections: vec![items, vec![settings]] }
    }
    pub(super) fn capture_finger_draft(&mut self, event: &PenEvent) {
        if event.tool != layer_engine::ToolKind::Finger || event.phase != PenPhase::Down
            || self.finger.contact.as_ref().is_none_or(|contact| contact.draft.is_some() || contact.time_ns != event.timestamp_ns) { return; }
        let draft = Draft { working: self.engine.document().working.clone(), tool: self.layer_interaction.tool, path: self.layer_interaction.path.clone(),
            paths: self.vector_paths.clone(), points: self.vector_points.clone(), selection: self.selection_tools.clone(),
            warp_nodes: self.operation.warp_selection(), text: self.capture_text_draft() };
        self.finger.contact.as_mut().unwrap().draft = Some(draft);
    }
    fn release_finger_cursor(&mut self) {
        if self.cursor.event.is_some_and(|event| event.tool == layer_engine::ToolKind::Finger) { self.cursor.place(None); }
    }
    pub(super) fn detach_finger_stream(&mut self, reply: &mut InputReply) {
        self.finger.contact = None;
        if let Some(raw) = self.finger.raw.take() {
            let _ = self.take_pen_cancel(raw, layer_engine::ToolKind::Finger);
            self.retire_finger_contact(raw);
            if self.live_pen_device == Some(raw) {
                self.live_pen_device = None;
            }
            self.end_live_stroke(Some(raw));
        }
        self.cancel_perspective_rechoose();
        self.sync_stroke_pinned_masks();
        self.release_finger_cursor();
        self.vector_taps.clear_sequence();
        if self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch) {
            self.interaction.pointer = None;
        }
        self.finger.withdrawn = true;
        reply.cancel_paint = true;
        reply.paint_cancelled = true;
    }
    pub(super) fn withdraw_finger(&mut self, reply: &mut InputReply) -> Result<(), String> {
        let contact = self.finger.contact.take();
        let pointer = self.interaction.pointer.filter(|pointer| pointer.kind == PointerKind::Touch);
        let raw = self.finger.raw.take();
        if contact.is_none() && pointer.is_none() && raw.is_none() { return Ok(()); }
        let line = contact.as_ref().and_then(|contact| contact.draft.as_ref()).filter(|draft| !draft.path.is_empty())
            .and_then(|_| self.region_tools.lines.take_open());
        self.vector_taps.clear_sequence();
        self.cancel_provisional_vector_anchor()?;
        self.cancel_vector_correct();
        self.release_finger_cursor();
        let text_pending = self.typing.press_pending();
        if let Some(raw) = raw && let Some(event) = self.take_pen_cancel(raw, layer_engine::ToolKind::Finger) {
            self.bubble_stroke(event.phase, [event.surface_position.x, event.surface_position.y]);
            if !self.straight_line_pen(event) {
                self.admit_pen(event);
            }
        }
        self.cancel_perspective_rechoose();
        self.sync_stroke_pinned_masks();
        if let Some(pointer) = pointer {
            self.clone_source_input(pointer.id, ContactPhase::Cancel, pointer.position);
            let _ = self.cancel_trial_handle_drag();
            self.interaction.pointer = None;
        }
        if let Some(contact) = contact {
            if let Some(draft) = contact.draft {
                let current = &self.engine.document().working;
                let mut working = draft.working;
                working.selection.clone_from(&current.selection);
                if working != *current { self.engine.preview_edit(layer_core::Edit::Working(working)).map_err(error)?; }
                self.set_canvas_tool(draft.tool);
                self.layer_interaction.path = draft.path;
                self.vector_paths.restore_contact(draft.paths);
                self.vector_points = draft.points;
                self.selection_tools.restore_contact(draft.selection);
                self.operation.restore_warp_selection(draft.warp_nodes);
                if let Some(text) = draft.text && !text_pending { self.restore_text_draft(text)?; }
                self.resume_snapped_line(line);
                self.show_vector_path_preview()?;
            }
            if self.state.camera.viewport == contact.camera.viewport
                && self.state.camera.revision == contact.camera.revision
            {
                self.restore_camera_view(&contact.camera);
            }
        }
        self.finger.withdrawn = true;
        if self.finger.tool_hold.is_some() {
            self.release_hold(held_actions::FINGER_TOOL);
            self.settle_finger_tool();
        }
        reply.cancel_paint = true;
        reply.paint_cancelled = true;
        self.refresh_document();
        self.refresh_tools();
        self.refresh_commands();
        let bubbles = self.take_bubble_changes();
        self.finger.withdrawing = true;
        let change = self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CAMERA | bubbles, true);
        self.finger.withdrawing = false;
        reply.change = reply.change.merged(change);
        if self.finger.tool_hold.is_some() && !self.finger_tool_releasing() {
            self.finger.tool_hold = None;
        }
        Ok(())
    }
    pub(super) fn finger_input(&mut self, input: &UiInput, cancel_reason: TouchCancelReason, reply: &mut InputReply) -> Result<bool, String> {
        match *input {
            UiInput::Pointer { id, phase, kind: PointerKind::Touch, position, time_ns, .. } => {
                let rejected = self.finger.rejected.contains(&id);
                if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                    self.finger.rejected.remove(&id);
                }
                if rejected {
                    reply.handled = true;
                    return Ok(true);
                }
                if phase == ContactPhase::Down {
                    if self.finger.pen.is_some() {
                        self.finger.rejected.insert(id);
                        reply.handled = true;
                        return Ok(true);
                    }
                    self.edge_swipe(id, phase, position);
                    if let Some(contact) = self.finger.contact.as_ref().filter(|contact| contact.id != id) {
                        if self.touch.contacts.decided() != Some(crate::interaction::TouchGesture::Hold)
                            && time_ns.saturating_sub(contact.time_ns) <= contact_gestures::CHORD_NS
                        {
                            self.withdraw_finger(reply)?;
                        } else {
                            self.finger.rejected.insert(id);
                            reply.handled = true;
                            return Ok(true);
                        }
                    } else if !self.trying()
                        && self.interaction.pointer.is_none()
                        && !self.touch.contacts.active()
                        && (!self.uses_fill_gesture() || self.finger_tool_command().is_some())
                        && ((self.finger_drawing() && self.finger_canvas_available())
                            || (self.finger_may_grab_handle(false) && self.object_touch_hit(position))
                            || (self.finger_may_grab_handle(true) && self.finger_types(position))) {
                        self.finger.contact = Some(Contact { id, time_ns, camera: self.state.camera.clone(), draft: None });
                    }
                }
                if self.finger.owns(id) {
                    if phase == ContactPhase::Cancel {
                        if cancel_reason == TouchCancelReason::Turn && !self.touch.contacts.stationary() {
                            self.finger.contact = None;
                            self.release_finger_cursor();
                        } else {
                            self.withdraw_finger(reply)?;
                        }
                    } else if phase == ContactPhase::Up {
                        self.finger.contact = None;
                        self.release_finger_cursor();
                    }
                }
            }
            UiInput::Pointer { id, phase, kind, .. } if kind != PointerKind::Touch => {
                if phase == ContactPhase::Down {
                    let change = if kind == PointerKind::Pen && self.pinch_live_edit() {
                        self.pinch_commit_for_command()?
                    } else {
                        self.pinch_cancel(true)?
                    };
                    reply.change = reply.change.merged(change);
                    self.withdraw_finger(reply)?;
                    self.finger.withdrawn = false;
                    self.finger.rejected.extend(self.touch.contacts.ids());
                    if kind == PointerKind::Pen {
                        self.finger.pen = Some(id);
                    }
                    self.touch.clear();
                    self.interaction.gesture_camera = None;
                } else if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) && self.finger.pen == Some(id) {
                    self.finger.pen = None;
                }
            }
            UiInput::Blur => {
                if !self.finger.has_contact() {
                    self.vector_taps.clear_all();
                    let _ = self.cancel_provisional_vector_anchor();
                }
                self.finger.pen = None;
            }
            _ => (),
        }
        Ok(false)
    }
    pub(super) fn save_admitted_pen(&mut self) -> Result<u32, String> {
        let admitted = std::mem::take(&mut self.finger.admitted_pen) | self.engine.take_admitted_pen();
        if !admitted || self.state.settings.pen_seen { return Ok(0); }
        self.state.settings.pen_seen = true;
        self.request(HostRequestKind::SaveSettings { settings: Box::new(self.state.settings.clone()) })?;
        Ok(regions::SETTINGS | regions::CUSTOMIZATION)
    }

    pub fn finger_object_held(&self) -> bool { self.finger.object.is_some() }
    pub(super) fn finger_object_tool(&self) -> LayerCanvasTool {
        if self.finger.object.is_some() && !self.typing.open() { LayerCanvasTool::Move } else { self.layer_interaction.tool }
    }
    pub(super) fn finger_object_kind(&self, kind: FingerObjectKind) -> bool {
        self.finger.object.as_ref().is_some_and(|h| h.kind == kind) && !self.typing.open()
    }
    fn restored_working(doc: &layer_core::Document, saved: &layer_core::WorkingState) -> layer_core::WorkingState {
        let (scene, mut w) = (doc.scene(), doc.working.clone());
        let live = |h| scene.occurrence(h).is_some();
        if let Some(occ) = saved.occurrence.filter(|&h| live(h)) {
            let valid_mask = matches!(saved.target, Some(layer_core::authored::SourceTarget::Coverage(src))
                if scene.occurrence(occ).and_then(|l| l.mask.as_ref()).is_some_and(|m| m.source == src));
            let sel: BTreeSet<_> = saved.layer_selection.iter().copied().filter(|&h| live(h)).collect();
            (w.occurrence, w.target) = (Some(occ), if valid_mask { saved.target } else { scene.source_target(occ) });
            w.layer_selection = if sel.is_empty() { BTreeSet::from([occ]) } else { sel };
            w.layer_anchor = saved.layer_anchor.filter(|&h| live(h)).or(Some(occ));
            w.inspect_mask = saved.inspect_mask.filter(|&h| live(h));
        }
        w.vector_items = saved.vector_items.clone().filter(|v| scene.vector_layer(v.layer).is_some_and(|o| v.items.iter().any(|id| o.contains(*id))));
        w
    }
    pub(super) fn painter_vector_layer(&self) -> Option<OccurrenceHandle> {
        let Some(hold) = self.finger.object.as_ref().filter(|_| !self.typing.open()) else { return self.editing_vector_layer(); };
        if hold.selection_mask.is_some() { return None; }
        let w = Self::restored_working(self.engine.document(), &hold.working);
        w.occurrence.filter(|&l| !matches!(w.target, Some(layer_core::authored::SourceTarget::Coverage(_))) && self.engine.document().scene().vector_layer(l).is_some())
    }
    pub(super) fn painter_document_blocked(&self, event: &PenEvent, content_only: bool) -> Option<bool> {
        let hold = self.finger.object.as_ref().filter(|_| !self.typing.open() && event.tool != layer_engine::ToolKind::Finger)?;
        if hold.selection_mask.is_some() { return Some(self.mask_brush_reason().is_some()); }
        let mut doc = self.engine.document().clone();
        doc.working = Self::restored_working(&doc, &hold.working);
        let erasing = self.state.brush.tool == Tool::Eraser || self.state.colors.transparent() || self.erasing_event(event);
        let vector_ok = doc.working_vector_layer().is_some_and(|l| !doc.is_locked(l) && if content_only {
            matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { .. } | LayerCanvasTool::LassoFill)
        } else { erasing || self.engine.configured_brush().draws_vector_lines() });
        Some(if content_only { doc.drawing_content().is_none() } else { doc.drawing_target().is_none() } && !vector_ok)
    }
    pub(super) fn end_finger_object_hold(&mut self) {
        if let Some(hold) = self.finger.object.take() {
            if hold.kind == FingerObjectKind::Ruler { self.rulers.selected = None; }
            self.refresh_document(); self.refresh_tools(); self.refresh_commands();
            self.layer_interaction.changed = true;
        }
    }

    pub(super) fn release_finger_object_for_pen(&mut self) -> Option<UiChange> {
        (self.finger.object.is_some() && !self.typing.open()).then(|| self.release_finger_object(true).ok()).flatten()
    }

    fn finger_tap_events(&self, position: [f32; 2], down_ns: u64, up_ns: u64) -> (layer_core::Point, [PenEvent; 2]) {
        let (p, rev) = (self.state.camera.input_transform().map(layer_core::Point { x: position[0], y: position[1] }), self.state.camera.revision);
        let make = |phase, timestamp_ns| PenEvent {
            device_id: 0, sequence: 0, timestamp_ns, view_revision: rev, surface_position: layer_core::Point { x: position[0], y: position[1] },
            pressure: if phase == PenPhase::Down { 1. } else { 0. }, tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
            phase, tool: layer_engine::ToolKind::Finger, flags: layer_engine::SampleFlags::PRIMARY,
        };
        (p, [make(PenPhase::Down, down_ns), make(PenPhase::Up, up_ns)])
    }

    fn has_object_selection(&self) -> bool {
        self.selected_vector_items().is_some() || !self.selected_objects().is_empty()
            || self.selected_ruler().is_some() || self.typing.open()
    }

    pub(super) fn finger_tap(&mut self, position: [f32; 2], down_ns: u64, up_ns: u64) -> Result<bool, String> {
        let mode = self.finger_effective_mode();
        if self.trying() || !matches!(mode, FingerDrawing::Object | FingerDrawing::MoveCanvas) { return Ok(false); }
        let is_text = self.layer_interaction.tool == LayerCanvasTool::Text;
        if is_text && self.finger_types(position) { return Ok(false); }
        if !is_text && mode != FingerDrawing::Object { return Ok(false); }
        if !is_text && (self.finger.object.is_some() || !Self::finger_object_direct_tool(self.layer_interaction.tool)) {
            if !self.tap_finger_object(position, down_ns, up_ns)? { return Ok(false); }
            self.sync_text_typing_view();
            return Ok(true);
        }
        let had = self.has_object_selection();
        let (p, events) = self.finger_tap_events(position, down_ns, up_ns);
        let mut took = false;
        for event in events {
            match self.object_tool_pen(event, p, true) {
                Ok(hit) => took |= hit,
                Err(error) => { let _ = self.cancel_layer_gesture(); self.notify(error); return Ok(true); }
            }
            if !is_text && self.typing.open() { break; }
        }
        if !took || (!is_text && !had && !self.has_object_selection()) { return Ok(false); }
        self.refresh_document(); self.refresh_tools(); self.refresh_commands();
        self.sync_text_typing_view();
        self.layer_interaction.changed = true;
        Ok(true)
    }

    pub(super) fn finger_object_direct_tool(tool: LayerCanvasTool) -> bool {
        match tool {
            LayerCanvasTool::Move | LayerCanvasTool::EditPoints | LayerCanvasTool::Text
            | LayerCanvasTool::Transform | LayerCanvasTool::Crop
            | LayerCanvasTool::Ruler { .. } | LayerCanvasTool::RefineEdge => true,
            LayerCanvasTool::Paint | LayerCanvasTool::CorrectLine | LayerCanvasTool::Balloon
            | LayerCanvasTool::Select | LayerCanvasTool::Selection { .. } | LayerCanvasTool::SelectColor { .. }
            | LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::PaintUnfilled { .. }
            | LayerCanvasTool::Hand | LayerCanvasTool::Zoom | LayerCanvasTool::RotateView
            | LayerCanvasTool::PickVisible | LayerCanvasTool::PickLayer
            | LayerCanvasTool::Region { .. } | LayerCanvasTool::Gradient { .. } | LayerCanvasTool::Figure { .. } => false,
        }
    }

    fn with_finger_object(&mut self, f: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<(), String> {
        self.finger.object_applying = true;
        let out = f(self);
        self.finger.object_applying = false;
        out?;
        self.refresh_document(); self.refresh_tools(); self.refresh_commands();
        self.layer_interaction.changed = true;
        Ok(())
    }

    fn pick_finger_object(&self, position: [f32; 2]) -> Option<PickedFingerObject> {
        let point = self.pointer64(position);
        let reach = self.vector_pick_reach(layer_engine::ToolKind::Finger);
        self.pick_canvas_object(point, reach, self.object_picks_all_layers())
            .map(PickedFingerObject::Canvas)
            .or_else(|| self.ruler_line_at(self.state.camera.input_transform().map(layer_core::Point { x: position[0], y: position[1] })).map(PickedFingerObject::Ruler))
    }

    pub(super) fn tap_finger_object(&mut self, position: [f32; 2], down_ns: u64, up_ns: u64) -> Result<bool, String> {
        if self.finger_effective_mode() != FingerDrawing::Object || self.trying() || self.operation.active()
            || self.objects.placing() || self.typing.open()
            || (self.finger.object.is_none() && Self::finger_object_direct_tool(self.layer_interaction.tool))
        { return Ok(false); }
        let Some(picked) = self.pick_finger_object(position) else {
            if self.finger.object.is_none() { return Ok(false); }
            let released = self.release_finger_object(true)?;
            self.defer_publication(released);
            return Ok(true);
        };
        let kind = match picked {
            PickedFingerObject::Canvas(super::vector_moves::CanvasObjectPick::Vector { .. }) => FingerObjectKind::Vector,
            PickedFingerObject::Canvas(super::vector_moves::CanvasObjectPick::Image { .. }) => FingerObjectKind::Image,
            PickedFingerObject::Ruler(_) => FingerObjectKind::Ruler,
        };
        if let Some(hold) = &mut self.finger.object { hold.kind = kind; } else {
            self.finger.object = Some(FingerObjectHold {
                tool: self.current_tool_choice(), working: self.engine.document().working.clone(),
                selection_mask: self.selection_masks.target(), ruler: self.rulers.selected, kind,
            });
        }
        self.with_finger_object(|s| {
            if s.selection_masks.target().is_some() { s.return_to_artwork()?; }
            match picked {
                PickedFingerObject::Canvas(pick) => {
                    s.rulers.selected = None;
                    s.select_canvas_object_pick(pick)?;
                    if let super::vector_moves::CanvasObjectPick::Vector { layer, item, balloon_body } = pick
                        && (balloon_body.is_some() || s.is_text(layer, item))
                    {
                        let (p, events) = s.finger_tap_events(position, down_ns, up_ns);
                        for e in events { if s.object_tap_or_double_click(e, p)? { break; } }
                    }
                }
                PickedFingerObject::Ruler(id) => {
                    if s.engine.document().working.vector_items.is_some() {
                        let mut w = s.engine.document().working.clone();
                        w.vector_items = None;
                        s.engine.apply_edit(layer_core::Edit::Working(w)).map_err(error)?;
                    }
                    (s.rulers.selected, s.rulers.edge_target, s.rulers.selected_line) = (Some(id), None, None);
                }
            }
            Ok(())
        })?;
        Ok(true)
    }

    fn keeps_finger_object_command(command: CommandId) -> bool {
        matches!(command, CommandId::Move | CommandId::ScaleRotate | CommandId::EditPoints
            | CommandId::CorrectLine | CommandId::Text)
    }

    fn keeps_finger_object_canvas(tool: LayerCanvasTool) -> bool {
        matches!(tool, LayerCanvasTool::Move | LayerCanvasTool::Transform | LayerCanvasTool::EditPoints
            | LayerCanvasTool::CorrectLine | LayerCanvasTool::Text)
    }

    fn keeps_finger_object(&self, action: &UiAction) -> bool {
        match action.unscoped() {
            UiAction::Invoke { command }
            | UiAction::ChooseToolVariant { variant: ToolVariant::Command { command }, .. } => {
                Self::keeps_finger_object_command(*command)
            }
            UiAction::Layer { action: LayerAction::Tool { tool } } => Self::keeps_finger_object_canvas(*tool),
            UiAction::CycleTool { family } => Self::keeps_finger_object_command(self.next_cycle_tool_command(*family)),
            UiAction::PreviousTool => self.interaction.tools[1].is_some_and(|t| Self::keeps_finger_object_canvas(t.canvas)),
            _ => false,
        }
    }

    pub(super) fn release_finger_object(&mut self, restore_layer: bool) -> Result<UiChange, String> {
        let Some(hold) = self.finger.object.take() else { return Ok(UiChange::default()) };
        self.release_finger_object_hold(hold, restore_layer, true)?;
        Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR, true))
    }

    pub(super) fn let_go_of_finger_object(&mut self, restore_layer: bool) {
        if let Ok(released) = self.release_finger_object(restore_layer) { self.defer_publication(released); }
    }

    fn release_finger_object_hold(&mut self, hold: FingerObjectHold, restore_layer: bool, restore_tool: bool) -> Result<(), String> {
        self.with_finger_object(|s| {
            if restore_layer && !restore_tool && s.typing.open() { s.finish_text()?; }
            s.rulers.selected = restore_layer.then_some(hold.ruler).flatten().filter(|id| s.engine.document().rulers().any(|r| r.id == *id));
            if restore_layer {
                let doc = s.engine.document();
                let w = Self::restored_working(doc, &hold.working);
                if w != doc.working { let _ = s.engine.apply_edit(layer_core::Edit::Working(w)); }
                if let Some(target) = hold.selection_mask { let _ = s.begin_selection_mask(target); }
            }
            if restore_tool && s.current_tool_choice() != hold.tool {
                if s.state.brush.preset == hold.tool.preset && s.is_erasing() == hold.tool.erasing { s.object_tool(hold.tool.canvas)?; }
                else {
                    let restored = s.restore(crate::interaction::Restore::Tool(hold.tool))?;
                    s.defer_publication(restored);
                }
            }
            Ok(())
        })
    }

    pub(super) fn drop_finger_object_for_action(&mut self, action: &UiAction) -> u32 {
        if self.finger.object_applying || self.finger.object.is_none() { return 0; }
        let a = action.unscoped();
        if held_actions::selects_tool(action)
            || matches!(a, UiAction::PreviousTool | UiAction::ChooseToolVariant { .. }
                | UiAction::Balloon { action: BalloonAction::SetShape { .. } })
        {
            if matches!(a, UiAction::PreviousTool) && self.previous_tool_restore().is_none() { return 0; }
            if self.keeps_finger_object(action) {
                self.finger.object = None;
                self.refresh_document(); self.refresh_tools(); self.refresh_commands();
                self.layer_interaction.changed = true;
                return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR;
            }
            if let Some(hold) = self.finger.object.take() {
                let _ = self.release_finger_object_hold(hold, true, false);
                return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR;
            }
        } else if matches!(a, UiAction::SelectLayer { .. }
            | UiAction::Layer { action: LayerAction::Select { .. } | LayerAction::SelectContent { .. } | LayerAction::SelectRow { .. }
                | LayerAction::ToggleSelection { .. } | LayerAction::SelectAdjacent { .. } | LayerAction::SelectAllLayers { .. }
                | LayerAction::New { .. } | LayerAction::NewVector | LayerAction::NewBelow | LayerAction::Duplicate { .. } }
            | UiAction::Invoke { command: CommandId::AddLayer | CommandId::NewVectorLayer })
        {
            self.let_go_of_finger_object(false);
            return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR;
        }
        0
    }
}
