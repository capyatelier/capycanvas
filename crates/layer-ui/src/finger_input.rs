use super::*;
use std::collections::BTreeSet;

struct Draft {
    working: layer_core::WorkingState,
    tool: LayerCanvasTool,
    path: Vec<layer_core::Point>,
    paths: vector_paths::VectorPaths,
    points: vector_points::VectorPoints,
    selection: selection_tools::SelectionTools,
}
struct Contact {
    id: u64,
    time_ns: u64,
    camera: Camera,
    draft: Option<Draft>,
}
#[derive(Default)]
pub(super) struct FingerInput {
    pub(super) device: DeviceClass,
    rejected: BTreeSet<u64>,
    pen: Option<u64>,
    contact: Option<Contact>,
    pub raw: Option<u64>,
    pub withdrawn: bool,
    pub admitted_pen: bool,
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
        if self.finger.raw.is_some() || self.finger.has_contact() { self.withdraw_finger(&mut merged)?; }
        if self.touch.contacts.active() { self.touch.clear(); }
        Ok(merged)
    }
    pub fn set_device_class(&mut self, device: DeviceClass) -> UiChange {
        self.finger.device = device;
        self.state.phone.device_class = device;
        let (bounds_changed, followed) = self.sync_work_area();
        let props_changed = self.text_properties() != self.letters.shown_properties;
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
    pub fn finger_drawing(&self) -> bool { self.finger_mode() == FingerDrawing::On }
    pub(crate) fn one_finger_drag_menu(&self) -> ContextMenu {
        let localization = self.localization();
        let items = FingerDrawing::ALL.iter().enumerate().map(|(index, mode)| {
            ContextMenuItem::command(mode.localized_label(localization).to_string(), UiAction::Preferences {
                action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, value: PreferenceValue::Choice(index as u32) } }).radio(*mode == self.state.settings.finger_drawing)
        }).collect();
        let settings = ContextMenuItem::command(localization.text(MessageId::SETTINGS_MORE_TOUCH_SETTINGS).to_string(),
            UiAction::OpenSettings { page: SettingsPage::Touch });
        ContextMenu { title: localization.text(MessageId::SETTINGS_ONE_FINGER_DRAG).to_string(), sections: vec![items, vec![settings]] }
    }
    pub(super) fn capture_finger_draft(&mut self, event: &PenEvent) {
        if event.tool != layer_engine::ToolKind::Finger || event.phase != PenPhase::Down
            || self.finger.contact.as_ref().is_none_or(|contact| contact.draft.is_some() || contact.time_ns != event.timestamp_ns) { return; }
        let draft = Draft { working: self.engine.document().working.clone(), tool: self.layer_interaction.tool, path: self.layer_interaction.path.clone(),
            paths: self.vector_paths.clone(), points: self.vector_points.clone(), selection: self.selection_tools.clone() };
        self.finger.contact.as_mut().unwrap().draft = Some(draft);
    }
    fn release_finger_cursor(&mut self) {
        if self.cursor.event.is_some_and(|event| event.tool == layer_engine::ToolKind::Finger) { self.cursor.place(None); }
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
        if let Some(raw) = raw && let Some(event) = self.take_pen_cancel(raw, layer_engine::ToolKind::Finger) {
            self.bubble_stroke(event.phase, [event.surface_position.x, event.surface_position.y]);
            if !self.straight_line_pen(event) {
                self.admit_pen(event);
            }
        }
        self.cancel_perspective_rechoose();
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
                self.layer_interaction.tool = draft.tool;
                self.state.layer_tools.tool = draft.tool;
                self.layer_interaction.path = draft.path;
                self.vector_paths.restore_contact(draft.paths);
                self.vector_points = draft.points;
                self.selection_tools.restore_contact(draft.selection);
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
        reply.cancel_paint = true;
        reply.paint_cancelled = true;
        self.refresh_document();
        self.refresh_tools();
        self.refresh_commands();
        let bubbles = self.take_bubble_changes();
        reply.change = reply.change.merged(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CAMERA | bubbles, true));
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
                        && (self.finger_drawing()
                            || (self.finger_mode() == FingerDrawing::Auto && self.object_touch_hit(position))
                            || self.finger_types(position))
                        && self.interaction.pointer.is_none()
                        && !self.uses_fill_gesture() && self.navigation_mode().is_none()
                        && !self.zen_peek.swiping()
                        && !self.workspace_transition && !self.workspace_read_only() && !self.state.settings_open
                        && !self.interaction.facts.popup_open && self.state.command_search.is_none()
                        && self.eyedropper.picking.previous.is_none()
                        && !self.touch.contacts.active() {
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
}
