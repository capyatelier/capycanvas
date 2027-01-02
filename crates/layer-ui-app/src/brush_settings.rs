use accesskit::{Action, ActionData, ActionRequest};
use ctk::widget::number_field::{NumberFieldPolicy, NumericTarget};
use ctk::{
    LocalHit, NumericControlAction, NumericControlsState, NumericControlsUpdate, NumericFieldBegin,
    PointerEvent, PointerPhase, ScrollInput, TextFieldEvent, Update,
};
use ctk_scene::Rect;
use layer_ui::{
    BrushCurveKey, BrushLibraryAction, BrushPenPart, BrushRowMenuItem, BrushSettingRow, BrushSettingsAction, BrushSettingsChoice,
    BrushSettingsFold, BrushSettingsItem, BrushSettingsSection, BrushSettingsView, ContactPhase, ContextMenu, ContextMenuItem,
    ControlInput, ControlSurface, BrushPictureLibrary, BrushPicturesView, BrushTipWellView, CurveEditorAction,
    LibraryPage, PenInput, TipTarget, ToolOption, UiAction, UiSnapshot,
};
use layer_ui_kit::components::form::{
    BrushTypeFooter, Form, FormBinding, FormBlock, FormLibrary, FormPicture, FormControl, FormEntry, FormEvent, FormHost, FormNumberEye, FormNumberRow, FormOption, FormStyle, OptionFace, FormPart, FormPress, FormRow, FormSetting, FormSwatch, FormTarget, FormToggle, FormValue, SectionCollapse, ToggleInk,
};
use layer_ui_kit::components::curve::{CurveEditor, curve_form_actions, curve_key, curve_remove};
use layer_ui_kit::components::header::{ids::FloatingPanelId, overlays::{FloatingPad, FloatingPanel, FloatingToggleBar, PageButton, PageButtonKind, PanelFooter, PanelHost, PanelRail, TitleButton, mount_panel, mount_panel_with_body}};
use layer_ui_kit::components::number_row::{MountedNumericControl, NumericControlPolicy};
use layer_ui_kit::CapyButton;

use crate::brush_library::{BrushLibraryHost, LibraryItem};

use crate::dialogs::{Activation, DialogItem};
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::hit::ComponentKey;
use crate::overlays::OverlayPart;
use crate::panels::AppIntent;
use crate::popup::{AppPopupKey, MenuSource};
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::property_nodes::PropertyTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BrushItem {
    Grip, Name, Undo, Redo, Add, SearchToggle, ResetAll, Menu, Close, Type, Search, Sections, More(BrushSettingsFold),
    Section(BrushSettingsSection), PenHeading(PenInput),
    Setting(&'static str), Choice(&'static str), TipShape(TipTarget),
    Pictures(BrushPictureLibrary), PictureLibrary(BrushPictureLibrary), PictureImport(BrushPictureLibrary), PictureGroups(BrushPictureLibrary),
    ToolAction(layer_ui::CommandId),
    PenAmount(&'static str), PenAdd(PenInput), PenUnused, Dynamic(&'static str), Color(&'static str), PenPopover, PenCurveLink, PenMore, Curve(PenInput), PartCurve(BrushCurveKey),
    PenCurve(PenInput), PenSharedCurve(PenInput),
    EditLastStroke, About(usize),
    Library(LibraryItem),
}

#[derive(Default)]
pub(crate) struct BrushSettingsHost {
    pub(crate) form: FormHost<DialogItem>,
    pub(crate) library: BrushLibraryHost,
    pub(crate) numeric: NumericControlsState<BrushItem, NumericControlPolicy>,
    numeric_edit_target: Option<crate::panels::FocusedNumberTarget<BrushItem>>,
    pub(crate) pad: ctk::AsyncResult<u64>,
    pub(crate) search_open: bool,
    mount: std::cell::Cell<Option<ctk::MountId>>,
    dynamics: ctk::Popover<&'static str>,
    dynamics_anchor: Rect,
    pub(crate) dynamics_scroll: Option<ctk::ScrollView>,
    dynamics_more: bool,
    touched_response: Option<&'static str>,
    last_preset: Option<u32>,
    last_page: Option<LibraryPage>,
    last_section: Option<(u32, BrushSettingsSection, bool)>,
    section_reveal: layer_ui_kit::components::list_reveal::ListReveal<()>,
    drag: Option<ctk::DirectDrag<()>>,
    curve_points: layer_ui_kit::components::curve::CurveTapState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct BrushSettingsRetainedKey {
    search_open: bool,
    library_search_open: bool,
    dynamics: Option<&'static str>,
    dynamics_more: bool,
    editing: Option<BrushItem>,
    typed: [u64; 4],
    form_contact: bool,
    library_scrolls: [u64; 3],
    form_scrolls: [u64; 3],
    dynamics_scroll: Option<u64>,
}

impl BrushSettingsHost {
    fn anchor_dynamics(&mut self, button: Rect) {
        self.dynamics_anchor = button.translate(0.0, self.form.scroll().presented_offset_y());
        self.dynamics_scroll = Some(ctk::ScrollView::new(OverlayScroll::PenDynamics.key()));
        self.dynamics_more = false;
        self.touched_response = None;
    }
    pub(crate) fn flush_reveals(&mut self, motion: layer_ui_kit::components::list_reveal::SheetMotion) {
        self.library.flush_reveals(motion);
        self.section_reveal.commit(self.form.strip_scroll_mut(), motion);
    }
    pub(crate) fn has_brush_contact(&self) -> bool {
        self.form.has_contact() || self.form.has_slider_drag() || self.numeric.has_active_drag()
    }
    pub(crate) fn retained_key(&self) -> BrushSettingsRetainedKey {
        BrushSettingsRetainedKey {
            search_open: self.search_open,
            library_search_open: self.library.search.is_shown(),
            dynamics: self.dynamics.open_key(),
            dynamics_more: self.dynamics_more,
            editing: self.numeric.editing_id().copied(),
            typed: [self.library.search.field().revision(), self.library.rename.revision(), self.numeric.editor().map_or(0, ctk::TextField::revision), self.form.typed_revision()],
            form_contact: self.form.has_contact(),
            library_scrolls: self.library.scroll_views().map(ctk::ScrollView::revision),
            form_scrolls: self.form.scroll_views().map(ctk::ScrollView::revision),
            dynamics_scroll: self.dynamics_scroll.as_ref().map(ctk::ScrollView::revision),
        }
    }
    pub(crate) fn numeric_editor(&self, node: accesskit::NodeId) -> Option<&ctk::TextField> {
        let id = self.numeric.editing_id()?;
        let expected = OverlayPart::Form(part(*id, FormTarget::Readout)).node()?;
        (expected == node).then(|| self.numeric.editor()).flatten()
    }
    #[cfg(test)]
    pub(crate) fn has_held_grip(&self) -> bool {
        self.drag.as_ref().is_some_and(ctk::DirectDrag::is_held)
    }
}

fn brush(action: BrushSettingsAction) -> UiAction { UiAction::BrushSettings { action } }
fn item(item: BrushItem) -> DialogItem { DialogItem::Brush(item) }
fn part(brush: BrushItem, target: FormTarget) -> FormPart<DialogItem> { FormPart { item: item(brush), target } }

fn entry(label: &str) -> FormEntry<'_> {
    FormEntry { label, detail: "", icon: None, swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false }
}

fn menu(title: &str, items: impl IntoIterator<Item = ContextMenuItem>) -> Activation {
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items.into_iter().collect()] })
}

fn choice_items(option: &ToolOption) -> &[layer_ui::ToolSetItem] {
    match option {
        ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items,
        _ => &[],
    }
}

pub(crate) fn floating_visible(ctx: &CapyCtx<'_>) -> bool {
    if ctx.frame().resolved.is_some_and(|r| r.phone.is_some()) {
        return ctx.state().phone.sheet.owns(|kind| kind == layer_ui::PhoneSheetKind::BrushSettings);
    }
    ctx.frame().snapshot.is_some_and(|snap| snap.brush_settings.as_ref().is_some_and(|v| !v.anchored))
}

fn view(snap: Option<&UiSnapshot>) -> Option<&BrushSettingsView> { snap?.brush_settings.as_deref() }

fn library_takes_input(ctx: &CapyEventCtx<'_>) -> bool {
    ctx.state().brush_settings.library.has_active_drag() || view(ctx.snapshot()).is_some_and(|v| v.page == LibraryPage::Library)
}

fn field_values(view: &BrushSettingsView) -> Vec<(DialogItem, FormValue<'_>)> {
    let mut values = vec![(item(BrushItem::Search), FormValue::Search(&view.query))];
    if view.naming { values.push((item(BrushItem::Name), FormValue::Text(&view.title))); }
    values
}

pub(crate) fn naming_node(snap: Option<&UiSnapshot>) -> Option<accesskit::NodeId> {
    let view = view(snap)?;
    if view.page == LibraryPage::Library {
        return crate::brush_library::item_node(LibraryItem::Rename, FormTarget::Field)
            .filter(|_| view.library.as_ref().is_some_and(|lib| lib.renaming.is_some()));
    }
    view.naming.then(|| OverlayPart::Form(part(BrushItem::Name, FormTarget::Field)).node()).flatten()
}

pub(crate) fn initial_focus_node(snap: Option<&UiSnapshot>) -> Option<accesskit::NodeId> {
    let view = view(snap)?;
    let header_fallback = |has_search: bool| {
        let item = if view.closes_from_header() {
            Some(BrushItem::Close)
        } else if has_search {
            Some(BrushItem::SearchToggle)
        } else if view.can_back {
            Some(BrushItem::Library(LibraryItem::Back))
        } else {
            None
        };
        item.and_then(|item| OverlayPart::Form(part(item, FormTarget::Activate)).node())
    };
    if view.page == LibraryPage::Library {
        let has_search = view.library.is_some()
            || view.drawer_picker.as_deref().is_some_and(|p| p.picker.has_search());
        return BrushLibraryHost::initial_focus_node(view)
            .or_else(|| header_fallback(has_search));
    }
    let section = view.sections.iter().position(|group| group.section == view.section);
    section
        .and_then(|index| OverlayPart::Form(part(BrushItem::Sections, FormTarget::Option(index))).node())
        .or_else(|| header_fallback(view.available))
}

pub(crate) fn open_pen_dynamics(state: &mut HostState, setting: &str) -> bool {
    let Some(row) = view(state.snapshot.as_deref()).and_then(|view| view.row(setting)).filter(|row| row.has_pen_settings()) else {
        return false;
    };
    let id = row.setting.id;
    let target = OverlayPart::Form(part(BrushItem::Setting(id), FormTarget::Pen));
    let anchor = state.layout.hits.visible_rect(&[], |hit| {
        state.layout.parts.with_overlay(*hit, |p| *p == target) == Some(true)
    }).unwrap_or_default();
    let host = &mut state.brush_settings;
    host.anchor_dynamics(anchor);
    host.dynamics.open(id);
    true
}

pub(crate) fn sync(state: &mut HostState, snap: Option<&UiSnapshot>, focused: Option<accesskit::NodeId>, font_size: f32) {
    let current = view(snap);
    let next_preset = current.filter(|view| view.page == LibraryPage::Brush && view.available).map(|view| view.preset);
    if next_preset != state.brush_settings.last_preset {
        state.brush_settings.last_preset = next_preset;
        state.brush_settings.dynamics.close();
        state.brush_settings.numeric_edit_target = None;
        let _ = state.brush_settings.numeric.cancel();
        state.brush_settings.form.cancel_brush_contact();
    }
    let next_page = current.map(|v| v.page);
    if next_page != state.brush_settings.last_page {
        state.brush_settings.last_page = next_page;
        state.brush_settings.search_open = false;
    }
    if let Some(view) = current.filter(|v| v.page == LibraryPage::Brush) {
        if view.naming {
            state.brush_settings.search_open = false;
        } else if !view.query.is_empty() {
            state.brush_settings.search_open = true;
        }
    } else {
        state.brush_settings.search_open = false;
    }
    let scale = state.last_scale.max(0.5);
    state.brush_settings.library.sync(current, focused, font_size, scale);
    let values = current.filter(|v| v.page == LibraryPage::Brush).map(field_values).unwrap_or_default();
    let page = current.filter(|v| v.page == LibraryPage::Brush).map_or(0, |v| {
        ctk::hash_key(("brush-settings", v.preset, std::mem::discriminant(&v.section), v.query.is_empty(), open_pictures(v).is_some()))
    });
    let depth = u8::from(current.is_some_and(|v| v.page == LibraryPage::Brush && open_pictures(v).is_some()));
    let rail_page = current.filter(|v| v.page == LibraryPage::Brush).map_or(0, |view| ctk::hash_key(("brush-settings-rail", view.preset)));
    let section = current.filter(|v| v.page == LibraryPage::Brush).map(|v| (v.preset, v.section, v.narrow || v.phone));
    if section != state.brush_settings.last_section {
        state.brush_settings.last_section = section;
        state.brush_settings.section_reveal.request((), ctk::widget::RevealAlign::Nearest);
    }
    let form = &mut state.brush_settings.form;
    form.sync_with_rail((page, depth), rail_page, values, focused, font_size);
    let acked = snap.map_or(0, |snap| snap.acked_action_seq);
    form.acknowledge(acked, 0, |_| None);
    ctk::DirectDrag::reconcile_slot(&mut state.brush_settings.drag, 0, acked);
}

fn setting_row<'a>(host: &'a BrushSettingsHost, row: &'a BrushSettingRow) -> FormNumberRow<'a, DialogItem> {
    let details = &row.setting.details;
    let brush_item = BrushItem::Setting(row.setting.id);
    let id = item(brush_item);
    let value = host.form.slider_value(id, row.setting.value);
    FormNumberRow {
        id,
        label: &row.setting.label,
        description: &details.description,
        numeric: &row.setting.numeric,
        value,
        eye: Some(FormNumberEye {
            shown: row.in_tool_panel.unwrap_or(true),
            enabled: row.enabled && row.in_tool_panel.is_some(),
            label: &row.panel_tooltip,
        }),
        indent: true,
        dynamics: row.has_pen_settings().then_some(details),
        pen_expanded: host.dynamics.open_key() == Some(row.setting.id),
        pen_steer: row.has_pen_settings().then(|| brush_dynamics_steer(row.setting.id)),
        reset: row.changed.then_some(&*row.default_tooltip),
        trailing: None,
        editor: host.numeric.editing_field(&brush_item),
        enabled: row.enabled,
        pen_sets: row.pen_sets,
    }
}

fn curve_editor(view: &layer_ui::CurveEditorView, disabled: bool) -> CurveEditor<'_> {
    CurveEditor { view, white: None, disabled, directions: None, histogram: &[] }
}

fn remove_toggle(label: &str) -> FormToggle<'_> {
    FormToggle { icon: "layer-window-close-symbolic", label, on: None, enabled: true, ink: ToggleInk::Input }
}

