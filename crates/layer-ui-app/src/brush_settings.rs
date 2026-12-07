use accesskit::{Action, ActionData, ActionRequest};
use ctk::{LocalHit, PointerEvent, PointerPhase, TextFieldEvent, Update};
use ctk_scene::Rect;
use layer_ui::{
    BrushRowMenuItem, BrushSettingRow, BrushSettingsAction, BrushSettingsChoice, BrushSettingsSection, BrushSettingsView, ContactPhase, CurveEditorAction,
    ContextMenu, ContextMenuItem, PenInput, ToolOption, ToolbarContext, UiAction, UiSnapshot,
};
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormEvent, FormHost, FormOption, OptionFace, FormPart, FormPress, FormRow, FormSetting, FormSwatch, FormTarget, FormToggle, FormValue, ToggleInk,
    TileSize,
};
use layer_ui_kit::components::curve::{CurveEditor, curve_form_actions};
use layer_ui_kit::components::header::{ids::FloatingPanelId, overlays::{FloatingKind, FloatingPad, FloatingPanel, PageButton, PageButtonKind, PanelFooter, PanelRail, mount_floating_panel}};
use layer_ui_kit::CapyButton;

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
    Grip, Name, Undo, Redo, Menu, Close, Type, Search, Sections, More,
    Setting(&'static str), Choice(&'static str), TipShape, TipImages, TipImport, Textures, TextureImport,
    PenAmount(&'static str), PenAdd(PenInput), PenUnused, Dynamic(&'static str), Color(&'static str), PenPopover, Curve(PenInput),
}

const PEN_POPOVER: &str = "brush-settings-pen-popover";

#[derive(Default)]
pub(crate) struct BrushSettingsHost {
    pub(crate) form: FormHost<DialogItem>,
    pub(crate) pad: Option<u64>,
    dynamics: ctk::Popover<&'static str>,
    dynamics_anchor: Rect,
    dragging: bool,
    curve_points: usize,
}

fn brush(action: BrushSettingsAction) -> UiAction { UiAction::BrushSettings { action } }
fn item(item: BrushItem) -> DialogItem { DialogItem::Brush(item) }
fn part(brush: BrushItem, target: FormTarget) -> FormPart<DialogItem> { FormPart { item: item(brush), target } }

fn entry(label: &str) -> FormEntry<'_> {
    FormEntry { label, detail: "", icon: None, swatch: None, image: None, mask: false, selected: false, enabled: true, marked: false, warning: false }
}

fn menu(title: &str, items: impl IntoIterator<Item = (String, bool, bool, UiAction)>) -> Activation {
    let items = items.into_iter().map(|(label, selected, enabled, action)| ContextMenuItem { enabled, ..ContextMenuItem::command(label, action).radio(selected) })
        .collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

fn choice_items(option: &ToolOption) -> &[layer_ui::ToolSetItem] {
    match option {
        ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items,
        _ => &[],
    }
}

fn choice_label(option: &ToolOption) -> &str {
    match option {
        ToolOption::Choice { label, .. } => label,
        ToolOption::Checklist { items, .. } => items.first().map_or("", |item| &item.label),
        _ => "",
    }
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool { ctx.frame().snapshot.is_some_and(|snap| snap.brush_settings.is_some()) }

fn view(snap: Option<&UiSnapshot>) -> Option<&BrushSettingsView> { snap?.brush_settings.as_deref() }

fn shows(view: &BrushSettingsView, section: BrushSettingsSection) -> bool {
    view.query.is_empty() && view.shown.iter().any(|group| group.section == section)
}

fn field_values(view: &BrushSettingsView) -> Vec<(DialogItem, FormValue<'_>)> {
    let mut values = vec![(item(BrushItem::Search), FormValue::Search(&view.query))];
    if view.naming { values.push((item(BrushItem::Name), FormValue::Text(&view.title))); }
    values
}

pub(crate) fn naming_node(snap: Option<&UiSnapshot>) -> Option<accesskit::NodeId> {
    view(snap).filter(|view| view.naming).and_then(|_| OverlayPart::Form(part(BrushItem::Name, FormTarget::Field)).node())
}

pub(crate) fn sync(state: &mut HostState, snap: Option<&UiSnapshot>, focused: Option<accesskit::NodeId>, font_size: f32) {
    let values = view(snap).map(field_values).unwrap_or_default();
    let page = view(snap).map_or(0, |view| ctk::hash_key(("brush-settings", view.preset, std::mem::discriminant(&view.section), view.query.is_empty())));
    let form = &mut state.brush_settings.form;
    form.sync((page, 0), values, focused, font_size);
    form.acknowledge(snap.map_or(0, |snap| snap.acked_action_seq));
}

fn slider_row<'a>(form: &FormHost<DialogItem>, id: DialogItem, setting: &'a layer_ui::ToolSetting, reset: Option<&'a str>,
    toggles: Vec<FormToggle<'a>>) -> FormBlock<'a, DialogItem> {
    FormBlock::Setting(FormSetting {
        row: FormRow { id, label: &setting.label, description: "", enabled: true,
            control: FormControl::Slider { numeric: &setting.numeric, value: form.slider_value(id, setting.value) } },
        reset, toggles,
    })
}

fn setting_rows<'a>(host: &BrushSettingsHost, row: &'a BrushSettingRow) -> Vec<FormBlock<'a, DialogItem>> {
    let details = &row.setting.details;
    let expanded = host.dynamics.open_key() == Some(row.setting.id);
    let pen = (!details.dynamics.is_empty()).then(|| FormToggle {
        icon: details.inputs.first().map_or("layer-pen-symbolic", |input| input.icon()), label: &details.pen_tooltip,
        on: Some(expanded || !details.inputs.is_empty()), enabled: true, ink: ToggleInk::Input,
    });
    let shown = row.in_tool_panel.unwrap_or(true);
    let eye = FormToggle { icon: if shown { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" }, label: &row.panel_tooltip,
        on: Some(shown), enabled: row.in_tool_panel.is_some(), ink: ToggleInk::Eye };
    vec![slider_row(&host.form, item(BrushItem::Setting(row.setting.id)), &row.setting, row.changed.then_some(&*row.default_tooltip),
        pen.into_iter().chain([eye]).collect())]
}

fn pen_toggle(view: &BrushSettingsView, part: FormPart<DialogItem>) -> Option<&'static str> {
    match (part.item, part.target) {
        (DialogItem::Brush(BrushItem::Setting(id)), FormTarget::Toggle(0)) => view.row(id).filter(|row| !row.setting.details.dynamics.is_empty()).map(|_| id),
        _ => None,
    }
}

