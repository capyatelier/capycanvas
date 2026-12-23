use super::*;

#[derive(Clone, Copy)]
struct ActiveEdge {
    id: u64,
    target: EdgeTarget,
    motion: EdgeMotion,
    viewport: [f32; 2],
}

#[derive(Default)]
pub(crate) struct EdgeContacts {
    pending: Option<PendingEdge>,
    active: Option<ActiveEdge>,
    sheet: Option<SheetContact>,
}

#[derive(Clone, Copy)]
struct SheetContact {
    id: u64,
    revision: u64,
    down: ([f32; 2], u64),
    pressed: [f32; 2],
    grab: Option<contact_gestures::EdgeGrab<contact_gestures::Axis>>,
    held: bool,
}

impl SheetContact {
    fn sample(&self, phase: ContactPhase, position: [f32; 2], time_ns: u64) -> SheetEdgeSample {
        SheetEdgeSample { id: self.id, phase, position, time_ns, revision: self.revision }
    }
}

#[derive(Clone, Copy)]
struct PendingEdge {
    id: u64,
    revision: u64,
    kind: PointerKind,
    contact: EdgeContact,
    grab: EdgeGrab,
}

fn edge_action(target: EdgeTarget, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2]) -> UiAction {
    match target {
        EdgeTarget::Divider { id, .. } => UiAction::DragDivider { id, phase, position, viewport },
        EdgeTarget::Floating { group, edge } => UiAction::ResizeFloating { group, edge, phase, position, viewport },
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn edge_workspace_revision(&self) -> u64 {
        crate::layout::edge_workspace_revision(self.managed_workspace.as_ref().map(|w| w.id.as_str()), self.workspace_layout_generation().unwrap_or(0))
    }

    fn canvas_owns_edge(&self, layout: &ResolvedLayout, point: [f32; 2], kind: PointerKind) -> bool {
        if kind != PointerKind::Touch || !layout.work_area.contains(point[0], point[1]) { return false; }
        let scale = self.logical_viewport.map_or(1., |v| (self.state.camera.viewport[0] as f32 / v[0]).max(f32::EPSILON));
        self.object_touch_hit(point.map(|n| n * scale))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_touch(&mut self, id: u64, phase: ContactPhase, position: [f32; 2],
        viewport: [f32; 2], gesture_candidate: bool, gestures_only: bool, time_ns: u64,
        cancel_reason: TouchCancelReason) -> Result<InputReply, String> {
        if phase == ContactPhase::Down {
            if !self.touch.contacts.active() {
                self.touch.gestures_only = gestures_only;
                self.touch.down_pen_recent = gestures_only;
            } else {
                self.touch.down_pen_recent |= gestures_only;
            }
        }
        self.touch.current_pen_recent = gestures_only;
        let gesture_candidate = gesture_candidate && !self.touch.gestures_only;
        let pointer = |phase| UiInput::Pointer { id, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position, time_ns };
        let active = self.edge_contacts.active.is_some_and(|edge| edge.id == id);
        if !gesture_candidate && self.edge_contacts.pending.is_some_and(|edge| edge.id == id) {
            self.edge_contacts.pending = None;
        }
        let pending = self.edge_contacts.pending.is_some_and(|edge| edge.id == id);
        if active || pending || phase == ContactPhase::Down && gesture_candidate {
            let scale = self.state.camera.viewport[0] as f32 / viewport[0].max(1.);
            let point = position.map(|value| value / scale.max(f32::EPSILON));
            let mut edge = self.input(UiInput::EdgeContact { id, phase, kind: PointerKind::Touch,
                contact: EdgeContact::Free, position: point, viewport, time_ns })?;
            if !active && edge.handled && phase == ContactPhase::Move {
                let cancelled = self.input_inner(pointer(ContactPhase::Cancel), TouchCancelReason::Rollback)?;
                edge.change = edge.change.merged(cancelled.change);
                edge.cancel_paint = true;
                edge.paint_cancelled = cancelled.paint_cancelled;
            }
            if active || edge.handled || edge.edge_hold {
                self.touch.current_pen_recent = false;
                return Ok(edge);
            }
        }
        let out = self.input_inner(pointer(phase), cancel_reason);
        self.touch.current_pen_recent = false;
        out
    }

    pub fn phone_sheet_edge_revision(&self) -> Option<u64> {
        self.phone_sheet_edge().map(|(revision, _)| revision)
    }

    fn phone_sheet_edge(&self) -> Option<(u64, contact_gestures::Axis)> {
        use std::hash::{Hash, Hasher};
        let (kind, phone) = (self.state.active_phone_sheet()?, self.phone_layout()?);
        let policy = phone.sheet_policy(kind, None, false);
        if !policy.show_grip || policy.layout.full_page { return None; }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (kind, self.state.phone.sheet_serial, policy.edge as u8, phone.viewport.map(f32::to_bits)).hash(&mut hash);
        Some((hash.finish(), policy.edge.axis().into()))
    }

    pub fn sheet_edge_touch(&mut self, id: u64, phase: ContactPhase, position: [f32; 2],
        viewport: [f32; 2], revision: Option<u64>, time_ns: u64) -> Result<Option<InputReply>, String> {
        use contact_gestures::{EdgeGrabProgress as P, EdgeReach};
        let tracked = self.edge_contacts.sheet.filter(|sheet| sheet.id == id);
        if tracked.is_none() && (phase != ContactPhase::Down || revision.is_none()) { return Ok(None); }
        let scale = self.state.camera.viewport[0] as f32 / viewport[0].max(1.);
        let point = position.map(|value| value / scale.max(f32::EPSILON));
        let live = self.phone_sheet_edge().filter(|_| !self.finger_drawing());
        let Some(mut contact) = tracked else {
            let Some((live, axis)) = live.filter(|(live, _)| revision == Some(*live)) else { return Ok(None) };
            if self.object_touch_hit(position) { return Ok(None); }
            let mut edges = [None; 2];
            edges[usize::from(axis == contact_gestures::Axis::Vertical)] = Some(EdgeReach { target: axis, line: point, distance: 0. });
            self.edge_contacts.sheet = contact_gestures::EdgeGrab::new(point, edges, None)
                .map(|grab| SheetContact { id, revision: live, down: (point, time_ns), pressed: position, grab: Some(grab), held: false });
            let mut reply = self.canvas_touch(id, phase, position, viewport, false, false, time_ns, TouchCancelReason::Rollback)?;
            reply.edge_pending = self.edge_contacts.sheet.is_some();
            return Ok(Some(reply));
        };
        let mut reply = InputReply::default();
        let same_sheet = self.phone_sheet_edge_revision() == Some(contact.revision);
        let eligible = !contact.held && revision == Some(contact.revision) && live.is_some_and(|(live, _)| live == contact.revision);
        let progress = match contact.grab.as_mut() {
            None => {
                reply.handled = true;
                reply.sheet_edge[0] = Some(contact.sample(phase, point, time_ns));
                self.edge_contacts.sheet = (!matches!(phase, ContactPhase::Up | ContactPhase::Cancel)).then_some(contact);
                return Ok(Some(reply));
            }
            Some(grab) if phase == ContactPhase::Move && eligible => grab.track(point),
            Some(_) => P::Abandoned,
        };
        self.edge_contacts.sheet = None;
        match progress {
            P::Pending => {
                (reply.edge_pending, reply.edge_hold) = (true, true);
                self.edge_contacts.sheet = Some(contact);
            }
            P::Claimed(_) => {
                reply = self.canvas_touch(id, ContactPhase::Cancel, position, viewport, false, false, time_ns, TouchCancelReason::Rollback)?;
                (reply.handled, reply.cancel_paint) = (true, true);
                reply.sheet_edge = [Some(contact.sample(ContactPhase::Down, contact.down.0, contact.down.1)), Some(contact.sample(ContactPhase::Move, point, time_ns))];
                contact.grab = None;
                self.edge_contacts.sheet = Some(contact);
            }
            P::Abandoned if same_sheet && phase != ContactPhase::Cancel => reply.sheet_press = Some(contact.pressed),
            P::Abandoned => return Ok(None),
        }
        Ok(Some(reply))
    }

    pub(crate) fn hold_sheet_edge_contact(&mut self, id: u64) {
        if let Some(sheet) = self.edge_contacts.sheet.as_mut().filter(|sheet| sheet.id == id) { sheet.held = true; }
    }

    pub fn cancel_sheet_edge_contact(&mut self) -> Option<SheetEdgeSample> {
        let contact = self.edge_contacts.sheet.take()?;
        contact.grab.is_none().then(|| contact.sample(ContactPhase::Cancel, contact.down.0, contact.down.1))
    }

    pub(crate) fn edge_catching_up(&self) -> bool {
        self.edge_contacts.active.is_some_and(|active| active.motion.moving())
    }

    pub(crate) fn edge_contact_input(&mut self, input: UiInput) -> Result<InputReply, String> {
        let mut reply = InputReply::default();
        if self.workspace_transition || self.workspace_read_only() {
            reply.change = self.cancel_edge_contact()?;
            return Ok(reply);
        }
        if let UiInput::EdgeDoublePress { kind, contact, previous_position, position, viewport } = input {
            let layout = self.layout(viewport);
            let finger_drawing = self.finger_drawing();
            if let Some(id) = layout.edge_reset_at(position, kind, contact, finger_drawing)
                && previous_position.is_none_or(|point| layout.edge_reset_at(point, kind, contact, finger_drawing) == Some(id)) {
                reply.change = self.dispatch(UiAction::ResetColumnWidth { id, viewport })?;
                reply.handled = true;
            }
            return Ok(reply);
        }
        let UiInput::EdgeContact { id, phase, kind, contact, position, viewport, time_ns } = input else {
            return Ok(reply);
        };
        if phase == ContactPhase::Down && let Some(active) = self.edge_contacts.active.filter(|active| active.id == id) {
            self.edge_contacts.active = None;
            reply.change = self.dispatch(edge_action(active.target, ContactPhase::Cancel, active.motion.point, active.viewport))?;
        }
        if let Some(mut active) = self.edge_contacts.active.filter(|active| active.id == id) {
            active.motion.point = position;
            reply.handled = true;
            reply.edge_cursor = Some(active.target.cursor());
            reply.change = if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                self.edge_contacts.active = None;
                self.dispatch(edge_action(active.target, phase, position, active.viewport))?
            } else {
                let point = active.motion.sample(time_ns);
                self.edge_contacts.active = Some(active);
                self.dispatch(edge_action(active.target, ContactPhase::Move, point, active.viewport))?
            };
            return Ok(reply);
        }
        let pending = self.edge_contacts.pending.take();
        match phase {
            ContactPhase::Down => {
                if pending.is_some_and(|pending| pending.id != id) {
                    self.edge_contacts.pending = pending.filter(|_| kind != PointerKind::Touch);
                    reply.edge_retired = self.edge_contacts.pending.is_none();
                    return Ok(reply);
                }
                if self.edge_contacts.active.is_none() {
                    let layout = self.layout(viewport);
                    let canvas_owns = self.canvas_owns_edge(&layout, position, kind);
                    let finger_drawing = self.finger_drawing();
                    self.edge_contacts.pending = if canvas_owns { None } else { layout.edge_grab_at(position, kind, contact, finger_drawing).map(|grab| PendingEdge { id, kind, contact, grab, revision: self.edge_workspace_revision() }) };
                }
                reply.edge_pending = self.edge_contacts.pending.is_some_and(|pending| pending.id == id);
                reply.edge_select_on_release = reply.edge_pending && self.edge_contacts.pending.is_some_and(|pending| pending.grab.resizes(Axis::Vertical));
            }
            ContactPhase::Move => {
                let Some(mut pending) = pending.filter(|pending| pending.id == id && pending.kind == kind) else {
                    self.edge_contacts.pending = pending;
                    return Ok(reply);
                };
                match pending.grab.track(position) {
                    EdgeGrabProgress::Pending => {
                        reply.edge_pending = true;
                        reply.edge_hold = pending.grab.resizes(Axis::Vertical);
                        self.edge_contacts.pending = Some(pending);
                    }
                    EdgeGrabProgress::Abandoned => {}
                    EdgeGrabProgress::Claimed(target) => {
                        if kind == PointerKind::Touch {
                            let live = self.layout(viewport).edge_grab_at(pending.grab.origin(), kind, pending.contact, self.finger_drawing());
                            if pending.revision != self.edge_workspace_revision() || !live.is_some_and(|mut grab|
                                grab.track(position) == EdgeGrabProgress::Claimed(target) && grab.anchor(position) == pending.grab.anchor(position)) {
                                return Ok(reply);
                            }
                        }
                        reply.change = self.dispatch(edge_action(target, ContactPhase::Down, pending.grab.anchor(position), viewport))?;
                        self.edge_contacts.active = Some(ActiveEdge {
                            id,
                            target,
                            motion: EdgeMotion::new(pending.grab, position, time_ns),
                            viewport,
                        });
                        reply.handled = true;
                        reply.change.canvas_wake = true;
                        reply.edge_cursor = Some(target.cursor());
                    }
                }
            }
            ContactPhase::Up | ContactPhase::Cancel => {
                self.edge_contacts.pending = pending.filter(|pending| pending.id != id);
            }
        }
        Ok(reply)
    }

    pub(crate) fn advance_edge_contact(&mut self, now_ns: u64) -> Result<UiChange, String> {
        let Some(mut active) = self.edge_contacts.active.filter(|active| active.motion.moving()) else {
            return Ok(UiChange::default());
        };
        let point = active.motion.sample(now_ns);
        self.edge_contacts.active = Some(active);
        self.dispatch(edge_action(active.target, ContactPhase::Move, point, active.viewport))
    }

    pub(crate) fn cancel_edge_contact(&mut self) -> Result<UiChange, String> {
        self.edge_contacts.pending = None;
        if let Some(active) = self.edge_contacts.active.take() {
            return self.dispatch(edge_action(active.target, ContactPhase::Cancel, active.motion.point, active.viewport));
        }
        Ok(UiChange::default())
    }
}

#[cfg(test)]
#[path = "edge_contact_tests.rs"]
mod tests;
