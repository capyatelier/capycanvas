use std::collections::VecDeque;

use super::*;

pub(crate) const MAX_STEPS: usize = 32;

#[derive(Clone, Debug)]
pub(crate) struct Steps<T> {
    states: VecDeque<T>,
    cursor: usize,
}

impl<T> Default for Steps<T> {
    fn default() -> Self { Self { states: VecDeque::new(), cursor: 0 } }
}

impl<T> Steps<T> {
    pub(crate) fn seed(&mut self, initial: T) { self.states.clear(); self.states.push_back(initial); self.cursor = 0; }
    pub(crate) fn current(&self) -> Option<&T> { self.states.get(self.cursor) }
    pub(crate) fn current_mut(&mut self) -> Option<&mut T> { self.states.get_mut(self.cursor) }
    pub(crate) fn state(&self, differs: impl FnOnce(&T) -> bool) -> (bool, bool, bool) {
        (self.cursor > 0, self.cursor + 1 < self.states.len(), self.current().is_some_and(differs))
    }
    pub(crate) fn peek(&self, redo: bool) -> Option<&T> {
        if redo { self.states.get(self.cursor + 1) } else { self.cursor.checked_sub(1).and_then(|i| self.states.get(i)) }
    }
    pub(crate) fn commit(&mut self, redo: bool) {
        if redo { if self.cursor + 1 < self.states.len() { self.cursor += 1; } }
        else { self.cursor = self.cursor.saturating_sub(1); }
    }
    pub(crate) fn record_if_changed(&mut self, same: impl FnOnce(&T) -> bool, capture: impl FnOnce() -> T) -> bool {
        let Some(current) = self.current() else { return false };
        if same(current) { return false; }
        self.states.truncate(self.cursor + 1);
        self.states.push_back(capture());
        if self.states.len() > MAX_STEPS + 1 { self.states.pop_front(); }
        self.cursor = self.states.len() - 1;
        true
    }
    pub(crate) fn keep_newest_within(&mut self, budget: usize, added: impl Fn(&T, &T) -> usize) {
        let mut spent = 0;
        let kept = (1..self.states.len()).rev().take_while(|&i| { spent += added(&self.states[i - 1], &self.states[i]); spent <= budget }).count().max(1);
        let dropped = self.states.len().saturating_sub(kept + 1);
        self.states.drain(..dropped);
        self.cursor = self.cursor.saturating_sub(dropped);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalStepHistory {
    Disabled,
    UndoSlider,
    Undo,
    Redo,
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn is_step_setting(&self, setting_id: &str) -> bool {
        (self.operation.transforming() && setting_id.starts_with("transform_"))
            || (self.cropping() && setting_id.starts_with("crop_"))
            || (self.refining_edge() && setting_id == super::refine_edge::EDGE_WIDTH)
    }
    pub(super) fn step_setting_held(&self) -> bool {
        self.controls.active_setting.as_ref().is_some_and(|e| self.is_step_setting(&e.setting_id))
    }
    pub(super) fn settle_open_step(&mut self) -> u32 {
        if self.operation.dragging() || self.operation.nudging() || self.objects.busy()
            || self.step_setting_held() || self.mode_apply_pending() || self.content_bounds.opening_transform()
        {
            return 0;
        }
        let recorded = if self.operation.transforming() { self.operation.settle_transform_step() }
            else if self.cropping() { self.settle_crop_step() }
            else if self.refining_edge() { self.settle_edge_width() }
            else if self.objects.placing() { self.settle_placement_step() }
            else { return 0 };
        if recorded && self.refresh_commands() { regions::COMMANDS } else { 0 }
    }
    pub(super) fn local_transform_history(&self, redo: bool) -> Option<LocalStepHistory> {
        if self.mode_apply_pending() && !self.refining_edge() { return None; }
        if self.content_bounds.opening_transform() { return Some(LocalStepHistory::Disabled); }
        let (can_undo, can_redo, differs) = if self.operation.transforming() { self.operation.transform_step_state() }
            else if self.cropping() { self.crop_step_state() }
            else if self.refining_edge() { self.edge_step_state() }
            else if self.objects.placing() { self.objects.placement_step_state() }
            else { return None };
        if self.operation.dragging() || self.operation.nudging() || self.objects.busy() || !self.refining_edge() && self.has_pending_preview_input() {
            return Some(LocalStepHistory::Disabled);
        }
        if self.step_setting_held() {
            return Some(if redo { LocalStepHistory::Disabled }
                else if differs { LocalStepHistory::UndoSlider }
                else if can_undo { LocalStepHistory::Undo }
                else { LocalStepHistory::Disabled });
        }
        Some(if redo { if can_redo { LocalStepHistory::Redo } else { LocalStepHistory::Disabled } }
            else if can_undo { LocalStepHistory::Undo } else { LocalStepHistory::Disabled })
    }
    pub(super) fn retire_held_step_slider(&mut self) {
        if let Some(surface) = self.controls.active_setting.as_ref().filter(|e| self.is_step_setting(&e.setting_id)).map(|e| e.surface) {
            let _ = self.invalidate_controls(surface.bit());
        }
    }
    pub(super) fn restore_step_cursor(&mut self) -> Result<(), String> {
        if self.operation.transforming() { self.restore_transform_cursor() }
        else if self.cropping() { self.restore_crop_cursor(); Ok(()) }
        else if self.refining_edge() { self.restore_edge_cursor(); Ok(()) }
        else { Ok(()) }
    }
    pub(super) fn invoke_local_step_history(&mut self, local: LocalStepHistory) -> Result<(u32, bool), String> {
        use regions::{BRUSH, COMMANDS, DOCUMENT};
        let step = |this: &mut Self, redo: bool| if this.operation.transforming() { this.step_transform_history(redo) }
            else if this.cropping() { this.step_crop_history(redo); Ok(()) }
            else if this.refining_edge() { this.step_edge_history(redo); Ok(()) }
            else if this.objects.placing() { this.step_placement_history(redo) }
            else { Ok(()) };
        match local {
            LocalStepHistory::Disabled => Ok((0, false)),
            LocalStepHistory::UndoSlider => { self.retire_held_step_slider(); Ok((BRUSH | DOCUMENT | COMMANDS, true)) }
            LocalStepHistory::Undo => { self.retire_held_step_slider(); step(self, false)?; Ok((BRUSH | DOCUMENT | COMMANDS, true)) }
            LocalStepHistory::Redo => { step(self, true)?; Ok((BRUSH | DOCUMENT | COMMANDS, true)) }
        }
    }
}