fn choice_row(choice: &BrushSettingsChoice) -> Option<FormBlock<'_, DialogItem>> {
    let id = choice.id()?;
    let control = match &choice.option {
        ToolOption::Checklist { items, .. } => FormControl::Switch(items.first().is_some_and(|item| item.selected)),
        option => FormControl::Menu(choice_items(option).iter().find(|item| item.selected).map_or("", |item| &item.label)),
    };
    Some(FormBlock::Setting(FormSetting {
        row: FormRow { id: item(BrushItem::Choice(id)), label: choice_label(&choice.option), description: "", control, enabled: true },
        reset: choice.changed.then_some(&*choice.default_tooltip),
        toggles: Vec::new(),
    }))
}

fn header_kind(view: &BrushSettingsView) -> Option<FloatingKind<'_, DialogItem>> {
    let kind = view.brush_type.as_ref().filter(|_| !(view.narrow || view.phone))?;
    Some(FloatingKind {
        label: &kind.label, value: kind.options.iter().find(|option| option.selected).map_or("", |option| &option.label),
        menu: part(BrushItem::Type, FormTarget::Activate), reset: kind.changed.then(|| (part(BrushItem::Type, FormTarget::Reset), &*kind.default_tooltip)),
    })
}

fn rail<'a>(view: &'a BrushSettingsView, field: Option<&'a ctk::TextField>, search: &'a str) -> Form<'a, DialogItem> {
    let mut blocks = Vec::new();
    if let Some(kind) = view.brush_type.as_ref().filter(|_| view.narrow || view.phone) {
        let current = kind.options.iter().find(|option| option.selected).map_or("", |option| &option.label);
        blocks.push(FormBlock::Quiet {
            row: FormRow { id: item(BrushItem::Type), label: &kind.label, description: "", control: FormControl::Menu(current), enabled: true },
            reset: kind.changed.then_some(&*kind.default_tooltip),
        });
    }
    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::Search), label: "", description: "", enabled: true,
        control: FormControl::Field { field, placeholder: search, unit: "", steps: false } }));
    let entries = view.sections.iter().map(|group| FormEntry {
        selected: view.query.is_empty() && group.section == view.section, marked: group.changed, ..entry(&group.label)
    }).collect();
    let id = item(BrushItem::Sections);
    blocks.push(if view.narrow || view.phone { FormBlock::Strip { id, entries } } else { FormBlock::List { id, entries } });
    Form { blocks }
}