fn push_pen_part<'a>(host: &'a BrushSettingsHost, part: &'a BrushPenPart, blocks: &mut Vec<FormBlock<'a, DialogItem>>) {
    match part {
        BrushPenPart::Heading { label } => blocks.push(FormBlock::Heading(label)),
        BrushPenPart::Number { row, use_shared } => blocks.push(FormBlock::Number(FormNumberRow {
            eye: None, trailing: use_shared.as_deref().map(remove_toggle), ..setting_row(host, row)
        })),
        BrushPenPart::Choice { choice } => push_choice(host, choice, blocks),
        BrushPenPart::Curve { key, curve, blocked, .. } => {
            blocks.push(FormBlock::Curve { id: item(BrushItem::PartCurve(*key)), square: true, readouts: None, reset: &curve.controls.reset_label,
                curve: curve_editor(curve, !blocked.is_empty()) });
            if !blocked.is_empty() { blocks.push(FormBlock::Note(blocked)); }
        }
    }
}

fn mode_picture(item: &layer_ui::ToolSetItem) -> Option<layer_ui::BrushModePicture> {
    let UiAction::SetToolSetting { id, value } = &item.action else { return None };
    layer_ui::BrushModePicture::new(id, *value as u8)
}

fn choice_menu<'a>(host: &BrushSettingsHost, id: &str, option: &'a ToolOption) -> FormControl<'a, DialogItem> {
    let items = choice_items(option);
    let chosen = items.iter().find(|item| item.selected);
    let label = chosen.map_or("", |item| &*item.label);
    if !items.iter().any(|item| mode_picture(item).is_some()) { return FormControl::Menu(label); }
    FormControl::PictureMenu(label, form_picture(host, id, chosen.and_then(mode_picture)))
}

fn form_picture(host: &BrushSettingsHost, id: &str, picture: Option<layer_ui::BrushModePicture>) -> FormPicture {
    let key = crate::TileImage::BrushModes.key(id);
    FormPicture { key, texture: host.form.image(key), uv: picture.map(|picture| picture.uv(FormPicture::SIZE)) }
}

fn choice_row<'a>(host: &BrushSettingsHost, choice: &'a BrushSettingsChoice) -> Option<FormBlock<'a, DialogItem>> {
    let id = choice.id()?;
    let control = match &choice.option {
        ToolOption::Checklist { items, .. } => FormControl::Switch(items.first().is_some_and(|item| item.selected)),
        ToolOption::Choice { segmented: true, items, .. } => FormControl::Options(
            items.iter().map(|item| FormOption {
                label: &item.label,
                face: if let Some(picture) = mode_picture(item) { OptionFace::Picture(form_picture(host, id, Some(picture))) }
                    else if !item.icon.is_empty() { OptionFace::Icon(item.icon) } else { OptionFace::Label },
                selected: item.selected,
                enabled: choice.enabled && item.enabled,
            }).collect(),
        ),
        option => choice_menu(host, id, option),
    };
    Some(FormBlock::Setting(FormSetting {
        row: FormRow { id: item(BrushItem::Choice(id)), label: choice.name().unwrap_or(""), description: &choice.description, control, enabled: choice.enabled },
        eye: choice.in_tool_panel.map(|shown| FormNumberEye {
            shown,
            enabled: choice.enabled,
            label: &choice.panel_tooltip,
        }),
        reset: choice.changed.then_some(&*choice.default_tooltip),
        toggles: Vec::new(),
    }))
}

fn push_choice<'a>(host: &BrushSettingsHost, choice: &'a BrushSettingsChoice, blocks: &mut Vec<FormBlock<'a, DialogItem>>) {
    if let Some(block) = choice_row(host, choice) {
        blocks.push(block);
        if !choice.note.is_empty() {
            blocks.push(FormBlock::Note(&choice.note));
        }
    }
}

fn type_footer(view: &BrushSettingsView) -> Option<BrushTypeFooter<'_, DialogItem>> {
    let kind = view.brush_type.as_ref()?;
    Some(BrushTypeFooter {
        item: item(BrushItem::Type),
        label: &kind.label,
        value: kind.options.iter().find(|option| option.selected).map_or("", |option| &option.label),
        description: &kind.description,
        reset: kind.changed.then_some(&*kind.default_tooltip),
    })
}

fn rail<'a>(view: &'a BrushSettingsView) -> Form<'a, DialogItem> {
    let compact = view.narrow || view.phone;
    let entries = view.sections.iter().map(|group| FormEntry {
        icon: Some(group.icon),
        selected: view.query.is_empty() && group.section == view.section, marked: group.changed, ..entry(&group.label)
    }).collect();
    let id = item(BrushItem::Sections);
    Form { blocks: vec![if compact { FormBlock::Strip { id, entries } } else { FormBlock::List { id, entries } }] }
}

fn library_block(pictures: &BrushPicturesView, phone: bool) -> FormBlock<'_, DialogItem> {
    FormBlock::Library(FormLibrary {
        id: item(BrushItem::PictureLibrary(pictures.library)),
        name: &pictures.name,
        note: &pictures.note,
        toggle: &pictures.toggle_label,
        open: pictures.open,
        wide: phone,
        import: (item(BrushItem::PictureImport(pictures.library)), &pictures.import.label),
    })
}

fn tile_image(library: BrushPictureLibrary) -> crate::TileImage {
    if library.is_texture() { crate::TileImage::BrushTexture } else { crate::TileImage::BrushTip }
}

fn tiles_block<'a>(host: &'a BrushSettingsHost, pictures: &'a BrushPicturesView, numbered: bool, phone: bool) -> FormBlock<'a, DialogItem> {
    let kind = tile_image(pictures.library);
    let (entries, orders) = pictures.shown.iter().filter_map(|&index| pictures.tiles.get(index)).map(|tile| {
        let image_key = tile.icon.is_none().then(|| kind.key(&tile.preview_key));
        (FormEntry {
            icon: tile.icon.or(tile.badge), image: image_key.and_then(|key| host.form.image(key)), image_key, mask: kind == crate::TileImage::BrushTip && !tile.colored,
            selected: tile.selected, enabled: tile.enabled, ..entry(&tile.label)
        }, tile.order_index)
    }).unzip();
    FormBlock::Well {
        id: item(BrushItem::Pictures(pictures.library)),
        entries,
        orders,
        multi_select: numbered,
        closed: (!pictures.open).then_some([BrushPicturesView::closed_rows(phone), BrushPicturesView::closed_max_cols(phone)]),
        wide: phone,
        more: &pictures.toggle_label,
    }
}

fn open_pictures(view: &BrushSettingsView) -> Option<&BrushPicturesView> {
    BrushPictureLibrary::ALL.into_iter().filter(|library| library.section() == view.section).filter_map(|library| view.pictures(library)).find(|pictures| pictures.open)
}

fn library_head(view: &BrushSettingsView) -> Option<Form<'_, DialogItem>> {
    let pictures = open_pictures(view)?;
    let groups = pictures.groups.iter().map(|group| FormEntry { selected: group.selected, ..entry(&group.label) }).collect();
    Some(Form { blocks: vec![library_block(pictures, view.phone), FormBlock::Chips { id: item(BrushItem::PictureGroups(pictures.library)), entries: groups }] })
}

fn well_blocks<'a>(
    host: &'a BrushSettingsHost,
    view: &'a BrushSettingsView,
    section: BrushSettingsSection,
    tip_colors: Option<&'a BrushSettingsChoice>,
    blocks: &mut Vec<FormBlock<'a, DialogItem>>,
) {
    match section {
        BrushSettingsSection::Tip => if let Some(tip) = &view.tip_well { tip_well_blocks(host, tip, TipTarget::Primary, tip_colors, view.phone, blocks); },
        BrushSettingsSection::SecondTip => if let Some(tip) = &view.second_tip_well { tip_well_blocks(host, tip, TipTarget::Second, None, view.phone, blocks); },
        BrushSettingsSection::Texture => texture_well_blocks(host, view, BrushPictureLibrary::Texture, blocks),
        _ => {}
    }
}

fn texture_well_blocks<'a>(host: &'a BrushSettingsHost, view: &'a BrushSettingsView, library: BrushPictureLibrary, blocks: &mut Vec<FormBlock<'a, DialogItem>>) {
    if let Some(pictures) = view.pictures(library) {
        blocks.extend([library_block(pictures, view.phone), tiles_block(host, pictures, false, view.phone)]);
    }
}

fn tip_well_blocks<'a>(
    host: &'a BrushSettingsHost,
    tip: &'a BrushTipWellView,
    target: TipTarget,
    tip_colors: Option<&'a BrushSettingsChoice>,
    phone: bool,
    blocks: &mut Vec<FormBlock<'a, DialogItem>>,
) {
    let shapes = tip.shape_options.iter().map(|option| FormOption { label: &option.label, face: OptionFace::Label, selected: option.selected, enabled: option.enabled }).collect();
    blocks.push(FormBlock::Setting(FormSetting {
        row: FormRow { id: item(BrushItem::TipShape(target)), label: &tip.shape_label, description: &tip.shape_description, control: FormControl::Options(shapes), enabled: true },
        eye: None, reset: tip.shape_changed.then_some(&*tip.shape_default_tooltip), toggles: Vec::new(),
    }));
    let numbered = tip.on && tip.shape == layer_ui::BrushTipShape::Images;
    if let Some(pictures) = &tip.pictures {
        blocks.extend([library_block(pictures, phone), tiles_block(host, pictures, numbered, phone)]);
    }
    blocks.extend(tip_colors.and_then(|choice| choice_row(host, choice)));
    blocks.extend(tip.order.as_ref().and_then(|order| choice_row(host, order)));
}

fn push_items<'a>(host: &'a BrushSettingsHost, items: &[BrushSettingsItem<'a>], blocks: &mut Vec<FormBlock<'a, DialogItem>>) {
    for entry in items {
        match *entry {
            BrushSettingsItem::Row(row) if row.only_opens => blocks.push(FormBlock::Setting(FormSetting {
                row: FormRow { id: item(BrushItem::Setting(row.setting.id)), label: &row.setting.label, description: &row.setting.details.description, enabled: row.enabled,
                    control: FormControl::Opener { steer: brush_dynamics_steer(row.setting.id), open: host.dynamics.open_key() == Some(row.setting.id) } },
                eye: None,
                reset: row.changed.then_some(&*row.default_tooltip),
                toggles: Vec::new(),
            })),
            BrushSettingsItem::Row(row) => blocks.push(FormBlock::Number(setting_row(host, row))),
            BrushSettingsItem::Choice(choice) => push_choice(host, choice, blocks),
            BrushSettingsItem::Color(color) => blocks.push(FormBlock::Setting(FormSetting {
                row: FormRow { id: item(BrushItem::Color(color.id)), label: &color.label, description: &color.description, enabled: true,
                    control: FormControl::Color(FormSwatch::rgb(color.color, None)) },
                eye: None,
                reset: color.changed.then_some(&*color.default_tooltip),
                toggles: Vec::new(),
            })),
        }
    }
}

fn body<'a>(view: &'a BrushSettingsView, host: &'a BrushSettingsHost) -> Form<'a, DialogItem> {
    let form = &host.form;
    if let Some(pictures) = open_pictures(view) {
        let numbered = pictures.tiles.iter().any(|tile| tile.order_index.is_some());
        return Form { blocks: vec![tiles_block(host, pictures, numbered, view.phone)] };
    }
    let mut blocks = Vec::new();
    for group in &view.shown {
        let (heading_item, heading_reset) = if group.section == BrushSettingsSection::Texture && group.show_well {
            (
                BrushItem::Pictures(BrushPictureLibrary::Texture),
                view.texture_well.as_ref().filter(|texture| texture.changed).map(|texture| &*texture.default_tooltip),
            )
        } else {
            (BrushItem::Section(group.section), None)
        };
        blocks.push(FormBlock::SectionHeading {
            id: item(heading_item),
            icon: None,
            text: &group.label,
            tooltip: &group.description,
            reset: heading_reset,
            collapse: None,
        });
        let by_input = group.section == BrushSettingsSection::Pen && group.show_well;
        let searching = !view.query.is_empty();
        let tip_colors_id = layer_ui::PictureColorTarget::Tip.setting_id();
        let tip_colors = (!searching && group.show_well && group.section == BrushSettingsSection::Tip && view.tip_well.is_some())
            .then(|| group.choices.iter().find(|choice| choice.id() == Some(tip_colors_id)))
            .flatten();
        let mut items = group.items();
        if tip_colors.is_some() {
            items.retain(|entry| !matches!(entry, BrushSettingsItem::Choice(choice) if choice.id() == Some(tip_colors_id)));
        }
        if searching && !by_input { push_items(host, &items, &mut blocks); }
        if group.show_well { well_blocks(host, view, group.section, tip_colors, &mut blocks); }
        if !searching && !by_input { push_items(host, &items, &mut blocks); }
        for more in view.more.iter().filter(|more| more.page.section == group.section) {
            blocks.push(FormBlock::More { id: item(BrushItem::More(more.fold)), label: &more.label, set: &more.set, open: more.open, tooltip: &more.tooltip });
            if more.open {
                if more.fold == layer_ui::BrushSettingsFold::Texture { texture_well_blocks(host, view, BrushPictureLibrary::SecondTexture, &mut blocks); }
                let (works, asleep): (Vec<_>, Vec<_>) = more.page.items().into_iter().partition(BrushSettingsItem::enabled);
                push_items(host, &works, &mut blocks);
                push_items(host, &asleep, &mut blocks);
            }
        }
        for action in &group.actions {
            let control = if action.checkable {
                FormControl::Switch(action.selected)
            } else {
                FormControl::Action(&action.label)
            };
            blocks.push(FormBlock::Row(FormRow {
                id: item(BrushItem::ToolAction(action.command)),
                label: if action.checkable { &action.label } else { "" },
                description: &action.description,
                control,
                enabled: action.enabled,
            }));
        }
        if group.section == BrushSettingsSection::Main && view.query.is_empty() {
            blocks.push(FormBlock::Row(FormRow {
                id: item(BrushItem::ResetAll),
                label: "",
                description: "",
                control: FormControl::FlatAction(&view.reset_label),
                enabled: view.has_changes,
            }));
            if !view.about.is_empty() {
                blocks.push(FormBlock::Break);
                for (index, field) in view.about.iter().enumerate() {
                    blocks.push(FormBlock::Row(FormRow {
                        id: item(BrushItem::About(index)),
                        label: &field.label,
                        description: "",
                        control: FormControl::Value(&field.value),
                        enabled: true,
                    }));
                }
            }
            if (view.narrow || view.phone) && let Some(footer) = type_footer(view) {
                blocks.push(FormBlock::TypeFooter(footer));
            }
        }
        if group.section == BrushSettingsSection::Pen && group.show_well {
            if view.query.is_empty() {
                blocks.push(FormBlock::Note(&view.pen.note));
            }
            for input in &view.pen.active {
                blocks.push(FormBlock::SectionHeading {
                    id: item(BrushItem::PenHeading(input.input)),
                    icon: Some(input.icon),
                    text: &input.label,
                    tooltip: &input.description,
                    reset: None,
                    collapse: Some(SectionCollapse { open: input.expanded, summary: &input.summary }),
                });
                if !input.expanded {
                    continue;
                }
                if let Some(curves) = &input.curve_menu {
                    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::PenCurve(input.input)), label: &curves.label, description: "",
                        control: FormControl::Menu(&curves.selected), enabled: true }));
                }
                blocks.push(FormBlock::Curve { id: item(BrushItem::Curve(input.input)), square: true, readouts: None, reset: &input.curve.controls.reset_label,
                    curve: curve_editor(&input.curve, false) });
                if let Some(shared) = input.curve_menu.as_ref().and_then(|curves| curves.use_shared.as_ref()) {
                    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::PenSharedCurve(input.input)), label: "", description: "",
                        control: FormControl::FlatAction(&shared.label), enabled: true }));
                }
                push_items(host, &items.iter().filter(|entry| entry.pen_input() == Some(input.input)).copied().collect::<Vec<_>>(), &mut blocks);
                for binding in &input.bindings {
                    let brush_item = BrushItem::PenAmount(binding.dynamic_id);
                    let id = item(brush_item);
                    blocks.push(FormBlock::Number(FormNumberRow {
                        id,
                        label: &binding.label,
                        description: &binding.amount.details.description,
                        numeric: &binding.amount.numeric,
                        value: form.slider_value(id, binding.amount.value),
                        eye: None,
                        indent: true,
                        dynamics: None,
                        pen_expanded: false,
                        pen_steer: None,
                        reset: None,
                        trailing: Some(remove_toggle(&binding.remove_tooltip)),
                        editor: host.numeric.editing_field(&brush_item),
                        enabled: true,
                        pen_sets: false,
                    }));
                }
                if !input.addable.is_empty() {
                    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::PenAdd(input.input)), label: "", description: "",
                        control: FormControl::Menu(&view.pen.add_setting_label), enabled: true }));
                }
            }
            if !view.pen.unused.is_empty() {
                blocks.push(FormBlock::Heading(&view.pen.more_inputs_label));
                blocks.push(FormBlock::List { id: item(BrushItem::PenUnused), entries: view.pen.unused.iter().map(|unused| FormEntry {
                    detail: &unused.description, icon: Some(unused.icon), ..entry(&unused.label)
                }).collect() });
            }
        }
    }
    if view.shown.is_empty() { blocks.push(FormBlock::Note(&view.empty_message)); }
    Form { blocks }
}

