use ctk::{ScrollAreaKey, StableTransformPool, TextFieldEvent};
use layer_ui::{
    CanvasSizeAction, CanvasSizeView, ChoicePresentation, ContextMenu, ContextMenuItem, CustomizationAction, DialogEscape,
    DialogHeaderAction, DialogPresentation, ImageSizeAction, ImageSizeView, NewDrawingAction, NewDrawingDialogView, NewDrawingDrawerView, Orientation, PreferenceAction,
    PreferenceKind, PreferenceValue, PreferencesLayout, PreferencesView, ToolPickerView, ToolbarManagerView, UiAction, UiSnapshot,
};
use layer_ui_kit::CapyButton;
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormHost, FormOption, FormPart, FormRow, FormSwatch, FormTarget, FormValue, TileSize,
};
use layer_ui_kit::components::header::overlays::{PageButton, PageDialog};

use crate::property_nodes::PropertyTarget;

pub(crate) const DIALOG_SCROLL: ScrollAreaKey = ScrollAreaKey(900);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogItem {
    Header(DialogHeaderAction),
    Name, Width, Height, Link, Unit, Orientation, Resolution, Resolutions, Space, Depth, Blending,
    Presets, Paper, PaperColor,
    PresetSearch, PresetTabs, PresetTiles, SavePreset, DeletePreset, PresetName, PresetGroup,
    PaperTiles, Relief, Transparent, PaperColors, AddPaperColor,
    Pages, Search, Results, Preference(layer_ui::PreferenceId),
    ToolName, ToolSearch, ToolChoices, Toolbars, DeleteToolbar,
    Relative, Anchor, Constrain, Resample,
}

pub(crate) enum Activation {
    Action(UiAction),
    Menu(ContextMenu),
}