fn body<'a>(view: &'a BrushSettingsView, host: &BrushSettingsHost) -> Form<'a, DialogItem> {
    let form = &host.form;
    let mut blocks = Vec::new();
    for group in &view.shown {
        blocks.push(FormBlock::Heading(&group.label));
        let (head, tail) = group.rows.split_at((group.leading_rows as usize).min(group.rows.len()));
        blocks.extend(head.iter().flat_map(|row| setting_rows(host, row)));
        if group.section == BrushSettingsSection::Tip && shows(view, BrushSettingsSection::Tip) && let Some(tip) = &view.tip_well {
            let shapes = tip.shape_options.iter().map(|option| FormOption { label: &option.label, face: OptionFace::Label, selected: option.selected }).collect();
            blocks.push(FormBlock::Setting(FormSetting {
                row: FormRow { id: item(BrushItem::TipShape), label: &tip.shape_label, description: "", control: FormControl::Options(shapes), enabled: true },
                reset: tip.shape_changed.then_some(&*tip.shape_default_tooltip), toggles: Vec::new(),
            }));
            if tip.shape != layer_ui::BrushTipShape::Round {
                blocks.push(FormBlock::Tiles { id: item(BrushItem::TipImages), size: TileSize::Well, entries: tip.tiles.iter().map(|tile| FormEntry {
                    selected: tile.selected, image: host.form.image(crate::TileImage::BrushTip.key(&tile.id)), mask: true, ..entry(&tile.label)
                }).collect() });
                if let Some(import) = &tip.import {
                    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::TipImport), label: "", description: "", control: FormControl::Action(&import.label), enabled: true }));
                }
            }
            blocks.extend(tip.order.as_ref().and_then(choice_row));
        }
        if group.section == BrushSettingsSection::Texture && shows(view, BrushSettingsSection::Texture) && let Some(texture) = &view.texture_well {
            blocks.push(FormBlock::Tiles { id: item(BrushItem::Textures), size: TileSize::Well, entries: texture.tiles.iter().map(|tile| FormEntry {
                selected: tile.selected, image: host.form.image(crate::TileImage::BrushTexture.key(&tile.preview_key)), ..entry(&tile.label)
            }).collect() });
            if let Some(import) = &texture.import {
                blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::TextureImport), label: "", description: "", control: FormControl::Action(&import.label), enabled: true }));
            }
        }
        blocks.extend(group.colors.iter().map(|color| FormBlock::Setting(FormSetting {
            row: FormRow { id: item(BrushItem::Color(color.id)), label: &color.label, description: "", enabled: true,
                control: FormControl::Color(FormSwatch::rgb(color.color, None)) },
            reset: color.changed.then_some(&*color.default_tooltip),
            toggles: Vec::new(),
        })));
        let (toggles, choices): (Vec<_>, Vec<_>) = group.choices.iter().partition(|choice| matches!(choice.option, ToolOption::Checklist { .. }));
        blocks.extend(choices.into_iter().filter_map(choice_row));
        blocks.extend(tail.iter().flat_map(|row| setting_rows(host, row)));
        blocks.extend(toggles.into_iter().filter_map(choice_row));
        if group.section == BrushSettingsSection::Pen && view.query.is_empty() {
            blocks.push(FormBlock::Note(&view.pen.note));
            for input in &view.pen.active {
                blocks.push(FormBlock::Heading(&input.label));
                blocks.push(FormBlock::Curve { id: item(BrushItem::Curve(input.input)), square: false, readouts: None, reset: &input.curve.controls.reset_label,
                    curve: CurveEditor { view: &input.curve, white: None, disabled: false, directions: None } });
                for binding in &input.bindings {
                    let id = item(BrushItem::PenAmount(binding.dynamic_id));
                    blocks.push(FormBlock::Setting(FormSetting {
                        row: FormRow { id, label: &binding.label, description: "", enabled: true,
                            control: FormControl::Slider { numeric: &binding.amount.numeric, value: form.slider_value(id, binding.amount.value) } },
                        reset: None,
                        toggles: vec![FormToggle { icon: "layer-window-close-symbolic", label: &binding.remove_tooltip, on: None, enabled: true, ink: ToggleInk::Input }],
                    }));
                }
                if !input.addable.is_empty() {
                    blocks.push(FormBlock::Row(FormRow { id: item(BrushItem::PenAdd(input.input)), label: "", description: "",
                        control: FormControl::Action(&view.pen.add_setting_label), enabled: true }));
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
    if let Some(more) = &view.more {
        blocks.push(FormBlock::List { id: item(BrushItem::More), entries: vec![FormEntry {
            icon: Some(if more.open { "layer-pan-up-symbolic" } else { "layer-chevron-down-symbolic" }), ..entry(&more.label)
        }] });
    }
    if view.shown.is_empty() { blocks.push(FormBlock::Note(&view.empty_message)); }
    Form { blocks }
}

pub(crate) fn build(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::BrushSettings) else { return };
    let ctx = inputs.current_frame();
    let (frame, state) = (ctx.frame(), ctx.state());
    let Some(snap) = frame.snapshot else { return };
    let Some(view) = snap.brush_settings.as_deref() else { return };
    let loc = &snap.settings.localization;
    let (eyebrow, search, undo, redo, more) = (
        loc.text(layer_ui::MessageId::BRUSH_SETTINGS_TITLE), loc.text(layer_ui::MessageId::BRUSH_SETTINGS_SEARCH),
        loc.text(layer_ui::MessageId::BRUSH_SETTINGS_UNDO), loc.text(layer_ui::MessageId::BRUSH_SETTINGS_REDO),
        loc.text(layer_ui::MessageId::COMMON_MORE),
    );
    let eyebrow = if view.changes_text.is_empty() { eyebrow.to_string() } else { format!("{eyebrow} · {}", view.changes_text) };
    let form = &state.brush_settings.form;
    let tool = |brush: BrushItem, label, icon, enabled| PageButton {
        item: part(brush, FormTarget::Activate), label, icon: Some(icon), kind: PageButtonKind::Text, class: CapyButton::Standard, enabled,
    };
    let close = tool(BrushItem::Close, &*view.close_tooltip, "layer-window-close-symbolic", true);
    let tools = if view.available {
        vec![tool(BrushItem::Undo, &*undo, "layer-undo-symbolic", view.can_undo), tool(BrushItem::Redo, &*redo, "layer-redo-symbolic", view.can_redo),
            tool(BrushItem::Menu, &*more, "layer-more-symbolic", true), close]
    } else {
        vec![close]
    };
    let panel = FloatingPanel {
        bounds: layer_ui_kit::bounds_to_rect(view.bounds), narrow: view.narrow || view.phone, modal: view.dialog.modal, eyebrow: &eyebrow, title: &view.title,
        name: form.field(item(BrushItem::Name)).filter(|_| view.naming).map(|field| (part(BrushItem::Name, FormTarget::Field), field)),
        rename: (view.own && !view.naming).then(|| part(BrushItem::Name, FormTarget::Activate)),
        grip: part(BrushItem::Grip, FormTarget::Activate), tools, kind: view.available.then(|| header_kind(view)).flatten(),
        side: view.available.then(|| PanelRail { width: layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH, form: rail(view, form.field(item(BrushItem::Search)), &search) }),
        form: if view.available { body(view, &state.brush_settings) } else { Form { blocks: Vec::new() } },
        scroll: form.scroll(), strip: Some((form.strip_scroll(), PropertyTarget::Scroll(OverlayScroll::BrushSettingsSections.key()))),
        pool: &state.allocator, scroll_key: PropertyTarget::Scroll(OverlayScroll::BrushSettings.key()), slider_key: PropertyTarget::FormSlider,
        scrollbars: frame.scrollbars,
        pad: view.available.then_some(FloatingPad { texture: state.brush_settings.pad, ink: view.pad_color }),
        id: FloatingPanelId::BrushSettings,
        motion: ctk::DialogMotion { transform: state.allocator.id_for(PropertyTarget::Surface(FloatingPanelId::BrushSettings.node())), present: if view.narrow || view.phone { ctk::Presented::Slide } else { ctk::Presented::Panel }, pull: None },
        page: form.page(state.allocator.id_for(PropertyTarget::DialogPage(FloatingPanelId::BrushSettings.node()))),
        footer: PanelFooter { buttons: Vec::new(), lead: 0 },
    };
    let mut parts = mount_floating_panel::<_, UiAction, _, _>(out, ComponentKey::BrushSettings, mount, &frame.theme, frame.viewport, &panel);
    if let Some(popover) = mount_pen_popover(ctx, out, &mut parts, mount, view) {
        out.set_base_rect(panel.bounds.union(popover), false);
    }
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts)));
}