pub(crate) fn build(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::BrushSettings) else { return };
    if let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) {
        if !inputs.read(|ctx| ctx.state().phone.sheet.owns(|k| k == layer_ui::PhoneSheetKind::BrushSettings)) { return; }
        let _bs_view = inputs.read_shared(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::BrushSettings).or(ctx.frame().snapshot)?;
            s.brush_settings.clone()
        });
        let _snap_key = inputs.read(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::BrushSettings).or(ctx.frame().snapshot)?;
            Some((
                s.revision,
                crate::phone::filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
            ))
        });
        let _layout_ext = inputs.read(move |ctx| {
            crate::phone::sheet_retained_key(ctx, &phone, layer_ui::PhoneSheetKind::BrushSettings, ctx.state().phone.keyboard_focused)
        });
        let _theme = inputs.read(|ctx| ctx.frame().theme);
        let _scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
        let _open_footer_menu = inputs.read(|ctx| crate::overlays::open_canvas_menu(ctx.state()));
        let _bs_key = inputs.read(|ctx| ctx.state().brush_settings.retained_key());
        inputs.publish((out, mount), |ctx, (out, mount)| {
            let (frame, state) = (ctx.frame(), ctx.state());
            let Some(phone) = frame.resolved.and_then(|r| r.phone.as_ref()) else { return };
            let Some(snap) = state.phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::BrushSettings).or(frame.snapshot) else { return };
            let sheet_theme = crate::phone::sheet_theme(&frame.theme, layer_ui::PhoneSheetKind::BrushSettings, snap);
            let (presented, built) = crate::phone::paint_overlay_phone_sheet(
                out, state, &sheet_theme, phone, layer_ui::PhoneSheetKind::BrushSettings, snap, frame.now_ns,
                ComponentKey::BrushSettings, mount, FloatingPanelId::BrushSettings.node(),
                DialogItem::Brush(BrushItem::Grip), Some(ctk_scene::CursorIcon::Grab), false,
                |out, _, local, content, _| {
                    let bottom_clearance = local.scroll_bottom_extra(content, &sheet_theme);
                    paint_panel(ctx, snap, out, mount, &sheet_theme, PanelHost::Embedded { parent: FloatingPanelId::BrushSettings.node(), grip: local.grip_hit, phone_sheet: true }, Some(content), bottom_clearance)
                },
            );
            if !presented.retiring {
                out.a11y_owned(Some(layer_ui_kit::components::header::ids::ROOT_NODE_ID), FloatingPanelId::BrushSettings.node(), ComponentKey::BrushSettings, || {
                    let label = snap.brush_settings.as_deref().map_or("", |v| v.title.as_ref());
                    ctk::a11y::container_node(accesskit::Role::Dialog, "floating-panel", label, ctk::a11y::ak_rect(presented.sample.open_rect), Vec::new())
                });
            }
            let Some((parts, tile_requests)) = built else { return };
            state.demand.borrow_mut().requested_tile_images.extend(tile_requests);
            state.parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
        });
        return;
    }
    let ctx = inputs.current_frame();
    let frame = ctx.frame();
    let Some(snap) = frame.snapshot else { return };
    let theme = frame.theme.for_drawer(snap.brush_settings.as_deref().and_then(layer_ui::BrushSettingsView::drawer_scale));
    let Some((parts, tile_requests)) = paint_panel(ctx, snap, out, mount, &theme, PanelHost::Floating { viewport: frame.viewport }, None, [0.0; 2]) else {
        return;
    };
    inputs.publish((mount, parts, tile_requests), |ctx, (mount, parts, tile_requests)| {
        ctx.state().demand.borrow_mut().requested_tile_images.extend(tile_requests);
        ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_in_drawer(
    ctx: &CapyCtx<'_>,
    snap: &UiSnapshot,
    out: &mut crate::retained::CapyPaintCtx<'_>,
    theme: &layer_ui_kit::CapyTheme,
    rect: Rect,
    parent: accesskit::NodeId,
    grip: Option<Rect>,
    phone_sheet: bool,
    bottom_clearance: [f32; 2],
) {
    let Some(mount) = out.mount_id(&ComponentKey::BrushSettings) else { return };
    let Some((parts, tile_requests)) = paint_panel(ctx, snap, out, mount, theme, PanelHost::Embedded { parent, grip, phone_sheet }, Some(rect), bottom_clearance) else {
        return;
    };
    ctx.state().demand.borrow_mut().requested_tile_images.extend(tile_requests);
    ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
}

#[allow(clippy::too_many_arguments)]
fn paint_panel(
    ctx: &CapyCtx<'_>,
    snap: &UiSnapshot,
    out: &mut crate::retained::CapyPaintCtx<'_>,
    mount: ctk::MountId,
    theme: &layer_ui_kit::CapyTheme,
    host: PanelHost,
    drawer_rect: Option<Rect>,
    bottom_clearance: [f32; 2],
) -> Option<(ctk::PartTable<OverlayPart>, Vec<crate::TileImageRequest>)> {
    let (frame, state) = (ctx.frame(), ctx.state());
    let view = snap.brush_settings.as_deref()?;
    state.brush_settings.mount.set(Some(mount));
    let loc = &snap.settings.localization;
    let (default_eyebrow, search, more) = (
        loc.text(layer_ui::MessageId::BRUSH_SETTINGS_TITLE),
        loc.text(layer_ui::MessageId::BRUSH_SETTINGS_SEARCH),
        loc.text(layer_ui::MessageId::COMMON_MORE),
    );
    let form = &state.brush_settings.form;
    let tool = |brush: BrushItem, label, icon, enabled| PageButton {
        item: part(brush, FormTarget::Activate), label, icon: Some(icon), kind: PageButtonKind::Text, class: CapyButton::Standard, enabled,
    };
    let close = PageButton {
        item: part(BrushItem::Close, FormTarget::Activate),
        label: &view.close_tooltip,
        icon: None,
        kind: PageButtonKind::Close,
        class: CapyButton::Standard,
        enabled: true,
    };
    let section_node = ctk::a11y::keyed_node(FloatingPanelId::BrushSettings.node().0, "section");
    let page_motion = form.page(state.allocator.id_for(PropertyTarget::DialogPage(section_node)));
    let stack = Some(ctk::DialogPage {
        key: u64::from(view.page == LibraryPage::Brush),
        direction: std::cmp::Ordering::Equal,
        transform: state.allocator.id_for(PropertyTarget::DialogPage(FloatingPanelId::BrushSettings.node())),
    });
    let motion = ctk::DialogMotion {
        transform: state.allocator.id_for(PropertyTarget::Surface(FloatingPanelId::BrushSettings.node())),
        present: if view.narrow || view.phone { ctk::Presented::Slide } else { ctk::Presented::Panel },
        pull: None,
    };

    let bounds = match (host, drawer_rect) {
        (_, Some(rect)) => rect,
        (PanelHost::Floating { viewport }, None) => {
            let rect = layer_ui_kit::bounds_to_rect(view.bounds);
            state.brush_settings.drag.as_ref().map_or(rect, |d| d.clamped_rect([rect.width, rect.height], viewport, frame.now_ns))
        }
        (PanelHost::Embedded { .. }, None) => layer_ui_kit::bounds_to_rect(view.bounds),
    };
    let library_header = (view.page == LibraryPage::Library).then(|| {
        view.library
            .as_deref()
            .map(|l| (l.eyebrow.as_ref(), Some(loc.text(layer_ui::MessageId::BRUSH_LIBRARY_SEARCH)), Some(layer_ui::MessageId::BRUSH_LIBRARY_ADD_MENU)))
            .or_else(|| {
                view.drawer_picker.as_deref().map(|p| {
                    (
                        p.title.as_ref(),
                        p.picker.has_search().then(|| loc.text(p.picker.search_hint())),
                        p.picker.adds().then_some(layer_ui::MessageId::FONTS_ADD),
                    )
                })
            })
    }).flatten();
    if let Some((title, lib_search, add)) = library_header {
        let compact = view.narrow;
        let lib = view.library.as_deref();
        let name_field = lib.and_then(|lib| state.brush_settings.library.title_field(lib));
        let add_tip = add.map(|tip| loc.text(tip));
        let search_open = lib_search.is_some() && state.brush_settings.library.search.is_shown();
        let search_clear = search_open.then(|| tool(
            BrushItem::SearchToggle,
            view.close_tooltip.as_ref(),
            "layer-window-close-symbolic",
            true,
        ));
        let mut tools = Vec::with_capacity(3);
        if let Some(hint) = lib_search.as_deref().filter(|_| !search_open) {
            tools.push(tool(BrushItem::SearchToggle, hint, "system-search-symbolic", true));
        }
        let field_takes_its_place = search_open && view.drawer_picker.is_some();
        if let Some(tip) = add_tip.as_ref().filter(|_| !field_takes_its_place) {
            tools.push(tool(BrushItem::Add, tip, "layer-plus-symbolic", true));
        }
        if view.closes_from_header() {
            tools.push(close);
        }
        let panel = FloatingPanel {
            bounds,
            narrow: compact,
            modal: view.dialog.modal,
            start: None,
            eyebrow: "",
            title,
            title_tooltip: "",
            title_part: None,
            name: name_field.map(|field| (crate::brush_library::form_part(LibraryItem::Rename, FormTarget::Field), field)),
            name_error: name_field.and_then(|field| lib?.name_check.as_ref()?.error(&field.value())),
            title_button: lib.filter(|lib| lib.destinations.has_libraries() && name_field.is_none())
                .map(|_| TitleButton::Menu(crate::brush_library::form_part(LibraryItem::Title, FormTarget::Activate))),
            search: search_open
                .then(|| {
                    lib_search.as_deref().map(|hint| (
                        crate::brush_library::form_part(LibraryItem::Search, FormTarget::Field),
                        state.brush_settings.library.search.field(),
                        hint,
                    ))
                })
                .flatten(),
            search_clear,
            grip: part(BrushItem::Grip, FormTarget::Activate),
            tools,
            tool_rule_before: None,
            side: None,
            form_head: None,
            form: Form { blocks: Vec::new() },
            form_style: FormStyle::BrushColumn,
            scroll: form.scroll(),
            rail_scroll: None,
            strip: None,
            pool: &state.allocator,
            scroll_key: PropertyTarget::Scroll(OverlayScroll::BrushSettings.key()),
            slider_key: PropertyTarget::FormSlider,
            scrollbars: frame.scrollbars,
            pad: None,
            toggle_bar: None,
            id: FloatingPanelId::BrushSettings,
            motion,
            page: page_motion,
            stack,
            end_inset: 0.0,
            footer: PanelFooter { buttons: Vec::new(), lead: 0 },
        };
        let parts = mount_panel_with_body::<_, UiAction, _, _, _>(
            out,
            ComponentKey::BrushSettings,
            mount,
            theme,
            &panel,
            host,
            |out, body_mount, content, _| {
                state.brush_settings.library.paint(ctx, out, body_mount, content, view, loc, theme, bottom_clearance);
            },
        );
        return Some((parts, Vec::new()));
    }

    let base_eyebrow = if view.set_label.is_empty() { default_eyebrow.as_ref() } else { view.set_label.as_ref() };
    let eyebrow = if view.changes_text.is_empty() { base_eyebrow.to_string() } else { format!("{base_eyebrow} · {}", view.changes_text) };
    let search_open = view.available && state.brush_settings.search_open;
    let search_btn = tool(
        BrushItem::SearchToggle,
        if search_open { view.close_tooltip.as_ref() } else { search.as_ref() },
        if search_open { "layer-window-close-symbolic" } else { "system-search-symbolic" },
        true,
    );
    let mut tools = if view.available {
        vec![
            tool(BrushItem::Undo, &view.undo_tooltip, "layer-undo-symbolic", view.can_undo),
            tool(BrushItem::Redo, &view.redo_tooltip, "layer-redo-symbolic", view.can_redo),
            search_btn,
            tool(BrushItem::Menu, &*more, "layer-more-symbolic", true),
        ]
    } else {
        Vec::new()
    };
    if view.closes_from_header() {
        tools.push(close);
    }
    let name_field = form.field(item(BrushItem::Name)).filter(|_| view.naming);
    let name_text = name_field.map(|field| field.value());
    let name_error = name_text.as_deref().and_then(|text| view.name_check.as_ref()?.error(text));
    let start = view.can_back.then(|| PageButton {
        item: part(BrushItem::Library(LibraryItem::Back), FormTarget::Activate),
        label: &view.back_tooltip,
        icon: None,
        kind: PageButtonKind::Back,
        class: CapyButton::Standard,
        enabled: true,
    });
    let strip_offset = |offset, viewport, content, selected| state.brush_settings.section_reveal.scroll(offset, viewport, content, |()| selected);
    let panel = FloatingPanel {
        bounds, narrow: view.narrow || view.phone, modal: view.dialog.modal,
        start,
        eyebrow: &eyebrow, title: &view.title,
        title_tooltip: &view.name_tooltip,
        title_part: view.available.then(|| part(BrushItem::Grip, FormTarget::Label)),
        name: name_field.map(|field| (part(BrushItem::Name, FormTarget::Field), field)),
        name_error,
        title_button: (view.own && !view.naming).then(|| TitleButton::Rename(part(BrushItem::Name, FormTarget::Activate))),
        search: search_open
            .then(|| form.field(item(BrushItem::Search)).map(|field| (part(BrushItem::Search, FormTarget::Field), field, search.as_ref())))
            .flatten(),
        search_clear: None,
        grip: part(BrushItem::Grip, FormTarget::Activate), tools,
        tool_rule_before: view.available.then_some(2),
        side: view.available.then(|| PanelRail {
            width: theme.metrics.drawer.sidebar_width,
            form: rail(view),
            footer: (!(view.narrow || view.phone)).then(|| type_footer(view)).flatten(),
        }),
        form_head: library_head(view).filter(|_| view.available),
        form: if view.available { body(view, &state.brush_settings) } else { Form { blocks: Vec::new() } },
        form_style: FormStyle::BrushColumn,
        scroll: form.scroll(),
        rail_scroll: view.available.then(|| (form.layer_scroll(), PropertyTarget::Scroll(OverlayScroll::BrushSettingsRail.key()))),
        strip: Some((form.strip_scroll(), PropertyTarget::Scroll(OverlayScroll::BrushSettingsSections.key()), &strip_offset)),
        pool: &state.allocator, scroll_key: PropertyTarget::Scroll(OverlayScroll::BrushSettings.key()), slider_key: PropertyTarget::FormSlider,
        scrollbars: frame.scrollbars,
        pad: (view.available && !(view.phone && view.edit_last_stroke.as_ref().is_some_and(|bar| bar.active)))
            .then_some(FloatingPad {
                texture: state.brush_settings.pad.get().copied(),
                in_color: view.pad_in_color,
                ground: view.pad_ground,
                erase_cutout: frame.snapshot.is_some_and(|s| s.brush.brush.tool == layer_ui::Tool::Eraser),
                hint: &view.pad_hint,
            }),
        toggle_bar: view.edit_last_stroke.as_ref().map(|bar| FloatingToggleBar {
            toggle: part(BrushItem::EditLastStroke, FormTarget::Activate),
            label: &bar.label,
            active: bar.active,
            status: bar.status.as_deref(),
        }),
        id: FloatingPanelId::BrushSettings,
        motion,
        page: page_motion,
        stack,
        end_inset: bottom_clearance[0].max(bottom_clearance[1]),
        footer: PanelFooter { buttons: Vec::new(), lead: 0 },
    };
    let mut missing = Vec::new();
    let mut parts = mount_panel::<_, UiAction, _, _>(out, ComponentKey::BrushSettings, mount, loc, theme, &panel, host, &mut missing);
    let pen_parent = match host {
        PanelHost::Floating { .. } => FloatingPanelId::BrushSettings.node(),
        PanelHost::Embedded { parent, .. } => parent,
    };
    let popover_theme = if view.phone { theme } else { &frame.theme };
    if let Some(popover) = mount_pen_popover(ctx, out, &mut parts, mount, pen_parent, popover_theme, view)
        && matches!(host, PanelHost::Floating { .. })
    {
        out.set_base_rect(panel.bounds.union(popover), false);
    }
    let mut tile_requests = Vec::new();
    if !missing.is_empty() {
        let mut push = |kind: crate::TileImage, id: &std::sync::Arc<str>, side: u32| {
            let key = kind.key(id);
            if missing.contains(&key) && !tile_requests.iter().any(|req: &crate::TileImageRequest| req.key() == key) {
                tile_requests.push(crate::TileImageRequest { kind, id: id.clone(), side });
            }
        };
        for pictures in BrushPictureLibrary::ALL.into_iter().filter_map(|library| view.pictures(library)) {
            for tile in pictures.tiles.iter().filter(|tile| tile.icon.is_none()) { push(tile_image(pictures.library), &tile.preview_key, tile.preview_side); }
        }
        for sheet in layer_ui::BrushModePicture::SHEETS { push(crate::TileImage::BrushModes, &sheet.into(), layer_ui::BrushModePicture::SHEET_SIDE); }
    }
    Some((parts, tile_requests))
}

pub(crate) fn measure(snap: Option<&UiSnapshot>, viewport: [f32; 2], theme: &layer_ui_kit::CapyTheme) -> Option<UiAction> {
    let view = view(snap).filter(|v| !v.anchored)?;
    let extent = if view.page == LibraryPage::Library || view.available {
        [layer_ui::BRUSH_SETTINGS_WIDTH, layer_ui::BRUSH_SETTINGS_HEIGHT]
    } else {
        let drawer_theme = if view.phone { theme.for_phone_sheet_scale(layer_ui::PhoneSheetScale::Controls) } else { theme.for_drawer(view.drawer_scale()) };
        FloatingPanel::<DialogItem, PropertyTarget>::collapsed_extent(&drawer_theme, view.bounds.width)
    };
    Some(brush(BrushSettingsAction::Measure { extent, viewport }))
}

pub(crate) fn pad_size(snap: Option<&UiSnapshot>, scale: f32, theme: &layer_ui_kit::CapyTheme) -> Option<UiAction> {
    let view = view(snap).filter(|view| {
        view.page == LibraryPage::Brush
            && view.available
            && !(view.phone && view.edit_last_stroke.as_ref().is_some_and(|bar| bar.active))
    })?;
    let drawer_theme = if view.phone { theme.for_phone_sheet_scale(layer_ui::PhoneSheetScale::Controls) } else { theme.for_drawer(view.drawer_scale()) };
    let pad = FloatingPanel::<DialogItem, PropertyTarget>::pad_rect(
        &drawer_theme,
        layer_ui_kit::bounds_to_rect(view.bounds),
    );
    let size = [pad.width, pad.height];
    let toggle = view.edit_last_stroke.as_ref().map(|bar| bar.status.as_deref().unwrap_or(&bar.label));
    let text = FloatingPanel::<DialogItem, PropertyTarget>::pad_text_rects(&drawer_theme, pad, &view.pad_hint, toggle)
        .map(|rect| [rect.x - pad.x, rect.y - pad.y, rect.width, rect.height]);
    size.iter().all(|v| *v > 0.0).then(|| brush(BrushSettingsAction::PadSize { size, scale, text }))
}

fn scope_brush_action(snap: &UiSnapshot, action: UiAction, enabled: bool) -> UiAction {
    if matches!(
        action,
        UiAction::Control { .. } | UiAction::BrushLibrary { .. }
            | UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }
            | UiAction::BrushSettings {
                action: BrushSettingsAction::OpenPenDynamics { .. } | BrushSettingsAction::Close
                    | BrushSettingsAction::Section { .. }
                    | BrushSettingsAction::Search { .. } | BrushSettingsAction::CancelRename
                    | BrushSettingsAction::Drag { .. } | BrushSettingsAction::Focus { .. }
                    | BrushSettingsAction::PadSize { .. } | BrushSettingsAction::More { .. }
                    | BrushSettingsAction::Pictures { .. } | BrushSettingsAction::PictureGroup { .. }
            }
    ) {
        return action;
    }
    crate::panel_ctx::scope_control_action(&snap.controls, ControlSurface::BrushSettings, action, enabled)
}

fn scope_brush_menu(snap: &UiSnapshot, menu: ContextMenu) -> ContextMenu {
    crate::panel_ctx::scope_control_menu(menu, &|a| scope_brush_action(snap, a, true))
}

fn brush_set(snap: &UiSnapshot, id: &'static str, value: f32) -> UiAction {
    scope_brush_action(snap, UiAction::SetToolSetting { id: id.into(), value }, true)
}

fn activate(snap: &UiSnapshot, view: &BrushSettingsView, part: FormPart<DialogItem>) -> Option<Activation> {
    use BrushItem as B;
    use FormTarget as T;
    let DialogItem::Brush(brush_item) = part.item else { return None };
    let action = |action| Some(Activation::Action(brush(action)));
    let ui = |action| Some(Activation::Action(action));
    let edit = |action: &UiAction| ui(scope_brush_action(snap, action.clone(), true));
    let scoped = |action| edit(&brush(action));
    match (brush_item, part.target) {
        (B::Undo, _) => view.can_undo.then(|| scoped(BrushSettingsAction::Undo)).flatten(),
        (B::Redo, _) => view.can_redo.then(|| scoped(BrushSettingsAction::Redo)).flatten(),
        (B::Close, _) => action(BrushSettingsAction::Close),
        (B::EditLastStroke, _) => ui(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }),
        (B::ResetAll, _) => view.has_changes.then(|| scoped(BrushSettingsAction::ResetAll)).flatten(),
        (B::Add, _) => {
            if view.drawer_picker.is_some() { return ui(UiAction::Text { action: layer_ui::TextAction::AddFont }); }
            let lib = view.library.as_ref()?;
            Some(Activation::Menu(lib.add_menu(&snap.settings.localization)))
        }
        (B::Menu, _) => Some(Activation::Menu(scope_brush_menu(snap, view.menu.clone()))),
        (B::Library(LibraryItem::Back), _) => ui(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }),
        (B::Name, T::Activate) => view.own.then(|| scoped(BrushSettingsAction::BeginRename)).flatten(),
        (B::Type, T::Reset) => view.brush_type.as_ref().is_some_and(|k| k.changed)
            .then(|| scoped(BrushSettingsAction::ResetSetting { id: "brush_type".into() }))
            .flatten(),
        (B::Type, _) => {
            let kind = view.brush_type.as_ref()?;
            let items = kind.options.iter().map(|option| {
                ContextMenuItem::command(
                    option.label.to_string(),
                    scope_brush_action(snap, option.action.clone(), true),
                )
                .radio(option.selected)
                .with_tooltip(option.description.clone())
            }).collect();
            Some(Activation::Menu(ContextMenu { title: kind.label.to_string(), sections: vec![items] }))
        }
        (B::Sections, T::Option(index)) => action(BrushSettingsAction::Section { section: view.sections.get(index)?.section }),
        (B::More(fold), _) => view.more.iter().find(|more| more.fold == fold).and_then(|more| action(more.action.clone())),
        (B::Setting(id), T::Reset) => scoped(BrushSettingsAction::ResetSetting { id: id.into() }),
        (B::Setting(id), T::Toggle(_)) => edit(&view.use_shared(id)?.1),
        (B::ToolAction(command), _) => view.shown.iter().chain(&view.sections)
            .flat_map(|g| &g.actions)
            .any(|a| a.command == command && a.enabled)
            .then(|| edit(&UiAction::Invoke { command }))
            .flatten(),
        (B::Setting(id), T::Eye) => view.row(id).filter(|row| row.in_tool_panel.is_some())
            .and_then(|_| scoped(BrushSettingsAction::ShowInToolPanel { setting: id.into() })),
        (B::Choice(id), T::Eye) => view.choice_or_order(id).filter(|choice| choice.in_tool_panel.is_some())
            .and_then(|_| scoped(BrushSettingsAction::ShowInToolPanel { setting: id.into() })),
        (B::Choice(id), T::Reset) => edit(&UiAction::ResetToolSetting { id: id.into() }),
        (B::Choice(id), T::Option(index)) => {
            let choice = view.choice_or_order(id)?;
            edit(&choice_items(&choice.option).get(index).filter(|item| item.enabled)?.action)
        }
        (B::Choice(id), _) => {
            let choice = view.choice_or_order(id)?;
            match &choice.option {
                ToolOption::Checklist { items, .. } => edit(&items.first()?.action),
                option => Some(menu(choice.name().unwrap_or(""), choice_items(option).iter().map(|item| ContextMenuItem {
                    picture: mode_picture(item),
                    detail: mode_picture(item).and_then(layer_ui::BrushModePicture::about).map(|about| snap.settings.localization.text(about)),
                    enabled: item.enabled,
                    hint: item.disabled_reason.as_deref().unwrap_or_default().to_owned(),
                    ..ContextMenuItem::command(item.label.to_string(), scope_brush_action(snap, item.action.clone(), item.enabled)).radio(item.selected)
                }))),
            }
        }
        (B::Color(id), T::Reset) => scoped(BrushSettingsAction::ResetSetting { id: id.into() }),
        (B::Color(id), _) => edit(&UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::OpenBrush { id: id.into() } }),
        (B::TipShape(target), T::Reset) => scoped(BrushSettingsAction::ResetSetting { id: target.setting_id().into() }),
        (B::TipShape(target), T::Option(index)) => edit(&view.well(target)?.shape_options.get(index).filter(|option| option.enabled)?.action),
        (B::Pictures(BrushPictureLibrary::Texture), T::Reset) => scoped(BrushSettingsAction::ResetSetting { id: "texture".into() }),
        (B::Pictures(library), T::Option(index)) => edit(&view.pictures(library)?.shown_tile(index)?.action),
        (B::Pictures(library) | B::PictureLibrary(library), T::Activate) => edit(&view.pictures(library)?.toggle),
        (B::PictureGroups(library), T::Option(index)) => edit(&view.pictures(library)?.groups.get(index)?.action),
        (B::PictureImport(library), T::Activate) => edit(&view.pictures(library)?.import.action),
        (B::PenHeading(pen), T::Activate) => scoped(BrushSettingsAction::TogglePenInput { input: pen }),
        (B::PenAmount(id), T::Toggle(_)) => edit(&view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)?.remove),
        (B::PenAdd(pen), _) => {
            let input = pen_input(view, pen)?;
            Some(menu(&view.pen.add_setting_label, input.addable.iter().map(|add|
                ContextMenuItem::command(add.label.to_string(), scope_brush_action(snap, add.action.clone(), true)).radio(false))))
        }
        (B::PenUnused, T::Option(index)) => edit(&view.pen.unused.get(index)?.action),
        (B::PenCurve(pen), _) => {
            let curves = pen_input(view, pen)?.curve_menu.as_ref()?;
            Some(menu(&curves.label, curves.choices.iter().map(|choice|
                ContextMenuItem::command(choice.label.to_string(), scope_brush_action(snap, choice.action.clone(), true)).radio(choice.selected))))
        }
        (B::PenSharedCurve(pen), _) => edit(&pen_input(view, pen)?.curve_menu.as_ref()?.use_shared.as_ref()?.action),
        (B::Curve(_) | B::PartCurve(_), T::Activate) => edit(&UiAction::CurveEditor { target: curve_of(view, brush_item)?.0.clone(), action: CurveEditorAction::Reset }),
        _ => None,
    }
}