#[derive(Clone, Copy)]
pub(crate) enum OpenDialog<'a> {
    NewDrawing(&'a NewDrawingDialogView),
    Preferences(&'a PreferencesView),
    ToolPicker(&'a ToolPickerView),
    ToolbarManager(&'a ToolbarManagerView),
    CanvasSize(&'a CanvasSizeView),
    ImageSize(&'a ImageSizeView),
}

fn menu<T: Copy + PartialEq>(title: &str, choices: impl IntoIterator<Item = (T, String, bool)>, current: T, action: impl Fn(T) -> UiAction) -> Activation {
    let items = choices.into_iter().map(|(value, label, enabled)| ContextMenuItem {
        page: None, icon: None, label, selected: Some(value == current), exclusive: true, action: Some(action(value)),
        enabled, hint: String::new(), bindings: Vec::new(), sections: Vec::new(),
    }).collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

fn new_drawing(action: NewDrawingAction) -> UiAction { UiAction::NewDrawing { action } }
fn preference(action: PreferenceAction) -> UiAction { UiAction::Preferences { action } }
fn customize(action: CustomizationAction) -> UiAction { UiAction::Customize { action } }
fn canvas_size(action: CanvasSizeAction) -> UiAction { UiAction::CanvasSize { action } }
fn image_size(action: ImageSizeAction) -> UiAction { UiAction::ImageSize { action } }

fn entry(label: &str) -> FormEntry<'_> { FormEntry { label, detail: "", icon: None, swatch: None, selected: false, enabled: true } }

fn row<'a>(id: DialogItem, label: &'a str, control: FormControl<'a>) -> FormBlock<'a, DialogItem> {
    FormBlock::Row(FormRow { id, label, description: "", control, enabled: true })
}

impl<'a> OpenDialog<'a> {
    pub(crate) fn of(snap: &'a UiSnapshot) -> Option<Self> {
        snap.document.new_drawing.as_ref().map(Self::NewDrawing).or_else(|| snap.preferences.as_ref().as_ref().map(Self::Preferences))
            .or_else(|| snap.tool_picker.as_deref().map(Self::ToolPicker)).or_else(|| snap.toolbar_manager.as_deref().map(Self::ToolbarManager))
            .or_else(|| snap.document.layer_tools.canvas_size.as_ref().map(Self::CanvasSize))
            .or_else(|| snap.document.layer_tools.image_size.as_ref().map(Self::ImageSize))
    }

    pub(crate) fn subpage(&self, single_pane: bool) -> bool {
        match self {
            Self::NewDrawing(view) => view.drawer.is_some(),
            Self::Preferences(view) => PreferencesLayout::in_panes(single_pane, view.navigation.subpage, view.page_requested).subpage,
            Self::ToolPicker(_) | Self::ToolbarManager(_) | Self::CanvasSize(_) | Self::ImageSize(_) => false,
        }
    }

    pub(crate) fn page_key(&self, single_pane: bool) -> u64 {
        match self {
            Self::NewDrawing(view) => ctk::hash_key((1u8, view.drawer.as_ref().map(std::mem::discriminant),
                matches!(&view.drawer, Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some()))),
            Self::Preferences(view) => ctk::hash_key((2u8, view.page, self.subpage(single_pane), view.query.is_empty())),
            Self::ToolPicker(view) => ctk::hash_key((3u8, view.name.is_some())),
            Self::ToolbarManager(_) => ctk::hash_key(4u8),
            Self::CanvasSize(_) => ctk::hash_key(5u8),
            Self::ImageSize(_) => ctk::hash_key(6u8),
        }
    }

    pub(crate) fn field_values(&self) -> Vec<(DialogItem, FormValue<'a>)> {
        match *self {
            Self::NewDrawing(view) => match &view.drawer {
                None => vec![
                    (DialogItem::Name, FormValue::Text(&view.name)),
                    (DialogItem::Width, FormValue::Number(&view.numeric, view.values[0])),
                    (DialogItem::Height, FormValue::Number(&view.numeric, view.values[1])),
                    (DialogItem::Resolution, FormValue::Number(&view.resolution_numeric, f64::from(view.setup.resolution))),
                ],
                Some(NewDrawingDrawerView::Presets(browser)) => std::iter::once((DialogItem::PresetSearch, FormValue::Search(&browser.query)))
                    .chain(browser.save.as_ref().map(|save| (DialogItem::PresetName, FormValue::Text(&save.name)))).collect(),
                Some(NewDrawingDrawerView::Paper { relief, .. }) => vec![(DialogItem::Relief, FormValue::Number(&relief.numeric, relief.value))],
                Some(NewDrawingDrawerView::PaperColor(_)) => Vec::new(),
            },
            Self::Preferences(view) => std::iter::once((DialogItem::Search, FormValue::Search(&view.query)))
                .chain(view.pages.iter().filter(|page| page.id == view.page).flat_map(|page| &page.groups).flat_map(|group| &group.rows)
                    .filter_map(|row| match &row.kind {
                        PreferenceKind::Number { control, value } if row.visible => Some((DialogItem::Preference(row.id), FormValue::Number(control, f64::from(*value)))),
                        _ => None,
                    })).collect(),
            Self::ToolPicker(view) => view.name.as_deref().map(|name| (DialogItem::ToolName, FormValue::Text(name)))
                .into_iter().chain([(DialogItem::ToolSearch, FormValue::Search(&view.query))]).collect(),
            Self::ToolbarManager(_) => Vec::new(),
            Self::CanvasSize(view) => vec![
                (DialogItem::Width, FormValue::Number(&view.numeric[0], view.values[0])),
                (DialogItem::Height, FormValue::Number(&view.numeric[1], view.values[1])),
            ],
            Self::ImageSize(view) => vec![
                (DialogItem::Width, FormValue::Number(&view.numeric[0], view.values[0])),
                (DialogItem::Height, FormValue::Number(&view.numeric[1], view.values[1])),
                (DialogItem::Resolution, FormValue::Number(&view.resolution_numeric, view.resolution)),
            ],
        }
    }

    pub(crate) fn escape(&self, single_pane: bool, focused: Option<(DialogItem, String)>) -> Option<UiAction> {
        let search_item = match self {
            Self::NewDrawing(_) => Some(DialogItem::PresetSearch),
            Self::Preferences(_) => Some(DialogItem::Search),
            Self::ToolPicker(_) | Self::ToolbarManager(_) => Some(DialogItem::ToolSearch),
            Self::CanvasSize(_) | Self::ImageSize(_) => None,
        };
        let search = focused.filter(|(item, _)| Some(*item) == search_item).map(|(_, text)| text);
        let escape = layer_ui::dialog_escape(self.subpage(single_pane), search.is_some(), search.is_some_and(|text| !text.is_empty()));
        match (self, escape) {
            (Self::NewDrawing(_), DialogEscape::ClearSearch) => Some(new_drawing(NewDrawingAction::Search { query: String::new() })),
            (Self::NewDrawing(_), _) => Some(new_drawing(NewDrawingAction::Back)),
            (Self::Preferences(_), DialogEscape::ClearSearch) => Some(preference(PreferenceAction::Search { query: String::new() })),
            (Self::Preferences(_), DialogEscape::Back) => self.header(DialogHeaderAction::Back, single_pane),
            (Self::Preferences(_), DialogEscape::Cancel) => Some(UiAction::CloseSettings),
            (Self::ToolPicker(_), DialogEscape::ClearSearch) => Some(customize(CustomizationAction::PickerSearch { query: String::new() })),
            (Self::ToolPicker(_) | Self::ToolbarManager(_) | Self::CanvasSize(_) | Self::ImageSize(_), _) => self.header(DialogHeaderAction::Cancel, single_pane),
        }
    }

    fn header(&self, action: DialogHeaderAction, single_pane: bool) -> Option<UiAction> {
        match (self, action) {
            (Self::NewDrawing(_), DialogHeaderAction::Back) => Some(new_drawing(NewDrawingAction::Back)),
            (Self::NewDrawing(view), DialogHeaderAction::Cancel) => Some(new_drawing(view.close_action())),
            (Self::NewDrawing(view), DialogHeaderAction::Primary | DialogHeaderAction::Close) => Some(new_drawing(match &view.drawer {
                None => NewDrawingAction::Create,
                Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some() => NewDrawingAction::SavePreset,
                Some(NewDrawingDrawerView::Presets(_)) => NewDrawingAction::UsePreset,
                Some(NewDrawingDrawerView::Paper { .. }) => NewDrawingAction::UsePaper,
                Some(NewDrawingDrawerView::PaperColor(_)) => NewDrawingAction::UsePaperColor,
            })),
            (Self::Preferences(view), DialogHeaderAction::Back) => view.navigation.back.clone()
                .or_else(|| single_pane.then_some(PreferenceAction::PageList)).map(preference),
            (Self::Preferences(_), _) => Some(UiAction::CloseSettings),
            (Self::ToolPicker(_), DialogHeaderAction::Primary) => Some(customize(CustomizationAction::ConfirmTools)),
            (Self::ToolPicker(_), _) => Some(customize(CustomizationAction::CancelTools)),
            (Self::ToolbarManager(_), _) => Some(customize(CustomizationAction::CloseToolbarManager)),
            (Self::CanvasSize(view), DialogHeaderAction::Primary) => view.can_apply.then(|| canvas_size(CanvasSizeAction::Apply)),
            (Self::CanvasSize(_), _) => Some(canvas_size(CanvasSizeAction::Cancel)),
            (Self::ImageSize(view), DialogHeaderAction::Primary) => view.can_apply.then(|| image_size(ImageSizeAction::Apply)),
            (Self::ImageSize(_), _) => Some(image_size(ImageSizeAction::Cancel)),
        }
    }

    pub(crate) fn activate(&self, part: FormPart<DialogItem>, single_pane: bool) -> Option<Activation> {
        use DialogItem as D;
        use FormTarget as T;
        let action = |action| Some(Activation::Action(new_drawing(action)));
        match (self, part.item, part.target) {
            (_, D::Header(header), _) => self.header(header, single_pane).map(Activation::Action),
            (Self::NewDrawing(view), item, target) => {
                let setup = &view.setup;
                match (item, target, &view.drawer) {
                    (D::Link, _, _) => action(NewDrawingAction::Linked { linked: !view.linked }),
                    (D::Unit, _, _) => Some(menu(&view.copy.unit, view.units.iter().map(|c| (c.value, c.label.to_string(), true)), setup.unit,
                        |unit| new_drawing(NewDrawingAction::Unit { unit }))),
                    (D::Orientation, T::Option(index), _) => action(NewDrawingAction::Orientation {
                        orientation: if index == 0 { Orientation::Portrait } else { Orientation::Landscape } }),
                    (D::Resolutions, _, _) => Some(menu(&view.copy.common_resolutions,
                        view.resolutions.iter().map(|c| (c.value, format!("{} · {}", c.label, c.purpose), c.enabled)), setup.resolution,
                        |value| new_drawing(NewDrawingAction::Resolution { value: f64::from(value) }))),
                    (D::Space, _, _) => Some(menu(&view.copy.space, view.spaces.iter().map(|c| (c.value, c.label.to_string(), true)), setup.color.space,
                        |space| new_drawing(NewDrawingAction::Space { space }))),
                    (D::Depth, _, _) => Some(menu(&view.copy.depth, view.depths.iter().map(|c| (c.value, c.label.to_string(), true)), setup.color.depth,
                        |depth| new_drawing(NewDrawingAction::Depth { depth }))),
                    (D::Blending, _, _) => Some(menu(&view.copy.blending, view.blendings.iter().map(|c| (c.value, c.label.to_string(), true)), setup.blend_space,
                        |blending| new_drawing(NewDrawingAction::Blending { blending }))),
                    (D::Presets, _, _) => action(NewDrawingAction::Presets),
                    (D::Paper, _, _) => action(NewDrawingAction::Paper),
                    (D::PaperColor, _, _) => action(NewDrawingAction::PaperColor),
                    (D::PresetTabs, T::Option(index), _) => action(NewDrawingAction::Tab { index }),
                    (D::PresetTiles, T::Option(index), _) => action(NewDrawingAction::PickPreset { index }),
                    (D::SavePreset | D::DeletePreset, _, Some(NewDrawingDrawerView::Presets(browser))) => {
                        let picked = browser.tiles.iter().position(|tile| tile.selected && tile.own);
                        action(match (item, picked) {
                            (D::DeletePreset, Some(index)) => NewDrawingAction::DeletePreset { index },
                            (D::SavePreset, Some(index)) => NewDrawingAction::RenamePreset { index },
                            (D::SavePreset, None) => NewDrawingAction::SaveAs,
                            _ => return None,
                        })
                    }
                    (D::PresetGroup, _, Some(NewDrawingDrawerView::Presets(browser))) => {
                        let save = browser.save.as_ref()?;
                        Some(menu(&view.copy.preset_category, save.groups.iter().map(|c| (c.value, c.label.to_string(), true)), save.group,
                            |group| new_drawing(NewDrawingAction::PresetGroup { group })))
                    }
                    (D::PaperTiles, T::Option(index), Some(NewDrawingDrawerView::Paper { tiles, .. })) =>
                        action(NewDrawingAction::PickPaper { id: tiles.get(index)?.id.as_deref().map(str::to_owned) }),
                    (D::Transparent, _, Some(NewDrawingDrawerView::PaperColor(drawer))) => action(NewDrawingAction::Transparent { transparent: !drawer.transparent }),
                    (D::PaperColors, T::Option(index), Some(NewDrawingDrawerView::PaperColor(drawer))) =>
                        action(NewDrawingAction::PaperColorValue { color: drawer.palette.get(index)?.color }),
                    (D::AddPaperColor, _, _) => action(NewDrawingAction::AddPaperColor),
                    _ => None,
                }
            }
            (Self::Preferences(view), D::Pages, T::Option(index)) => Some(Activation::Action(preference(PreferenceAction::Page { page: view.pages.get(index)?.id }))),
            (Self::Preferences(view), D::Results, T::Option(index)) => Some(Activation::Action(preference(view.search_results.get(index)?.action.clone()))),
            (Self::Preferences(view), D::Preference(id), target) => {
                let row = view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.id == id)?;
                let edit = |value| Some(Activation::Action(preference(PreferenceAction::Edit { id, value })));
                match (&row.kind, target) {
                    (PreferenceKind::Switch { active }, _) => edit(PreferenceValue::Bool(!active)),
                    (PreferenceKind::Choice { options, selected, .. }, T::Activate) => Some(menu(&row.title,
                        options.iter().enumerate().map(|(index, label)| (index as u32, label.clone(), true)), *selected,
                        |choice| preference(PreferenceAction::Edit { id, value: PreferenceValue::Choice(choice) }))),
                    (PreferenceKind::Choice { .. }, T::Option(index)) => edit(PreferenceValue::Choice(index as u32)),
                    (PreferenceKind::Swatches { swatches, .. }, T::Option(index)) => edit(PreferenceValue::Text(swatches.get(index)?.value.clone())),
                    (PreferenceKind::Action { action, .. }, _) => Some(Activation::Action((**action).clone())),
                    _ => None,
                }
            }
            (Self::ToolPicker(view), D::ToolChoices, T::Option(index)) => {
                let choice = view.choices.get(index).filter(|choice| !view.disabled.contains(&choice.control))?;
                Some(Activation::Action(customize(CustomizationAction::PickerSelect { control: choice.control, selected: !choice.selected })))
            }
            (Self::ToolbarManager(view), D::Toolbars, T::Option(index)) =>
                Some(Activation::Action(customize(CustomizationAction::SelectManagedToolbar { panel: Some(view.toolbars.get(index)?.panel) }))),
            (Self::ToolbarManager(view), D::DeleteToolbar, _) => view.delete_action.clone().map(|action| Activation::Action(customize(action))),
            (Self::CanvasSize(view), D::Unit, _) => Some(menu(&view.unit_label, view.units.iter().map(|c| (c.unit, c.label.to_string(), true)), view.unit,
                |unit| canvas_size(CanvasSizeAction::Unit { unit }))),
            (Self::CanvasSize(view), D::Relative, _) => Some(Activation::Action(canvas_size(CanvasSizeAction::Relative { relative: !view.relative }))),
            (Self::CanvasSize(view), D::Anchor, T::Option(index)) =>
                Some(Activation::Action(canvas_size(CanvasSizeAction::Anchor { anchor: view.anchors.get(index)?.anchor }))),
            (Self::ImageSize(view), D::Unit, _) => Some(menu(&view.unit_label, view.units.iter().map(|c| (c.unit, c.label.to_string(), true)), view.unit,
                |unit| image_size(ImageSizeAction::Unit { unit }))),
            (Self::ImageSize(view), D::Constrain, _) => Some(Activation::Action(image_size(ImageSizeAction::Constrain { constrain: !view.constrain }))),
            (Self::ImageSize(view), D::Resample, _) => Some(menu(&view.resample_label,
                view.resamples.iter().map(|c| (c.resample, c.label.to_string(), true)), view.resample,
                |resample| image_size(ImageSizeAction::Resample { resample }))),
            _ => None,
        }
    }

    pub(crate) fn commit(&self, item: DialogItem, event: &TextFieldEvent) -> Option<UiAction> {
        if let (Self::ToolPicker(view), TextFieldEvent::Submitted(_)) = (self, event) {
            return view.can_confirm.then(|| customize(CustomizationAction::ConfirmTools));
        }
        let TextFieldEvent::Edited(text) = event else { return None };
        let text = text.clone();
        match (self, item) {
            (Self::NewDrawing(_), DialogItem::Name) => Some(new_drawing(NewDrawingAction::Name { text })),
            (Self::NewDrawing(_), DialogItem::PresetSearch) => Some(new_drawing(NewDrawingAction::Search { query: text })),
            (Self::NewDrawing(_), DialogItem::PresetName) => Some(new_drawing(NewDrawingAction::PresetName { text })),
            (Self::Preferences(_), DialogItem::Search) => Some(preference(PreferenceAction::Search { query: text })),
            (Self::ToolPicker(_), DialogItem::ToolSearch) => Some(customize(CustomizationAction::PickerSearch { query: text })),
            (Self::ToolPicker(_), DialogItem::ToolName) => Some(customize(CustomizationAction::PickerName { name: text })),
            _ => None,
        }
    }

    pub(crate) fn number(&self, item: DialogItem, value: f64) -> Option<UiAction> {
        match (self, item) {
            (Self::NewDrawing(_), DialogItem::Width) => Some(new_drawing(NewDrawingAction::Width { value })),
            (Self::NewDrawing(_), DialogItem::Height) => Some(new_drawing(NewDrawingAction::Height { value })),
            (Self::NewDrawing(_), DialogItem::Resolution) => Some(new_drawing(NewDrawingAction::Resolution { value })),
            (Self::NewDrawing(_), DialogItem::Relief) => Some(new_drawing(NewDrawingAction::PaperRelief { value })),
            (Self::Preferences(_), DialogItem::Preference(id)) => Some(preference(PreferenceAction::Edit { id, value: PreferenceValue::Number(value as f32) })),
            (Self::CanvasSize(_), DialogItem::Width) => Some(canvas_size(CanvasSizeAction::Width { value })),
            (Self::CanvasSize(_), DialogItem::Height) => Some(canvas_size(CanvasSizeAction::Height { value })),
            (Self::ImageSize(_), DialogItem::Width) => Some(image_size(ImageSizeAction::Width { value })),
            (Self::ImageSize(_), DialogItem::Height) => Some(image_size(ImageSizeAction::Height { value })),
            (Self::ImageSize(_), DialogItem::Resolution) => Some(image_size(ImageSizeAction::Resolution { value })),
            _ => None,
        }
    }

    pub(crate) fn page(
        &self, fields: &'a FormHost<DialogItem>, labels: (&'a str, &'a str), presentation: DialogPresentation,
        pool: &'a StableTransformPool<PropertyTarget>,
    ) -> PageDialog<'a, DialogItem, PropertyTarget> {
        let single_pane = presentation.single_pane();
        let (intent, title, natural, side, form) = match *self {
            Self::NewDrawing(view) => {
                let (title, form) = new_drawing_form(view, fields);
                (view.dialog, title, layer_ui::NEW_DRAWING_DIALOG_SIZE, None, form)
            }
            Self::Preferences(view) => {
                let pages = FormBlock::List { id: DialogItem::Pages, entries: view.pages.iter().map(|page| FormEntry { selected: page.id == view.page, ..entry(&page.title) }).collect() };
                let search = row(DialogItem::Search, "", FormControl::Field { field: fields.field(DialogItem::Search), placeholder: &view.search_placeholder, unit: "", steps: false });
                let subpage = self.subpage(single_pane);
                let title = if subpage { view.navigation.title.as_deref().unwrap_or(&view.title) } else { &view.title };
                let (side, form) = if single_pane && !subpage {
                    (None, Form { blocks: vec![search, pages] })
                } else if single_pane {
                    (None, preferences_form(view, fields))
                } else {
                    (Some(Form { blocks: vec![search, pages] }), preferences_form(view, fields))
                };
                (view.dialog, title, layer_ui::PREFERENCES_DIALOG_SIZE, side, form)
            }
            Self::ToolPicker(view) => (view.dialog, &*view.title, layer_ui::TOOL_PICKER_DIALOG_SIZE, None, tool_picker_form(view, fields)),
            Self::ToolbarManager(view) => (view.dialog, &*view.title, layer_ui::TOOLBAR_MANAGER_DIALOG_SIZE, None, toolbar_manager_form(view)),
            Self::CanvasSize(view) => (view.dialog, &*view.title, [0.0; 2], None, canvas_size_form(view, fields)),
            Self::ImageSize(view) => (view.dialog, &*view.title, [0.0; 2], None, image_size_form(view, fields)),
        };
        let header = intent.header(self.subpage(single_pane));
        let button = |action: DialogHeaderAction| {
            let item = FormPart { item: DialogItem::Header(action), target: FormTarget::Activate };
            let (label, enabled, class) = self.header_label(action, labels);
            PageButton { item, label, back: action == DialogHeaderAction::Back, class, enabled }
        };
        PageDialog {
            title, frame: intent.frame, natural, presentation, start: header.start.map(button), end: header.end.map(button), side, form,
            scroll: fields.scroll(), pool, scroll_key: PropertyTarget::Scroll(DIALOG_SCROLL),
        }
    }

    fn header_label(&self, action: DialogHeaderAction, (back, cancel): (&'a str, &'a str)) -> (&'a str, bool, CapyButton) {
        match (*self, action) {
            (_, DialogHeaderAction::Back) => (back, true, CapyButton::Standard),
            (Self::NewDrawing(view), DialogHeaderAction::Cancel) => (&view.copy.cancel, true, CapyButton::Standard),
            (Self::NewDrawing(view), _) => {
                let (label, enabled): (&str, bool) = match &view.drawer {
                    None => (&view.copy.create, view.can_create),
                    Some(NewDrawingDrawerView::Presets(browser)) => match &browser.save {
                        Some(save) => (&save.confirm, save.can_save),
                        None => (&view.copy.select, browser.can_select),
                    },
                    Some(NewDrawingDrawerView::Paper { .. }) => (&view.copy.use_texture, true),
                    Some(NewDrawingDrawerView::PaperColor(_)) => (&view.copy.use_color, true),
                };
                (label, enabled, CapyButton::Accent)
            }
            (Self::Preferences(view), _) => (&view.close_label, true, CapyButton::Standard),
            (Self::ToolPicker(view), DialogHeaderAction::Primary) => (&view.confirm_label, view.can_confirm, CapyButton::Accent),
            (Self::ToolPicker(_), _) => (cancel, true, CapyButton::Standard),
            (Self::ToolbarManager(view), _) => (&view.close_label, true, CapyButton::Accent),
            (Self::CanvasSize(view), DialogHeaderAction::Primary) => (&view.apply_label, view.can_apply, CapyButton::Accent),
            (Self::CanvasSize(view), _) => (&view.cancel_label, true, CapyButton::Standard),
            (Self::ImageSize(view), DialogHeaderAction::Primary) => (&view.apply_label, view.can_apply, CapyButton::Accent),
            (Self::ImageSize(view), _) => (&view.cancel_label, true, CapyButton::Standard),
        }
    }
}

fn tool_picker_form<'a>(view: &'a ToolPickerView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let field = |item, placeholder: &'a str| FormControl::Field { field: fields.field(item), placeholder, unit: "", steps: false };
    let mut blocks: Vec<_> = view.name.as_ref().map(|_| row(D::ToolName, &view.name_label, field(D::ToolName, &view.name_label))).into_iter().collect();
    blocks.push(row(D::ToolSearch, "", field(D::ToolSearch, &view.search_hint)));
    blocks.push(FormBlock::Checks { id: D::ToolChoices, entries: view.choices.iter().map(|choice| FormEntry {
        detail: &choice.description, icon: Some(choice.icon), selected: choice.selected, enabled: !view.disabled.contains(&choice.control),
        ..entry(&choice.label)
    }).collect() });
    blocks.push(FormBlock::Note(&view.selected_label));
    blocks.extend(view.error.as_deref().map(FormBlock::Note));
    Form { blocks }
}

fn toolbar_manager_form(view: &ToolbarManagerView) -> Form<'_, DialogItem> {
    let list = if view.toolbars.is_empty() { FormBlock::Note(&view.empty_label) } else {
        FormBlock::List { id: DialogItem::Toolbars, entries: view.toolbars.iter().map(|toolbar| FormEntry {
            detail: &toolbar.subtitle, icon: Some(toolbar.icon), selected: view.selected == Some(toolbar.panel), ..entry(&toolbar.title)
        }).collect() }
    };
    Form { blocks: vec![
        FormBlock::Note(&view.description),
        list,
        FormBlock::Row(FormRow { id: DialogItem::DeleteToolbar, label: "", description: "", control: FormControl::Action(&view.delete_label),
            enabled: view.delete_action.is_some() }),
    ] }
}

fn number_row<'a>(fields: &'a FormHost<DialogItem>, id: DialogItem, label: &'a str) -> FormBlock<'a, DialogItem> {
    row(id, label, FormControl::Field { field: fields.field(id), placeholder: "", unit: "", steps: true })
}

fn canvas_size_form<'a>(view: &'a CanvasSizeView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let unit = view.units.iter().find(|choice| choice.unit == view.unit).map_or("", |choice| choice.label.as_ref());
    let anchors = view.anchors.iter().map(|choice| {
        let selected = choice.anchor == view.anchor;
        FormOption { label: &choice.label, icon: selected.then_some("layer-rectangle-fill-symbolic"), selected }
    }).collect();
    Form { blocks: vec![
        number_row(fields, D::Width, &view.labels[0]),
        number_row(fields, D::Height, &view.labels[1]),
        row(D::Unit, &view.unit_label, FormControl::Menu(unit)),
        row(D::Relative, &view.relative_label, FormControl::Switch(view.relative)),
        row(D::Anchor, &view.anchor_label, FormControl::Grid { columns: 3, options: anchors }),
        FormBlock::Note(&view.message),
    ] }
}

fn image_size_form<'a>(view: &'a ImageSizeView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let unit = view.units.iter().find(|choice| choice.unit == view.unit).map_or("", |choice| choice.label.as_ref());
    let resample = view.resamples.iter().find(|choice| choice.resample == view.resample).map_or("", |choice| choice.label.as_ref());
    Form { blocks: vec![
        number_row(fields, D::Width, &view.labels[0]),
        number_row(fields, D::Height, &view.labels[1]),
        row(D::Unit, &view.unit_label, FormControl::Menu(unit)),
        row(D::Constrain, &view.constrain_label, FormControl::Switch(view.constrain)),
        number_row(fields, D::Resolution, &view.resolution_label),
        row(D::Resample, &view.resample_label, FormControl::Menu(resample)),
        FormBlock::Note(&view.message),
    ] }
}