pub(crate) fn measure(snap: Option<&UiSnapshot>, viewport: [f32; 2], theme: &layer_ui_kit::CapyTheme) -> Option<UiAction> {
    let view = view(snap)?;
    let extent = if view.available {
        [layer_ui::BRUSH_SETTINGS_WIDTH, layer_ui::BRUSH_SETTINGS_HEIGHT]
    } else {
        FloatingPanel::<DialogItem, PropertyTarget>::collapsed_extent(theme, view.bounds.width)
    };
    Some(brush(BrushSettingsAction::Measure { extent, viewport }))
}

pub(crate) fn pad_size(snap: Option<&UiSnapshot>, scale: f32, theme: &layer_ui_kit::CapyTheme) -> Option<UiAction> {
    let view = view(snap).filter(|view| view.available)?;
    let rect = FloatingPanel::<DialogItem, PropertyTarget>::pad_rect(theme, layer_ui_kit::bounds_to_rect(view.bounds));
    let size = [rect.width, rect.height];
    size.iter().all(|v| *v > 0.0).then(|| brush(BrushSettingsAction::PadSize { size, scale }))
}

fn context(snap: &UiSnapshot) -> ToolbarContext { snap.brush.toolbar_context }

fn activate(snap: &UiSnapshot, view: &BrushSettingsView, part: FormPart<DialogItem>) -> Option<Activation> {
    use BrushItem as B;
    use FormTarget as T;
    let DialogItem::Brush(brush_item) = part.item else { return None };
    let action = |action| Some(Activation::Action(brush(action)));
    let ui = |action| Some(Activation::Action(action));
    let edit = |action: &UiAction| ui(UiAction::ToolbarEdit { context: context(snap), action: Box::new(action.clone()) });
    match (brush_item, part.target) {
        (B::Undo, _) => action(BrushSettingsAction::Undo),
        (B::Redo, _) => action(BrushSettingsAction::Redo),
        (B::Close, _) => action(BrushSettingsAction::Close),
        (B::Menu, _) => Some(Activation::Menu(view.menu.clone())),
        (B::Name, T::Activate) => action(BrushSettingsAction::BeginRename),
        (B::Type, T::Reset) => action(BrushSettingsAction::ResetSetting { id: "brush_type".into() }),
        (B::Type, _) => {
            let kind = view.brush_type.as_ref()?;
            Some(menu(&kind.label, kind.options.iter().map(|option| (option.label.to_string(), option.selected, true, option.action.clone()))))
        }
        (B::Sections, T::Option(index)) => action(BrushSettingsAction::Section { section: view.sections.get(index)?.section }),
        (B::More, _) => view.more.as_ref().and_then(|more| action(more.action.clone())),
        (B::Setting(id), T::Reset) => action(BrushSettingsAction::ResetSetting { id: id.into() }),
        (B::Setting(id), T::Toggle(_)) => action(BrushSettingsAction::ShowInToolPanel { setting: id.into() }),
        (B::Choice(id), T::Reset) => ui(UiAction::ResetToolSetting { id: id.into() }),
        (B::Choice(id), _) => {
            let choice = view.choice(id).or_else(|| view.tip_well.as_ref()?.order.as_ref().filter(|order| order.id() == Some(id)))?;
            match &choice.option {
                ToolOption::Checklist { items, .. } => edit(&items.first()?.action),
                option => Some(menu(choice_label(option), choice_items(option).iter().map(|item| (item.label.to_string(), item.selected, item.enabled,
                    UiAction::ToolbarEdit { context: context(snap), action: Box::new(item.action.clone()) })))),
            }
        }
        (B::Color(id), T::Reset) => action(BrushSettingsAction::ResetSetting { id: id.into() }),
        (B::Color(id), _) => ui(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::OpenBrush { id: id.into() } }),
        (B::TipShape, T::Reset) => action(BrushSettingsAction::ResetSetting { id: "tip".into() }),
        (B::TipShape, T::Option(index)) => ui(view.tip_well.as_ref()?.shape_options.get(index)?.action.clone()),
        (B::TipImages, T::Option(index)) => ui(view.tip_well.as_ref()?.tiles.get(index)?.action.clone()),
        (B::TipImport, _) => ui(view.tip_well.as_ref()?.import.as_ref()?.action.clone()),
        (B::Textures, T::Option(index)) => ui(view.texture_well.as_ref()?.tiles.get(index)?.action.clone()),
        (B::TextureImport, _) => ui(view.texture_well.as_ref()?.import.as_ref()?.action.clone()),
        (B::PenAmount(id), T::Toggle(_)) => ui(view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)?.remove.clone()),
        (B::PenAdd(pen), _) => {
            let input = pen_input(view, pen)?;
            Some(menu(&view.pen.add_setting_label, input.addable.iter().map(|add| (add.label.to_string(), false, true, add.action.clone()))))
        }
        (B::PenUnused, T::Option(index)) => ui(view.pen.unused.get(index)?.action.clone()),
        (B::Curve(pen), T::Activate) => ui(UiAction::CurveEditor { target: pen_input(view, pen)?.curve_target.clone(), action: CurveEditorAction::Reset }),
        _ => None,
    }
}

