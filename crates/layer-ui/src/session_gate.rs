use crate::brush_library::{BrushLibraryReceipt, BrushOpEffect, DrawingPoint, QueuedBrushInput};
use crate::{
    CustomizationState, DockLayout, HeaderPresentation, HostRequestKind, LayoutChange, LayoutEdit,
    LayoutRead, LayoutRevision, Localizer, PanelMeasurement, Platform, ToolSlotMemory,
    UiAction, UiChange, UiSession, WorkspaceCommand, WorkspaceState, tools, workspace,
};
use layer_render::CanvasRenderer;
use serde::Serialize;
use std::collections::VecDeque;
use std::ops::Deref;

#[derive(Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Gated<T>(T);

impl<T> Gated<T> {
    const fn new(value: T) -> Self {
        Self(value)
    }

    pub fn snapshot(&self) -> T
    where
        T: Clone,
    {
        self.0.clone()
    }

    fn duplicate(&self) -> Self
    where
        T: Clone,
    {
        Self(self.0.clone())
    }

    fn inner_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> Deref for Gated<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: PartialEq> PartialEq<T> for Gated<T> {
    fn eq(&self, other: &T) -> bool {
        &self.0 == other
    }
}

impl<T: PartialEq> PartialEq<Gated<T>> for WorkspaceState
where
    WorkspaceState: PartialEq<T>,
{
    fn eq(&self, other: &Gated<T>) -> bool {
        self == &other.0
    }
}

impl PartialEq<Gated<tools::ToolMemory>> for tools::ToolMemory {
    fn eq(&self, other: &Gated<tools::ToolMemory>) -> bool {
        self == &other.0
    }
}

impl PartialEq<Gated<ToolSlotMemory>> for ToolSlotMemory {
    fn eq(&self, other: &Gated<ToolSlotMemory>) -> bool {
        self == &other.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GateError {
    Deferred,
    Failed(String),
}

impl From<String> for GateError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for GateError {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
}

pub(crate) type GateResult<T> = Result<T, GateError>;

use crate::session::deferred_edits::QueuedStroke;
type QueuedBrushEntry = (DrawingPoint, QueuedBrushInput, crate::control_offers::EditPlaces, QueuedStroke);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushOpQueue {
    pending: Option<DrawingPoint>,
    queued: VecDeque<QueuedBrushEntry>,
    replayed: Option<DrawingPoint>,
    active_action: Option<UiAction>,
    deferred: bool,
}

pub(crate) fn initial_gated_state(
    platform: Platform,
) -> (
    Gated<tools::ToolMemory>,
    Gated<ToolSlotMemory>,
    Gated<WorkspaceState>,
    Gated<workspace::WorkspaceHistory>,
    BrushOpQueue,
) {
    (
        Gated::new(tools::ToolMemory::default()),
        Gated::new(ToolSlotMemory::default()),
        Gated::new(WorkspaceState::for_platform(platform)),
        Gated::new(workspace::WorkspaceHistory::default()),
        BrushOpQueue::default(),
    )
}

pub(crate) struct SessionWrite<'a> {
    pub tools: &'a mut tools::ToolMemory,
    pub tool_slots: &'a mut ToolSlotMemory,
    pub workspace: &'a mut WorkspaceState,
    pub workspace_history: &'a mut workspace::WorkspaceHistory,
    pub customization: &'a mut CustomizationState,
    pub localization: &'a Localizer,
}

pub(crate) struct RuntimeLayoutMut<'a> {
    pub bottom_inset: &'a mut f32,
    pub titlebar_insets: &'a mut [f32; 3],
    pub header_presentation: &'a mut HeaderPresentation,
    pub layout_grid: &'a mut f32,
    pub measurements: &'a mut Vec<PanelMeasurement>,
    pub column_scroll: &'a mut Vec<(u32, f32)>,
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn has_queued_brush_input(&self) -> bool {
        self.has_pending_brush_op() || !self.brush_op_queue.queued.is_empty()
    }

    pub(crate) fn queued_brush_entries(&self) -> impl Iterator<Item = (&QueuedBrushInput, crate::control_offers::EditPlaces)> {
        self.brush_op_queue.queued.iter().map(|(_, input, places, _)| (input, *places))
    }

