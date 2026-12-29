use super::*;
use layer_core::{Edit, RecordChange, SourceTarget, liquify::Context, raster::RasterRevision};
use std::sync::Arc;

#[cfg(test)]
#[path = "liquify_tests.rs"]
mod tests;

struct AdjustmentMember {
    target: SourceTarget,
    context: Arc<Context>,
    alpha_locked: bool,
    revision: RasterRevision,
}

pub(super) struct Adjustment {
    selection: Vec<SourceTarget>,
    members: Vec<AdjustmentMember>,
    amount: f32,
    checkpoint: Option<u64>,
    gesture: Option<f32>,
}

impl Adjustment {
    fn valid(&self, document: &layer_core::Document, selection: &[SourceTarget], checkpoint: u64) -> bool {
        self.selection == selection
            && self.checkpoint.is_none_or(|c| c == checkpoint)
            && self.members.iter().all(|member| {
                document.target_raster(member.target).is_some_and(|r| r.identity() == member.revision.identity())
                    && document.scene().source_owner(member.target).is_some_and(|owner| !document.is_pixels_locked(owner)
                        && document.scene().occurrence(owner).is_some_and(|o| o.alpha_locked == member.alpha_locked))
            })
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn liquify_action(&mut self, reset: bool) -> Result<(), String> {
        self.require_document_idle()?;
        if !reset && self.operation.liquify.take().is_some() { self.refresh_tools(); return Ok(()); }
        let selection = self.engine.liquify_selection_targets();
        let live = self.engine.liquify_contexts();
        let members: Vec<layer_engine::LiquifyMember> = if !live.is_empty() {
            live
        } else if let Some(a) = self.operation.liquify.as_ref()
            .filter(|a| a.valid(self.engine.document(), &selection, self.engine.checkpoint()))
        {
            a.members.iter().map(|m| layer_engine::LiquifyMember {
                target: m.target,
                context: m.context.clone(),
                alpha_locked: m.alpha_locked,
            }).collect()
        } else {
            return Err(self.localization().text(MessageId::COMMANDS_LIQUIFY_NO_CHANGES).to_string());
        };
        if reset {
            let mut edits: Vec<Edit> = members.into_iter().map(|member| {
                let SourceTarget::Paint(handle) = member.target else { unreachable!() };
                Ok(Edit::Paint(RecordChange::replace(&self.engine.document().artwork.paint, handle,
                    Some((*member.context.original).clone())).map_err(error)?))
            }).collect::<Result<_, String>>()?;
            let edit = if edits.len() == 1 { edits.pop().unwrap() } else { Edit::Batch(edits) };
            self.operation.liquify = None;
            self.layer_edit(edit)?;
        } else {
            self.operation.liquify = Some(Adjustment {
                selection,
                members: members.into_iter().map(|m| AdjustmentMember {
                    target: m.target,
                    revision: m.context.current.raster.clone(),
                    context: m.context,
                    alpha_locked: m.alpha_locked,
                }).collect(),
                amount: 1.,
                checkpoint: None,
                gesture: None,
            });
        }
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn adjust_liquify(&mut self, amount: f32) -> Result<(), String> {
        let adjustment = self.operation.liquify.as_mut().ok_or("Open Liquify Adjust first")?;
        if amount == adjustment.amount { return Ok(()); }
        let preview = adjustment.gesture.is_some();
        let targets: Vec<_> = adjustment.members.iter().map(|m| layer_engine::LiquifyTarget {
            target: m.target,
            context: &m.context,
            alpha_locked: m.alpha_locked,
            expected: &m.revision,
        }).collect();
        if preview {
            self.engine.preview_liquify(&targets, amount).map_err(error)?;
        } else {
            let revisions = self.engine.adjust_liquify(&targets, amount, adjustment.checkpoint).map_err(error)?;
            for (member, revision) in adjustment.members.iter_mut().zip(revisions) {
                member.revision = revision;
            }
            adjustment.checkpoint = Some(self.engine.checkpoint());
        }
        adjustment.amount = amount;
        if !preview { self.refresh_document(); }
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn liquify_contact(&mut self, phase: ContactPhase) -> Result<(), String> {
        if phase == ContactPhase::Down { self.require_document_idle()?; }
        let Some(adjustment) = self.operation.liquify.as_mut() else { return Ok(()); };
        match phase {
            ContactPhase::Down => { adjustment.gesture.get_or_insert(adjustment.amount); }
            ContactPhase::Move => return Ok(()),
            ContactPhase::Up | ContactPhase::Cancel => {
                let Some(original) = adjustment.gesture.take() else { return Ok(()); };
                let amount = adjustment.amount;
                adjustment.amount = original;
                self.engine.clear_liquify_preview();
                if phase == ContactPhase::Up { return self.adjust_liquify(amount); }
            }
        }
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn finish_liquify_contact(&mut self, action: &UiAction) -> Result<(), String> {
        if action.is_host_report() || matches!(action,
            UiAction::ToolSettingContact { id, .. } | UiAction::SetToolSetting { id, .. }
            | UiAction::StepToolSetting { id, .. } | UiAction::ResetToolSetting { id } if id == "liquify_amount") { return Ok(()); }
        if self.operation.liquify.as_ref().is_some_and(|a| a.gesture.is_some()) {
            self.liquify_contact(ContactPhase::Up)?;
        }
        Ok(())
    }

    pub(super) fn liquify_preview_active(&self) -> bool {
        self.operation.liquify.as_ref().is_some_and(|a| a.gesture.is_some())
    }

    pub(super) fn liquify_controls(&mut self) {
        let selection = self.engine.liquify_selection_targets();
        let document = self.engine.document();
        if self.operation.liquify.as_ref().is_some_and(|a| !a.valid(document, &selection, self.engine.checkpoint()))
        { self.engine.clear_liquify_preview(); self.operation.liquify = None; }
        if self.layer_interaction.tool != LayerCanvasTool::Paint
            || self.engine.configured_brush().execution != layer_core::BrushExecution::Liquify { return; }
        self.state.tool_actions.extend([CommandId::LiquifyAdjust, CommandId::LiquifyReset]
            .map(|command| ToolSettingAction::new(command, command == CommandId::LiquifyAdjust)));
        if let Some(adjustment) = &self.operation.liquify {
            let label_id = MessageId::TOOL_CONTROL_LIQUIFY_AMOUNT;
            self.state.tool_settings.push(ToolSetting { preview: true, id: "liquify_amount", label_id,
                label: self.state.localization.text(label_id), group_id: "", group: "".into(),
                numeric: NumericControl::percent(), value: adjustment.amount,
                details: ToolSettingDetails { home: Some(crate::SettingHome::Liquify), ..Default::default() } });
        }
    }
}
