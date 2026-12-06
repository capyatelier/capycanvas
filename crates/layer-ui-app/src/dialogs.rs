use std::sync::Arc;

use ctk::{ScrollAreaKey, StableTransformPool, TextFieldEvent, TextFieldKind};
use ctk_scene::Color;
use layer_core::color::{RgbColor, RgbSpace};
use layer_ui::{
    ChoicePresentation, ContextMenu, ContextMenuItem, DialogEscape, DialogHeaderAction, DialogPresentation, Localizer, MessageId,
    NewDrawingAction, NewDrawingDialogView, NewDrawingDrawerView, NumericControl, NumericOperation, Orientation, PreferenceAction,
    PreferenceKind, PreferenceRow, PreferenceValue, PreferencesLayout, PreferencesView, UiAction, UiSnapshot,
};
use layer_ui_kit::CapyButton;
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormHost, FormOption, FormPart, FormRow, FormSwatch, FormTarget,
};
use layer_ui_kit::components::header::overlays::{PageButton, PageDialog, ProgressDialog};
use layer_ui_kit::components::progress::{Progress, ProgressAmount};

use crate::property_nodes::PropertyTarget;

pub(crate) const DIALOG_SCROLL: ScrollAreaKey = ScrollAreaKey(900);
const PULSE_NS: u64 = 1_500_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogItem {
    Header(DialogHeaderAction),
    Name, Width, Height, Link, Unit, Orientation, Resolution, Resolutions, Space, Depth, Blending,
    Presets, Paper, PaperColor,
    PresetSearch, PresetTabs, PresetTiles, SavePreset, DeletePreset, PresetName, PresetGroup,
    PaperTiles, Relief, Transparent, PaperColors, AddPaperColor,
    Pages, Search, Results, Preference(layer_ui::PreferenceId),
}

pub(crate) enum Activation {
    Action(UiAction),
    Menu(ContextMenu),
}