pub(crate) fn tooltip_content(view: &BrushSettingsView, part: FormPart<DialogItem>, loc: &layer_ui::Localizer) -> Option<ctk::TooltipContent> {
    if let DialogItem::Brush(BrushItem::Type) = part.item && part.target != FormTarget::Reset {
        let kind = view.brush_type.as_ref()?;
        let current = kind.options.iter().find(|option| option.selected).map_or("", |option| option.label.as_ref());
        return (!kind.description.is_empty()).then(|| ctk::TooltipContent::titled(current, kind.description.as_ref()));
    }
    tooltip(view, part, loc).map(Into::into)
}

pub(crate) fn tooltip(view: &BrushSettingsView, part: FormPart<DialogItem>, loc: &layer_ui::Localizer) -> Option<String> {
    use BrushItem as B;
    use FormTarget as T;
    use layer_ui::MessageId as M;
    let DialogItem::Brush(brush_item) = part.item else { return None };
    let text: &str = match (brush_item, part.target) {
        (B::Undo, _) => return Some(if view.undo_tooltip.is_empty() { loc.text(M::BRUSH_SETTINGS_UNDO).to_string() } else { view.undo_tooltip.clone() }),
        (B::Redo, _) => return Some(if view.redo_tooltip.is_empty() { loc.text(M::BRUSH_SETTINGS_REDO).to_string() } else { view.redo_tooltip.clone() }),
        (B::Library(lib_item), _) => return crate::brush_library::tooltip(view, lib_item, loc),
        (B::Add, _) => return Some(loc.text(if view.drawer_picker.is_some() { M::FONTS_ADD } else { M::BRUSH_LIBRARY_ADD_MENU }).to_string()),
        (B::SearchToggle, _) => {
            let msg = match view.drawer_picker.as_deref() {
                Some(picker) => picker.picker.search_hint(),
                None if view.page == LibraryPage::Library => M::BRUSH_LIBRARY_SEARCH,
                None => M::BRUSH_SETTINGS_SEARCH,
            };
            return Some(loc.text(msg).to_string());
        }
        (B::ResetAll, _) => &view.reset_label,
        (B::Menu, _) => return Some(loc.text(M::COMMON_MORE).to_string()),
        (B::Search, _) => return Some(loc.text(M::BRUSH_SETTINGS_SEARCH).to_string()),
        (B::Close, _) => &view.close_tooltip,
        (B::EditLastStroke, _) => return Some(loc.text(M::COMMANDS_HELP_EDIT_LAST_STROKE).to_string()),
        (B::Name, _) | (B::Grip, T::Label) => &view.name_tooltip,
        (B::Type, T::Reset) => &view.brush_type.as_ref()?.default_tooltip,
        (B::Type, _) => &view.brush_type.as_ref()?.description,
        (B::Section(section), _) => &view.group(section)?.description,
        (B::PenHeading(pen), _) => &pen_input(view, pen)?.description,
        (B::Sections, T::Option(index)) => &view.sections.get(index)?.description,
        (B::More(fold), _) => &view.more.iter().find(|more| more.fold == fold)?.tooltip,
        (B::Setting(id), T::Reset) => &view.row(id)?.default_tooltip,
        (B::Setting(id), T::Pen) => &view.row(id)?.setting.details.pen_tooltip,
        (B::Setting(id), T::Eye) => &view.row(id)?.panel_tooltip,
        (B::Setting(id), T::Toggle(_)) => view.use_shared(id)?.0,
        (B::Setting(id), _) => &view.row(id)?.setting.details.description,
        (B::ToolAction(command), _) => {
            let action = view.shown.iter().chain(&view.sections)
                .flat_map(|group| &group.actions)
                .find(|action| action.command == command)?;
            if action.description.is_empty() { &action.label } else { &action.description }
        }
        (B::Choice(id), T::Eye) => &view.choice_or_order(id)?.panel_tooltip,
        (B::Choice(id), T::Reset) => &view.choice_or_order(id)?.default_tooltip,
        (B::Choice(id), T::Option(index)) => {
            let item = choice_items(&view.choice_or_order(id)?.option).get(index)?;
            item.disabled_reason.as_deref().unwrap_or(&item.label)
        }
        (B::Color(id), T::Reset) => &view.color(id)?.default_tooltip,
        (B::Color(id), _) => &view.color(id)?.description,
        (B::Choice(id), _) => &view.choice_or_order(id)?.description,
        (B::TipShape(target), T::Reset) => &view.well(target)?.shape_default_tooltip,
        (B::TipShape(target), T::Option(index)) => &view.well(target)?.shape_options.get(index)?.tooltip,
        (B::TipShape(target), _) => &view.well(target)?.shape_description,
        (B::Pictures(BrushPictureLibrary::Texture), T::Reset) => &view.texture_well.as_ref()?.default_tooltip,
        (B::Pictures(library), T::Option(index)) => &view.pictures(library)?.shown_tile(index)?.tooltip,
        (B::PictureImport(library), _) => &view.pictures(library)?.import.label,
        (B::Pictures(library) | B::PictureLibrary(library), _) => match library {
            BrushPictureLibrary::Tip => &view.tip_well.as_ref()?.images_description,
            BrushPictureLibrary::SecondTip => &view.second_tip_well.as_ref()?.images_description,
            BrushPictureLibrary::Texture => &view.texture_well.as_ref()?.description,
            BrushPictureLibrary::SecondTexture => &view.second_texture_well.as_ref()?.description,
        },
        (B::PenAmount(id), T::Toggle(_)) => &view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)?.remove_tooltip,
        (B::PenAmount(id), _) => &view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)?.amount.details.description,
        (B::PenUnused, T::Option(index)) => &view.pen.unused.get(index)?.description,
        (B::PenAdd(pen), _) => &pen_input(view, pen)?.add_tooltip,
        (B::PenCurve(pen), _) => &pen_input(view, pen)?.curve_menu.as_ref()?.label,
        (B::Curve(_) | B::PartCurve(_), T::Activate) => &curve_of(view, brush_item)?.1.controls.reset_label,
        (B::Curve(_) | B::PartCurve(_), _) => &curve_of(view, brush_item)?.1.controls.help,
        (B::Dynamic(id), _) => &view.sections.iter().flat_map(|group| &group.rows).flat_map(|row| &row.setting.details.dynamics)
            .find(|dynamic| dynamic.setting.id == id)?.setting.details.description,
        _ => return None,
    };
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) fn holds_row_menu(snap: &UiSnapshot, part: FormPart<DialogItem>) -> bool {
    let DialogItem::Brush(brush_item) = part.item else { return false };
    if part.target == FormTarget::Reason { return false; }
    if let BrushItem::Library(lib_item) = brush_item {
        return crate::brush_library::holds_row_menu(snap, lib_item);
    }
    view(Some(snap)).is_some_and(|view| row_menu(view, brush_item).is_some())
}

