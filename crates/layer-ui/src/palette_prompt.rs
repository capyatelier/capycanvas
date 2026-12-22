use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptKind { New, Rename(u64), Remove(u64) }

pub(super) struct PalettePrompt {
    pub(super) id: u32,
    kind: PromptKind,
    name: String,
}

impl PalettePrompt {
    fn action(&self) -> ColorLibraryAction {
        match self.kind {
            PromptKind::New => ColorLibraryAction::CreatePalette { name: self.name.clone() },
            PromptKind::Rename(id) => ColorLibraryAction::RenamePalette { id, name: self.name.clone() },
            PromptKind::Remove(id) => ColorLibraryAction::RemovePalette { id },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PalettePromptAction {
    Open { request: u32 },
    Name { id: u32, text: String },
    Confirm { id: u32 },
    Cancel { id: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PalettePromptView {
    pub id: u32,
    pub dialog: DialogIntent,
    pub title: Arc<str>,
    pub message: String,
    pub name: Option<String>,
    pub name_label: Arc<str>,
    pub confirm_label: Arc<str>,
    pub cancel_label: Arc<str>,
    pub destructive: bool,
    pub can_confirm: bool,
    pub error: Option<String>,
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn palette_prompt_view(&self) -> Option<PalettePromptView> {
        let prompt = self.palette_prompt.as_ref()?;
        let l = self.localization();
        let (copy, common) = (crate::native_copy::PaletteCopy::new(l), CommonCopy::new(l));
        let library = &self.state.color_library;
        let check = library.check(prompt.action(), l);
        let palette = |id| library.palettes.iter().find(|palette| palette.id == id).map_or_else(String::new, |palette| palette.name.clone());
        let (title, message, dialog) = match prompt.kind {
            PromptKind::New => (copy.new_title, String::new(), PalettePanelView::EDIT_DIALOG),
            PromptKind::Rename(_) => (copy.rename_title, String::new(), PalettePanelView::EDIT_DIALOG),
            PromptKind::Remove(id) => (copy.remove_title, NativeCaption::RemovePalette { name: palette(id) }.message(l), PalettePanelView::DELETE_DIALOG),
        };
        let remove = matches!(prompt.kind, PromptKind::Remove(_));
        Some(PalettePromptView {
            id: prompt.id,
            dialog, title, message,
            name: (!remove).then(|| prompt.name.clone()),
            name_label: copy.palette_name,
            confirm_label: if remove { common.remove } else { common.save },
            cancel_label: common.cancel,
            destructive: remove,
            can_confirm: check.is_ok(),
            error: check.err().filter(|_| !prompt.name.trim().is_empty()),
        })
    }

    pub(super) fn palette_prompt_action(&mut self, action: PalettePromptAction) -> Result<Option<UiAction>, String> {
        match action {
            PalettePromptAction::Open { request } => {
                let kind = match self.state.requests.iter().find(|item| item.id == request).map(|item| &item.kind) {
                    Some(HostRequestKind::PaletteCommand { command: PaletteCommand::NewPalette }) => PromptKind::New,
                    Some(HostRequestKind::PaletteCommand { command: PaletteCommand::RenamePalette { id } }) => PromptKind::Rename(*id),
                    Some(HostRequestKind::PaletteCommand { command: PaletteCommand::RemovePalette { id } }) => PromptKind::Remove(*id),
                    _ => return Err("Unknown host request".into()),
                };
                self.retire_host_request(request)?;
                let name = match kind {
                    PromptKind::Rename(id) => self.state.color_library.palettes.iter().find(|palette| palette.id == id).ok_or("Choose a palette")?.name.clone(),
                    _ => String::new(),
                };
                self.palette_prompt = Some(PalettePrompt { id: crate::next_dialog_id(), kind, name });
                Ok(None)
            }
            PalettePromptAction::Name { text, .. } => {
                self.palette_prompt.as_mut().ok_or("The palette prompt is not open")?.name = text;
                Ok(None)
            }
            PalettePromptAction::Confirm { .. } => {
                let prompt = self.palette_prompt.as_ref().ok_or("The palette prompt is not open")?;
                let action = prompt.action();
                self.state.color_library.check(action.clone(), self.localization())?;
                self.palette_prompt = None;
                Ok(Some(UiAction::Color { action: ColorAction::Library { action } }))
            }
            PalettePromptAction::Cancel { .. } => {
                self.palette_prompt = None;
                Ok(None)
            }
        }
    }
}