#[derive(Clone, Copy)]
pub(crate) enum OpenDialog<'a> {
    NewDrawing(&'a NewDrawingDialogView),
    Preferences(&'a PreferencesView),
}

fn format(control: &NumericControl, value: f64) -> String {
    control.resolve(value, NumericOperation::Format).map(|v| v.text).unwrap_or_default()
}

fn resolve(control: &NumericControl, current: f64, operation: NumericOperation) -> Option<f64> {
    control.resolve(current, operation).ok().map(|v| v.value)
}

fn parsed(event: &TextFieldEvent) -> Option<&str> {
    match event {
        TextFieldEvent::Submitted(text) | TextFieldEvent::Blurred(text) => Some(text),
        TextFieldEvent::Edited(_) | TextFieldEvent::Cancelled => None,
    }
}

fn edited(event: &TextFieldEvent) -> Option<String> {
    if let TextFieldEvent::Edited(text) = event { Some(text.clone()) } else { None }
}

fn swatch(color: RgbColor, aspect: Option<f32>) -> FormSwatch {
    let [r, g, b] = color.space.convert(RgbSpace::Srgb, color.rgba[..3].iter().map(|v| f64::from(*v)).collect::<Vec<_>>().try_into().unwrap_or([0.; 3]));
    FormSwatch { color: Color::rgba(r as f32, g as f32, b as f32, color.rgba[3]), aspect }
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

fn entry(label: &str) -> FormEntry<'_> { FormEntry { label, detail: "", swatch: None, selected: false, enabled: true } }

fn row<'a>(id: DialogItem, label: &'a str, control: FormControl<'a>) -> FormBlock<'a, DialogItem> {
    FormBlock::Row(FormRow { id, label, description: "", control, enabled: true })
}

impl<'a> OpenDialog<'a> {
    pub(crate) fn of(snap: &'a UiSnapshot) -> Option<Self> {
        snap.document.new_drawing.as_ref().map(Self::NewDrawing).or_else(|| snap.preferences.as_ref().as_ref().map(Self::Preferences))
    }

    fn layout(&self, single_pane: bool) -> Option<PreferencesLayout> {
        match self {
            Self::Preferences(view) => Some(PreferencesLayout::in_panes(single_pane, view.navigation.subpage, view.page_requested)),
            Self::NewDrawing(_) => None,
        }
    }

    pub(crate) fn subpage(&self, single_pane: bool) -> bool {
        match self {
            Self::NewDrawing(view) => view.drawer.is_some(),
            Self::Preferences(_) => self.layout(single_pane).is_some_and(|layout| layout.subpage),
        }
    }

    pub(crate) fn page_key(&self, single_pane: bool) -> u64 {
        match self {
            Self::NewDrawing(view) => ctk::hash_key((1u8, view.drawer.as_ref().map(std::mem::discriminant),
                matches!(&view.drawer, Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some()))),
            Self::Preferences(view) => ctk::hash_key((2u8, view.page, self.subpage(single_pane), view.query.is_empty())),
        }
    }

    pub(crate) fn field_values(&self) -> Vec<(DialogItem, TextFieldKind, String)> {
        let text = TextFieldKind::Text;
        match self {
            Self::NewDrawing(view) => match &view.drawer {
                None => vec![
                    (DialogItem::Name, text, view.name.clone()),
                    (DialogItem::Width, text, format(&view.numeric, view.values[0])),
                    (DialogItem::Height, text, format(&view.numeric, view.values[1])),
                    (DialogItem::Resolution, text, format(&view.resolution_numeric, f64::from(view.setup.resolution))),
                ],
                Some(NewDrawingDrawerView::Presets(browser)) => std::iter::once((DialogItem::PresetSearch, TextFieldKind::Search, browser.query.clone()))
                    .chain(browser.save.as_ref().map(|save| (DialogItem::PresetName, text, save.name.clone()))).collect(),
                Some(NewDrawingDrawerView::Paper { relief, .. }) => vec![(DialogItem::Relief, text, format(&relief.numeric, relief.value))],
                Some(NewDrawingDrawerView::PaperColor(_)) => Vec::new(),
            },
            Self::Preferences(view) => std::iter::once((DialogItem::Search, TextFieldKind::Search, view.query.clone()))
                .chain(view.pages.iter().filter(|page| page.id == view.page).flat_map(|page| &page.groups).flat_map(|group| &group.rows)
                    .filter_map(|row| match &row.kind {
                        PreferenceKind::Number { control, value } if row.visible => Some((DialogItem::Preference(row.id), text, format(control, f64::from(*value)))),
                        _ => None,
                    })).collect(),
        }
    }

    pub(crate) fn escape(&self, single_pane: bool, focused: Option<(DialogItem, String)>) -> Option<UiAction> {
        let search = focused.filter(|(item, _)| *item == self.search_item()).map(|(_, text)| text);
        let escape = layer_ui::dialog_escape(self.subpage(single_pane), search.is_some(), search.is_some_and(|text| !text.is_empty()));
        match (self, escape) {
            (Self::NewDrawing(_), DialogEscape::ClearSearch) => Some(new_drawing(NewDrawingAction::Search { query: String::new() })),
            (Self::NewDrawing(_), _) => Some(new_drawing(NewDrawingAction::Back)),
            (Self::Preferences(_), DialogEscape::ClearSearch) => Some(preference(PreferenceAction::Search { query: String::new() })),
            (Self::Preferences(_), DialogEscape::Back) => self.header(DialogHeaderAction::Back, single_pane),
            (Self::Preferences(_), DialogEscape::Cancel) => Some(UiAction::CloseSettings),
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
        }
    }

    fn preference_row(view: &PreferencesView, id: layer_ui::PreferenceId) -> Option<&PreferenceRow> {
        view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.id == id)
    }

    pub(crate) fn activate(&self, part: FormPart<DialogItem>, single_pane: bool) -> Option<Activation> {
        use DialogItem as D;
        use FormTarget as T;
        let action = |action| Some(Activation::Action(new_drawing(action)));
        match (self, part.item, part.target) {
            (_, D::Header(header), _) => self.header(header, single_pane).map(Activation::Action),
            (Self::NewDrawing(view), item, target) => {
                let setup = &view.setup;
                let step = |control: &NumericControl, current: f64, delta: i8| resolve(control, current, NumericOperation::Step { steps: f64::from(delta) });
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
                    (D::Width | D::Height, T::Step(delta), None) => {
                        let index = usize::from(item == D::Height);
                        let value = step(&view.numeric, view.values[index], delta)?;
                        action(if index == 0 { NewDrawingAction::Width { value } } else { NewDrawingAction::Height { value } })
                    }
                    (D::Resolution, T::Step(delta), None) => action(NewDrawingAction::Resolution {
                        value: step(&view.resolution_numeric, f64::from(setup.resolution), delta)? }),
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
                    (D::Relief, T::Step(delta), Some(NewDrawingDrawerView::Paper { relief, .. })) =>
                        action(NewDrawingAction::PaperRelief { value: step(&relief.numeric, relief.value, delta)? }),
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
                let row = Self::preference_row(view, id)?;
                let edit = |value| Some(Activation::Action(preference(PreferenceAction::Edit { id, value })));
                match (&row.kind, target) {
                    (PreferenceKind::Switch { active }, _) => edit(PreferenceValue::Bool(!active)),
                    (PreferenceKind::Choice { options, selected, .. }, T::Activate) => Some(menu(&row.title,
                        options.iter().enumerate().map(|(index, label)| (index as u32, label.clone(), true)), *selected,
                        |choice| preference(PreferenceAction::Edit { id, value: PreferenceValue::Choice(choice) }))),
                    (PreferenceKind::Choice { .. }, T::Option(index)) => edit(PreferenceValue::Choice(index as u32)),
                    (PreferenceKind::Swatches { swatches, .. }, T::Option(index)) => edit(PreferenceValue::Text(swatches.get(index)?.value.clone())),
                    (PreferenceKind::Number { control, value }, T::Step(delta)) =>
                        edit(PreferenceValue::Number(resolve(control, f64::from(*value), NumericOperation::Step { steps: f64::from(delta) })? as f32)),
                    (PreferenceKind::Action { action, .. }, _) => Some(Activation::Action((**action).clone())),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(crate) fn commit(&self, item: DialogItem, event: &TextFieldEvent) -> Option<UiAction> {
        use DialogItem as D;
        let parse = |control: &NumericControl, current: f64| parsed(event).and_then(|text| resolve(control, current, NumericOperation::Expression { text: text.to_owned() }));
        match (self, item) {
            (Self::NewDrawing(_), D::Name) => edited(event).map(|text| new_drawing(NewDrawingAction::Name { text })),
            (Self::NewDrawing(_), D::PresetSearch) => edited(event).map(|query| new_drawing(NewDrawingAction::Search { query })),
            (Self::NewDrawing(_), D::PresetName) => edited(event).map(|text| new_drawing(NewDrawingAction::PresetName { text })),
            (Self::NewDrawing(view), D::Width) => parse(&view.numeric, view.values[0]).map(|value| new_drawing(NewDrawingAction::Width { value })),
            (Self::NewDrawing(view), D::Height) => parse(&view.numeric, view.values[1]).map(|value| new_drawing(NewDrawingAction::Height { value })),
            (Self::NewDrawing(view), D::Resolution) => parse(&view.resolution_numeric, f64::from(view.setup.resolution))
                .map(|value| new_drawing(NewDrawingAction::Resolution { value })),
            (Self::NewDrawing(view), D::Relief) => match &view.drawer {
                Some(NewDrawingDrawerView::Paper { relief, .. }) => parse(&relief.numeric, relief.value).map(|value| new_drawing(NewDrawingAction::PaperRelief { value })),
                _ => None,
            },
            (Self::Preferences(_), D::Search) => edited(event).map(|query| preference(PreferenceAction::Search { query })),
            (Self::Preferences(_), D::Preference(id)) => parsed(event)
                .map(|text| preference(PreferenceAction::Edit { id, value: PreferenceValue::Text(text.to_owned()) })),
            _ => None,
        }
    }

    fn search_item(&self) -> DialogItem {
        match self { Self::NewDrawing(_) => DialogItem::PresetSearch, Self::Preferences(_) => DialogItem::Search }
    }

    pub(crate) fn page(
        &self, fields: &'a FormHost<DialogItem>, back: &'a str, presentation: DialogPresentation,
        pool: &'a StableTransformPool<PropertyTarget>,
    ) -> PageDialog<'a, DialogItem, PropertyTarget> {
        let single_pane = presentation.single_pane();
        let (intent, title, natural, side, form) = match *self {
            Self::NewDrawing(view) => {
                let (title, form) = new_drawing_form(view, fields);
                (view.dialog, title, [520.0, 640.0], None, form)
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
                (view.dialog, title, [760.0, 600.0], side, form)
            }
        };
        let header = intent.header(self.subpage(single_pane));
        let button = |action: DialogHeaderAction| {
            let item = FormPart { item: DialogItem::Header(action), target: FormTarget::Activate };
            let (label, enabled, class) = self.header_label(action, back);
            PageButton { item, label, icon: (action == DialogHeaderAction::Back).then_some("go-previous-symbolic"), class, enabled }
        };
        PageDialog {
            title, natural, presentation, start: header.start.map(button), end: header.end.map(button), side, form,
            scroll: fields.scroll(), pool, scroll_key: PropertyTarget::Scroll(DIALOG_SCROLL),
        }
    }

    fn header_label(&self, action: DialogHeaderAction, back: &'a str) -> (&'a str, bool, CapyButton) {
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
        }
    }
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
            let mut blending = FormRow { id: D::Blending, label: &copy.blending, description: view.blending_note.as_deref().unwrap_or(""),
                control: FormControl::Menu(current(&view.blendings, setup.blend_space)), enabled: true };
            blending.enabled = view.blendings.len() > 1;
            let orientation = [(copy.portrait.as_ref(), "layer-portrait-symbolic", Orientation::Portrait), (copy.landscape.as_ref(), "layer-landscape-symbolic", Orientation::Landscape)]
                .map(|(label, icon, value)| FormOption { label, icon: Some(icon), selected: view.page.orientation == value }).into();
            (&copy.title, Form { blocks: vec![
                FormBlock::Tiles { id: D::Presets, entries: vec![FormEntry { label: &view.page.preset, detail: &view.page.size,
                    swatch: Some(swatch(view.sheet.color, sheet(view.sheet.extent))), selected: false, enabled: true }], min_width: 10_000.0 },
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
                    blocks.push(FormBlock::Tiles { id: D::PresetTiles, min_width: 132.0, entries: browser.tiles.iter().map(|tile| FormEntry {
                        label: &tile.name, detail: &tile.dimensions, swatch: Some(swatch(tile.sheet.color, sheet(tile.sheet.extent))),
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
            FormBlock::Tiles { id: D::PaperTiles, min_width: 112.0, entries: tiles.iter().map(|tile| FormEntry { selected: tile.selected, ..entry(&tile.label) }).collect() },
            FormBlock::Row(FormRow { id: D::Relief, label: &copy.relief, description: "", control: field(D::Relief, "", &copy.relief_unit, true), enabled: relief.enabled }),
        ] }),
        Some(NewDrawingDrawerView::PaperColor(drawer)) => (&copy.paper_color, Form { blocks: vec![
            row(D::Transparent, &copy.transparent, FormControl::Switch(drawer.transparent)),
            FormBlock::Heading(&copy.paper_colors),
            FormBlock::Tiles { id: D::PaperColors, min_width: 88.0, entries: drawer.palette.iter().map(|choice| FormEntry {
                label: &choice.name, detail: "", swatch: Some(swatch(choice.color, None)), selected: choice.selected, enabled: true,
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
                        swatch: swatch.color.map(|hex| FormSwatch { color: layer_ui_kit::color_from_hex(hex, 1.0), aspect: None }),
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
            if let Some(entries) = tiles { blocks.push(FormBlock::Tiles { id, entries, min_width: 96.0 }); }
        }
    }
    Form { blocks }
}

pub(crate) fn progress<'a>(snap: &UiSnapshot, cancel: &'a str, now_ns: u64) -> Option<ProgressDialog<'a>> {
    let job = snap.progress.as_deref()?;
    let amount = ProgressAmount::Pulse((now_ns % PULSE_NS) as f32 / PULSE_NS as f32);
    Some(ProgressDialog { progress: Progress { title: job.title.clone(), amount }, cancel: job.cancellable.then_some((cancel, job.job)) })
}

pub(crate) fn back_label(loc: &Localizer) -> Arc<str> { loc.text(MessageId::COMMON_BACK) }
