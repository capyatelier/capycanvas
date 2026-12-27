//! Merge Down (Merge Clipped Layers, Apply Effect to Layer Below), Merge
//! Group, Merge Visible, Flatten Image and Stamp Visible. Each bakes into one
//! new layer in one undo step; placed photos become document pixels.
use super::*;
use layer_core::{MergeDown, MergeKind, MergeRefusal};

pub(super) fn merge_kind(document: &layer_core::Document, command: CommandId) -> Option<MergeKind> {
    Some(match command {
        CommandId::MergeDown => document.merge_down_kind(),
        CommandId::MergeGroup => MergeKind::Group,
        CommandId::MergeVisible => MergeKind::Visible,
        CommandId::FlattenImage => MergeKind::Flatten,
        CommandId::StampVisible => MergeKind::Stamp,
        _ => return None,
    })
}

fn refusal_text(doc: &layer_core::Document, refusal: MergeRefusal, l: &Localizer) -> std::sync::Arc<str> {
    use MergeRefusal as R;
    match refusal {
        R::NoLayer => l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_SELECT_A_LAYER_FIRST),
        R::SelectionLayer => l.text(MessageId::COMMANDS_REFUSAL_MERGES_A_SELECTION_LAYER_HOLDS_A_SELECTION_NOT_ARTWORK),
        R::Hidden => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SHOW_THE_LAYER_BEFORE_MERGING_IT),
        R::NotNormal => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SET_THE_LAYER_TO_NORMAL_BEFORE_MERGING_IT_DOWN),
        R::Locked(lock, holder) => notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_REFUSAL_MERGES_UNLOCK_THE_LAYERS_TO_MERGE_FIRST, l),
        R::NoLayerBelow => l.text(MessageId::COMMANDS_REFUSAL_MERGES_THERE_S_NO_LAYER_BELOW_TO_MERGE_INTO),
        R::BelowHidden => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SHOW_THE_LAYER_BELOW_FIRST),
        R::BelowLocked(lock, holder) => notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_REFUSAL_MERGES_THE_LAYER_BELOW_IS_LOCKED, l),
        R::BelowNotNormal => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SET_THE_LAYER_BELOW_TO_NORMAL_BEFORE_MERGING),
        R::BelowEffect => l.text(MessageId::COMMANDS_REFUSAL_MERGES_THE_LAYER_BELOW_IS_AN_EFFECT_LAYER_WITH_NO_PIXELS_TO_MERGE_INTO),
        R::BelowClipped => l.text(MessageId::COMMANDS_REFUSAL_MERGES_THE_LAYER_BELOW_IS_CLIPPED_MERGE_ITS_CLIPPED_LAYERS_FIRST),
        R::BaseHidden => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SHOW_THE_CLIPPING_BASE_FIRST),
        R::BaseNotNormal => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SET_THE_CLIPPING_BASE_TO_NORMAL_BEFORE_MERGING),
        R::ClipsHidden => l.text(MessageId::COMMANDS_REFUSAL_MERGES_THE_CLIPPED_LAYERS_ARE_HIDDEN),
        R::NotGroup => l.text(MessageId::COMMANDS_REFUSAL_MERGES_SELECT_A_GROUP_TO_MERGE),
        R::NothingVisible => l.text(MessageId::COMMANDS_REFUSAL_MERGES_NO_VISIBLE_LAYERS_TO_MERGE),
        R::SelectionLayersInside => l.text(MessageId::COMMANDS_REFUSAL_MERGES_MOVE_THE_SELECTION_LAYERS_OUT_OF_THE_GROUP_FIRST),
        R::TooLarge => l.text(MessageId::COMMANDS_REFUSAL_MERGES_THE_MERGED_LAYER_WOULD_EXCEED_THE_1_GIB_LIMIT_FOR_ONE_EDIT),
        R::UnboundedSupport => l.text(MessageId::COMMANDS_REFUSAL_MERGES_A_FILTER_REACHES_TOO_FAR),
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn merge_down_label(&self) -> std::sync::Arc<str> {
        match self.engine.document().merge_down() {
            MergeDown::Layer => CommandId::MergeDown.localized_label(self.localization()),
            MergeDown::Selected => self.localization().text(MessageId::COMMAND_MERGE_SELECTED),
            MergeDown::ClippingStack => self.localization().text(MessageId::COMMAND_MERGE_CLIPPED_LAYERS),
            MergeDown::ApplyEffect => self.localization().text(MessageId::COMMAND_APPLY_EFFECT_TO_LAYER_BELOW),
        }
    }

    /// Why a merge can't run once the document is idle. The size limit is
    /// checked when it runs.
    pub(super) fn merge_refusal(&self, kind: MergeKind) -> Option<std::sync::Arc<str>> {
        let l = self.localization();
        if self.selection_masks.target().is_some() {
            return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST));
        }
        if self.operation.active() {
            return Some(self.operation_refusal());
        }
        let doc = self.engine.document();
        doc.merge_refusal(kind).map(|refusal| refusal_text(doc, refusal, l))
    }

    /// Flatten Image asks, through the notice, before it discards hidden layers.
    pub(super) fn merge(&mut self, kind: MergeKind) -> Result<(), String> {
        refused(self.merge_refusal(kind))?;
        let document = self.engine.document();
        if kind == MergeKind::Down && let Some(edits) = document.vector_merge_down() {
            return self.layer_edit(layer_core::Edit::Batch(edits));
        }
        let hidden = if kind == MergeKind::Flatten { document.flatten_discards() } else { 0 };
        let rasterized: Vec<std::sync::Arc<str>> = document.merge_rasterizes(kind).into_iter()
            .filter_map(|h| document.scene().occurrence(h).map(|o| o.name.clone())).collect();
        if hidden > 0 {
            self.offer_flatten(hidden, rasterized);
            return Ok(());
        }
        if rasterized.is_empty() { return self.bake(kind); }
        self.offer_rasterizing_merge(kind, rasterized);
        Ok(())
    }

    pub(super) fn bake(&mut self, kind: MergeKind) -> Result<(), String> {
        refused(self.merge_refusal(kind))?;
        let doc = self.engine.document();
        let plan = doc.merge_plan(kind).map_err(|refusal| refusal_text(doc, refusal, self.localization()).to_string())?;
        self.insert_bake(plan, None, None, Vec::new())
    }

    /// Merge commands for a layer's menu: Merge Down, or Merge Group for a
    /// group, on the active layer, then the whole-image merges.
    pub(super) fn merge_menu_items(&self, handle: layer_core::authored::OccurrenceHandle) -> Vec<ContextMenuItem> {
        let doc = self.engine.document();
        let Some(layer) = doc.scene().occurrence(handle) else { return Vec::new(); };
        let multiple = doc.layer_roots(self.selected_layers()).len() > 1 && self.selected_layers().contains(&handle);
        let active = [if !multiple && layer.kind() == LayerKind::Group { CommandId::MergeGroup } else { CommandId::MergeDown }];
        let own = multiple || Some(handle) == doc.working.occurrence;
        let active = if own { &active[..] } else { &[] };
        active
            .iter()
            .chain(&[CommandId::MergeVisible, CommandId::StampVisible, CommandId::FlattenImage])
            .map(|&command| {
                let state = self.published_command(command);
                let target = if matches!(command, CommandId::MergeDown | CommandId::MergeGroup) {
                    self.layer_working_target()
                } else {
                    self.layer_document_target()
                };
                ContextMenuItem { enabled: state.enabled, ..ContextMenuItem::command(state.label.to_string(), UiAction::layer_edit(target, UiAction::Invoke { command })) }
            })
            .collect()
    }
}
