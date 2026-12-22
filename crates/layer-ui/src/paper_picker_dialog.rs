use super::*;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PaperPickerAction {
    Open { layer: u64 },
    Pick { id: u32, index: usize },
    Tile { id: u32, index: usize, action: usize },
    Name { id: u32, text: String },
    Import { id: u32 },
    Apply { id: u32 },
    Cancel { id: u32 },
}

pub(super) struct PaperPickerDialog {
    pub(super) id: u32,
    pub(super) layer: u64,
    pub(super) epoch: u64,
    pub(super) trial_serial: Option<u64>,
    pending: Option<Option<Arc<str>>>,
    renaming: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaperRenameView {
    pub title: String,
    pub name: String,
    pub name_label: Arc<str>,
    pub confirm_label: Arc<str>,
    pub can_confirm: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaperPickerDialogView {
    pub id: u32,
    pub picker: PaperPickerView,
    pub selected: Option<usize>,
    pub title: Arc<str>,
    pub apply_label: Arc<str>,
    pub cancel_label: Arc<str>,
    pub rename: Option<PaperRenameView>,
}

fn view_picker(view: &LayerPropertiesView, layer: u64) -> Option<(&PaperPickerView, usize)> {
    if view.layer != Some(layer) { return None; }
    view.controls.iter().find_map(|control| match (&control.paper, &control.value) {
        (Some(view), layer_core::EffectValue::Choice(selected)) => Some((view, *selected as usize)),
        _ => None,
    })
}

impl<R: CanvasRenderer> UiSession<R> {
    fn dialog_picker(&self, dialog: &PaperPickerDialog) -> Option<(&PaperPickerView, usize)> {
        if dialog.epoch != self.state.document_file.epoch { return None; }
        match dialog.trial_serial {
            Some(serial) if self.filter_trial_serial_for(dialog.layer) == Some(serial) => {
                view_picker(self.property_view_for(dialog.layer), dialog.layer)
            }
            None if !self.is_filter_trial_target(dialog.layer) => view_picker(&self.state.layer_properties, dialog.layer),
            _ => None,
        }
    }

    pub fn shown_paper_ids(&self) -> Vec<Arc<str>> {
        let picker = self.paper_picker.as_ref().and_then(|dialog| self.dialog_picker(dialog))
            .into_iter().flat_map(|(picker, _)| picker.tiles.iter().filter_map(|tile| tile.id.clone()));
        let drawer = match self.state.new_drawing.as_ref().map(|view| (view, view.drawer.as_ref())) {
            Some((_, Some(NewDrawingDrawerView::Paper { tiles, .. }))) => tiles.iter().filter_map(|tile| tile.id.as_deref().map(Arc::from)).collect(),
            Some((view, None)) => view.sheet.texture.iter().cloned().collect(),
            _ => Vec::new(),
        };
        picker.chain(drawer).collect()
    }

    pub fn paper_picker_view(&self) -> Option<PaperPickerDialogView> {
        let dialog = self.paper_picker.as_ref()?;
        let (picker, current) = self.dialog_picker(dialog)?;
        let l = self.localization();
        let copy = crate::native_copy::PaperCopy::new(l);
        let selected = match &dialog.pending {
            Some(pending) => picker.tiles.iter().position(|tile| tile.id == *pending),
            None => Some(current),
        };
        Some(PaperPickerDialogView {
            id: dialog.id,
            picker: picker.clone(),
            selected,
            title: copy.choose,
            apply_label: copy.use_texture,
            cancel_label: l.text(MessageId::COMMON_CANCEL),
            rename: dialog.renaming.as_ref().map(|(_, name)| PaperRenameView {
                title: copy.rename_title, name: name.clone(), name_label: l.text(MessageId::COMMON_NAME), confirm_label: copy.rename,
                can_confirm: crate::paper_library::paper_name(name).is_some(),
            }),
        })
    }

    pub(super) fn paper_picker_action(&mut self, action: PaperPickerAction) -> Result<Option<UiAction>, String> {
        if let PaperPickerAction::Open { layer } = action {
            let trial_serial = self.filter_trial_serial_for(layer);
            view_picker(self.property_view_for(layer), layer).ok_or("Choose a paper layer")?;
            if trial_serial.is_none() && self.engine.document().working.occurrence != Some(crate::occurrence_handle(layer)?) {
                self.layer_action(crate::LayerAction::Select { id: layer, mask: false })?;
            }
            self.paper_picker = Some(PaperPickerDialog {
                id: crate::next_dialog_id(),
                layer,
                epoch: self.state.document_file.epoch,
                trial_serial,
                pending: None,
                renaming: None,
            });
            return Ok(None);
        }
        let current = self.paper_picker.as_ref().and_then(|d| self.dialog_picker(d)).map(|(p, s)| (p.clone(), s));
        let dialog = self.paper_picker.as_mut().ok_or("The paper picker is not open")?;
        let tile = |index: usize| current.as_ref().and_then(|(picker, _)| picker.tiles.get(index)).ok_or("Choose a paper");
        match action {
            PaperPickerAction::Open { .. } => unreachable!(),
            PaperPickerAction::Pick { index, .. } => dialog.pending = Some(tile(index)?.id.clone()),
            PaperPickerAction::Tile { index, action, .. } => {
                let action = tile(index)?.actions.get(action).ok_or("Choose a paper action")?.action.clone();
                if let EffectAction::RenamePaper { id, name } = action {
                    dialog.id = crate::next_dialog_id();
                    dialog.renaming = Some((id, name));
                } else {
                    return Ok(Some(UiAction::Effect { action }));
                }
            }
            PaperPickerAction::Name { text, .. } => dialog.renaming.as_mut().ok_or("Rename a paper first")?.1 = text,
            PaperPickerAction::Import { .. } => {
                let import = current.as_ref().and_then(|(picker, _)| picker.import.clone()).ok_or("Import is not available")?;
                self.paper_picker = None;
                return Ok(Some(UiAction::Effect { action: import.action }));
            }
            PaperPickerAction::Apply { .. } => {
                if let Some((id, name)) = dialog.renaming.take() {
                    dialog.id = crate::next_dialog_id();
                    return Ok(Some(UiAction::Effect { action: EffectAction::RenamePaper { id, name } }));
                }
                let (layer, pending) = (dialog.layer, dialog.pending.take());
                self.paper_picker = None;
                let Some((picker, selected)) = current else {
                    self.raise_message_notice(MessageId::COMMON_ACTION_FAILED);
                    return Ok(None);
                };
                let index = pending.and_then(|pending| picker.tiles.iter().position(|tile| tile.id == pending)).filter(|index| *index != selected);
                return Ok(index.map(|index| UiAction::Effect { action: EffectAction::Set {
                    layer, key: "texture".into(), value: layer_core::EffectValue::Choice(index as u32),
                } }));
            }
            PaperPickerAction::Cancel { .. } => {
                if dialog.renaming.take().is_none() {
                    self.paper_picker = None;
                } else {
                    dialog.id = crate::next_dialog_id();
                }
            }
        }
        Ok(None)
    }
}
