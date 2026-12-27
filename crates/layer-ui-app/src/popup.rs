use std::{borrow::Cow, sync::Arc};
use ctk::{MountId, PopupItemLayout, PopupItemSpec, PopupModel};
use layer_ui::{ApplicationMenu, ContextMenu, ContextTarget, Localizer, MenuTarget, Platform, UiAction, UiSnapshot};

#[derive(Clone, Debug, PartialEq)]
pub enum AppPopupKey {
    Application(ApplicationMenu),
    LayerBlend { document_id: Option<Arc<str>>, layer_id: u64, opener_mount: MountId },
    Context { workspace: Option<String>, target: layer_ui::ContextTarget },
    WorkspaceSwitcher,
    WorkspaceOptions,
    WorkspaceOptionsAt,
    DrawingSelector,
    HeaderOverflow { zone: usize },
    CanvasBarMenu { context: layer_ui::CanvasBarContext, id: layer_ui::CanvasBarMenuId },
    ColorContext { target: layer_ui::ContextTarget, context: layer_ui::ColorEditContext },
    PanelContext(PanelMenuKey),
    LayerContext { request: u64, target: layer_ui::LayerContextTarget, button: bool },
    BrushSettings { item: crate::brush_settings::BrushItem, preset: u32 },
    BrushLibrary { item: crate::brush_library::LibraryItem },
    Dialog(crate::dialogs::DialogItem),
    DialogValue(crate::dialogs::DialogItem),
    GalleryItem,
    GalleryMore,
    GalleryFiles,
    GalleryImport,
    GalleryNew,
    GalleryBulkMore,
    GalleryEmpty,
    GallerySidebar,
    GalleryCapy,
    GalleryPath,
    TextEdit,
}

impl AppPopupKey {
    pub(crate) fn context_target(&self) -> Option<ContextTarget> {
        match self {
            Self::Context { target, .. } | Self::ColorContext { target, .. } => Some(*target),
            _ => None,
        }
    }

    pub(crate) fn menu_class(&self) -> layer_ui_kit::CapyMenu {
        use crate::brush_settings::BrushItem;
        use layer_ui_kit::CapyMenu;
        match self {
            Self::PanelContext(key) => key.popup,
            Self::WorkspaceOptions | Self::WorkspaceOptionsAt => CapyMenu::Visibility,
            Self::LayerBlend { .. } | Self::GalleryFiles => CapyMenu::ChoiceList,
            Self::DialogValue(_) => CapyMenu::Value,
            Self::Application(_) | Self::WorkspaceSwitcher | Self::DrawingSelector | Self::HeaderOverflow { .. }
            | Self::CanvasBarMenu { .. } | Self::BrushSettings { item: BrushItem::Add | BrushItem::Menu, .. }
            | Self::LayerContext { button: true, .. } | Self::GalleryMore | Self::GalleryImport | Self::GalleryBulkMore
            | Self::GalleryPath => CapyMenu::Button,
            Self::BrushSettings { .. } | Self::Context { .. } | Self::ColorContext { .. } | Self::LayerContext { button: false, .. }
            | Self::BrushLibrary { .. } | Self::Dialog(_) | Self::GalleryItem | Self::GalleryNew | Self::GalleryEmpty
            | Self::GallerySidebar | Self::GalleryCapy | Self::TextEdit => CapyMenu::Context,
        }
    }

