use super::*;
use crate::native_copy::ColorCopy;
use layer_core::color::{RgbColor, RgbSpace};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum ColorEditTarget {
    Slot(ColorSlot),
    Property(PropertyColorTarget),
    Gradient(GradientColorTarget),
    Brush(String),
}

impl ColorEditTarget {
    pub fn accept(&self, color: RgbColor, intensity: Option<f32>) -> UiAction {
        match self {
            Self::Slot(slot) => UiAction::Color { action: match intensity {
                Some(stops) => ColorAction::SetSlotIntensity { slot: *slot, color, stops },
                None => ColorAction::SetSlot { slot: *slot, color },
            } },
            Self::Property(target) => UiAction::PropertyColorValue { target: target.clone(), color },
            Self::Gradient(target) => UiAction::GradientColorValue { target: target.clone(), color },
            Self::Brush(id) => UiAction::BrushSettings { action: crate::BrushSettingsAction::SetColor { id: id.clone(), color } },
        }
    }

    fn editor(kind: &HostRequestKind, colors: &ColorState) -> Option<(Self, Result<ColorEditor, ColorEditorError>)> {
        Some(match kind {
            HostRequestKind::ColorSlot { slot, library: false } => (Self::Slot(*slot), ColorEditor::for_slot(colors, *slot)),
            HostRequestKind::PropertyColor { target, color, opaque } => (Self::Property(target.clone()), ColorEditor::for_color(colors, *color, *opaque)),
            HostRequestKind::GradientColor { target, color } => (Self::Gradient(target.clone()), ColorEditor::for_color(colors, *color, false)),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ColorEditorDialogAction {
    Open { request: u32 },
    OpenBrush { id: String },
    Edit { id: u32, action: ColorEditorAction },
    Pick { id: u32 },
    Apply { id: u32 },
    Cancel { id: u32 },
}

pub(super) struct ColorEditorDialog {
    pub(super) id: u32,
    target: ColorEditTarget,
    session: ColorEditorSession,
    epoch: u64,
}

pub(super) struct ColorEditorSession {
    pub(super) editor: ColorEditor,
    error: Option<(Option<ColorEditorField>, ColorEditorError)>,
}

impl ColorEditorSession {
    pub(super) fn new(editor: ColorEditor) -> Self { Self { editor, error: None } }

    pub(super) fn apply(&mut self, action: ColorEditorAction) {
        let field = ColorEditorField::of(&action);
        self.error = self.editor.apply(action).err().map(|error| (field, error));
    }

    pub(super) fn problem(&self, l: &Localizer) -> Option<String> { self.error.as_ref().map(|(_, error)| error.message(l)) }

    pub(super) fn form(&self, l: &Localizer) -> Option<ColorEditorFormView> {
        let editor = self.editor.view(RgbSpace::Srgb, None, l).ok()?;
        let picker = self.editor.picker().clone();
        Some(ColorEditorFormView {
            hdr_range: editor.stops.map(|stops| HdrIntensityArc::range(stops, picker.hdr_depth())),
            picker,
            editor,
            copy: ColorCopy::new(l),
            error: self.problem(l),
            invalid: self.error.as_ref().and_then(|(field, _)| *field),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColorEditorField { Hex, Value { row: usize, index: usize }, Intensity }

impl ColorEditorField {
    fn of(action: &ColorEditorAction) -> Option<Self> {
        match action {
            ColorEditorAction::Text { row: None, .. } => Some(Self::Hex),
            ColorEditorAction::Value { row, index, .. } => Some(Self::Value { row: *row, index: *index }),
            ColorEditorAction::Intensity { .. } => Some(Self::Intensity),
            ColorEditorAction::Scrub { target, .. } | ColorEditorAction::Step { target, .. } => Some(Self::target(*target)),
            _ => None,
        }
    }
    fn target(target: ColorEditorTarget) -> Self {
        match target {
            ColorEditorTarget::Value { row, index } => Self::Value { row, index },
            ColorEditorTarget::Intensity => Self::Intensity,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ColorChipView {
    pub color: RgbColor,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorPickStrip {
    pub view: ColorStripView,
    pub colors: [RgbColor; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ColorEditorFormView {
    pub editor: ColorEditorView,
    pub picker: ColorState,
    pub hdr_range: Option<[f32; 2]>,
    pub copy: ColorCopy,
    pub error: Option<String>,
    pub invalid: Option<ColorEditorField>,
}

#[derive(Clone, Debug)]
pub struct ColorEditorDialogView {
    pub id: u32,
    pub form: ColorEditorFormView,
    pub cancel: Arc<str>,
    pub add_current: Arc<str>,
    pub recent: Vec<ColorChipView>,
    pub sheet: Option<SwatchSheetView>,
    pub picking: bool,
    pub strip: Option<ColorPickStrip>,
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn color_editor_view(&self) -> Option<ColorEditorDialogView> {
        let dialog = self.color_editor.as_ref()?;
        let l = self.localization();
        let form = dialog.session.form(l)?;
        let library = &self.state.color_library;
        let sheet = (form.editor.route == ColorEditorRoute::Swatches)
            .then(|| SwatchSheetView::new(library, &form.editor.search, form.editor.value, |color| color.rgba, l));
        let original = dialog.session.editor.value();
        let sample = self.state.color_picker.preview.unwrap_or(original);
        let strip = self.eyedropper.editor.then(|| dialog.session.editor.strip(sample).ok()).flatten()
            .map(|view| ColorPickStrip { view, colors: [original, sample] });
        Some(ColorEditorDialogView {
            id: dialog.id,
            form,
            cancel: l.text(MessageId::COMMON_CANCEL),
            add_current: l.text(MessageId::NATIVE_PALETTES_ADD_CURRENT),
            recent: library.history.iter().map(|&color| ColorChipView { color, detail: ColorLibrary::tile_detail("", color) }).collect(),
            sheet,
            picking: self.eyedropper.editor,
            strip,
        })
    }

    pub(super) fn apply_picked_color(&mut self, color: RgbColor) {
        if let Some(dialog) = self.color_editor.as_mut() {
            dialog.session.apply(ColorEditorAction::Color { color });
        }
    }

    pub(super) fn color_editor_action(&mut self, action: ColorEditorDialogAction) -> Result<Vec<UiAction>, String> {
        match action {
            ColorEditorDialogAction::Open { request } => {
                let kind = self.state.requests.iter().find(|item| item.id == request).map(|item| item.kind.clone()).ok_or("Unknown host request")?;
                let (target, editor) = ColorEditTarget::editor(&kind, self.state.display_colors()).ok_or("Choose a color to edit")?;
                self.retire_host_request(request)?;
                let editor = editor.map_err(|error| error.message(self.localization()))?;
                self.color_editor = Some(ColorEditorDialog { id: crate::next_dialog_id(), target, session: ColorEditorSession::new(editor), epoch: self.state.document_file.epoch });
                Ok(Vec::new())
            }
            ColorEditorDialogAction::OpenBrush { id } => {
                let color = self.state.brush_settings.as_ref().and_then(|view| view.sections.iter().flat_map(|group| &group.colors)
                    .find(|color| color.id == id)).map(|color| color.color).ok_or("Choose a brush color to edit")?;
                let editor = ColorEditor::for_color(self.state.display_colors(), color, false).map_err(|error| error.message(self.localization()))?;
                self.color_editor = Some(ColorEditorDialog { id: crate::next_dialog_id(), target: ColorEditTarget::Brush(id), session: ColorEditorSession::new(editor), epoch: self.state.document_file.epoch });
                Ok(Vec::new())
            }
            ColorEditorDialogAction::Edit { action, .. } => {
                self.color_editor.as_mut().ok_or("The color editor is not open")?.session.apply(action);
                Ok(Vec::new())
            }
            ColorEditorDialogAction::Pick { .. } => {
                let dialog = self.color_editor.as_ref().ok_or("The color editor is not open")?;
                Ok(vec![UiAction::ColorPicker { action: ColorPickerAction::Editor { original: dialog.session.editor.value(), touch_offset: 0. } }])
            }
            ColorEditorDialogAction::Apply { .. } | ColorEditorDialogAction::Cancel { .. } => {
                let apply = matches!(action, ColorEditorDialogAction::Apply { .. });
                let dialog = self.color_editor.take().ok_or("The color editor is not open")?;
                let editor = &dialog.session.editor;
                let memory = editor.memory_action().map(|action| UiAction::Color { action });
                let current = dialog.epoch == self.state.document_file.epoch;
                if apply && !current { self.raise_message_notice(MessageId::COMMON_ACTION_FAILED); }
                let accept = (apply && current).then(|| dialog.target.accept(editor.value(), editor.intensity()));
                Ok(memory.into_iter().chain(accept).collect())
            }
        }
    }
}