fn row_menu(view: &BrushSettingsView, brush_item: BrushItem) -> Option<ContextMenu> {
    let (menu_items, pen_setting): (&[BrushRowMenuItem], Option<&'static str>) = match brush_item {
        BrushItem::Setting(id) => (&view.row(id)?.menu, Some(id)),
        BrushItem::Choice(id) => (&view.choice_or_order(id)?.menu, None),
        BrushItem::Color(id) => (&view.color(id)?.menu, None),
        BrushItem::TipShape(target) => (&view.well(target)?.menu, None),
        BrushItem::Pictures(library) | BrushItem::PictureLibrary(library) => (match library {
            BrushPictureLibrary::Tip => &view.tip_well.as_ref()?.menu,
            BrushPictureLibrary::SecondTip => &view.second_tip_well.as_ref()?.menu,
            BrushPictureLibrary::Texture => &view.texture_well.as_ref()?.menu,
            BrushPictureLibrary::SecondTexture => &view.second_texture_well.as_ref()?.menu,
        }, None),
        BrushItem::Type => (&view.brush_type.as_ref()?.menu, None),
        _ => return None,
    };
    let items: Vec<_> = menu_items.iter().filter_map(|item| match item {
        BrushRowMenuItem::Action { label, action } => Some(ContextMenuItem::command(label.to_string(), action.clone())),
        BrushRowMenuItem::PenDynamics { label } => pen_setting.map(|id| {
            ContextMenuItem::command(label.to_string(), brush(BrushSettingsAction::OpenPenDynamics { setting: id.into() }))
        }),
    }).collect();
    (!items.is_empty()).then(|| ContextMenu { title: String::new(), sections: vec![items] })
}

fn slider(view: &BrushSettingsView, brush_item: BrushItem) -> Option<(&layer_ui::NumericControl, f32)> {
    match brush_item {
        BrushItem::Setting(id) => view.row(id).map(|row| (&row.setting.numeric, row.setting.value)),
        BrushItem::PenAmount(id) => view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)
            .map(|binding| (&binding.amount.numeric, binding.amount.value)),
        BrushItem::Dynamic(id) => view.sections.iter().flat_map(|group| &group.rows).flat_map(|row| &row.setting.details.dynamics)
            .find(|dynamic| dynamic.setting.id == id).map(|dynamic| (&dynamic.setting.numeric, dynamic.setting.value)),
        _ => None,
    }
}

fn setting_id(brush_item: BrushItem) -> Option<&'static str> {
    match brush_item { BrushItem::Setting(id) | BrushItem::PenAmount(id) | BrushItem::Dynamic(id) => Some(id), _ => None }
}

fn note_response(ctx: &mut CapyEventCtx<'_>, brush_item: BrushItem) {
    if let BrushItem::Dynamic(id) = brush_item { ctx.state_mut().brush_settings.touched_response = Some(id); }
}

fn set_value(ctx: &mut CapyEventCtx<'_>, brush_item: BrushItem, value: f32) -> Option<Update<AppIntent>> {
    note_response(ctx, brush_item);
    Some(Update::intent(AppIntent::from(brush_set(ctx.snapshot()?, setting_id(brush_item)?, value))))
}

fn curve_response<'a>(state: &HostState, view: Option<&'a BrushSettingsView>) -> Option<&'a layer_ui::BrushSettingDynamic> {
    let responses = &view?.row(state.brush_settings.dynamics.open_key()?)?.setting.details.dynamics;
    let used = |response: &&layer_ui::BrushSettingDynamic| response.setting.value != 0.0;
    responses.iter().filter(used).find(|response| Some(response.setting.id) == state.brush_settings.touched_response).or_else(|| responses.iter().find(used))
}

fn apply_numeric(ctx: &mut CapyEventCtx<'_>, upd: NumericControlsUpdate<BrushItem>) -> Update<AppIntent> {
    let cap = ctx.snapshot_arc();
    let live = ctx.state().snapshot.clone().or_else(|| cap.clone());
    let refresh = |action: &UiAction| cap.as_deref().and_then(|c| crate::panels::match_contact_down(ControlSurface::BrushSettings, Some(&c.controls), live.as_deref().map(|l| &l.controls), None, action));
    let turn = cap.as_deref().map_or(0, |s| s.phone_turn_generation);
    let editing = ctx.state().brush_settings.numeric.editing_id().copied();
    let mut editor_target = ctx.state_mut().brush_settings.numeric_edit_target
        .take_if(|t| editing != Some(t.id));
    upd.flat_map(|action| match action {
        NumericControlAction::FocusEdit(brush_item) => {
            if let Some(s) = setting_id(brush_item) {
                let ui = UiAction::SetToolSetting { id: s.into(), value: 0.0 };
                let existing = ctx.state().brush_settings.numeric_edit_target.as_ref().filter(|t| t.id == brush_item).cloned();
                if let Some(existing) = existing {
                    if live.as_deref().is_some_and(|l| l.controls.refresh_surface_action_ref(&existing.offers, existing.surface, existing.group, &ui).is_none()) {
                        ctx.state_mut().brush_settings.numeric.cancel_editing();
                        ctx.state_mut().brush_settings.numeric_edit_target = None;
                        return initial_focus_node(cap.as_deref()).map_or_else(|| Update::consumed().with_rebuild(), |n| Update::consumed().with_rebuild().with_focus(n));
                    }
                } else {
                    if refresh(&ui).is_none() {
                        ctx.state_mut().brush_settings.numeric.cancel_editing();
                        ctx.state_mut().brush_settings.numeric_edit_target = None;
                        return Update::consumed().with_rebuild();
                    }
                    if ctx.state().brush_settings.numeric.editing_id() == Some(&brush_item)
                        && let Some(offers) = cap.as_deref().and_then(|c| c.controls.surface_offers(ControlSurface::BrushSettings))
                    {
                        ctx.state_mut().brush_settings.numeric_edit_target = Some(crate::panels::FocusedNumberTarget {
                            id: brush_item, offers, surface: ControlSurface::BrushSettings, group: None,
                        });
                    }
                }
            }
            match OverlayPart::Form(part(brush_item, FormTarget::Readout)).node() {
                Some(node) => { ctx.state_mut().brush_settings.numeric.attach_editor(node); Update::consumed().with_focus(node) }
                None => Update::consumed(),
            }
        }
        NumericControlAction::ClearFocus => initial_focus_node(cap.as_deref()).map_or_else(Update::consumed, |n| Update::consumed().with_focus(n)),
        NumericControlAction::SetValue { id, value, phase, commit, press } => {
            let contact = crate::panels::pointer_to_contact(phase);
            let Some(setting) = setting_id(id) else { return Update::consumed(); };
            let ui = UiAction::ToolSettingContact { id: setting.into(), phase: contact, value: Some(value), gesture_id: 0 };
            let (cid, matched) = match contact {
                ContactPhase::Down => {
                    let Some(source) = refresh(&ui) else { return Update::consumed().with_rebuild(); };
                    (ctx.state_mut().running_edits.begin(crate::panels::STREAM_BRUSH_SLIDER, press), Some(source))
                }
                _ => match ctx.state().running_edits.get(press) {
                    Some(cid) => (cid, None),
                    None => {
                        if contact == ContactPhase::Cancel { ctx.state_mut().brush_settings.form.discard_slider_value(&item(id)); }
                        return Update::consumed().with_rebuild();
                    }
                },
            };
            note_response(ctx, id);
            if contact == ContactPhase::Cancel {
                ctx.state_mut().brush_settings.form.discard_slider_value(&item(id));
            } else {
                let seq = commit.then(|| ctx.state_mut().shell.next_action_seq());
                ctx.state_mut().brush_settings.form.set_slider_value(item(id), value, seq);
            }
            let Some(wrapped) = crate::panels::wrap_contact_action(matched, turn, contact, cid, ui) else { return Update::consumed().with_rebuild(); };
            Update::intent(AppIntent::from(wrapped)).with_rebuild()
        }
        NumericControlAction::DirectValue { id, value } => {
            let Some(setting) = setting_id(id) else { return Update::consumed(); };
            let ui = UiAction::SetToolSetting { id: setting.into(), value };
            let source = match editor_target.take_if(|t| t.id == id) {
                Some(target) => live.as_deref().and_then(|l| l.controls.refresh_surface_action_ref(&target.offers, target.surface, target.group, &ui)),
                None => refresh(&ui),
            };
            let Some(source) = source else { return Update::consumed().with_rebuild(); };
            note_response(ctx, id);
            let seq = ctx.state_mut().shell.next_action_seq();
            ctx.state_mut().brush_settings.form.set_slider_value(item(id), value, Some(seq));
            Update::intent(AppIntent::from(ControlInput::activate(source, ui))).with_rebuild()
        }
        NumericControlAction::Reset(id) => {
            let Some(raw) = setting_id(id).map(|s| brush(BrushSettingsAction::ResetSetting { id: s.into() })) else { return Update::consumed().with_rebuild(); };
            let Some(source) = refresh(&raw) else { return Update::consumed().with_rebuild(); };
            note_response(ctx, id);
            ctx.state_mut().brush_settings.form.discard_slider_value(&item(id));
            Update::intent(AppIntent::from(ControlInput::activate(source, raw))).with_rebuild()
        }
        NumericControlAction::LabelTap(id) => match setting_id(id).and_then(|s| refresh(&brush(BrushSettingsAction::ResetSetting { id: s.into() }))) {
            Some(source) => Update::intent(AppIntent::from(ControlInput::tap(source))),
            None => Update::consumed().with_rebuild(),
        },
        NumericControlAction::DoubleTapReset { id, default, fallback, press } => {
            let Some(setting) = setting_id(id) else { return Update::consumed().with_rebuild(); };
            let raw = match default {
                Some(value) => UiAction::SetToolSetting { id: setting.into(), value },
                None => brush(BrushSettingsAction::ResetSetting { id: setting.into() }),
            };
            let up_of = |cid, v| ControlInput::Up { id: cid, action: Box::new(UiAction::ToolSettingContact { id: setting.into(), phase: ContactPhase::Up, value: Some(v), gesture_id: 0 }) };
            let Some(source) = refresh(&raw) else {
                return match press.and_then(|p| ctx.state().running_edits.get(p)).zip(fallback) {
                    Some((cid, v)) => Update::intent(AppIntent::from(UiAction::Control { input: up_of(cid, v) })).with_rebuild(),
                    None => Update::consumed().with_rebuild(),
                };
            };
            let fb = match fallback {
                Some(v) => match press {
                    Some(p) => { let Some(cid) = ctx.state().running_edits.get(p) else { return Update::consumed().with_rebuild(); }; Some(up_of(cid, v)) }
                    None => {
                        let ui = UiAction::SetToolSetting { id: setting.into(), value: v };
                        let Some(s) = refresh(&ui) else { return Update::consumed().with_rebuild(); };
                        Some(ControlInput::Activate { source: s, action: Box::new(ui) })
                    }
                },
                None => Some(ControlInput::Tap { source }),
            };
            note_response(ctx, id);
            ctx.state_mut().brush_settings.form.discard_slider_value(&item(id));
            Update::intent(AppIntent::from(ControlInput::double_tap(source, raw, fb))).with_rebuild()
        }
    })
}

