use super::*;
use super::filter_trial::FilterTrialBase;
use layer_core::authored::OccurrenceHandle;
use layer_core::authored::vector::{ItemId, PathItem, Position, VectorObject};
use layer_engine::PathSimplify;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) const SIMPLIFY_AMOUNT: &str = "simplify_amount";
pub(crate) const SIMPLIFY_OPENING_AMOUNT: f32 = 0.5;
const WORK_PER_FRAME: usize = 16_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SimplifyPathsAction {
    Apply,
    Cancel,
}

pub(super) struct SimplifyDraft {
    pub(super) id: u32,
    base: FilterTrialBase,
    layer: OccurrenceHandle,
    items: Arc<BTreeSet<ItemId>>,
    original: VectorObject,
    paths: Vec<(Position, PathSimplify)>,
    ready: usize,
    amount: f32,
    pub(super) points: usize,
    pub(super) points_left: Option<usize>,
    simplified: BTreeMap<ItemId, (Position, PathItem)>,
}
impl SimplifyDraft {
    pub(super) fn working(&self) -> bool { self.ready < self.paths.len() }
    pub(super) fn simplified(&self, id: ItemId) -> Option<&PathItem> { self.simplified.get(&id).map(|(_, path)| path) }
    fn advance(&mut self) {
        let mut quota = WORK_PER_FRAME;
        while let Some((_, path)) = self.paths.get_mut(self.ready) && path.advance(&mut quota) { self.ready += 1; }
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn simplify_setting(&self) -> Option<ToolSetting> {
        let draft = self.vector_simplify.as_ref()?;
        Some(ToolSetting {
            preview: false,
            id: SIMPLIFY_AMOUNT,
            label: self.localization().text(MessageId::COMMANDS_SIMPLIFY_TITLE),
            label_id: MessageId::COMMANDS_SIMPLIFY_TITLE,
            group_id: "",
            group: "".into(),
            numeric: NumericControl::percent(),
            value: draft.amount,
            details: Default::default(),
        })
    }

    pub(super) fn open_simplify_paths(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        if self.vector_simplify.is_some() { return Ok(()); }
        let refusal = |message| Err(self.localization().text(message).to_string());
        let Some(layer) = self.editing_vector_layer() else { return refusal(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER) };
        let document = self.engine.document();
        if document.is_locked(layer) { return refusal(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED); }
        let Some(selection) = self.selected_vector_items().filter(|s| s.layer == layer) else { return refusal(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER) };
        let original = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
        let chosen = self.selected_points();
        let paths: Vec<(Position, PathSimplify)> = original.selected_paths(&selection.items).into_iter()
            .filter(|(_, path)| path.pickable() && (chosen.is_empty() || chosen.contains_key(&path.id)))
            .map(|(position, path)| (position, PathSimplify::new(path, chosen.get(&path.id))))
            .filter(|(_, path)| path.removable()).collect();
        if paths.is_empty() {
            return refusal(if chosen.is_empty() { MessageId::COMMANDS_NO_POINTS_TO_REMOVE } else { MessageId::COMMANDS_SELECT_THREE_POINTS_IN_A_ROW });
        }
        let items: Arc<BTreeSet<ItemId>> = Arc::new(paths.iter().map(|(_, path)| path.path().id).collect());
        let points = if chosen.is_empty() { paths.iter().map(|(_, path)| path.path().geometry.anchor_count()).sum() } else { chosen.values().map(BTreeSet::len).sum() };
        let _ = self.discard_filter_trial_internal();
        let mut draft = SimplifyDraft {
            id: crate::next_dialog_id(),
            base: FilterTrialBase::capture(self),
            layer, items, original, paths, points,
            ready: 0,
            amount: SIMPLIFY_OPENING_AMOUNT,
            points_left: None,
            simplified: BTreeMap::new(),
        };
        draft.advance();
        self.vector_simplify = Some(draft);
        self.show_simplified_paths();
        let _ = self.invalidate_controls(control_offers::SurfaceMask::SETTINGS_BAR | control_offers::SurfaceMask::PHONE_RAILS);
        Ok(())
    }

    fn show_simplified_paths(&mut self) {
        let Some(draft) = self.vector_simplify.as_mut().filter(|draft| !draft.working()) else { return };
        let amount = f64::from(draft.amount);
        draft.simplified = draft.paths.iter().filter_map(|(position, path)| Some((path.path().id, (*position, path.at(amount)?)))).collect();
        let preview: Vec<PathItem> = draft.paths.iter().map(|(_, path)| draft.simplified(path.path().id).unwrap_or(path.path()).clone()).collect();
        let anchors = |path: &PathItem| path.geometry.anchor_count();
        let removed = draft.paths.iter().map(|(_, path)| anchors(path.path())).sum::<usize>() - preview.iter().map(anchors).sum::<usize>();
        draft.points_left = Some(draft.points - removed);
        let (layer, items, changed) = (draft.layer, draft.items.clone(), !draft.simplified.is_empty());
        if changed { self.show_path_preview(layer, items, preview.into()); } else { self.clear_path_preview(); }
    }

    pub(super) fn set_simplify_amount(&mut self, amount: f32) -> Result<(), String> {
        let setting = self.simplify_setting().ok_or("Simplify is not open")?;
        setting.numeric.validate(amount, &*setting.label).map_err(|reason| reason.message(&self.state.localization))?;
        if setting.value != amount && let Some(draft) = &mut self.vector_simplify {
            draft.amount = amount;
            self.show_simplified_paths();
        }
        Ok(())
    }

    pub(super) fn simplify_paths_action(&mut self, action: SimplifyPathsAction) -> Result<(), String> {
        match action {
            SimplifyPathsAction::Apply => {
                self.require_document_idle()?;
                if self.vector_simplify.as_ref().is_some_and(SimplifyDraft::working) { return Ok(()); }
                if self.vector_simplify.is_none() { return Err("Simplify is not open".into()); }
                self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_setting(e, SIMPLIFY_AMOUNT))?;
                let (draft, _) = self.close_simplify_paths().ok_or("Simplify is not open")?;
                let document = self.engine.document();
                if document.is_locked(draft.layer) {
                    return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
                }
                let current = document.scene().vector_layer(draft.layer).ok_or("The vector layer was removed")?;
                if draft.simplified.is_empty() || !current.same_root(&draft.original) {
                    return Ok(());
                }
                let simplified = draft.simplified;
                let ids: BTreeSet<ItemId> = simplified.keys().copied().collect();
                let updated = draft.original.map_paths(&ids, |path| Ok(simplified.get(&path.id).map(|(_, p)| p.clone())))
                    .map_err(str::to_string)?.unwrap_or(draft.original);
                let edit = document.vector_object_edit(draft.layer, updated).map_err(|e| e.to_string())?;
                self.layer_edit(edit)
            }
            SimplifyPathsAction::Cancel => {
                self.discard_simplify_paths();
                Ok(())
            }
        }
    }

