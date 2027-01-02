use ctk::text_edit::KeyModifiers;
use ctk::TextFieldEvent;
use ctk_scene::Rect;
use layer_ui_kit::components::charts::ColorDisplay;
use layer_ui::{ColorAction, ColorEditorAction, ColorEditorField, ColorEditorFormView, ColorEditorTarget, ColorScrubSpeed, UiAction};
use layer_ui_kit::components::form::{
    Caption, ColorStage, Form, FormBlock, FormCell, FormControl, FormField, FormHost, FormIcon, FormOption, FormReadout, FormSwatch, FormTarget, FormValue, OptionFace,
};
use layer_ui_kit::components::panel_layout::ColorPanelStage;

use crate::panels::CopyTarget;
use super::{Activation, DialogItem, cell, cells, menu};

#[derive(Clone, Copy)]
pub(super) enum ColorFormEdit {
    ColorEditor(u32),
    NewDrawing(u32),
}

impl ColorFormEdit {
    fn action(self, action: ColorEditorAction) -> UiAction {
        match self {
            Self::ColorEditor(id) => UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Edit { id, action } },
            Self::NewDrawing(id) => UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Color { action } },
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ColorForm<'a> {
    pub(super) view: &'a ColorEditorFormView,
    pub(super) edit: ColorFormEdit,
    pub(super) dialog: bool,
    pub(super) clear: Option<&'a str>,
}

fn target(item: DialogItem) -> Option<ColorEditorTarget> {
    match item {
        DialogItem::ColorValue(row, index) => Some(ColorEditorTarget::Value { row, index }),
        DialogItem::ColorIntensity => Some(ColorEditorTarget::Intensity),
        _ => None,
    }
}

fn speed(modifiers: KeyModifiers) -> ColorScrubSpeed {
    if modifiers.shift { ColorScrubSpeed::Fast } else if modifiers.primary() || modifiers.alt { ColorScrubSpeed::Fine } else { ColorScrubSpeed::Normal }
}