fn current<T: PartialEq>(choices: &[layer_ui::NewDrawingChoice<T>], value: T) -> &str {
    choices.iter().find(|choice| choice.value == value).map_or("", |choice| choice.label.as_ref())
}

fn new_drawing_form<'a>(view: &'a NewDrawingDialogView, fields: &'a FormHost<DialogItem>) -> (&'a str, Form<'a, DialogItem>) {
    use DialogItem as D;
    let copy = &view.copy;
    let field = |item, placeholder: &'a str, unit: &'a str, steps| FormControl::Field { field: fields.field(item), placeholder, unit, steps };
    let sheet = |extent: [u32; 2]| Some(extent[0] as f32 / extent[1].max(1) as f32);
    match &view.drawer {
        None => {
            let setup = &view.setup;
            let resolution = view.resolutions.iter().find(|c| c.selected).map_or(copy.common_resolutions.as_ref(), |c| c.label.as_str());
            let blending = FormRow { id: D::Blending, label: &copy.blending, description: view.blending_note.as_deref().unwrap_or(""),
                control: FormControl::Menu(current(&view.blendings, setup.blend_space)), enabled: view.blendings.len() > 1 };
            let orientation = [(copy.portrait.as_ref(), "layer-portrait-symbolic", Orientation::Portrait), (copy.landscape.as_ref(), "layer-landscape-symbolic", Orientation::Landscape)]
                .map(|(label, icon, value)| FormOption { label, icon: Some(icon), selected: view.page.orientation == value }).into();
            (&copy.title, Form { blocks: vec![
                FormBlock::Tiles { id: D::Presets, entries: vec![FormEntry { label: &view.page.preset, detail: &view.page.size,
                    icon: None, swatch: Some(FormSwatch::rgb(view.sheet.color, sheet(view.sheet.extent))), selected: false, enabled: true }], size: TileSize::Preview },
                row(D::Name, &copy.name, field(D::Name, &view.untitled, "", false)),
                FormBlock::Heading(&copy.size),
                row(D::Width, &copy.width_name, field(D::Width, "", "", true)),
                row(D::Height, &copy.height_name, field(D::Height, "", "", true)),
                row(D::Link, &copy.link, FormControl::Switch(view.linked)),
                row(D::Unit, &copy.unit, FormControl::Menu(current(&view.units, setup.unit))),
                row(D::Orientation, &view.page.orientation_label, FormControl::Options(orientation)),
                row(D::Resolution, &copy.resolution, field(D::Resolution, "", &copy.resolution_unit, true)),
                row(D::Resolutions, &copy.common_resolutions, FormControl::Menu(resolution)),
                FormBlock::Note(&view.page.capacity),
                FormBlock::Heading(&copy.color),
                row(D::Space, &copy.space, FormControl::Menu(current(&view.spaces, setup.color.space))),
                row(D::Depth, &copy.depth, FormControl::Menu(current(&view.depths, setup.color.depth))),
                FormBlock::Row(blending),
                FormBlock::Heading(&copy.paper),
                row(D::Paper, &copy.paper, FormControl::Action(&view.page.texture)),
                FormBlock::Row(FormRow { id: D::PaperColor, label: &copy.paper_color, description: "", control: FormControl::Action(&view.page.paper_color),
                    enabled: view.paper_color_enabled }),
            ] })
        }
        Some(NewDrawingDrawerView::Presets(browser)) => {
            let blocks = match &browser.save {
                Some(save) => vec![
                    row(D::PresetName, &copy.preset_name, field(D::PresetName, "", "", false)),
                    row(D::PresetGroup, &copy.preset_category, FormControl::Menu(current(&save.groups, save.group))),
                ],
                None => {
                    let own = browser.tiles.iter().any(|tile| tile.selected && tile.own);
                    let tabs = browser.tabs.iter().map(|tab| FormOption { label: &tab.label, icon: None, selected: tab.selected }).collect();
                    let mut blocks = vec![
                        row(D::PresetSearch, "", field(D::PresetSearch, &copy.search, "", false)),
                        FormBlock::Row(FormRow { id: D::PresetTabs, label: "", description: "", control: FormControl::Options(tabs), enabled: browser.tabs_enabled }),
                    ];
                    blocks.extend(browser.empty.as_deref().map(FormBlock::Note));
                    blocks.push(FormBlock::Tiles { id: D::PresetTiles, size: TileSize::Large, entries: browser.tiles.iter().map(|tile| FormEntry {
                        label: &tile.name, detail: &tile.dimensions, icon: None, swatch: Some(FormSwatch::rgb(tile.sheet.color, sheet(tile.sheet.extent))),
                        selected: tile.selected, enabled: tile.enabled,
                    }).collect() });
                    blocks.push(FormBlock::Note(&browser.summary.details));
                    blocks.push(row(D::SavePreset, &browser.summary.name, FormControl::Action(&browser.save_label)));
                    blocks.push(FormBlock::Row(FormRow { id: D::DeletePreset, label: "", description: "", control: FormControl::Action(&copy.delete), enabled: own }));
                    blocks
                }
            };
            (&copy.presets, Form { blocks })
        }
        Some(NewDrawingDrawerView::Paper { tiles, relief }) => (&copy.paper, Form { blocks: vec![
            FormBlock::Tiles { id: D::PaperTiles, size: TileSize::Medium, entries: tiles.iter().map(|tile| FormEntry { selected: tile.selected, ..entry(&tile.label) }).collect() },
            FormBlock::Row(FormRow { id: D::Relief, label: &copy.relief, description: "", control: field(D::Relief, "", &copy.relief_unit, true), enabled: relief.enabled }),
        ] }),
        Some(NewDrawingDrawerView::PaperColor(drawer)) => (&copy.paper_color, Form { blocks: vec![
            row(D::Transparent, &copy.transparent, FormControl::Switch(drawer.transparent)),
            FormBlock::Heading(&copy.paper_colors),
            FormBlock::Tiles { id: D::PaperColors, size: TileSize::Small, entries: drawer.palette.iter().map(|choice| FormEntry {
                label: &choice.name, detail: "", icon: None, swatch: Some(FormSwatch::rgb(choice.color, None)), selected: choice.selected, enabled: true,
            }).collect() },
            FormBlock::Row(FormRow { id: D::AddPaperColor, label: "", description: "", control: FormControl::Action(&copy.add_paper_color), enabled: drawer.can_add }),
        ] }),
    }
}