fn numeric_target(
    view: &BrushSettingsView, form: &FormHost<DialogItem>, part: FormPart<DialogItem>, rect: Rect, font_size: f32, scale: f32,
) -> Option<NumericTarget<BrushItem, NumericControlPolicy>> {
    let DialogItem::Brush(brush_item) = part.item else { return None };
    let (numeric, current) = slider(view, brush_item)?;
    let value = form.slider_value(part.item, current);
    let policy = NumericControlPolicy(numeric.clone());
    match part.target {
        FormTarget::Readout => Some(NumericTarget::Readout(NumericFieldBegin {
            id: brush_item, rect, value, font_size, scale, policy, bar: None,
        })),
        FormTarget::Slider => Some(NumericTarget::Slider { id: brush_item, value, policy }),
        FormTarget::Label => Some(NumericTarget::Label(brush_item, rect, policy)),
        _ => None,
    }
}

fn form_update(ctx: &mut CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>) -> Update<AppIntent> { form_update_with(ctx, update, None) }
fn form_update_with(ctx: &mut CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>, matched_down: Option<layer_ui::ControlRef>) -> Update<AppIntent> {
    let snap = ctx.snapshot_arc();
    let Some(view) = view(snap.as_deref()) else { return update.flat_map(|_| Update::consumed()) };
    let action = |action: Option<UiAction>| action.map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)));
    let scoped_ui = |ui: UiAction| snap.as_deref().map(|snap| scope_brush_action(snap, ui, true));
    update.flat_map(|event| match event {
        FormEvent::Slide(DialogItem::Brush(brush_item), phase, value, press) => {
            note_response(ctx, brush_item);
            let contact = crate::panels::pointer_to_contact(phase);
            let Some(cid) = ctx.state_mut().running_edits.step(crate::panels::STREAM_BRUSH_SLIDER, contact, press) else {
                if contact == ContactPhase::Cancel {
                    ctx.state_mut().brush_settings.form.discard_slider_value(&item(brush_item));
                }
                return Update::consumed().with_rebuild();
            };
            action(snap.as_deref().zip(setting_id(brush_item)).and_then(|(s, id)| crate::panels::wrap_contact_action(matched_down, s.phone_turn_generation, contact, cid, UiAction::ToolSettingContact { id: id.into(), phase: contact, value: Some(value), gesture_id: 0 })))
        }
        FormEvent::Text(DialogItem::Brush(BrushItem::Search), TextFieldEvent::Edited(query)) => action(Some(brush(BrushSettingsAction::Search { query }))),
        FormEvent::Text(DialogItem::Brush(BrushItem::Name), TextFieldEvent::Edited(_)) if view.naming => Update::consumed().with_rebuild(),
        FormEvent::Text(DialogItem::Brush(BrushItem::Name), TextFieldEvent::Submitted(name)) if view.naming => {
            if view.name_check.as_ref().and_then(|check| check.error(&name)).is_some() {
                Update::consumed().with_rebuild()
            } else {
                action(scoped_ui(brush(BrushSettingsAction::Rename { id: view.preset, name })))
            }
        }
        FormEvent::Text(DialogItem::Brush(BrushItem::Name), TextFieldEvent::Blurred(name)) if view.naming => {
            if view.name_check.as_ref().and_then(|check| check.error(&name)).is_some() {
                action(Some(brush(BrushSettingsAction::CancelRename)))
            } else {
                action(scoped_ui(brush(BrushSettingsAction::Rename { id: view.preset, name })))
            }
        }
        FormEvent::Escape(Some((DialogItem::Brush(BrushItem::Name), _))) => action(Some(brush(BrushSettingsAction::CancelRename))),
        FormEvent::Escape(Some((DialogItem::Brush(BrushItem::Search), query))) => {
            ctx.state_mut().brush_settings.search_open = false;
            if let Some(search_node) = OverlayPart::Form(part(BrushItem::Search, FormTarget::Field)).node() {
                let _ = ctx.state_mut().brush_settings.form.set_text(search_node, "");
            }
            let mut upd = if !query.is_empty() {
                action(Some(brush(BrushSettingsAction::Search { query: String::new() })))
            } else {
                Update::consumed()
            };
            if let Some(toggle) = OverlayPart::Form(part(BrushItem::SearchToggle, FormTarget::Activate)).node() {
                upd = upd.with_focus(toggle);
            }
            upd.with_rebuild().with_ime_changed()
        }
        FormEvent::Escape(_) if ctx.state().brush_settings.search_open || !view.query.is_empty() => {
            ctx.state_mut().brush_settings.search_open = false;
            if let Some(search_node) = OverlayPart::Form(part(BrushItem::Search, FormTarget::Field)).node() {
                let _ = ctx.state_mut().brush_settings.form.set_text(search_node, "");
            }
            let mut upd = if !view.query.is_empty() {
                action(Some(brush(BrushSettingsAction::Search { query: String::new() })))
            } else {
                Update::consumed()
            };
            if let Some(toggle) = OverlayPart::Form(part(BrushItem::SearchToggle, FormTarget::Activate)).node() {
                upd = upd.with_focus(toggle);
            }
            upd.with_rebuild().with_ime_changed()
        }
        FormEvent::Escape(_) => action(Some(brush(BrushSettingsAction::Close))),
        FormEvent::Reset(id @ DialogItem::Brush(brush_item)) => {
            ctx.state_mut().brush_settings.form.discard_slider_value(&id);
            action(snap.as_deref()
                .and_then(|snap| match activate(snap, view, part(brush_item, FormTarget::Reset)) { Some(Activation::Action(a)) => Some(a), _ => None }))
                .with_rebuild()
        }
        FormEvent::Press(node) => click(ctx, node).unwrap_or_else(Update::consumed),
        FormEvent::Contact { item: DialogItem::Brush(brush_item), .. } | FormEvent::Key { item: DialogItem::Brush(brush_item), .. } => {
            let Some((target, curve_view)) = curve_of(view, brush_item) else { return Update::consumed() };
            let Some(snap) = snap.as_deref() else { return Update::consumed() };
            let contact_press = match event {
                FormEvent::Contact { press, .. } => press,
                _ => None,
            };
            curve_form_actions(curve_view, &event, &mut ctx.state_mut().brush_settings.curve_points).into_iter().fold(Update::consumed(), |mut update, curve| {
                let ui = match &curve {
                    CurveEditorAction::Contact { phase, .. } => {
                        let phase = *phase;
                        let Some(cid) = contact_press.and_then(|press| ctx.state_mut().running_edits.step(crate::panels::STREAM_BRUSH_CURVE, phase, press)) else {
                            return update;
                        };
                        let action = UiAction::CurveEditor { target: target.clone(), action: curve };
                        match crate::panels::wrap_contact_action(matched_down, snap.phone_turn_generation, phase, cid, action) { Some(ui) => ui, None => return update }
                    }
                    CurveEditorAction::RemoveAt { epoch, first_point: Some(_), pick_radius, .. } => {
                        let (epoch, pick_radius) = (*epoch, *pick_radius);
                        let fallback = match event {
                            FormEvent::Contact { press: Some(press), point, rect, .. } => {
                                let Some(cid) = ctx.state().running_edits.get(press) else { return update; };
                                let up_action = layer_ui_kit::components::curve::curve_contact(rect, curve_view.controls.inset, epoch, ContactPhase::Up, point, pick_radius);
                                Some(ControlInput::Up { id: cid, action: Box::new(UiAction::CurveEditor { target: target.clone(), action: up_action }) })
                            }
                            _ => None,
                        };
                        let remove = UiAction::CurveEditor { target: target.clone(), action: curve };
                        let source = snap.controls.find_action(ControlSurface::BrushSettings, &remove)
                            .unwrap_or(layer_ui::ControlRef { revision: 0, surface: ControlSurface::BrushSettings as u32, slot: 0 });
                        ControlInput::double_tap(source, remove, fallback)
                    }
                    _ => scope_brush_action(snap, UiAction::CurveEditor { target: target.clone(), action: curve }, true),
                };
                update.push_intent(AppIntent::from(ui));
                update
            })
        }
        _ => Update::consumed(),
    })
}

fn pen_input(view: &BrushSettingsView, pen: PenInput) -> Option<&layer_ui::BrushPenInputView> { view.pen.active.iter().find(|input| input.input == pen) }

fn curve_of(view: &BrushSettingsView, brush_item: BrushItem) -> Option<(&layer_ui::CurveEditorTarget, &layer_ui::CurveEditorView)> {
    match brush_item {
        BrushItem::Curve(pen) => pen_input(view, pen).map(|input| (&input.curve_target, &input.curve)),
        BrushItem::PartCurve(key) => view.curve(key),
        _ => None,
    }
}

pub(crate) fn curve_epoch(snap: Option<&UiSnapshot>, brush_item: BrushItem) -> Option<(u32, u64)> {
    let view = view(snap)?;
    Some((view.preset, curve_of(view, brush_item)?.1.controls.epoch))
}

pub(crate) fn resettable_label_preset(snap: Option<&UiSnapshot>, item: BrushItem) -> Option<u32> {
    let (snap, view) = (snap?, view(snap)?);
    (slider(view, item).is_some() || matches!(activate(snap, view, part(item, FormTarget::Reset)), Some(Activation::Action(_)))).then_some(view.preset)
}

fn part_update(ctx: &mut CapyEventCtx<'_>, part: FormPart<DialogItem>, hit: LocalHit) -> Update<AppIntent> {
    let node = OverlayPart::Form(part).node();
    if let (DialogItem::Brush(BrushItem::Setting(id)), FormTarget::Pen | FormTarget::Activate) = (part.item, part.target)
        && view(ctx.snapshot()).and_then(|view| view.row(id)).is_some_and(|row| row.has_pen_settings() && (part.target == FormTarget::Pen || row.only_opens))
    {
        let anchor = ctx.rect_of(hit).unwrap_or_default();
        let state = ctx.state_mut();
        state.brush_settings.anchor_dynamics(anchor);
        state.brush_settings.dynamics.toggle(id);
        let update = Update::consumed().with_rebuild();
        return match node { Some(node) => update.with_focus(node), None => update };
    }
    if part.item == DialogItem::Brush(BrushItem::PenMore) {
        let more = &mut ctx.state_mut().brush_settings.dynamics_more;
        *more = !*more;
        let update = Update::consumed().with_rebuild();
        return match node { Some(node) => update.with_focus(node), None => update };
    }
    if part.item == DialogItem::Brush(BrushItem::PenCurveLink) {
        let action = curve_response(ctx.state(), view(ctx.snapshot())).map_or(BrushSettingsAction::Section { section: BrushSettingsSection::Pen },
            |response| BrushSettingsAction::EditPenCurve { setting: response.setting.id.into() });
        ctx.state_mut().brush_settings.dynamics.close();
        return Update::intent(AppIntent::from(brush(action))).with_rebuild();
    }
    let Some(snap) = ctx.snapshot().cloned() else { return Update::consumed() };
    let Some(view) = snap.brush_settings.as_deref() else { return Update::consumed() };
    if matches!(part.item, DialogItem::Brush(BrushItem::SearchToggle)) {
        if view.page == LibraryPage::Library {
            return crate::brush_library::toggle_search(ctx, view);
        }
        let open = !ctx.state().brush_settings.search_open;
        ctx.state_mut().brush_settings.search_open = open;
        if open {
            let mut upd = if view.naming {
                Update::intent(AppIntent::from(brush(BrushSettingsAction::CancelRename)))
            } else {
                Update::consumed()
            };
            if let Some(search) = OverlayPart::Form(self::part(BrushItem::Search, FormTarget::Field)).node() {
                upd = upd.with_focus(search);
            }
            return upd.with_rebuild().with_ime_changed();
        }
        if let Some(search) = OverlayPart::Form(self::part(BrushItem::Search, FormTarget::Field)).node() {
            let _ = ctx.state_mut().brush_settings.form.set_text(search, "");
        }
        let mut upd = if !view.query.is_empty() {
            Update::intent(AppIntent::from(brush(BrushSettingsAction::Search { query: String::new() })))
        } else {
            Update::consumed()
        };
        if let Some(node) = node {
            upd = upd.with_focus(node);
        }
        return upd.with_rebuild().with_ime_changed();
    }
    if matches!(part.item, DialogItem::Brush(BrushItem::Sections)) {
        ctx.state_mut().brush_settings.search_open = false;
    }
    if part.target == FormTarget::Reset {
        ctx.state_mut().brush_settings.form.discard_slider_value(&part.item);
    } else if matches!(part.item, DialogItem::Brush(BrushItem::ResetAll | BrushItem::Undo | BrushItem::Redo)) {
        ctx.state_mut().brush_settings.form.discard_all_sliders();
    }
    let update = match activate(&snap, view, part) {
        Some(Activation::Action(action)) => Update::intent(AppIntent::from(action)),
        Some(Activation::Sequence(actions)) => actions.into_iter().fold(Update::consumed(), |mut update, action| {
            update.push_intent(AppIntent::from(action));
            update
        }),
        Some(Activation::Menu(model)) => {
            let anchor = ctx.rect_of(hit).unwrap_or_default();
            let key = match part.item {
                DialogItem::Brush(brush_item) => AppPopupKey::BrushSettings { item: brush_item, preset: view.preset },
                other => AppPopupKey::Dialog(other),
            };
            Update::intent(MenuSource::Frozen(key, std::sync::Arc::new(model)).open(anchor, Some((hit.mount, node))))
        }
        Some(Activation::Effect(effect)) => Update::consumed().with_effect(effect),
        Some(Activation::MenuAfter(..) | Activation::Copy { .. }) | None => Update::consumed(),
    };
    match node { Some(node) => update.with_focus(node), None => update }
}

