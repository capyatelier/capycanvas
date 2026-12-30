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
        EdgeTarget::QuickMenu { edge } => UiAction::QuickMenu {
            action: QuickMenuAction::Resize { edge, phase, position, viewport },
        },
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

    fn pending_grab(&self, layout: &ResolvedLayout, point: [f32; 2], kind: PointerKind, contact: EdgeContact) -> Option<EdgeGrab> {
        if self.canvas_owns_edge(layout, point, kind) { return None; }
        let docks = &self.state.workspace.layout;
        let narrows = |edge: contact_gestures::EdgeReach<EdgeTarget>| layout.dividers.iter()
            .find(|d| edge.target == EdgeTarget::Divider { id: d.id, axis: d.axis })
            .and_then(|d| docks.owner_resize(d, layout, point[1]))
            .is_some_and(|owner| docks.owner_open(owner.owner) && owner.narrows());
        layout.edge_grab_at(point, kind, contact, self.finger_drawing())
            .filter(|grab| !grab.must_cross || grab.edges[0].is_some_and(narrows))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_touch(&mut self, id: u64, phase: ContactPhase, position: [f32; 2],
        viewport: [f32; 2], gesture_candidate: bool, time_ns: u64,
        cancel_reason: TouchCancelReason) -> Result<InputReply, String> {
        self.canvas_touch_nav(id, phase, position, viewport, gesture_candidate, false, time_ns, cancel_reason, &[])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_touch_nav(&mut self, id: u64, phase: ContactPhase, position: [f32; 2],
        viewport: [f32; 2], gesture_candidate: bool, navigation_only: bool, time_ns: u64,
        cancel_reason: TouchCancelReason, dismiss_surfaces: &[SurfaceId]) -> Result<InputReply, String> {
        if phase == ContactPhase::Down {
            self.touch.navigation_only = navigation_only || (self.touch.navigation_only && self.touch.contacts.active());
        }
        let gesture_candidate = gesture_candidate && !self.touch.navigation_only;
        let pointer = |phase| UiInput::Pointer { id, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position, time_ns };
        let active = self.edge_contacts.active.is_some_and(|edge| edge.id == id);
        let held = if phase == ContactPhase::Cancel { UiChange::default() } else { self.advance_due_touch(time_ns)? };
        let canvas_holds = !gesture_candidate || self.eyedropper.picking.touch == Some(id) || self.operation.dragging();
        if canvas_holds && self.edge_contacts.pending.is_some_and(|edge| edge.id == id) {
            self.edge_contacts.pending = None;
        }
        let pending = self.edge_contacts.pending.is_some_and(|edge| edge.id == id);
        if active || pending || phase == ContactPhase::Down && gesture_candidate {
            let scale = self.state.camera.viewport[0] as f32 / viewport[0].max(1.);
            let point = position.map(|value| value / scale.max(f32::EPSILON));
            let mut edge = self.input(UiInput::EdgeContact { id, phase, kind: PointerKind::Touch,
                contact: EdgeContact::Free, position: point, viewport, time_ns })?;
            if !active && edge.handled && phase == ContactPhase::Move {
                let cancelled = self.input_inner(pointer(ContactPhase::Cancel), TouchCancelReason::Rollback, &[])?;
                edge.change = edge.change.merged(cancelled.change);
                edge.cancel_paint = true;
                edge.paint_cancelled = cancelled.paint_cancelled;
            }
            if active || edge.handled || edge.edge_hold {
                edge.change = held.merged(edge.change);
                return Ok(edge);
            }
        }
        let mut reply = self.input_inner(pointer(phase), cancel_reason, dismiss_surfaces)?;
        reply.change = held.merged(reply.change);
        Ok(reply)
    }

    pub fn phone_sheet_edge_revision(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let (kind, phone) = (self.state.active_phone_sheet()?, self.phone_layout()?);
        let policy = phone.sheet_policy(kind, None, false);
        if !policy.show_grip || policy.layout.full_page { return None; }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (kind, self.state.phone.sheet_serial, policy.edge as u8, phone.viewport.map(f32::to_bits)).hash(&mut hash);
        Some(hash.finish())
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
                    self.edge_contacts.pending = self.pending_grab(&layout, position, kind, contact)
                        .map(|grab| PendingEdge { id, kind, contact, grab, revision: self.edge_workspace_revision() });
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