    pub(crate) fn menu_target(&self) -> Option<MenuTarget> {
        Some(match self {
            Self::Application(_) | Self::LayerBlend { .. } | Self::WorkspaceSwitcher | Self::WorkspaceOptions
                | Self::DrawingSelector | Self::HeaderOverflow { .. } => MenuTarget::Button,
            Self::WorkspaceOptionsAt => MenuTarget::WorkspaceOptions,
            Self::CanvasBarMenu { .. } => MenuTarget::CanvasBar,
            Self::ColorContext { target, .. } | Self::Context { target, .. } => MenuTarget::Customization { target: *target },
            Self::LayerContext { .. } => MenuTarget::LayerRow,
            Self::PanelContext(_) | Self::BrushSettings { .. } | Self::BrushLibrary { .. } | Self::Dialog(_) | Self::DialogValue(_) | Self::GalleryItem | Self::GalleryMore | Self::GalleryFiles | Self::GalleryImport | Self::GalleryNew | Self::GalleryBulkMore | Self::GalleryEmpty | Self::GallerySidebar | Self::GalleryCapy | Self::GalleryPath | Self::TextEdit => return None,
        })
    }

    pub(crate) fn published_model<'a>(&self, snap: &'a UiSnapshot) -> Option<&'a ContextMenu> {
        match self {
            Self::Application(menu) => snap.application_menu(*menu)
                .or_else(|| snap.application_menu(ApplicationMenu::File)).or_else(|| snap.application_menu(ApplicationMenu::Primary)),
            Self::WorkspaceSwitcher => snap.workspace_switcher_menu.as_deref(),
            Self::WorkspaceOptions | Self::WorkspaceOptionsAt => snap.workspace_switcher_options.as_deref(),
            Self::DrawingSelector => snap.drawing_selector_menu.as_deref(),
            Self::CanvasBarMenu { context, id } => snap.canvas_bar_menu(*context, *id),
            Self::LayerBlend { document_id, layer_id, .. } => {
                let tools = &snap.document.layer_tools;
                (active_document_id_str(snap) == document_id.as_deref() && tools.controls.blend
                    && tools.editing_layer.as_ref().is_some_and(|layer| layer.id == *layer_id)).then_some(tools.blend_menu.as_ref()).flatten()
            }
            _ => None,
        }
    }
    pub(crate) fn model<'a>(&self, snap: &'a UiSnapshot, previous: Option<&UiSnapshot>) -> Option<Cow<'a, ContextMenu>> {
        if let Some(target) = self.context_target() {
            if previous.is_some_and(|old| !snap.context_menu_changed(old)) { return None; }
            return snap.context_menu(target).map(Cow::Owned);
        }
        let model = self.published_model(snap)?;
        (previous.and_then(|old| self.published_model(old)) != Some(model)).then_some(Cow::Borrowed(model))
    }

}

pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<AppPopupKey, UiAction>;

pub fn active_document_id_str(snap: &UiSnapshot) -> Option<&str> {
    layer_ui::DocumentTab::active_or_first(&snap.document.tabs).map(|tab| tab.id.as_str())
}