fn preferences_form<'a>(view: &'a PreferencesView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    if !view.query.is_empty() {
        if view.search_results.is_empty() { return Form { blocks: vec![FormBlock::Note(&view.no_results)] }; }
        return Form { blocks: vec![FormBlock::List { id: DialogItem::Results, entries: view.search_results.iter()
            .map(|result| FormEntry { detail: &result.description, ..entry(&result.title) }).collect() }] };
    }
    let mut blocks = Vec::new();
    for group in view.pages.iter().filter(|page| page.id == view.page).flat_map(|page| &page.groups) {
        if !group.title.is_empty() { blocks.push(FormBlock::Heading(group.title.as_str())); }
        for pref in group.rows.iter().filter(|row| row.visible) {
            let id = DialogItem::Preference(pref.id);
            let mut tiles = None;
            let control = match &pref.kind {
                PreferenceKind::Switch { active } => FormControl::Switch(*active),
                PreferenceKind::Choice { options, selected, presentation: ChoicePresentation::Dropdown, .. } =>
                    FormControl::Menu(options.get(*selected as usize).map_or("", String::as_str)),
                PreferenceKind::Choice { options, selected, .. } => {
                    tiles = Some(options.iter().enumerate().map(|(index, label)| FormEntry { selected: index == *selected as usize, ..entry(label) }).collect());
                    FormControl::Value("")
                }
                PreferenceKind::Swatches { swatches, selected, .. } => {
                    tiles = Some(swatches.iter().enumerate().map(|(index, swatch)| FormEntry {
                        swatch: swatch.color.map(FormSwatch::hex),
                        selected: index == *selected as usize, ..entry(&swatch.label)
                    }).collect());
                    FormControl::Value("")
                }
                PreferenceKind::Number { .. } => FormControl::Field { field: fields.field(id), placeholder: "", unit: "", steps: true },
                PreferenceKind::Info { value } => FormControl::Value(value),
                PreferenceKind::Link { label, .. } => FormControl::Value(label),
                PreferenceKind::Action { label, .. } => FormControl::Action(label),
            };
            blocks.push(FormBlock::Row(FormRow { id, label: &pref.title, description: &pref.description, control, enabled: pref.enabled }));
            if let Some(entries) = tiles { blocks.push(FormBlock::Tiles { id, entries, size: TileSize::Medium }); }
        }
    }
    Form { blocks }
}