pub(crate) fn tooltip(view: &BrushSettingsView, part: FormPart<DialogItem>, loc: &layer_ui::Localizer) -> Option<String> {
    use BrushItem as B;
    use FormTarget as T;
    use layer_ui::MessageId as M;
    let DialogItem::Brush(brush_item) = part.item else { return None };
    let text: &str = match (brush_item, part.target) {
        (B::Undo, _) => return Some(loc.text(M::BRUSH_SETTINGS_UNDO).to_string()),
        (B::Redo, _) => return Some(loc.text(M::BRUSH_SETTINGS_REDO).to_string()),
        (B::Menu, _) => return Some(loc.text(M::COMMON_MORE).to_string()),
        (B::Close, _) => &view.close_tooltip,
        (B::Name, _) => &view.name_tooltip,
        (B::Type, T::Reset) => &view.brush_type.as_ref()?.default_tooltip,
        (B::Type, _) => &view.brush_type.as_ref()?.description,
        (B::Sections, T::Option(index)) => &view.sections.get(index)?.description,
        (B::More, _) => &view.more.as_ref()?.tooltip,
        (B::Setting(id), T::Reset) => &view.row(id)?.default_tooltip,
        (B::Setting(id), T::Toggle(0)) if pen_toggle(view, part).is_some() => &view.row(id)?.setting.details.pen_tooltip,
        (B::Setting(id), T::Toggle(_)) => &view.row(id)?.panel_tooltip,
        (B::Setting(id), _) => &view.row(id)?.setting.details.description,
        (B::Choice(id), T::Reset) => &view.choice(id)?.default_tooltip,
        (B::Color(id), T::Reset) => &view.sections.iter().flat_map(|group| &group.colors).find(|color| color.id == id)?.default_tooltip,
        (B::Color(id), _) => &view.sections.iter().flat_map(|group| &group.colors).find(|color| color.id == id)?.description,
        (B::Choice(id), _) => &view.choice(id)?.description,
        (B::TipShape, T::Option(index)) => &view.tip_well.as_ref()?.shape_options.get(index)?.tooltip,
        (B::TipShape, _) => &view.tip_well.as_ref()?.shape_description,
        (B::TipImages, _) => &view.tip_well.as_ref()?.images_description,
        (B::Textures, _) => &view.texture_well.as_ref()?.description,
        (B::PenAmount(id), T::Toggle(_)) => &view.pen.active.iter().flat_map(|input| &input.bindings).find(|binding| binding.dynamic_id == id)?.remove_tooltip,
        (B::PenUnused, T::Option(index)) => &view.pen.unused.get(index)?.description,
        (B::PenAdd(pen), _) => &pen_input(view, pen)?.add_tooltip,
        (B::Dynamic(id), _) => &view.sections.iter().flat_map(|group| &group.rows).flat_map(|row| &row.setting.details.dynamics)
            .find(|dynamic| dynamic.setting.id == id)?.setting.details.description,
        _ => return None,
    };
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) fn holds_row_menu(snap: &UiSnapshot, part: FormPart<DialogItem>) -> bool {
    let DialogItem::Brush(BrushItem::Setting(id) | BrushItem::Choice(id)) = part.item else { return false };
    view(Some(snap)).is_some_and(|view| row_menu(view, id).is_some())
}