impl<'a> ColorForm<'a> {
    pub(super) fn lead(&self, display: ColorDisplay) -> Form<'a, DialogItem> {
        let (view, copy) = (self.view, &self.view.copy);
        self.fade(vec![
            FormBlock::Picker { id: DialogItem::ColorWheel, stage: ColorStage { colors: &view.picker, headroom: display.headroom, hdr_range: view.hdr_range, label: &copy.wheel } },
            cells(vec![cell(DialogItem::ColorShapes, &copy.wheel, FormControl::Options(view.editor.shapes.iter().map(|shape| FormOption { label: shape.label,
                face: OptionFace::IconLabel(shape.shape.icon()), selected: shape.selected, enabled: true }).collect()), Caption::Hidden, 1.0)]),
        ])
    }

    fn fade(&self, blocks: Vec<FormBlock<'a, DialogItem>>) -> Form<'a, DialogItem> {
        Form { blocks: if self.clear.is_some() { vec![FormBlock::Faded(Form { blocks })] } else { blocks } }
    }

    pub(super) fn values(&self, display: ColorDisplay, fields: &'a FormHost<DialogItem>, trailing: Option<FormCell<'a, DialogItem>>, tail: Vec<FormBlock<'a, DialogItem>>, copied: Option<CopyTarget>) -> Form<'a, DialogItem> {
        use DialogItem as D;
        let (view, editor, copy) = (self.view, &self.view.editor, &self.view.copy);
        let invalid = |field| view.invalid == Some(field);
        let input = |item, name, invalid, text, large| FormField { item, field: fields.field(item), name, invalid, readout: Some(FormReadout { text, large }) };
        let copy_icon = |target| self.dialog.then(|| if copied == Some(target) { FormIcon { icon: "layer-check-symbolic", label: &copy.copied } } else { FormIcon { icon: "layer-copy-symbolic", label: &copy.copy } });
        let note = editor.hex_note.as_ref().map_or("", |note| &note.text);
        let mut header = if self.dialog {
            vec![
                cell(D::ColorPair, &copy.current, FormControl::Pair { swatches: [FormSwatch::preview(editor.current_value, display, None), FormSwatch::preview(editor.value, display, None)], captions: [&copy.current, &copy.new] },
                    Caption::Hidden, 0.0),
                cell(D::ColorPick, &copy.pick_canvas, FormControl::Eyedropper(&copy.pick_canvas), Caption::Hidden, 0.0),
            ]
        } else {
            let patch = if self.clear.is_some() { FormSwatch { color: ctk_scene::Color::TRANSPARENT, aspect: None, glass: None } } else { FormSwatch::preview(editor.value, display, None) };
            vec![cell(D::ColorPair, &copy.new, FormControl::Patch(patch), Caption::Hidden, 0.0)]
        };
        header.extend([
            cell(D::ColorHex, note, FormControl::Badge(note), Caption::Hidden, 0.0),
            cell(D::ColorHex, &copy.hex, FormControl::Fields(vec![input(D::ColorHex, &*copy.hex, invalid(ColorEditorField::Hex), self.clear.unwrap_or(&editor.hex), true)], copy_icon(CopyTarget::ColorHex)), Caption::Hidden, 1.0),
        ]);
        header.extend(trailing);
        let mut blocks = Vec::new();
        for (row, shown) in editor.rows.iter().enumerate() {
            blocks.push(cells(vec![
                cell(D::ColorForm(row), &shown.label, FormControl::FlatMenu(&shown.label), Caption::Hidden, 0.0),
                cell(D::ColorForm(row), shown.space.unwrap_or(""), FormControl::Badge(shown.space.unwrap_or("")), Caption::Hidden, 0.0),
                cell(D::ColorValues(row), &shown.label, FormControl::Fields(shown.values.iter().enumerate()
                    .map(|(index, value)| input(D::ColorValue(row, index), &value.name, invalid(ColorEditorField::Value { row, index }), &value.text, false)).collect(), copy_icon(CopyTarget::ColorValues(row))), Caption::Hidden, 1.0),
            ]));
        }
        blocks.extend(editor.intensity.as_ref().map(|value| cells(vec![cell(D::ColorIntensity, &value.name,
            FormControl::Fields(vec![input(D::ColorIntensity, &value.name, invalid(ColorEditorField::Intensity), &value.text, false)], None), Caption::Indented, 1.0)])));
        blocks.extend(view.error.as_deref().map(|error| cells(vec![cell(D::ColorHex, error, FormControl::Status { text: error, problem: true }, Caption::Hidden, 1.0)])));
        blocks.extend(tail);
        let mut form = self.fade(blocks);
        form.blocks.insert(0, cells(header));
        form
    }

    pub(super) fn field_values(&self) -> impl Iterator<Item = (DialogItem, FormValue<'a>)> {
        let editor = &self.view.editor;
        std::iter::once((DialogItem::ColorHex, FormValue::Edit(&editor.hex)))
            .chain(editor.rows.iter().enumerate().flat_map(|(row, shown)| shown.values.iter().enumerate()
                .map(move |(index, value)| (DialogItem::ColorValue(row, index), FormValue::Scrub(&value.edit)))))
            .chain(editor.intensity.iter().map(|value| (DialogItem::ColorIntensity, FormValue::Scrub(&value.edit))))
    }

    pub(super) fn activate(&self, item: DialogItem, part: FormTarget) -> Option<Activation> {
        use DialogItem as D;
        let editor = &self.view.editor;
        let edit = |action| Some(Activation::Action(self.edit.action(action)));
        match (item, part) {
            (D::ColorShapes, FormTarget::Option(index)) => edit(ColorEditorAction::Wheel { action: ColorAction::Shape { shape: editor.shapes.get(index)?.shape } }),
            (D::ColorPair, FormTarget::Option(0)) if self.dialog => edit(ColorEditorAction::Revert),
            (D::ColorForm(row), _) => {
                let shown = editor.rows.get(row)?;
                let target = self.edit;
                Some(menu(&self.view.copy.format, shown.forms.iter().map(|choice| (choice.form, choice.label.to_string(), true)), shown.form,
                    move |form| target.action(ColorEditorAction::Form { row, form })))
            }
            (D::ColorHex, FormTarget::Activate) => Some(Activation::Copy { text: editor.hex.clone(), target: CopyTarget::ColorHex }),
            (D::ColorValues(row), FormTarget::Activate) => Some(Activation::Copy { text: editor.rows.get(row)?.copy.clone(), target: CopyTarget::ColorValues(row) }),
            _ => None,
        }
    }

    pub(super) fn scrub(&self, item: DialogItem, pixels: f32, modifiers: KeyModifiers) -> Option<UiAction> {
        Some(self.edit.action(ColorEditorAction::Scrub { target: target(item)?, pixels, speed: speed(modifiers) }))
    }

    pub(super) fn end_scrub(&self, item: DialogItem, cancel: bool) -> Option<UiAction> {
        target(item)?;
        Some(self.edit.action(ColorEditorAction::EndScrub { cancel }))
    }

    pub(super) fn step(&self, item: DialogItem, steps: f32, modifiers: KeyModifiers) -> Option<UiAction> {
        Some(self.edit.action(ColorEditorAction::Step { target: target(item)?, steps, speed: speed(modifiers) }))
    }

    pub(super) fn owns_surface_point(&self, item: DialogItem, rect: Rect, point: [f32; 2]) -> bool {
        let DialogItem::ColorWheel = item else { return true };
        ColorPanelStage::bare(rect, self.view.hdr_range.is_some())
            .and_then(|stage| stage.contact(&self.view.picker, self.view.hdr_range, point))
            .is_some()
    }

    pub(super) fn contact(&self, item: DialogItem, point: [f32; 2], start: [f32; 2], rect: Rect) -> Option<UiAction> {
        let DialogItem::ColorWheel = item else { return None };
        let stage = ColorPanelStage::bare(rect, self.view.hdr_range.is_some())?;
        let action = stage.contact(&self.view.picker, self.view.hdr_range, start)?.action(point)?;
        Some(self.edit.action(ColorEditorAction::Wheel { action }))
    }

    pub(super) fn commit(&self, item: DialogItem, event: &TextFieldEvent) -> Option<UiAction> {
        let editor = &self.view.editor;
        let (TextFieldEvent::Submitted(text) | TextFieldEvent::Blurred(text)) = event else { return None };
        let current = match item {
            DialogItem::ColorHex => &editor.hex,
            DialogItem::ColorValue(row, index) => &editor.rows.get(row)?.values.get(index)?.edit,
            DialogItem::ColorIntensity => &editor.intensity.as_ref()?.edit,
            _ => return None,
        };
        if text.trim() == current { return None; }
        let text = text.clone();
        Some(self.edit.action(match item {
            DialogItem::ColorHex => ColorEditorAction::Text { text, row: None },
            DialogItem::ColorValue(row, index) => ColorEditorAction::Value { row, index, text },
            _ => ColorEditorAction::Intensity { text },
        }))
    }
}