    pub(super) fn advance_simplify_paths(&mut self) -> u32 {
        let Some(draft) = self.vector_simplify.as_mut().filter(|draft| draft.working()) else { return 0 };
        draft.advance();
        if draft.working() { return 0; }
        self.show_simplified_paths();
        regions::SETTINGS_BAR
    }

    pub(super) fn reconcile_simplify_paths(&mut self) -> u32 {
        if self.vector_simplify.as_ref().is_none_or(|draft| self.filter_trial.is_none() && draft.base.matches(self)) { return 0; }
        self.discard_simplify_paths()
    }

    pub(super) fn discard_simplify_paths(&mut self) -> u32 {
        if self.vector_simplify.is_none() { return 0; }
        let cancelled = self.retire_controls(control_offers::RetireEnd::Cancel, |s, e| s.holds_setting(e, SIMPLIFY_AMOUNT)).map_or(0, |c| c.regions);
        cancelled | self.close_simplify_paths().map_or(0, |(_, regions)| regions)
    }

    fn close_simplify_paths(&mut self) -> Option<(SimplifyDraft, u32)> {
        let draft = self.vector_simplify.take()?;
        self.clear_path_preview();
        let regions = regions::DOCUMENT | regions::BRUSH | regions::COMMANDS
            | self.retire_settings_bar() | self.invalidate_controls(control_offers::SurfaceMask::PHONE_RAILS);
        self.refresh_commands();
        self.defer_publication(UiChange { regions, canvas_wake: true, ..Default::default() });
        Some((draft, regions))
    }
}