fn row_menu(view: &BrushSettingsView, id: &str) -> Option<ContextMenu> {
    let items: Vec<_> = view.row(id).map(|row| &row.menu).or_else(|| view.choice(id).map(|choice| &choice.menu))?
        .iter().filter_map(|item| match item {
            BrushRowMenuItem::Action { label, action } => Some(ContextMenuItem::command(label.to_string(), action.clone())),
            BrushRowMenuItem::PenDynamics { .. } => None,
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

fn form_update(ctx: &mut CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>) -> Update<AppIntent> {
    let snap = ctx.state().snapshot.clone();
    let Some(view) = view(snap.as_deref()) else { return update.flat_map(|_| Update::consumed()) };
    let action = |action: Option<UiAction>| action.map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)));
    update.flat_map(|event| match event {
        FormEvent::Slide(DialogItem::Brush(brush_item), _, value) =>
            action(setting_id(brush_item).map(|id| UiAction::SetToolSetting { id: id.into(), value })),
        FormEvent::Text(DialogItem::Brush(BrushItem::Search), TextFieldEvent::Edited(query)) => action(Some(brush(BrushSettingsAction::Search { query }))),
        FormEvent::Text(DialogItem::Brush(BrushItem::Name), TextFieldEvent::Submitted(name) | TextFieldEvent::Blurred(name)) if view.naming =>
            action(Some(brush(BrushSettingsAction::Rename { id: view.preset, name }))),
        FormEvent::Escape(Some((DialogItem::Brush(BrushItem::Name), _))) => action(Some(brush(BrushSettingsAction::CancelRename))),
        FormEvent::Escape(Some((DialogItem::Brush(BrushItem::Search), query))) if !query.is_empty() =>
            action(Some(brush(BrushSettingsAction::Search { query: String::new() }))),
        FormEvent::Escape(_) => action(Some(brush(BrushSettingsAction::Close))),
        FormEvent::Reset(DialogItem::Brush(brush_item)) => match snap.as_deref().and_then(|snap| activate(snap, view, part(brush_item, FormTarget::Reset))) {
            Some(Activation::Action(reset)) => action(Some(reset)),
            _ => Update::consumed(),
        },
        FormEvent::Press(node) => click(ctx, node).unwrap_or_else(Update::consumed),
        FormEvent::Contact { item: DialogItem::Brush(BrushItem::Curve(pen)), .. } | FormEvent::Key { item: DialogItem::Brush(BrushItem::Curve(pen)), .. } => {
            let Some(input) = pen_input(view, pen) else { return Update::consumed() };
            curve_form_actions(&input.curve, &event, &mut ctx.state_mut().brush_settings.curve_points).into_iter().fold(Update::consumed(), |mut update, curve| {
                update.push_intent(AppIntent::from(UiAction::CurveEditor { target: input.curve_target.clone(), action: curve }));
                update
            })
        }
        _ => Update::consumed(),
    })
}

fn pen_input(view: &BrushSettingsView, pen: PenInput) -> Option<&layer_ui::BrushPenInputView> { view.pen.active.iter().find(|input| input.input == pen) }

