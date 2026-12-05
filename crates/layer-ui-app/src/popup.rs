use ctk::{MountId, PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupStack};
use ctk_scene::IconId;
use layer_ui::{ApplicationMenu, ContextMenu, ContextMenuItem, UiAction, UiSnapshot};

#[derive(Clone, Debug, PartialEq)]
pub enum AppPopupKey {
    Application(ApplicationMenu),
    LayerBlend { document_id: Option<String>, layer_id: u64, opener_mount: MountId },
    LayerRow { document_id: Option<String>, layer_id: u64, mask: bool, opener_mount: MountId },
}

pub type AppPopupKind = PopupKind<AppPopupKey>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<AppPopupKey, UiAction>;
pub type AppPopupStack = PopupStack<AppPopupKey, UiAction>;

pub fn active_document_id_str(snap: &UiSnapshot) -> Option<&str> {
    snap.document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| snap.document.tabs.first())
        .map(|t| t.id.as_str())
}

pub fn active_document_id(snap: &UiSnapshot) -> Option<String> {
    active_document_id_str(snap).map(str::to_owned)
}

pub fn menu_sections(model: &ContextMenu) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    convert_sections(&model.sections)
}

fn convert_sections(sections: &[Vec<ContextMenuItem>]) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    sections.iter().map(|sec| sec.iter().map(|item| {
        let heading = item.is_heading();
        let submenu = convert_sections(&item.sections);
        PopupItemSpec {
            label: item.label.clone(),
            icon: item.icon.as_deref().filter(|n| !n.is_empty()).map(IconId::intern),
            shortcut: (!item.hint.is_empty()).then(|| item.hint.clone()),
            enabled: item.enabled && !heading,
            selected: item.selected,
            heading,
            keep_open: item.keep_open(),
            has_submenu: !submenu.is_empty(),
            submenu,
            action: item.action.clone(),
        }
    }).collect()).collect()
}