    pub(crate) fn queued_brush_inputs(&self) -> impl Iterator<Item = &QueuedBrushInput> {
        self.brush_op_queue.queued.iter().map(|(_, input, ..)| input)
    }

    pub(crate) fn queued_brush_actions(&self) -> impl Iterator<Item = &UiAction> {
        self.queued_brush_inputs().filter_map(|input| match input {
            QueuedBrushInput::Action(action) => Some(action),
            _ => None,
        })
    }

    pub(crate) fn queued_brush_actions_with_places(&self) -> impl Iterator<Item = (&UiAction, crate::control_offers::EditPlaces)> {
        self.brush_op_queue.queued.iter().filter_map(|(_, input, places, _)| match input {
            QueuedBrushInput::Action(action) => Some((action, *places)),
            _ => None,
        })
    }

    pub(crate) fn has_pending_brush_op(&self) -> bool {
        self.brush_op_queue.pending.is_some()
    }

    pub(crate) fn brush_op_pending_here(&self) -> bool {
        let here = self.drawing_point();
        self.brush_op_queue.pending.is_some_and(|at| at.meets(here) || self.brush_op_queue.queued.iter().any(|(at, ..)| at.meets(here)))
    }

    pub(crate) fn drawing_point(&self) -> DrawingPoint {
        self.brush_op_queue.replayed.unwrap_or_else(|| self.drawing_point_now())
    }

    pub(crate) fn pop_queued_brush_input(&mut self) -> Option<(QueuedBrushInput, QueuedStroke)> {
        let ready = !self.has_pending_brush_op()
            && matches!(self.workspace_access, crate::WorkspaceAccess::Writable | crate::WorkspaceAccess::Closed);
        let next = ready.then(|| self.brush_op_queue.queued.pop_front()).flatten();
        self.brush_op_queue.replayed = next.as_ref().map(|(at, ..)| *at);
        next.map(|(_, input, _, stroke)| (input, stroke))
    }

    pub(crate) fn move_queued_brush_inputs(&mut self, from: DrawingPoint, to: DrawingPoint) {
        for (at, ..) in self.brush_op_queue.queued.iter_mut().filter(|(at, ..)| at.meets(from)) { *at = to; }
    }

    pub(crate) fn has_active_brush_dispatch(&self) -> bool { self.brush_op_queue.active_action.is_some() }
    pub(crate) fn replaying_brush_input(&self) -> bool { self.brush_op_queue.replayed.is_some() }
    pub(crate) fn brush_queue_idle(&self) -> bool { self.brush_op_queue.queued.is_empty() && self.brush_op_queue.replayed.is_none() }
    fn queue_brush_input(&mut self, input: QueuedBrushInput) {
        let (places, stroke) = match &input {
            QueuedBrushInput::Action(action) => {
                if let UiAction::Control { input } = action { self.controls.keep_pressed(input); }
                let places = match Self::action_contact(action) {
                    Some((_, crate::control_offers::EditContactPhase::Move | crate::control_offers::EditContactPhase::End)) => crate::control_offers::EditPlaces::NONE,
                    _ => match action {
                        UiAction::Control { input: crate::ControlInput::Activate { source, action: inner } } => {
                            self.edit_action_on(inner, crate::ControlSurface::from_u32(source.surface)).places
                        }
                        _ => self.edit_action(action).places,
                    },
                };
                let stroke = if let Some((tag, carried, _)) = self.replaying_deferred_stroke.as_mut() {
                    (*tag, carried.take())
                } else {
                    (self.deferred_stroke_tag(action, self.deferred_action_preview(action), places), None)
                };
                (places, stroke)
            }
            _ => (crate::control_offers::EditPlaces::NONE, (None, None)),
        };
        self.brush_op_queue.queued.push_back((self.drawing_point(), input, places, stroke));
    }

    pub(crate) fn discard_queued_brush_inputs(&mut self) -> bool {
        let had = !self.brush_op_queue.queued.is_empty();
        self.brush_op_queue.queued.clear();
        self.release_pressed_offers_if_idle();
        had
    }

    pub fn dispatch_workspace_completion(&mut self, action: UiAction) -> Result<UiChange, String> {
        if self.workspace_access == crate::WorkspaceAccess::Checking {
            self.queue_brush_input(QueuedBrushInput::Action(action));
            return Ok(UiChange::default());
        }
        self.dispatch(action)
    }