fn part_update(ctx: &mut CapyEventCtx<'_>, part: FormPart<DialogItem>, hit: LocalHit) -> Update<AppIntent> {
    let node = OverlayPart::Form(part).node();
    if let Some(id) = view(ctx.state().snapshot.as_deref()).and_then(|view| pen_toggle(view, part)) {
        let anchor = ctx.rect_of(hit).unwrap_or_default();
        let host = &mut ctx.state_mut().brush_settings;
        host.dynamics_anchor = anchor.translate(0.0, host.form.scroll().offset_y());
        host.dynamics.toggle(id);
        let update = Update::consumed().with_rebuild();
        return match node { Some(node) => update.with_focus(node), None => update };
    }
    let Some(snap) = ctx.state().snapshot.as_deref() else { return Update::consumed() };
    let Some(view) = snap.brush_settings.as_deref() else { return Update::consumed() };
    let update = match activate(snap, view, part) {
        Some(Activation::Action(action)) => Update::intent(AppIntent::from(action)),
        Some(Activation::Sequence(actions)) => actions.into_iter().fold(Update::consumed(), |mut update, action| {
            update.push_intent(AppIntent::from(action));
            update
        }),
        Some(Activation::Menu(model)) => {
            let anchor = ctx.rect_of(hit).unwrap_or_default();
            Update::intent(MenuSource::Frozen(AppPopupKey::Dialog(part.item), std::sync::Arc::new(model)).open(anchor, Some((hit.mount, node))))
        }
        Some(Activation::Effect(effect)) => Update::consumed().with_effect(effect),
        Some(Activation::MenuAfter(..)) | None => Update::consumed(),
    };
    match node { Some(node) => update.with_focus(node), None => update }
}

fn click(ctx: &mut CapyEventCtx<'_>, node: accesskit::NodeId) -> Option<Update<AppIntent>> {
    let (part, hit) = ctx.hits().iter().find_map(|(_, hit)| ctx.parts().with_overlay(*hit, |part| match part {
        OverlayPart::Form(form) if part.node() == Some(node) => Some((*form, *hit)),
        _ => None,
    }).flatten())?;
    Some(part_update(ctx, part, hit))
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    let mut update = handle_pointer(ctx, hit, ev);
    if ev.phase == PointerPhase::Down && hit.is_some() {
        update.push_intent(AppIntent::from(brush(BrushSettingsAction::Focus { focused: true })));
    }
    update
}

fn handle_pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    let pressed = hit.filter(|_| ev.phase == PointerPhase::Down)
        .and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten());
    let viewport = ctx.layout().viewport;
    if pressed.is_some_and(|part| part.item == item(BrushItem::Grip)) || ctx.state().brush_settings.dragging {
        let phase = match ev.phase {
            PointerPhase::Down => ContactPhase::Down,
            PointerPhase::Move => ContactPhase::Move,
            PointerPhase::Up => ContactPhase::Up,
            PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
        };
        let host = &mut ctx.state_mut().brush_settings;
        host.dragging = matches!(phase, ContactPhase::Down | ContactPhase::Move);
        let update = Update::intent(AppIntent::from(brush(BrushSettingsAction::Drag { phase, position: ev.pos, viewport })));
        return match phase { ContactPhase::Down => update.with_capture(), ContactPhase::Move => update, _ => update.with_release() };
    }
    let press = pressed.zip(hit).and_then(|(part, hit)| {
        let slider = match part.item { DialogItem::Brush(brush_item) => slider(view(ctx.state().snapshot.as_deref())?, brush_item), _ => None };
        Some((part, ctx.rect_of(hit)?, slider.map(|(numeric, value)| (numeric.clone(), value))))
    });
    let focused = ctx.focused();
    let state = ctx.state_mut();
    let (form, shell) = (&mut state.brush_settings.form, &mut state.shell);
    let field = form.input(press.as_ref().map(|(part, rect, slider)| FormPress { part: *part, rect: *rect,
        slider: slider.as_ref().map(|(numeric, value)| (numeric, *value)), reorder: None }), ev, focused, || shell.next_action_seq());
    let mut update = form_update(ctx, field);
    if update.consumed || ev.phase != PointerPhase::Down { return update; }
    update.merge(match (pressed, hit) {
        (Some(part), Some(hit)) if part.target != FormTarget::Field => part_update(ctx, part, hit),
        _ => Update::consumed(),
    });
    update
}

pub(crate) fn secondary(ctx: &CapyEventCtx<'_>, hit: Option<LocalHit>, rect: Rect) -> Update<AppIntent> {
    let part = hit.and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten());
    let id = match part.map(|part| part.item) {
        Some(DialogItem::Brush(BrushItem::Setting(id) | BrushItem::Choice(id))) => id,
        _ => return Update::consumed(),
    };
    let (Some(view), Some(hit)) = (view(ctx.state().snapshot.as_deref()), hit) else { return Update::consumed() };
    match row_menu(view, id) {
        Some(model) => Update::intent(MenuSource::Frozen(AppPopupKey::Dialog(item(BrushItem::Setting(id))), std::sync::Arc::new(model))
            .open(rect, Some((hit.mount, None)))),
        None => Update::consumed(),
    }
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &ctk::KeyPress) -> Update<AppIntent> {
    let focused = ctx.focused();
    if key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo && matches!(key.keysym, 0x46 | 0x66)
        && let Some(search) = OverlayPart::Form(part(BrushItem::Search, FormTarget::Field)).node()
        && view(ctx.state().snapshot.as_deref()).is_some_and(|view| view.available)
    {
        return Update::consumed().with_focus(search);
    }
    let surface = view(ctx.state().snapshot.as_deref()).and_then(|view| view.pen.active.iter().map(|input| item(BrushItem::Curve(input.input)))
        .find(|curve| focused.is_some() && OverlayPart::Form(FormPart { item: *curve, target: FormTarget::Surface }).node() == focused));
    if surface.is_none() && ctk::dialog_key(key) == ctk::DialogKey::Swallow && ctx.state().brush_settings.form.focused(focused).is_none() { return Update::ignored(); }
    let form = ctx.state_mut().brush_settings.form.key(focused, surface, key);
    form_update(ctx, form)
}

