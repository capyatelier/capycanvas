use super::*;
use super::effects::{FilterPlan, FilterPlanSite, FilterScope};
use layer_core::{
    Document, EffectInstance, EffectValue,
    authored::{EffectApplication, OccurrenceHandle},
};
use std::sync::Arc;

const MASK_PREVIEW_TAG: u64 = 1 << 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScenePreviewOwner {
    FilterTrial,
    FrequencySeparation,
    ImportCompare,
    TextShape,
    RefineEdge,
    OpenText,
    TextMotion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterTrialEnd {
    Apply { serial: u64 },
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilterTrialBase {
    pub document_owner: u64,
    pub file_epoch: u64,
    pub revision: u64,
    pub working_generation: u64,
    pub canvas_tool: LayerCanvasTool,
    pub brush_tool: Tool,
    pub brush_preset: u32,
    pub workspace_id: Option<String>,
    pub fixed_settings: bool,
    pub workspace_read_only: bool,
    pub workspace_transition: bool,
    pub workspace_preview: bool,
    pub mode_active: bool,
    pub selection_mask: Option<layer_core::SelectionTarget>,
}

impl FilterTrialBase {
    fn mode_active<R: CanvasRenderer>(session: &UiSession<R>) -> bool {
        session.mode_open()
            || session.frequency_separation.is_some()
            || session.files.import_report.comparing
    }

    fn effective_canvas_tool<R: CanvasRenderer>(session: &UiSession<R>) -> LayerCanvasTool {
        let sampling_trial = session.eyedropper.calibration.as_ref().is_some_and(|c| c.trial_serial.is_some())
            || session.targeted_curve.as_ref().is_some_and(|t| t.trial_serial.is_some());
        if sampling_trial {
            session.eyedropper.picking.previous.unwrap_or(session.layer_interaction.tool)
        } else {
            session.layer_interaction.tool
        }
    }

    pub(crate) fn capture<R: CanvasRenderer>(session: &UiSession<R>) -> Self {
        let doc = session.engine.document();
        Self {
            document_owner: doc.owner,
            file_epoch: session.state.document_file.epoch,
            revision: doc.revision,
            working_generation: doc.working.generation,
            canvas_tool: Self::effective_canvas_tool(session),
            brush_tool: session.state.brush.tool,
            brush_preset: session.state.brush.preset,
            workspace_id: session.managed_workspace.as_ref().map(|w| w.id.clone()),
            fixed_settings: session.state.workspace.layout.fixed_settings(),
            workspace_read_only: session.workspace_read_only(),
            workspace_transition: session.workspace_transition,
            workspace_preview: session.workspace_preview.is_some(),
            mode_active: Self::mode_active(session),
            selection_mask: session.selection_masks.target(),
        }
    }

    pub(crate) fn matches<R: CanvasRenderer>(&self, session: &UiSession<R>) -> bool {
        let doc = session.engine.document();
        self.document_owner == doc.owner
            && self.file_epoch == session.state.document_file.epoch
            && self.revision == doc.revision
            && self.working_generation == doc.working.generation
            && self.canvas_tool == Self::effective_canvas_tool(session)
            && self.brush_tool == session.state.brush.tool
            && self.brush_preset == session.state.brush.preset
            && self.workspace_id.as_deref() == session.managed_workspace.as_ref().map(|w| w.id.as_str())
            && self.fixed_settings == session.state.workspace.layout.fixed_settings()
            && self.workspace_read_only == session.workspace_read_only()
            && self.workspace_transition == session.workspace_transition
            && self.workspace_preview == session.workspace_preview.is_some()
            && self.mode_active == Self::mode_active(session)
            && self.selection_mask == session.selection_masks.target()
    }
}

pub(crate) struct FilterTrial {
    pub serial: u64,
    pub plan_generation: u64,
    pub base: FilterTrialBase,
    pub site: FilterPlanSite,
    pub edited: Option<OccurrenceHandle>,
    pub plan: FilterPlan,
    pub candidate: Document,
    pub editor: effects::PropertyEditorState,
    pub properties: LayerPropertiesView,
    pub properties_generation: u64,
    pub bw_channel: u8,
    pub initial_scope: Option<FilterScope>,
    pub handle_drag: Option<filter_handles::FilterHandleDrag>,
}

pub(crate) const BW_CHANNEL_KEYS: [&str; 6] = ["reds", "yellows", "greens", "cyans", "blues", "magentas"];

impl FilterTrial {
    pub(crate) fn draft(&self) -> &EffectApplication {
        self.candidate.artwork.effects.get(self.plan.effect).expect("trial effect")
    }

    pub(crate) fn program_id(&self) -> &str {
        self.draft().program.id.as_ref()
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn has_filter_trial(&self) -> bool {
        self.filter_trial.is_some()
    }

    pub(crate) fn trying(&self) -> bool {
        self.filter_trial.is_some() || self.trying_item()
    }

    pub(super) fn trying_item(&self) -> bool { self.vector_simplify.is_some() || self.text_shape.is_some() }
    pub(super) fn discard_item_trial(&mut self) -> u32 { self.discard_simplify_paths() | self.discard_text_shape() }

    pub(super) fn trial_can_apply(&self) -> bool { self.trying() && self.vector_simplify.as_ref().is_none_or(|draft| draft.points_left.is_some()) }
    pub(super) fn apply_trial(&mut self) -> Result<u32, String> {
        if let Some(serial) = self.active_filter_trial_serial() { return self.finish_filter_trial(FilterTrialEnd::Apply { serial }); }
        if self.vector_simplify.is_some() { self.simplify_paths_action(SimplifyPathsAction::Apply)?; } else { self.text_shape_action(TextShapeAction::Apply)?; }
        Ok(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS)
    }

    pub(super) fn trial_handles(&self) -> Vec<[f32; 2]> {
        self.filter_handle_overlay().map_or_else(|| self.text_shape_handles(), |overlay| overlay.handles.into_iter().map(|handle| handle.logical).collect())
    }
    pub(super) fn trial_handle_dragging(&self) -> bool { self.filter_handle_dragging() || self.text_shape_dragging() }
    pub(super) fn begin_trial_handle_drag(&mut self, id: u64, kind: PointerKind, position: [f32; 2]) -> bool {
        self.begin_filter_handle_contact(id, kind, position) || self.begin_text_shape_drag(id, kind, position)
    }
    pub(super) fn trial_handle_input(&mut self, id: u64, kind: PointerKind, phase: ContactPhase, position: [f32; 2]) -> Option<UiChange> {
        self.filter_handle_input(id, kind, phase, position).or_else(|| self.text_shape_input(id, kind, phase, position))
    }
    pub(super) fn cancel_trial_handle_drag(&mut self) -> bool { self.cancel_filter_handle_drag() || self.cancel_text_shape_drag() }

    pub fn discard_trial(&mut self) -> UiChange {
        let regions = self.discard_trial_internal();
        if regions == 0 {
            UiChange::default()
        } else {
            self.changed(regions, true)
        }
    }

    pub(crate) fn discard_trial_internal(&mut self) -> u32 {
        self.discard_filter_trial_internal() | self.discard_item_trial()
    }

    pub(crate) fn active_filter_trial_serial(&self) -> Option<u64> {
        self.filter_trial.as_ref().map(|trial| trial.serial)
    }

    pub(crate) fn filter_trial_serial_for(&self, layer: u64) -> Option<u64> {
        self.filter_trial
            .as_ref()
            .filter(|trial| occurrence_token(trial.plan.occurrence) == layer)
            .map(|trial| trial.serial)
    }

    pub(crate) fn is_filter_trial_target(&self, layer: u64) -> bool {
        self.filter_trial_serial_for(layer).is_some()
    }

    pub(crate) fn filter_trial_document(&self, layer: u64) -> Option<&Document> {
        self.filter_trial
            .as_ref()
            .filter(|trial| occurrence_token(trial.plan.occurrence) == layer)
            .map(|trial| &trial.candidate)
    }

    pub(crate) fn document_for_serial(&self, trial_serial: Option<u64>) -> Option<&Document> {
        match trial_serial {
            Some(serial) => self.filter_trial.as_ref().filter(|t| t.serial == serial).map(|t| &t.candidate),
            None => Some(self.engine.document()),
        }
    }

    pub(crate) fn trial_target_document(
        &self,
        trial_serial: Option<u64>,
        occurrence: OccurrenceHandle,
        doc_epoch: u64,
        prop_epoch: u64,
    ) -> Option<&Document> {
        if self.state.document_file.epoch != doc_epoch {
            return None;
        }
        let token = occurrence_token(occurrence);
        match trial_serial {
            Some(serial) => self.filter_trial.as_ref()
                .filter(|t| t.serial == serial && t.plan.occurrence == occurrence && t.editor.accepts(token, prop_epoch))
                .map(|t| &t.candidate),
            None => (self.engine.document().working.occurrence == Some(occurrence) && self.property_editor.accepts(token, prop_epoch))
                .then(|| self.engine.document()),
        }
    }

    pub(crate) fn apply_effect_to_target(
        &mut self,
        trial_serial: Option<u64>,
        occurrence: OccurrenceHandle,
        effect: EffectInstance,
    ) -> Result<(), String> {
        if trial_serial.is_some() {
            effect.validate().map_err(str::to_string)?;
            let mut app = self.filter_trial.as_ref().ok_or("No active filter trial")?.draft().clone();
            app.values = effect.values;
            self.patch_filter_trial_candidate(app, &[])
        } else {
            self.layer_edit(effects::effect_edit(self.engine.document(), occurrence, effect)?)
        }
    }

    pub(crate) fn property_editor_for(&self, layer: u64) -> &effects::PropertyEditorState {
        self.filter_trial
            .as_ref()
            .filter(|trial| occurrence_token(trial.plan.occurrence) == layer)
            .map_or(&self.property_editor, |trial| &trial.editor)
    }

    pub(crate) fn property_editor_mut_for(&mut self, layer: u64) -> &mut effects::PropertyEditorState {
        if self.is_filter_trial_target(layer) {
            &mut self.filter_trial.as_mut().unwrap().editor
        } else {
            &mut self.property_editor
        }
    }

    pub(crate) fn property_view_for(&self, layer: u64) -> &LayerPropertiesView {
        self.filter_trial
            .as_ref()
            .filter(|trial| occurrence_token(trial.plan.occurrence) == layer)
            .map_or(&self.state.layer_properties, |trial| &trial.properties)
    }

    pub(crate) fn refresh_trial_properties(&mut self) {
        let Some(trial) = self.filter_trial.as_mut() else { return };
        let mut view = effects::effect_properties(&trial.candidate, trial.plan.occurrence, &self.papers, &self.state.localization);
        effects::publish_properties(
            &mut view,
            &trial.candidate,
            &mut trial.editor,
            self.effect_gesture.as_ref(),
            &self.state.localization,
            Some(trial.serial),
        );
        if self.auto_levels.as_ref().is_some_and(|a| a.trial_serial == Some(trial.serial)) {
            for action in &mut view.actions {
                if matches!(action.action, EffectAction::AutoLevels { .. }) {
                    action.label = self.state.localization.text(MessageId::TOOLBAR_CANCEL).to_string();
                }
            }
        }
        trial.properties = view;
        trial.properties_generation = trial.properties_generation.wrapping_add(1);
    }

    pub(crate) fn claim_scene_preview(
        &mut self,
        owner: ScenePreviewOwner,
        above: OccurrenceHandle,
        scene: layer_core::SceneSnapshot,
    ) {
        if owner != ScenePreviewOwner::FilterTrial && self.filter_trial.is_some() {
            let _ = self.discard_filter_trial_internal();
        }
        if owner != ScenePreviewOwner::OpenText { self.typing.preview_replaced(); }
        self.scene_preview_owner = Some(owner);
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared scene ownership includes single-threaded Wasm Liquify fields"))]
        let scene = Arc::new(scene);
        self.engine.set_scene_preview(Some(layer_engine::ScenePreview { above, scene, full_replace: owner == ScenePreviewOwner::ImportCompare }));
    }

    pub(crate) fn release_scene_preview(&mut self, owner: ScenePreviewOwner) {
        if self.scene_preview_owner == Some(owner) {
            self.scene_preview_owner = None;
            self.engine.set_scene_preview(None);
        }
    }

    pub(crate) fn clear_all_scene_previews(&mut self) {
        let _ = self.discard_filter_trial_internal();
        self.typing.preview_replaced();
        self.scene_preview_owner = None;
        self.engine.set_scene_preview(None);
    }

    fn effect_catalog_entry(&self, id: &str) -> Result<layer_core::EffectDefinition, String> {
        self.effect_catalog
            .get(id)
            .cloned()
            .ok_or_else(|| self.state.localization.text(MessageId::RESOURCES_ERROR_UNKNOWN_FILTER).to_string())
    }

    fn require_filter_trial_admissible(&self) -> Result<(), String> {
        if self.rendering_suspended {
            return Err(renderer_lifecycle::PAINTING_UNAVAILABLE.into());
        }
        if self.workspace_read_only() || self.workspace_transition || self.state.document_file.close_ready {
            return Err(self.localization().text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string());
        }
        if self.selection_masks.target().is_some() {
            return Err(self.localization().text(MessageId::RESOURCES_ERROR_ARTWORK_REQUIRED).to_string());
        }
        self.require_document_snapshot_idle()?;
        if self.files.import_report.comparing
            || self.frequency_separation.is_some()
            || self.region_tools.busy()
            || self.content_bounds.busy()
            || self.vector_paths.drafting()
            || self.engine.live_edit_settle_pending()
            || !self.deferred_edits.is_empty()
            || self.files.pending.is_some()
            || self.file_boundary_pending()
            || self.engine.history_waits_for_wet()
        {
            return Err("Finish the current operation first".into());
        }
        Ok(())
    }

    fn publish_trial_preview(&mut self, install_mask: bool) {
        let (above, scene, mask_preview) = {
            let Some(trial) = &self.filter_trial else { return };
            let mask_preview = install_mask
                .then(|| {
                    trial
                        .plan
                        .mask_preview()
                        .map(|(target, operation)| (MASK_PREVIEW_TAG | trial.plan_generation, target, operation))
                })
                .flatten();
            (trial.plan.occurrence, trial.candidate.scene().snapshot(), mask_preview)
        };
        self.claim_scene_preview(ScenePreviewOwner::FilterTrial, above, scene);
        if install_mask {
            let preview = mask_preview.map(|(transaction, target, operation)| {
                layer_render::FillPreview { transaction, revision: 0, target, operations: vec![operation] }
            });
            self.engine.set_fill_preview(preview);
        }
    }

    pub(crate) fn patch_filter_trial_candidate(
        &mut self,
        application: EffectApplication,
        scalars: &[(&str, f32)],
    ) -> Result<(), String> {
        let mut fast = false;
        {
            let trial = self.filter_trial.as_mut().ok_or("No active filter trial")?;
            let slot = trial.candidate.artwork.effects.get_mut(trial.plan.effect).ok_or("Missing trial effect")?;
            *slot = application;
            trial.candidate.revision = trial.candidate.revision.wrapping_add(1);
            if !scalars.is_empty()
                && scalars.iter().all(|(key, _)| !matches!(*key, "hdr_stops" | "transparency"))
            {
                let mut matched = 0usize;
                for &(key, number) in scalars {
                    if let Some(control) = trial.properties.controls.iter_mut().find(|c| c.key == key) {
                        control.value = EffectValue::Number(number);
                        matched += 1;
                    }
                }
                fast = matched == scalars.len();
            }
        }
        self.publish_trial_preview(false);
        if !fast {
            self.refresh_trial_properties();
        }
        Ok(())
    }

    pub(crate) fn sync_filter_picker_selection(&mut self) -> bool {
        let doc = self.engine.document();
        let next = self.filter_trial.as_ref()
            .map(|trial| trial.draft().program.id.clone())
            .or_else(|| doc.working.occurrence.and_then(|handle| doc.scene().effect(handle)).map(|effect| effect.program.id.clone()));
        if self.state.filter_picker.selected == next {
            false
        } else {
            self.state.filter_picker.selected = next;
            true
        }
    }

    pub(crate) fn pick_filter_trial(&mut self, effect: Arc<str>) -> Result<u32, String> {
        if self.filter_trial.as_ref().is_some_and(|trial| trial.program_id() == effect.as_ref()) {
            return self.finish_filter_trial(FilterTrialEnd::Discard);
        }
        let carried_scope = self.filter_trial.as_ref().and_then(|t| t.plan.scope);
        let _ = self.discard_filter_trial_internal();
        self.require_filter_trial_admissible()?;
        let catalog = self.effect_catalog_entry(&effect)?;
        let (site, edited, plan, candidate) = {
            let doc = self.engine.document();
            let edited = layer_core::paper::is_paper(&catalog.program).then(|| doc.bottom_paper()).flatten();
            let site = FilterPlanSite::capture(doc, edited);
            let draft = match edited {
                Some(handle) => effects::effect_application(doc, handle).ok_or("Missing adjustment")?.1.clone(),
                None => self.initialize_effect_application(&catalog, doc)?,
            };
            let availability = effects::filter_scope_availability(doc, &catalog.program, &site, edited, self.localization());
            let requested_scope = (!availability.fixed).then(|| {
                let preferred = carried_scope.unwrap_or(FilterScope::Layer);
                if preferred == FilterScope::Layer && !availability.layer_enabled() { FilterScope::WholeImage } else { preferred }
            });
            let target = match edited {
                Some(handle) => effects::FilterTrialTarget::Edit(handle),
                None => effects::FilterTrialTarget::New(&catalog, None),
            };
            let (plan, candidate) = self.plan_filter_trial(doc, target, &site, requested_scope, draft)?;
            (site, edited, plan, candidate)
        };
        self.install_filter_trial(site, edited, plan, candidate);
        let invalid = self.invalidate_controls(
            control_offers::SurfaceMask::SETTINGS_BAR | control_offers::SurfaceMask::PHONE_RAILS,
        );
        let picker_region = if self.sync_filter_picker_selection() { regions::DOCUMENT } else { 0 };
        Ok(regions::COMMANDS | regions::SETTINGS_BAR | picker_region | invalid)
    }

    pub(crate) fn try_open_filter_row_trial(&mut self, handle: OccurrenceHandle) -> Result<bool, String> {
        if !self.state.workspace.layout.fixed_settings() || self.selection_masks.target().is_some() {
            return Ok(false);
        }
        {
            let doc = self.engine.document();
            if doc.scene().effect(handle).is_none() || doc.is_locked(handle) {
                return Ok(false);
            }
        }
        if self.filter_trial.as_ref().is_some_and(|trial| trial.edited == Some(handle)) {
            return Ok(true);
        }
        let _ = self.discard_filter_trial_internal();
        self.require_filter_trial_admissible()?;
        let (site, plan, candidate) = {
            let doc = self.engine.document();
            let draft = effects::effect_application(doc, handle).ok_or("Missing adjustment")?.1.clone();
            let site = FilterPlanSite::capture(doc, Some(handle));
            let requested_scope = effects::row_initial_scope(doc, handle);
            let (plan, candidate) = self.plan_filter_trial(doc, effects::FilterTrialTarget::Edit(handle), &site, requested_scope, draft)?;
            (site, plan, candidate)
        };
        self.install_filter_trial(site, Some(handle), plan, candidate);
        Ok(true)
    }

    fn install_filter_trial(
        &mut self,
        site: FilterPlanSite,
        edited: Option<OccurrenceHandle>,
        plan: FilterPlan,
        candidate: Document,
    ) {
        self.filter_trial_serial = self.filter_trial_serial.wrapping_add(1).max(1);
        self.filter_trial_plan_generation = self.filter_trial_plan_generation.wrapping_add(1).max(1);
        let has_mask = plan.has_mask();
        let initial_scope = plan.scope;
        self.filter_trial = Some(FilterTrial {
            serial: self.filter_trial_serial,
            plan_generation: self.filter_trial_plan_generation,
            base: FilterTrialBase::capture(self),
            site,
            edited,
            plan,
            candidate,
            editor: effects::PropertyEditorState::default(),
            properties: LayerPropertiesView::default(),
            properties_generation: 0,
            bw_channel: 0,
            initial_scope,
            handle_drag: None,
        });
        self.refresh_trial_properties();
        self.publish_trial_preview(has_mask);
        self.refresh_commands();
    }

    fn replan_filter_trial(
        &self,
        site: &FilterPlanSite,
        edited: Option<OccurrenceHandle>,
        scope: Option<FilterScope>,
        draft: EffectApplication,
        effect_id: Option<layer_core::PortableId>,
    ) -> Result<(FilterPlan, Document), String> {
        let catalog = edited.is_none().then(|| self.effect_catalog_entry(&draft.program.id)).transpose()?;
        let target = match edited {
            Some(handle) => effects::FilterTrialTarget::Edit(handle),
            None => effects::FilterTrialTarget::New(catalog.as_ref().unwrap(), effect_id),
        };
        self.plan_filter_trial(self.engine.document(), target, site, scope, draft)
    }

    pub(crate) fn set_filter_trial_scope(&mut self, serial: u64, scope: FilterScope) -> Result<u32, String> {
        {
            let Some(trial) = &self.filter_trial else { return Ok(0) };
            if trial.serial != serial { return Ok(0); }
            if trial.plan.availability.fixed {
                return Err(self.localization().text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
            }
            if scope == FilterScope::Layer && !trial.plan.availability.layer_enabled() {
                return Err(trial.plan.availability.layer_reason.as_deref().unwrap_or("Unavailable").to_string());
            }
            if scope == FilterScope::WholeImage && !trial.plan.availability.whole_enabled() {
                return Err(trial.plan.availability.whole_reason.as_deref().unwrap_or("Unavailable").to_string());
            }
            if trial.plan.scope == Some(scope) { return Ok(0); }
        }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_filter_trial(e, serial))?;
        let _ = self.cancel_filter_handle_drag();
        let (site, edited, draft, effect_id) = {
            let Some(trial) = &self.filter_trial else { return Ok(0) };
            let draft = trial.draft().clone();
            let effect_id = trial.edited.is_none().then(|| trial.candidate.artwork.effects.id(trial.plan.effect)).flatten();
            (trial.site.clone(), trial.edited, draft, effect_id)
        };
        let (plan, candidate) = self.replan_filter_trial(&site, edited, Some(scope), draft, effect_id)?;
        self.filter_trial_plan_generation = self.filter_trial_plan_generation.wrapping_add(1).max(1);
        let had_mask = self.filter_trial.as_ref().is_some_and(|trial| trial.plan.has_mask());
        let has_mask = plan.has_mask();
        if let Some(trial) = self.filter_trial.as_mut() {
            trial.plan_generation = self.filter_trial_plan_generation;
            trial.plan = plan;
            trial.candidate = candidate;
        }
        self.refresh_trial_properties();
        self.publish_trial_preview(had_mask || has_mask);
        Ok(regions::COMMANDS | regions::SETTINGS_BAR)
    }

    pub(crate) fn reconcile_trial(&mut self) -> (u32, bool) {
        let (filter, discarded) = self.reconcile_filter_trial();
        let item = self.reconcile_simplify_paths() | self.reconcile_text_shape() | self.reconcile_text_path_choice() | self.reconcile_balloon_pick();
        let reading_closed = self.reconcile_reading();
        let opened = self.show_words_over_picture();
        (filter | item, discarded || item != 0 || reading_closed || opened)
    }

    fn reconcile_filter_trial(&mut self) -> (u32, bool) {
        let Some(trial) = &self.filter_trial else { return (0, false) };
        if trial.base.matches(self) {
            return (0, false);
        }
        (self.discard_filter_trial_internal(), true)
    }

    pub(crate) fn discard_filter_trial_internal(&mut self) -> u32 {
        let Some(serial) = self.filter_trial.as_ref().map(|t| t.serial) else { return 0 };
        let cancelled = self.retire_controls(control_offers::RetireEnd::Cancel, |s, e| s.holds_filter_trial(e, serial)).map_or(0, |c| c.regions);
        let Some(trial) = self.filter_trial.take() else { return cancelled };
        let invalid = cancelled | self.invalidate_controls(
            control_offers::SurfaceMask::SETTINGS_BAR | control_offers::SurfaceMask::PHONE_RAILS,
        );
        if self.eyedropper.calibration.as_ref().is_some_and(|c| c.trial_serial == Some(trial.serial))
            || self.targeted_curve.as_ref().is_some_and(|t| t.trial_serial == Some(trial.serial))
        {
            self.cancel_picker();
        }
        if self.auto_levels.as_ref().is_some_and(|a| a.trial_serial == Some(trial.serial)) {
            self.cancel_auto_levels();
        }
        if self.paper_picker.as_ref().is_some_and(|p| p.trial_serial == Some(trial.serial)) {
            self.paper_picker = None;
        }
        if self.papers.pending.as_ref().is_some_and(|p| p.trial_serial == Some(trial.serial)) {
            self.papers.pending = None;
        }
        if trial.plan.has_mask() {
            self.engine.set_fill_preview(None);
        }
        self.release_scene_preview(ScenePreviewOwner::FilterTrial);
        let picker_region = if self.sync_filter_picker_selection() { regions::DOCUMENT } else { 0 };
        self.refresh_commands();
        let changed = regions::COMMANDS | regions::SETTINGS_BAR | regions::HOST | picker_region | invalid;
        self.defer_publication(UiChange { regions: changed, canvas_wake: true, ..Default::default() });
        changed
    }

    pub(crate) fn finish_filter_trial(&mut self, end: FilterTrialEnd) -> Result<u32, String> {
        match end {
            FilterTrialEnd::Discard => Ok(self.discard_filter_trial_internal()),
            FilterTrialEnd::Apply { serial } => {
                if self.filter_trial.as_ref().is_none_or(|t| t.serial != serial) {
                    return Ok(0);
                }
                let (reconciled, discarded) = self.reconcile_filter_trial();
                if discarded {
                    return Ok(reconciled);
                }
                self.require_filter_trial_admissible()?;
                self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_filter_trial(e, serial))?;
                self.apply_latest_effect()?;
                if let Some(trial) = self.filter_trial.as_mut() {
                    trial.handle_drag = None;
                }
                let (site, edited, scope, draft, effect_id) = {
                    let trial = self.filter_trial.as_ref().unwrap();
                    let draft = trial.draft().clone();
                    let effect_id = trial.edited.is_none().then(|| trial.candidate.artwork.effects.id(trial.plan.effect)).flatten();
                    (trial.site.clone(), trial.edited, trial.plan.scope, draft, effect_id)
                };
                let remembered_paper = layer_core::paper::is_paper(&draft.program)
                    .then(|| effects::paper_choice(&draft, &self.papers));
                let (plan, _) = self.replan_filter_trial(&site, edited, scope, draft, effect_id)?;
                let Some((batch, operations)) = plan.into_commit_batch() else {
                    return Ok(self.discard_filter_trial_internal());
                };
                let before_rev = self.engine.document().revision;
                if let Err(cause) = self.layer_edit_with(batch, operations) {
                    if self.engine.document().revision != before_rev {
                        let _ = self.discard_filter_trial_internal();
                    }
                    return Err(cause);
                }
                if let Some(remembered) = remembered_paper
                    && self.state.settings.new_document.paper != remembered
                {
                    self.state.settings.new_document.paper = remembered;
                    let _ = self.request(HostRequestKind::SaveSettings { settings: Box::new(self.state.settings.clone()) });
                }
                let _ = self.discard_filter_trial_internal();
                self.refresh_document();
                self.refresh_commands();
                Ok(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::SETTINGS_BAR | regions::HOST)
            }
        }
    }
}