    pub(crate) fn queue_or_check_workspace_input(&mut self, input: QueuedBrushInput) -> Result<bool, String> {
        if self.workspace_access == crate::WorkspaceAccess::Checking {
            self.queue_brush_input(input);
            Ok(true)
        } else if self.workspace_read_only() {
            Err(self.workspace_read_only_error().into())
        } else {
            Ok(self.queue_brush_input_if_pending(input))
        }
    }

    pub(crate) fn queue_outer_brush_end(&mut self) -> bool {
        if self.workspace_read_only() || !self.has_pending_brush_op() { return false; }
        let Some(action) = self.brush_op_queue.active_action.take() else { return false; };
        self.queue_brush_input(QueuedBrushInput::Action(action));
        true
    }

    pub(crate) fn queue_brush_input_if_pending(&mut self, input: QueuedBrushInput) -> bool {
        if !self.workspace_read_only() && self.has_pending_brush_op() {
            self.queue_brush_input(input);
            true
        } else {
            false
        }
    }

    pub(crate) fn run_gated_dispatch(
        &mut self,
        action: UiAction,
        run: impl FnOnce(&mut Self, UiAction) -> GateResult<UiChange>,
    ) -> Result<UiChange, String> {
        let outer = self.brush_op_queue.active_action.is_none();
        if outer {
            self.brush_op_queue.deferred = false;
            if !self.workspace_read_only() && self.has_pending_brush_op() {
                self.brush_op_queue.active_action = Some(action.clone());
            }
        }
        let result = run(self, action);
        if outer {
            self.brush_op_queue.active_action = None;
            if std::mem::take(&mut self.brush_op_queue.deferred) {
                return Ok(std::mem::take(&mut self.deferred_change));
            }
        }
        match result {
            Ok(change) => Ok(change),
            Err(GateError::Deferred) => Ok(UiChange::default()),
            Err(GateError::Failed(message)) => Err(message),
        }
    }

    fn enter_gate(&mut self) -> GateResult<()> {
        if !self.workspace_read_only() && self.has_pending_brush_op() {
            if let Some(action) = self.brush_op_queue.active_action.take() {
                self.queue_brush_input(QueuedBrushInput::Action(action));
                self.brush_op_queue.deferred = true;
            }
            return Err(GateError::Deferred);
        }
        Ok(())
    }

    pub(crate) fn check_session_gate(&mut self) -> GateResult<()> {
        self.enter_gate()
    }