fn find_form_hit(ctx: &CapyEventCtx<'_>, node: accesskit::NodeId) -> Option<(FormPart<DialogItem>, LocalHit)> {
    ctx.hits().iter().find_map(|(_, hit)| ctx.parts().with_overlay(*hit, |part| match part {
        OverlayPart::Form(form) if part.node() == Some(node) => Some((*form, *hit)),
        _ => None,
    }).flatten())
}

pub(crate) fn click(ctx: &mut CapyEventCtx<'_>, node: accesskit::NodeId) -> Option<Update<AppIntent>> {
    let (part, hit) = find_form_hit(ctx, node)?;
    Some(part_update(ctx, part, hit))
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    let down = ev.phase == PointerPhase::Down;
    let update = handle_pointer(ctx, hit, ev, down);
    if down && hit.is_some() {
        let mut focused = Update::intent(AppIntent::from(brush(BrushSettingsAction::Focus { focused: true })));
        focused.merge(update);
        return focused;
    }
    update
}

fn handle_pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent, down: bool) -> Update<AppIntent> {
    if let Some(h) = hit && let Some(upd) = crate::phone::overlay_footer_pointer_update(ctx, h, ev) {
        return upd;
    }
    let pressed = hit.filter(|_| down)
        .and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten());
    if ctx.layout().resolved.as_ref().is_some_and(|r| r.phone.is_some()) {
        let on_grip = pressed.is_some_and(|part| part.item == item(BrushItem::Grip));
        let layout = ctx.layout_arc();
        if let Some(upd) = crate::phone::handle_sheet_grip_pointer(ctx.state_mut(), &layout, ev, on_grip, false) {
            return upd;
        }
    }
    let viewport = ctx.layout().viewport;
    let scale = ctx.layout().scale;
    let grip = pressed.filter(|part| part.item == item(BrushItem::Grip))
        .and_then(|_| view(ctx.snapshot()).filter(|v| !v.anchored).map(|v| [v.bounds.x, v.bounds.y]));
    let state = ctx.state_mut();
    if let Some(step) = ctk::DirectDrag::track_slot(&mut state.brush_settings.drag, || grip.map(|a| ((), a)), ev, || state.shell.next_action_seq()) {
        let phase = match step { ctk::DirectStep::Down => ContactPhase::Down, ctk::DirectStep::Move => ContactPhase::Move, ctk::DirectStep::Up(_) => ContactPhase::Up, ctk::DirectStep::Cancel => ContactPhase::Cancel };
        let update = Update::intent(AppIntent::from(brush(BrushSettingsAction::Drag { phase, position: ev.pos, viewport }))).with_rebuild();
        return match step { ctk::DirectStep::Down => update.with_capture(), ctk::DirectStep::Move => update, _ => update.with_release() };
    }
    if library_takes_input(ctx) {
        if down && let Some((part, hit)) = pressed.zip(hit)
            && matches!(
                part.item,
                DialogItem::Brush(
                    BrushItem::SearchToggle
                        | BrushItem::Add
                        | BrushItem::Close
                )
            )
        {
            return part_update(ctx, part, hit);
        }
        return crate::brush_library::pointer(ctx, hit, ev);
    }
    let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
    let numeric_press = pressed.zip(hit).filter(|(part, _)| matches!(part.target, FormTarget::Readout | FormTarget::Label))
        .and_then(|(part, hit)| {
            let rect = ctx.rect_of(hit)?;
            let snap = ctx.snapshot()?;
            numeric_target(view(Some(snap))?, &ctx.state().brush_settings.form, part, rect, font_size, scale)
        });
    if let Some(upd) = ctx.state_mut().brush_settings.numeric.pointer(ev, scale, || numeric_press) {
        return apply_numeric(ctx, upd);
    }
    let mut blur_update = Update::ignored();
    if down && let Some(blur) = ctx.state_mut().brush_settings.numeric.handle_focus_lost() {
        blur_update = apply_numeric(ctx, blur);
    }
    let press = pressed.zip(hit).and_then(|(part, hit)| {
        let slider = match part.item { DialogItem::Brush(brush_item) => slider(view(ctx.snapshot())?, brush_item), _ => None };
        Some((part, ctx.rect_of(hit)?, slider.map(|(numeric, value)| (numeric.clone(), value))))
    });
    let matched_down = match down.then(|| match &press {
        Some((FormPart { item: DialogItem::Brush(bi), target: FormTarget::Slider }, _, Some(_))) =>
            setting_id(*bi).map(|id| UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Down, value: None, gesture_id: 0 }),
        Some((FormPart { item: DialogItem::Brush(bi), target: FormTarget::Surface }, _, _)) if !ev.source.is_secondary() && !(ev.is_double_click() && ev.double_click_first().is_some()) =>
            view(ctx.snapshot()).and_then(|v| curve_of(v, *bi)).map(|(t, _)| UiAction::CurveEditor { target: t.clone(), action: CurveEditorAction::Contact { epoch: 0, phase: ContactPhase::Down, point: [0.0; 2], extent: [0.0; 2], pick_radius: None, contact: None } }),
        _ => None,
    }).flatten().map(|ui| crate::panels::match_contact_down(ControlSurface::BrushSettings, ctx.snapshot().map(|s| &s.controls), ctx.state().snapshot.as_deref().map(|s| &s.controls), None, &ui)) {
        Some(None) => { blur_update.merge(Update::consumed().with_rebuild()); return blur_update; }
        other => other.flatten(),
    };
    let surface_focus = pressed.filter(|part| part.target == FormTarget::Surface)
        .and_then(|part| OverlayPart::Form(part).node());
    let focused = ctx.focused();
    let state = ctx.state_mut();
    let (form, shell) = (&mut state.brush_settings.form, &mut state.shell);
    let field = form.input(press.as_ref().map(|(part, rect, slider)| FormPress { part: *part, rect: *rect,
        slider: slider.as_ref().map(|(numeric, value)| (numeric, *value)), reorder: None }), ev, focused, || shell.next_action_seq());
    let mut update = form_update_with(ctx, field, matched_down);
    if let Some(node) = surface_focus {
        update = update.with_focus(node);
    }
    if update.consumed || !down {
        blur_update.merge(update);
        return blur_update;
    }
    update.merge(match (pressed, hit) {
        (Some(part), Some(hit)) if !matches!(part.target, FormTarget::Field | FormTarget::Readout | FormTarget::Row | FormTarget::Reason | FormTarget::Label) => part_update(ctx, part, hit),
        _ => Update::consumed(),
    });
    blur_update.merge(update);
    blur_update
}

pub(crate) fn secondary(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, rect: Rect, pos: Option<[f32; 2]>, press: Option<ctk::PressId>) -> Update<AppIntent> {
    if view(ctx.snapshot()).is_some_and(|v| v.page == LibraryPage::Library) {
        return crate::brush_library::secondary(ctx, hit, rect, pos, press);
    }
    let part = hit.and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten());
    let (Some(snap), Some(hit), Some(part)) = (ctx.snapshot(), hit, part) else { return Update::consumed() };
    let Some(view) = snap.brush_settings.as_deref() else { return Update::consumed() };
    let DialogItem::Brush(brush_item) = part.item else { return Update::consumed() };
    if let Some((target, curve)) = curve_of(view, brush_item).filter(|_| part.target == FormTarget::Surface) {
        let point = pos.unwrap_or([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]);
        let remove = curve_remove(rect, curve.controls.inset, curve.controls.epoch, point, None, None, Some(layer_ui::CURVE_PICK_RADIUS_PRECISE));
        let mut update = Update::intent(AppIntent::from(scope_brush_action(snap, UiAction::CurveEditor { target: target.clone(), action: remove }, true)));
        if let Some(node) = OverlayPart::Form(part).node() {
            update = update.with_focus(node);
        }
        return update;
    }
    match row_menu(view, brush_item).filter(|_| pos.is_some() || part.target != FormTarget::Reason) {
        Some(model) => Update::intent(MenuSource::Frozen(AppPopupKey::BrushSettings { item: brush_item, preset: view.preset }, std::sync::Arc::new(scope_brush_menu(snap, model)))
            .open(rect, Some((hit.mount, None)))),
        None if pos.is_none() => Update::ignored(),
        None => Update::consumed(),
    }
}

pub(crate) fn scroll(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, scroll: &ScrollInput) -> Update<AppIntent> {
    let Some(hit) = hit else { return Update::ignored() };
    let part = ctx.parts().with_overlay(hit, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten();
    let Some(FormPart { item: DialogItem::Brush(brush_item), target: FormTarget::Readout }) = part else {
        return Update::ignored();
    };
    let Some((numeric, shown)) = view(ctx.snapshot()).and_then(|view| slider(view, brush_item)) else {
        return Update::ignored();
    };
    let numeric = numeric.clone();
    let live = ctx.state().snapshot.clone().or_else(|| ctx.snapshot_arc());
    let bs = &mut ctx.state_mut().brush_settings;
    let stale = crate::panels::FocusedNumberTarget::take_stale_wheel(&mut bs.numeric_edit_target, bs.numeric.editing_id(), live.as_deref(), |k| {
        setting_id(*k).map(|s| UiAction::SetToolSetting { id: s.into(), value: 0.0 })
    });
    if let Some(k) = stale { bs.form.discard_slider_value(&item(k)); }
    let current = bs.form.slider_value(item(brush_item), shown);
    match bs.numeric.handle_wheel(brush_item, scroll.delta[1], scroll.modifiers, current, &NumericControlPolicy(numeric), stale.is_some()) {
        Some(upd) => apply_numeric(ctx, upd),
        None => Update::ignored(),
    }
}

fn can_type_to_search(view: &BrushSettingsView, focused: Option<accesskit::NodeId>) -> bool {
    focused.is_none()
        || focused == Some(FloatingPanelId::BrushSettings.node())
        || focused == OverlayPart::Form(part(BrushItem::SearchToggle, FormTarget::Activate)).node()
        || (0..view.sections.len()).any(|index| {
            OverlayPart::Form(part(BrushItem::Sections, FormTarget::Option(index))).node() == focused
        })
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &ctk::KeyPress) -> Update<AppIntent> {
    if library_takes_input(ctx) {
        return crate::brush_library::key(ctx, key);
    }
    if key.keysym == ctk::text_edit::KEYSYM_ESCAPE
        && (ctx.state().brush_settings.form.has_contact()
            || ctx.state().brush_settings.form.has_slider_drag()
            || ctx.state().brush_settings.numeric.has_active_drag()
            || ctx.state().brush_settings.drag.as_ref().is_some_and(ctk::DirectDrag::is_held))
    {
        return Update::ignored();
    }
    let focused = ctx.focused();
    let text_field = ctx.state().brush_settings.form.focused(focused);
    let composing = text_field.is_some_and(|field| field.is_composing())
        || ctx.state().brush_settings.numeric.editor().is_some_and(|field| field.is_composing());
    if !composing && crate::brush_library::is_back_shortcut(key)
        && view(ctx.snapshot()).is_some_and(|v| v.can_back)
    {
        return Update::intent(AppIntent::from(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }));
    }
    let editing_text = text_field.is_some() || ctx.state().brush_settings.numeric.is_editing();
    let plain_text_key = editing_text && !key.modifiers.chorded() && !key.utf8.is_empty();
    if !composing && !plain_text_key && ctx.snapshot().is_some_and(|snap| crate::command_shortcut(snap, key, layer_ui::CommandId::EditBrush)) {
        return Update::ignored();
    }
    let scale = ctx.layout().scale;
    let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
    let focused_numeric = focused.and_then(|node| {
        let (form_part, hit) = find_form_hit(ctx, node)?;
        matches!(form_part.target, FormTarget::Readout | FormTarget::Slider).then_some(())?;
        let rect = ctx.rect_of(hit)?;
        let snap = ctx.snapshot()?;
        numeric_target(view(Some(snap))?, &ctx.state().brush_settings.form, form_part, rect, font_size, scale)
    });
    if let Some(upd) = ctx.state_mut().brush_settings.numeric.mounted_key(key, |_| focused_numeric,
        |id| OverlayPart::Form(part(*id, FormTarget::Readout)).node() == focused)
    {
        return apply_numeric(ctx, upd);
    }
    if key.modifiers.primary_chord() && matches!(key.keysym, 0x46 | 0x66)
        && let Some(search) = OverlayPart::Form(part(BrushItem::Search, FormTarget::Field)).node()
        && view(ctx.snapshot()).is_some_and(|view| view.available)
    {
        ctx.state_mut().brush_settings.search_open = true;
        return Update::consumed().with_focus(search).with_rebuild().with_ime_changed();
    }
    let surface_curve = focused.and_then(|node| find_form_hit(ctx, node)).filter(|(part, _)| part.target == FormTarget::Surface)
        .and_then(|(part, _)| match part.item {
            DialogItem::Brush(brush_item) => curve_epoch(ctx.snapshot(), brush_item).map(|(_, epoch)| (part.item, epoch)),
            _ => None,
        });
    if let Some((surface_item, epoch)) = surface_curve {
        if curve_key(epoch, key).is_some() {
            let now = ctx.now_ns();
            let form = ctx.state_mut().brush_settings.form.key(focused, Some(surface_item), key, now);
            return form_update(ctx, form);
        }
        if ctk::dialog_key(key) != ctk::DialogKey::Escape {
            return Update::ignored();
        }
    }
    if ctx.state().brush_settings.form.focused(focused).is_none()
        && !ctx.state().brush_settings.numeric.is_editing()
        && !key.modifiers.chorded()
        && !key.utf8.is_empty() && key.utf8 != " " && key.utf8.chars().all(|c| !c.is_control())
        && let Some(view) = view(ctx.snapshot()).filter(|view| view.available && can_type_to_search(view, focused))
        && let Some(search) = OverlayPart::Form(part(BrushItem::Search, FormTarget::Field)).node()
    {
        let query = format!("{}{}", view.query, key.utf8);
        ctx.state_mut().brush_settings.search_open = true;
        let _ = ctx.state_mut().brush_settings.form.set_text(search, &query);
        return Update::intent(AppIntent::from(brush(BrushSettingsAction::Search { query }))).with_focus(search).with_rebuild().with_ime_changed();
    }
    if ctk::dialog_key(key) == ctk::DialogKey::Swallow && ctx.state().brush_settings.form.focused(focused).is_none() {
        return Update::ignored();
    }
    let now = ctx.now_ns();
    let form = ctx.state_mut().brush_settings.form.key(focused, None, key, now);
    form_update(ctx, form)
}