pub(crate) fn ime(ctx: &mut CapyEventCtx<'_>, ime: &ctk::ImeEvent) -> Update<AppIntent> {
    let focused = ctx.focused();
    match ctx.state_mut().brush_settings.form.ime(focused, ime) {
        Some(form) => form_update(ctx, form),
        None => Update::ignored(),
    }
}

pub(crate) fn focus_lost(ctx: &mut CapyEventCtx<'_>, node: accesskit::NodeId) -> Update<AppIntent> {
    let form = ctx.state_mut().brush_settings.form.blur(node);
    form_update(ctx, form)
}

pub(crate) fn dismiss(state: &mut HostState, generation: Option<u64>) -> bool {
    state.brush_settings.dynamics.dismiss(PEN_POPOVER, generation)
}

fn mount_pen_popover(frame: &CapyCtx<'_>, out: &mut crate::retained::CapyPaintCtx<'_>, parts: &mut ctk::PartTable<OverlayPart>, mount: ctk::MountId,
    view: &BrushSettingsView) -> Option<Rect> {
    use layer_ui_kit::components::number_row::{InlineSlider, PenDynamicsPopover, paint_inline_slider};
    let state = frame.state();
    let host = &state.brush_settings;
    let row = view.row(host.dynamics.open_key()?)?;
    let theme = &frame.frame().theme;
    let title = view_text(frame, layer_ui::MessageId::BRUSH_SETTINGS_PEN_DYNAMICS)?;
    let scope = out.begin_overlay();
    let popup = PenDynamicsPopover::paint(out, theme, host.dynamics_anchor.translate(0.0, -host.form.scroll().offset_y()), Rect::from_size(frame.frame().viewport), &title, &row.setting);
    let mut register = |out: &mut crate::retained::CapyPaintCtx<'_>, brush_item, target| {
        let overlay = OverlayPart::Form(part(brush_item, target));
        let node = overlay.node();
        let hit = parts.register_hit(mount, overlay.part_key(), overlay);
        (hit, node, out.interaction_for_owned(&ComponentKey::BrushSettings, &hit, node))
    };
    let (surface, ..) = register(out, BrushItem::PenPopover, FormTarget::Activate);
    popup.outline.input_rects(|rect| { out.hit_unconditional(rect, surface); });
    for (index, dynamic) in row.setting.details.dynamics.iter().enumerate() {
        let rect = popup.row(index);
        if rect.is_empty() { continue; }
        let id = item(BrushItem::Dynamic(dynamic.setting.id));
        let (hit, node, interaction) = register(out, BrushItem::Dynamic(dynamic.setting.id), FormTarget::Slider);
        let value = host.form.slider_value(id, dynamic.setting.value);
        let thumb = PropertyTarget::FormSlider(ctk::hash_key(part(BrushItem::Dynamic(dynamic.setting.id), FormTarget::Slider)));
        let layout = paint_inline_slider(out, theme, InlineSlider { rect, numeric: &dynamic.setting.numeric, value, state: interaction, scale: false },
            |ctx, track, fill| ctx.slider_thumb(&state.allocator, thumb, track, false, fill));
        out.hit_unconditional(layout.hit_rect, hit);
        if let Some(node) = node {
            out.a11y_owned(Some(FloatingPanelId::BrushSettings.node()), node, ComponentKey::BrushSettings, || {
                let mut declared = ctk::a11y::labeled_node(accesskit::Role::Slider, "", &*dynamic.setting.label, Some(layout.hit_rect));
                declared.set_numeric_value(f64::from(value));
                declared.set_min_numeric_value(dynamic.setting.numeric.min);
                declared.set_max_numeric_value(dynamic.setting.numeric.max);
                declared
            });
        }
    }
    let generation = host.dynamics.generation(PEN_POPOVER);
    out.end_surface_overlay(scope, generation);
    out.nonmodal(ctk_scene::NonmodalTransient { generation, opener: host.dynamics_anchor, bounds: popup.outline });
    Some(popup.outline.rect)
}

fn view_text(frame: &CapyCtx<'_>, message: layer_ui::MessageId) -> Option<std::sync::Arc<str>> {
    Some(frame.frame().snapshot?.settings.localization.text(message))
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action == Action::SetValue && let Some(ActionData::Value(value)) = req.data.as_ref()
        && let Some(form) = ctx.state_mut().brush_settings.form.set_text(req.target_node, value) {
        return Some(form_update(ctx, form));
    }
    (req.action == Action::Click).then(|| click(ctx, req.target_node)).flatten()
}