    pub(crate) fn mutate_session<T>(&mut self, f: impl FnOnce(SessionWrite<'_>) -> T) -> GateResult<T> {
        self.enter_gate()?;
        Ok(f(SessionWrite {
            tools: self.tools.inner_mut(),
            tool_slots: self.state.tool_slots.inner_mut(),
            workspace: self.state.workspace.inner_mut(),
            workspace_history: self.workspace_history.inner_mut(),
            customization: &mut self.state.customization,
            localization: &self.state.localization,
        }))
    }

    pub(crate) fn try_mutate_session<T>(
        &mut self,
        f: impl FnOnce(SessionWrite<'_>) -> Result<T, String>,
    ) -> GateResult<T> {
        self.enter_gate()?;
        f(SessionWrite {
            tools: self.tools.inner_mut(),
            tool_slots: self.state.tool_slots.inner_mut(),
            workspace: self.state.workspace.inner_mut(),
            workspace_history: self.workspace_history.inner_mut(),
            customization: &mut self.state.customization,
            localization: &self.state.localization,
        })
        .map_err(GateError::Failed)
    }

    pub(crate) fn request_pending_brush_op(&mut self, command: WorkspaceCommand) -> GateResult<()> {
        self.enter_gate()?;
        self.request(HostRequestKind::Workspace { command })?;
        self.brush_op_queue.pending = Some(self.drawing_point());
        Ok(())
    }

    pub(crate) fn mutate_runtime_layout<T>(&mut self, f: impl FnOnce(RuntimeLayoutMut<'_>) -> T) -> T {
        let layout = &mut self.state.workspace.inner_mut().layout;
        f(RuntimeLayoutMut {
            bottom_inset: &mut layout.bottom_inset,
            titlebar_insets: &mut layout.titlebar_insets,
            header_presentation: &mut layout.header_presentation,
            layout_grid: &mut layout.layout_grid,
            measurements: &mut layout.measurements,
            column_scroll: &mut layout.column_scroll,
        })
    }

    pub(crate) fn sync_accept_brush_op(
        &mut self,
        tools: Option<tools::ToolMemory>,
        tool_slots: Option<ToolSlotMemory>,
        receipt: &BrushLibraryReceipt,
    ) -> DrawingPoint {
        if let Some(mut tools) = tools {
            tools.refresh_all_compiled_curves();
            self.tools = Gated::new(tools);
            if let Some(tool_slots) = tool_slots {
                self.state.tool_slots = Gated::new(tool_slots);
            }
        } else if let BrushOpEffect::History { redo, step_id, .. } = receipt.effect {
            self.brush_history.replay_in_flight(
                redo,
                step_id,
                self.tools.inner_mut(),
                self.state.tool_slots.inner_mut(),
            );
        } else {
            receipt.replay_committed(self.tools.inner_mut(), self.state.tool_slots.inner_mut());
        }
        self.brush_op_queue.pending.take().unwrap_or_else(|| self.drawing_point())
    }

    pub(crate) fn sync_reload_tools(&mut self, mut tools: tools::ToolMemory, tool_slots: ToolSlotMemory) {
        tools.refresh_all_compiled_curves();
        self.tools = Gated::new(tools);
        self.state.tool_slots = Gated::new(tool_slots);
    }

    pub(crate) fn sync_reject_brush_op(&mut self) {
        self.brush_op_queue.pending = None;
    }

    pub(crate) fn sync_restore_editing(&mut self, mut tools: tools::ToolMemory, tool_slots: ToolSlotMemory) {
        tools.refresh_all_compiled_curves();
        self.tools = Gated::new(tools);
        self.state.tool_slots = Gated::new(tool_slots);
    }

    pub(crate) fn sync_adopt_workspace(
        &mut self,
        workspace: WorkspaceState,
        history: workspace::WorkspaceHistory,
    ) {
        self.state.workspace = Gated::new(workspace);
        self.workspace_history = Gated::new(history);
    }

    pub(crate) fn sync_restore_workspace_layout(
        &mut self,
        preview_original: Option<WorkspaceState>,
        next: DockLayout,
        description: LayoutChange,
    ) {
        if let Some(mut original) = preview_original {
            original.layout.adopt_runtime(&self.state.workspace.layout);
            self.state.workspace = Gated::new(original);
        }
        let before = self.state.workspace.snapshot();
        self.state.workspace.inner_mut().layout = next;
        self.workspace_history
            .inner_mut()
            .record_named(before, &self.state.workspace, description);
    }

    pub(crate) fn sync_preview_workspace_layout(&mut self, next: DockLayout) {
        let workspace = self.state.workspace.inner_mut();
        workspace.layout = next;
        workspace.zen_mode = false;
    }

    pub(crate) fn sync_cancel_workspace_preview(&mut self, mut original: WorkspaceState) {
        original.layout.adopt_runtime(&self.state.workspace.layout);
        self.state.workspace = Gated::new(original);
    }

    pub(crate) fn capture_workspace_history(&mut self, committed: &WorkspaceState) -> LayoutEdit {
        self.workspace_history.inner_mut().capture(committed)
    }

    pub(crate) fn supply_workspace_history(&mut self, read: &LayoutRead, revision: Option<LayoutRevision>) -> bool {
        self.workspace_history.inner_mut().supply(read, revision)
    }

    pub(crate) fn cancel_workspace_history_read(&mut self) {
        self.workspace_history.inner_mut().cancel_read();
    }

    pub(crate) fn sync_acknowledge_layouts(&mut self, revisions: &[String]) {
        self.workspace_history.inner_mut().acknowledge(revisions);
    }

    pub(crate) fn sync_quick_menu_panels(&mut self, panels: std::sync::Arc<[crate::PanelConfig]>) {
        self.state.workspace.inner_mut().layout.quick_menu_panels = panels;
    }

    pub(crate) fn sync_inherit_from(&mut self, previous: &Self) {
        self.state.workspace = previous.state.workspace.duplicate();
        self.state.tool_slots = previous.state.tool_slots.duplicate();
        self.workspace_history = previous.workspace_history.duplicate();
        self.tools = previous.tools.duplicate();
        self.brush_op_queue = previous.brush_op_queue.clone();
    }
}