pub fn menu_sections(model: &ContextMenu, platform: Platform, localization: &Localizer) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    layer_ui_kit::components::menu::menu_sections(&model.sections, platform, localization, |item| item.action.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelMenuKey {
    pub(crate) id: u64,
    pub(crate) popup: layer_ui_kit::CapyMenu,
    panel: layer_ui::Panel,
    stamp: u64,
    pub(crate) canvas_bar: Option<(layer_ui::CanvasBarContext, layer_ui::CanvasBarMenuId)>,
}

impl PanelMenuKey {
    pub(crate) fn new(id: u64, panel: layer_ui::Panel, snap: &UiSnapshot) -> Self {
        Self { id, panel, popup: Default::default(), stamp: panel_context_stamp(snap, panel), canvas_bar: None }
    }

    pub(crate) fn canvas_bar(id: u64, context: layer_ui::CanvasBarContext, menu: layer_ui::CanvasBarMenuId, snap: &UiSnapshot) -> Self {
        Self { canvas_bar: Some((context, menu)), ..Self::new(id, layer_ui::Panel::ToolSettings, snap) }
    }

    pub(crate) fn is_live(self, snap: &UiSnapshot) -> bool {
        match self.canvas_bar {
            Some((context, id)) => snap.canvas_bar_menu(context, id).is_some(),
            None => self.stamp == panel_context_stamp(snap, self.panel),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MenuSource {
    Published(AppPopupKey),
    Frozen(AppPopupKey, Arc<ContextMenu>),
}

pub(crate) fn layer_context_menu(snap: &UiSnapshot, request: u64, target: layer_ui::LayerContextTarget) -> Option<&ContextMenu> {
    let receipt = snap.layer_context_receipt.as_ref()?;
    (receipt.request == request && receipt.target == target && receipt.document_revision == snap.document.document_file.revision)
        .then_some(&receipt.menu)
}

impl MenuSource {
    pub(crate) fn key(&self) -> &AppPopupKey {
        match self {
            Self::Published(key) | Self::Frozen(key, _) => key,
        }
    }

    pub(crate) fn open(self, anchor: ctk_scene::Rect, opener: Option<(MountId, Option<accesskit::NodeId>)>) -> crate::panels::AppIntent {
        crate::panels::AppIntent::OpenMenu { source: self, anchor, opener }
    }
}

pub(crate) fn open_context_menu(
    ctx: &crate::host::CapyEventCtx<'_>, hit: ctk::LocalHit, widget: ctk_scene::Rect, contact: Option<[f32; 2]>,
    long_press: bool, opener: Option<accesskit::NodeId>,
) -> Option<ctk::Update<crate::panels::AppIntent>> {
    let snap = ctx.layout().snapshot.as_deref()?;
    if let Some(part) = ctx.parts().form_part(hit) && let Some(menu) = crate::dialogs::OpenDialog::of(snap).and_then(|dialog| dialog.context_menu(part)) {
        let anchor = contact.map_or(widget, ctk::overlay::pointer_anchor);
        let node = crate::overlays::OverlayPart::Form(part).node();
        return Some(ctk::Update::intent(MenuSource::Frozen(AppPopupKey::Dialog(part.item), Arc::new(menu)).open(anchor, Some((hit.mount, node)))));
    }
    if ctx.parts().opens_workspace_options(hit) {
        let anchor = layer_ui_kit::components::menu::menu_anchor(MenuTarget::WorkspaceOptions.presentation(), widget, contact);
        return Some(ctk::Update::intent(MenuSource::Published(AppPopupKey::WorkspaceOptionsAt).open(anchor, Some((hit.mount, opener)))));
    }
    let (target, hold) = ctx.parts().context_target(hit, snap)?;
    if long_press && !hold { return None; }
    let contact = contact.filter(|_| !matches!(target, ContextTarget::Tile { .. }) && !(long_press && matches!(target, ContextTarget::PhoneTile { .. })));
    target_menu(snap, target, widget, contact, (hit.mount, opener)).map(ctk::Update::intent)
}

pub(crate) fn tool_menu(
    snap: &UiSnapshot, anchor: layer_ui::DrawerAnchor, widget: ctk_scene::Rect, opener: (MountId, Option<accesskit::NodeId>),
) -> Option<crate::panels::AppIntent> {
    button_menu(snap, ContextTarget::ToolVariants { anchor }, widget, opener)
}

pub(crate) fn button_menu(
    snap: &UiSnapshot, target: ContextTarget, widget: ctk_scene::Rect, opener: (MountId, Option<accesskit::NodeId>),
) -> Option<crate::panels::AppIntent> {
    target_menu(snap, target, widget, Some([widget.x + widget.width * 0.5, widget.max_y()]), opener)
}

fn target_menu(
    snap: &UiSnapshot, target: ContextTarget, widget: ctk_scene::Rect, contact: Option<[f32; 2]>, opener: (MountId, Option<accesskit::NodeId>),
) -> Option<crate::panels::AppIntent> {
    let key = AppPopupKey::Context { workspace: snap.layout.workspace_id.clone(), target };
    key.model(snap, None)?;
    let anchor = layer_ui_kit::components::menu::menu_anchor(target.presentation(), widget, contact);
    Some(MenuSource::Published(key).open(anchor, Some(opener)))
}

fn panel_context_stamp(snap: &UiSnapshot, panel: layer_ui::Panel) -> u64 {
    use layer_ui::Panel;
    let layer = snap.document.layer_tools.editing_layer.as_ref().map(|l| (l.id, l.mask_selected));
    let target = match panel {
        Panel::Layers => ctk::hash_key(layer),
        Panel::Properties => ctk::hash_key((snap.document.layer_properties.layer, snap.document.layer_properties.epoch)),
        Panel::ToolSettings => ctk::hash_key((snap.toolbar_context_generation, snap.controls.surface_revision(layer_ui::ControlSurface::ToolPanel))),
        Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) => ctk::hash_key((snap.toolbar_context_generation, snap.controls.surface_revision(layer_ui::ControlSurface::Toolbar))),
        _ => 0,
    };
    ctk::hash_key((snap.document.document_file.epoch, snap.layout.workspace_id.as_deref(), target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, ContextMenuItem, WorkspaceCommand};

    #[test]
    fn workspace_options_button_presents_like_gtk_menu_buttons() {
        assert_eq!(AppPopupKey::WorkspaceOptions.menu_target(), Some(MenuTarget::Button));
    }

    #[test]
    fn layer_blend_and_gallery_file_dropdowns_open_as_choice_lists() {
        let blend = AppPopupKey::LayerBlend { document_id: None, layer_id: 1, opener_mount: MountId::new(ctk::WidgetId::next(), Default::default()) };
        for key in [blend, AppPopupKey::GalleryFiles] {
            assert_eq!(key.menu_class(), layer_ui_kit::CapyMenu::ChoiceList, "{key:?}");
        }
    }

    #[test]
    fn menu_sections_preserves_headings_icons_keep_open_checks_and_recursive_submenus() {
        let leaf = ContextMenuItem {
            page: None,
            label: "Gaussian Blur".into(),
            hint: "Ctrl+B".into(),
            tooltip: None,
            icon: Some(std::sync::Arc::from("blur")),
            enabled: true,
            selected: Some(true), exclusive: false,
            action: Some(UiAction::Invoke { command: CommandId::Settings }),
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let heading = ContextMenuItem {
            page: None,
            label: "Filters".into(),
            hint: String::new(),
            tooltip: None,
            icon: None,
            enabled: true,
            selected: None, exclusive: false,
            action: None,
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let keep_open_item = ContextMenuItem {
            page: None,
            label: "Show in Switcher".into(),
            hint: String::new(),
            tooltip: None,
            icon: None,
            enabled: true,
            selected: Some(true), exclusive: false,
            action: Some(UiAction::WorkspaceManager {
                command: WorkspaceCommand::ShowInSwitcher { id: "painter".into(), visible: true },
            }),
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let parent = ContextMenuItem {
            page: None,
            label: "Blur".into(),
            hint: String::new(),
            tooltip: None,
            icon: None,
            enabled: true,
            selected: None, exclusive: false,
            action: None,
            bindings: Vec::new(),
            sections: vec![vec![leaf]],
        };
        let model = ContextMenu {
            title: "Filter".into(),
            sections: vec![vec![heading, keep_open_item, parent]],
        };
        let converted = menu_sections(&model, Platform::Gtk, &Localizer::shared(layer_ui::UiLanguage::English));
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].len(), 3);
        assert!(converted[0][0].heading);
        assert!(!converted[0][0].enabled);
        assert!(converted[0][1].keep_open);
        assert!(converted[0][2].has_submenu);
        assert_eq!(converted[0][2].submenu.len(), 1);
        let child = &converted[0][2].submenu[0][0];
        assert_eq!(child.label, "Gaussian Blur");
        assert_eq!(child.shortcut.as_deref(), Some("Ctrl+B"));
        assert_eq!(child.selected, Some(ctk::ChoiceIndicator::Check(true)));
        assert_eq!(child.action, Some(UiAction::Invoke { command: CommandId::Settings }));
        assert!(child.icon.is_some());
    }
}