pub(crate) fn ime(ctx: &mut CapyEventCtx<'_>, ime: &ctk::ImeEvent) -> Update<AppIntent> {
    if view(ctx.snapshot()).is_some_and(|v| v.page == LibraryPage::Library) {
        return crate::brush_library::ime(ctx, ime);
    }
    if let Some(upd) = ctx.state_mut().brush_settings.numeric.handle_ime(ime) {
        return apply_numeric(ctx, upd);
    }
    let focused = ctx.focused();
    match ctx.state_mut().brush_settings.form.ime(focused, ime) {
        Some(form) => form_update(ctx, form),
        None => Update::ignored(),
    }
}

pub(crate) fn focus_lost(ctx: &mut CapyEventCtx<'_>, node: accesskit::NodeId) -> Update<AppIntent> {
    if view(ctx.snapshot()).is_some_and(|v| v.page == LibraryPage::Library) {
        return crate::brush_library::focus_lost(ctx, node);
    }
    if let Some(upd) = ctx.state_mut().brush_settings.numeric.blur_control(|id| OverlayPart::Form(part(*id, FormTarget::Readout)).node() == Some(node)) {
        return apply_numeric(ctx, upd);
    }
    let form = ctx.state_mut().brush_settings.form.blur(node);
    form_update(ctx, form)
}

pub(crate) fn dismiss(state: &mut HostState, generation: Option<u64>) -> bool {
    let dismissed = state.brush_settings.dynamics.dismiss(generation);
    if dismissed {
        state.brush_settings.numeric_edit_target = None;
        let _ = state.brush_settings.numeric.cancel();
    }
    dismissed
}

fn brush_dynamics_steer(setting: &str) -> ctk_scene::SteerKey {
    ctk_scene::SteerKey::hashed(0x44, setting.as_bytes())
}

pub(crate) fn dynamics_surface_entry(
    state: &HostState,
    snap: &UiSnapshot,
    parent: Option<ctk_scene::SurfaceId>,
) -> Option<ctk_scene::SurfaceEntry> {
    let view = snap.brush_settings.as_deref()?;
    if view.page != LibraryPage::Brush || !view.available {
        return None;
    }
    let host = &state.brush_settings;
    let generation = host.dynamics.generation()?;
    let row = view.row(host.dynamics.open_key()?)?;
    host.dynamics_scroll.as_ref()?;
    let mut entry = ctk_scene::SurfaceEntry::new(
        ctk_scene::SurfaceId::popover(generation),
        ctk_scene::SurfacePreset::POPUP_PASS_THROUGH,
    )
    .with_steered_by(ctk_scene::SteerKeys::one(brush_dynamics_steer(row.setting.id)));
    entry.parent = parent;
    Some(entry)
}

fn mount_pen_popover(frame: &CapyCtx<'_>, out: &mut crate::retained::CapyPaintCtx<'_>, parts: &mut ctk::PartTable<OverlayPart>, mount: ctk::MountId,
    parent: accesskit::NodeId, theme: &layer_ui_kit::CapyTheme, view: &BrushSettingsView) -> Option<Rect> {
    use layer_ui_kit::components::controls::ToolNumberStyle;
    use layer_ui_kit::components::number_row::{NumberRow, NumberRowLayout, NumberRowMode, PenDynamicsPopover, resolve_slider_fill_and_text, zero_fill};
    let state = frame.state();
    let host = &state.brush_settings;
    let snap = frame.frame().snapshot?;
    let entry = dynamics_surface_entry(state, snap, None)?;
    let row = view.row(host.dynamics.open_key()?)?;
    let scroll = host.dynamics_scroll.as_ref()?;
    let title = if row.only_opens { row.setting.label.trim_end_matches('…').trim_end().into() } else { view_text(frame, layer_ui::MessageId::BRUSH_SETTINGS_PEN_DYNAMICS)? };
    let sub_title = if row.only_opens { &row.setting.details.description } else { &row.setting.label };
    let loc = &snap.settings.localization;
    let more = (!row.pen.is_empty() && !row.setting.details.dynamics.is_empty()).then(|| {
        let count = |message, count: usize| {
            let mut args = layer_ui::FluentArgs::new();
            args.set("count", count);
            loc.format(message, &args)
        };
        let set = row.pen.iter().filter(|part| part.in_use()).count();
        if host.dynamics_more {
            (loc.text(layer_ui::MessageId::BRUSH_SETTINGS_FEWER).to_string(), String::new())
        } else {
            (count(layer_ui::MessageId::BRUSH_SETTINGS_MORE, row.pen.iter().filter(|part| part.is_setting()).count()),
                if set > 0 { count(layer_ui::MessageId::BRUSH_SETTINGS_FOLDED_SET, set) } else { String::new() })
        }
    });
    let mut parts_form = Form { blocks: Vec::new() };
    if let Some((label, set)) = &more {
        parts_form.blocks.push(FormBlock::More { id: item(BrushItem::PenMore), label, set, open: host.dynamics_more, tooltip: "" });
    }
    if more.is_none() || host.dynamics_more {
        for part in &row.pen { push_pen_part(host, part, &mut parts_form.blocks); }
    }
    let indent = layer_ui_kit::components::form::brush_column_indent(theme);
    let viewport = Rect::from_size(frame.frame().viewport);
    let parts_height = parts_form.height(out, theme, PenDynamicsPopover::line_width(theme, viewport, true) + indent, FormStyle::BrushColumn);
    let link = (!row.only_opens).then(|| match curve_response(state, Some(view)) {
        Some(response) => {
            let mut args = layer_ui::FluentArgs::new();
            args.set("input", response.name.to_string());
            loc.format(layer_ui::MessageId::BRUSH_SETTINGS_PEN_EDIT_CURVE, &args)
        }
        None => loc.text(layer_ui::MessageId::BRUSH_SETTINGS_PEN_OPEN_PAGE).to_string(),
    });
    let scope = out.begin_overlay();
    let focus = out.replace_focus_kind(ctk::FocusScopeKind::Popover);
    let popup_rect = out.in_popup(entry, |out| {
        let popup = PenDynamicsPopover::paint(out, theme, host.dynamics_anchor.translate(0.0, -host.form.scroll().presented_offset_y()), viewport, (&title, sub_title), &row.setting, Some((link.as_deref(), parts_height)));
        let scroll_part = OverlayPart::DialogBody(OverlayScroll::PenDynamics.key());
        let scroll_hit = parts.register_hit(mount, scroll_part.part_key(), scroll_part);
        let mut bind = |part: FormPart<DialogItem>, _: &str| {
            let overlay = OverlayPart::Form(part);
            let node = overlay.node().expect("form parts have nodes");
            (parts.register_hit(mount, overlay.part_key(), overlay), node)
        };
        let state_of = |out: &mut crate::retained::CapyPaintCtx<'_>, hit: LocalHit, node| out.interaction_for_owned(&ComponentKey::BrushSettings, &hit, Some(node));
        let (surface, _) = bind(part(BrushItem::PenPopover, FormTarget::Activate), "");
        out.hit_popup_outline(popup.outline, surface);
        let area = crate::brush_library::scroll_area(frame, OverlayScroll::PenDynamics, popup.rows, popup.rows_height);
        let mut thumb = |out: &mut crate::retained::CapyPaintCtx<'_>, part: FormPart<DialogItem>, track, fill| out.slider_thumb(&state.allocator, PropertyTarget::FormSlider(ctk::hash_key(part)), track, false, fill);
        scroll.paint(out, theme, area, scroll_hit, |out, _| {
            popup.paint_labels(out, theme, &row.setting);
            for (index, dynamic) in row.setting.details.dynamics.iter().enumerate() {
                let rect = popup.row(&theme.metrics, index);
                let brush_item = BrushItem::Dynamic(dynamic.setting.id);
                let id = item(brush_item);
                let (slider_hit, slider_node) = bind(part(brush_item, FormTarget::Slider), "");
                let (readout_hit, readout_node) = bind(part(brush_item, FormTarget::Readout), "");
                let (slider_state, readout_state) = (state_of(out, slider_hit, slider_node), state_of(out, readout_hit, readout_node));
                let value = host.form.slider_value(id, dynamic.setting.value);
                let (fill, readout) = resolve_slider_fill_and_text(&dynamic.setting.numeric, value);
                let editor = host.numeric.editing_field(&brush_item);
                let layout = NumberRowLayout::for_control(out, theme, ToolNumberStyle::Inline, rect, &dynamic.setting.numeric, ("", editor.is_none().then_some(readout.as_str())), slider_state);
                let track = layout.track_rect.unwrap_or(layout.hit_rect);
                let thumb_transform = thumb(out, part(brush_item, FormTarget::Slider), track, fill);
                NumberRow {
                    layout, label: "", readout: &readout,
                    mode: NumberRowMode::Slider { fill, zero: zero_fill(&dynamic.setting.numeric), thumb_transform },
                    slider: layer_ui_kit::CapySlider::Labeled,
                    row_state: slider_state, readout_state,
                    editor: editor.map(|(field, _)| field), invalid: editor.is_some_and(|(_, bad)| bad),
                }.paint(out, theme);
                MountedNumericControl {
                    slider: Some((slider_hit, slider_node, layout.hit_rect, true)),
                    readout: Some((readout_hit, readout_node)),
                    readout_drags_track: false,
                    parent,
                    author: "",
                    label: &dynamic.setting.label,
                    editable: true,
                    numeric: &dynamic.setting.numeric,
                    value,
                    layout,
                    editor,
                    enabled: true,
                    loc,
                }.mount(out, ComponentKey::BrushSettings, popup.rows, |_, _, _| {});
            }
            let area = Rect { x: popup.parts.x - indent, width: popup.parts.width + indent, ..popup.parts };
            parts_form.paint(out, theme, area, FormStyle::BrushColumn, &mut FormBinding {
                owner: ComponentKey::BrushSettings,
                parent,
                clip: popup.rows,
                bind: &mut bind,
                thumb: &mut thumb,
                rows: None,
                strip: None,
                loc,
                missing_images: None,
                top_fade: false,
            });
        });
        if let Some(link) = &link {
            let (link_hit, link_node) = bind(part(BrushItem::PenCurveLink, FormTarget::Activate), "");
            let link_state = state_of(out, link_hit, link_node);
            popup.mount_link(out, theme, link, (link_hit, link_node, link_state), (ComponentKey::BrushSettings, parent, popup.outline.rect));
        }
        popup.outline.rect
    });
    out.stamp_owner(ComponentKey::BrushSettings);
    out.replace_focus_kind(focus);
    out.end_overlay(scope);
    Some(popup_rect)
}

fn view_text(frame: &CapyCtx<'_>, message: layer_ui::MessageId) -> Option<std::sync::Arc<str>> {
    Some(frame.frame().snapshot?.settings.localization.text(message))
}

fn numeric_part(ctx: &CapyEventCtx<'_>, target: accesskit::NodeId) -> Option<(BrushItem, layer_ui::NumericControl, f32)> {
    let (form, _) = find_form_hit(ctx, target)?;
    matches!(form.target, FormTarget::Readout | FormTarget::Slider).then_some(())?;
    let DialogItem::Brush(brush_item) = form.item else { return None };
    let (numeric, current) = slider(view(ctx.snapshot())?, brush_item)?;
    let live = ctx.state().brush_settings.form.slider_value(form.item, current);
    Some((brush_item, numeric.clone(), live))
}

fn is_live(ctx: &CapyEventCtx<'_>) -> bool {
    let Some(mount) = ctx.state().brush_settings.mount.get() else { return false };
    ctx.hits().find_rect(|hit| hit.mount == mount).is_some()
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if !is_live(ctx) {
        return None;
    }
    if view(ctx.snapshot()).is_some_and(|v| v.page == LibraryPage::Library) {
        if let Some(upd) = crate::brush_library::accessibility_action(ctx, req) {
            return Some(upd);
        }
        if req.action == Action::Click {
            return click(ctx, req.target_node);
        }
        return None;
    }
    match req.action {
        Action::Increment | Action::Decrement => {
            let (amount, numeric, current) = numeric_part(ctx, req.target_node)?;
            let delta = if req.action == Action::Increment { 1.0 } else { -1.0 };
            let next = NumericControlPolicy(numeric).step(f64::from(current), delta, false) as f32;
            return set_value(ctx, amount, next);
        }
        Action::SetValue => match req.data.as_ref() {
            Some(ActionData::NumericValue(value)) => {
                let (amount, numeric, _) = numeric_part(ctx, req.target_node)?;
                let clamped = value.clamp(numeric.min, numeric.max) as f32;
                return set_value(ctx, amount, clamped);
            }
            Some(ActionData::Value(value)) => {
                if let Some(form) = ctx.state_mut().brush_settings.form.set_text(req.target_node, value) {
                    return Some(form_update(ctx, form));
                }
                let (amount, numeric, _) = numeric_part(ctx, req.target_node)?;
                let parsed = NumericControlPolicy(numeric).parse(value)? as f32;
                return set_value(ctx, amount, parsed);
            }
            _ => {}
        },
        Action::Click => return click(ctx, req.target_node),
        _ => {}
    }
    None
}
