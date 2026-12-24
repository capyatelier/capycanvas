use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerGesture {
    Opacity(u64),
    Contents(u64),
    Merge(u64, u64),
}

impl LayerGesture {
    pub fn recognized(rows: [u64; 2], intent: contact_gestures::Intent,
        pinch: Option<contact_gestures::PairMotion>, slop: f32) -> Option<Self> {
        use contact_gestures::Intent;
        let [first, last] = rows;
        match intent {
            Intent::Tap(2) if first == last => Some(Self::Opacity(first)),
            Intent::Hold if first == last => Some(Self::Contents(first)),
            Intent::Transform | Intent::QuickPinch { .. } | Intent::Tap(2) if first != last
                && pinch.is_some_and(|p| p.converged(slop, 0.55)) => Some(Self::Merge(first, last)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct LayerTouches {
    pub epoch: u64,
    pub revision: u64,
    contacts: contact_gestures::Contacts,
    rows: [Option<u64>; 2],
    latched_policy: Option<contact_gestures::Policy>,
}

impl LayerTouches {
    pub(super) fn pending(&self) -> bool {
        self.contacts.repeat_fingers() == 2 && self.rows[0] == self.rows[1] && self.contacts.decided().is_none() && self.contacts.repeat_pending()
    }
    pub(super) fn hold_deadline(&self) -> Option<u64> { self.contacts.repeat_deadline() }
    pub(super) fn cancel(&mut self) { self.contacts.cancel(); self.latched_policy = None; }
    pub(super) fn advance(&mut self, now_ns: u64) -> Option<LayerGesture> {
        if self.pending() && self.contacts.advance(now_ns).is_some() { Some(LayerGesture::Contents(self.rows[0]?)) } else { None }
    }
    pub(super) fn contact(&mut self, input: &UiInput, epoch: u64, revision: u64, policy: TouchPolicy) -> (bool, Option<LayerGesture>) {
        use contact_gestures::Intent;
        let UiInput::LayerTouch { surface, id, phase, position, row, time_ns } = *input else { return (false, None); };
        if phase == ContactPhase::Down && !self.contacts.active() {
            self.epoch = epoch;
            self.revision = revision;
            self.rows = [None; 2];
            self.latched_policy = Some(policy.into());
        }
        let active_policy = self.latched_policy.unwrap_or_else(|| policy.into());
        if !self.contacts.in_scope(surface, phase.into()) || (phase != ContactPhase::Down && self.contacts.contact_position(id).is_none()) {
            return (false, None);
        }
        if phase == ContactPhase::Down && let Some(slot) = self.rows.get_mut(self.contacts.repeat_fingers()) { *slot = row; }
        let eligible = self.epoch == epoch && (phase != ContactPhase::Down || (row.is_some() && !self.contacts.lifting()));
        let intent = self.contacts.contact(id, phase.into(), Some(position), time_ns, active_policy, eligible);
        let action = match self.rows {
            [Some(first), Some(last)] if phase == ContactPhase::Up => {
                let pair = self.contacts.released_pair();
                intent.or_else(|| pair.map(|_| Intent::Transform))
                    .and_then(|kind| LayerGesture::recognized([first, last], kind, pair, active_policy.slop))
            }
            _ => None,
        };
        if !self.contacts.active() { self.latched_policy = None; }
        (self.contacts.peak() >= 2, action)
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn layer_touch_input(&mut self, mut input: UiInput) -> Result<InputReply, String> {
        if let UiInput::LayerTouch { ref mut row, .. } = input {
            *row = row.filter(|id| self.state.layers.iter().any(|layer| layer.id == *id));
        }
        let eligible = !self.workspace_transition && !self.workspace_read_only() && !self.state.settings_open && self.require_idle().is_ok();
        let (handled, action) = self.layer_interaction.touches.contact(&input, self.state.document_file.epoch, self.engine.document().revision, self.interaction.touch_policy);
        let mut change = UiChange::default();
        if !eligible { self.layer_interaction.touches.cancel(); }
        if eligible && let Some(action) = action { change = self.perform_layer_gesture(self.layer_interaction.touches.epoch, Some(self.layer_interaction.touches.revision), self.layer_interaction.touches.contacts.scope(), action)?; }
        change.canvas_wake |= self.layer_interaction.touches.pending();
        Ok(InputReply { handled, change, ..Default::default() })
    }
    pub(super) fn advance_layer_touches(&mut self, now_ns: u64) -> Result<u32, String> {
        if self.state.document_file.epoch != self.layer_interaction.touches.epoch || self.workspace_transition
            || self.workspace_read_only() || self.state.settings_open || self.require_idle().is_err() {
            self.layer_interaction.touches.cancel();
        }
        let Some(action) = self.layer_interaction.touches.advance(now_ns) else { return Ok(0); };
        Ok(self.perform_layer_gesture(self.layer_interaction.touches.epoch, Some(self.layer_interaction.touches.revision), self.layer_interaction.touches.contacts.scope(), action)?.regions)
    }
    pub(super) fn perform_layer_gesture(&mut self, document_epoch: u64, document_revision: Option<u64>, surface: u64, gesture: LayerGesture) -> Result<UiChange, String> {
        if self.state.document_file.epoch != document_epoch || self.workspace_transition || self.workspace_read_only()
            || self.state.settings_open || self.require_idle().is_err() { return Ok(UiChange::default()); }
        let exists = |id| self.state.layers.iter().any(|row| row.id == id);
        let live = match gesture {
            LayerGesture::Opacity(id) | LayerGesture::Contents(id) => exists(id),
            LayerGesture::Merge(first, last) => first != last && exists(first) && exists(last)
                && document_revision.is_none_or(|rev| self.engine.document().revision == rev),
        };
        if !live { return Ok(UiChange::default()); }
        match gesture {
            LayerGesture::Opacity(id) => {
                if self.state.layer_tools.editing_layer.as_ref().is_none_or(|layer| layer.id != id || layer.mask_selected) {
                    let selected = self.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: false } })?;
                    self.defer_publication(selected);
                }
                if self.state.layer_tools.controls.opacity {
                    self.state.layer_tools.opacity_popup = Some(id);
                    self.state.layer_tools.opacity_surface = surface;
                    self.state.layer_tools.opacity_generation = self.state.revision.wrapping_add(1);
                }
                Ok(self.changed(regions::DOCUMENT, false))
            }
            LayerGesture::Contents(id) => self.dispatch(UiAction::Selection { action: SelectionAction::LoadThumbnail {
                id, mask: false, shift: false, alt: false,
            } }),
            LayerGesture::Merge(first, last) => {
                self.merge(layer_core::MergeKind::Range { first: occurrence_handle(first)?, last: occurrence_handle(last)? })?;
                self.refresh_document();
                Ok(self.changed(regions::DOCUMENT | regions::BRUSH, true))
            }
        }
    }
}

#[cfg(test)]
#[path = "layer_gesture_tests.rs"]
mod tests;
