use ctk::text_edit::KeyModifiers;
use ctk::{PointerPhase, StableTransformPool, TextFieldEvent};
use ctk_scene::Rect;
use layer_core::authored::ImportReportGroup;
use layer_core::color::hdr::SdrRendition;
use layer_ui::{
    BrushLibraryAction, BrushLibrarySheetView, CanvasSizeAction, CanvasSizeView, ChoicePresentation, ColorAction, ColorEditorAction, ColorEditorDialogAction, ColorEditorDialogView, ColorEditorRoute,
    ColorLibraryAction, DeleteSetMode, DialogIntent, DialogPrimary, PalettePromptAction, PalettePromptView, PaperPickerAction, PaperPickerDialogView, FrequencySeparationAction, FrequencySeparationView, SimplifyPathsAction, SimplifyPathsView, NumericControl, NumericKind, SelectionAction, SelectionRefineView, ContextMenu, ContextMenuItem, CustomizationAction, DialogEscape,
    DialogHeaderAction, DialogPresentation, DocumentPropertiesPublished, ExportChoice, ImportPromptAction, ImportPromptView, ImportReportAction, ImportReportView, PackageAction, SourceDialogAction, SourceDialogView, ColorChangeChoices, ColorChangeDialogAction, ColorChangeDialogView, ExportDialogAction, ExportDialogPage, ExportDialogPresetOperation,
    ExportDialogPublished, ExportDraftAction, ImageSizeAction, ImageSizeView, NewDrawingAction, NewDrawingDialogView, NewDrawingDrawerView,
    Orientation, PreferenceAction,
    PreferenceKind, PreferenceValue, PreferencesLayout, PreferencesView, ToolPickerView, ToolbarManagerView, UiAction, UiSnapshot, WorkspaceView,
};
use layer_ui::gallery::{
    GALLERY_IMPORT_SUMMARY_DIALOG_SIZE, GalleryAction, GalleryImportGroupKind,
    GalleryImportFilePromptView, GalleryImportSummaryView, ScreenMode,
};
use layer_ui::saved_profiles::{ProfileManagerView, ProfileTarget, SavedProfile, SavedProfileAction};
use layer_ui_kit::{CapyButton, CapyDialog};
use layer_ui_kit::components::form::{
    Caption, CellSpacing, Form, FormAction, FormBlock, FormCell, FormChip, SwatchLayout, FormControl, FormEntry, FormField, FormHost, FormIcon, FormOption, FormOrdered, FormPart, FormRow, FormStyle,
    FormSwatch, FormSwatchEditor, FormTarget, FormToggle, FormValue, OptionFace, PreviewSize, TileSize, ToggleInk,
};
use layer_ui_kit::components::header::{ids::PAGE_DIALOG_NODE_ID, overlays::{PageButton, PageButtonKind, PageDialog, PageFooter, PageHeight, PageSidebar, PaneKind}};

use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::panels::CopyTarget;
use crate::property_nodes::PropertyTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogItem {
    Header(DialogHeaderAction),
    Name, Width, Height, Link, Unit, Orientation, Resolution, Resolutions, Space, Depth, Blending,
    Presets, Preview, Paper, PaperColor,
    PresetSearch, PresetTabs, PresetTiles, SavePreset, DeletePreset, PresetName, PresetGroup,
    PaperTiles, Relief, Transparent, PaperColors,
    Pages, Search, Results, Preference(layer_ui::PreferenceId),
    ToolName, ToolSearch, ToolChoices, Toolbars, DeleteToolbar,
    Relative, Anchor, Constrain, Resample, Radius,
    ExportOutput, ExportFormat, ExportFlatten, ExportQuality, ExportMetadata, ExportRemoveLocation, ExportRendition, ExportClip,
    ExportPage(u8), ExportFit, ExportWidth, ExportHeight, ExportEnlarge, ExportResolution, ExportPpi,
    ExportProfile, ExportPrintProfile, ExportDepth, ExportBackground, ExportDither, ExportConversion, ExportIntent, ExportPreset, ExportPresetStatus, ExportPresetOperation(u8), ExportPresetName, ExportPsdChange(usize),
    PropertyRow, PropertiesAppearance, InterpretProfile, PackageCopy, PackageExport, SourceProfile, ChangeResult, ChangeIntent, ChangeDither, ProfileAdd, ProfileSearch, ProfileRows, ProfileLibrary,
    WorkspaceTabs, WorkspaceSearch, WorkspaceRows, WorkspaceActions, NewToolbar, DetailAction(u8), DetailMore,
    PromptName, PromptDescription, PromptChoice, PromptHeader(DialogHeaderAction), RowName,
    ShortcutKeymap, ShortcutSearch, ShortcutContext, ShortcutShow, ShortcutCategories, Shortcut(u16, u16), ShortcutModifier(u16),
    AddModifier, ModifierSame, ModifierActions, ResetModifier, RemoveModifier, PickerSearch, PickerNothing, PickerSection(u16), PickerReset,
    KeymapDifferences, Trigger(u16, u16), PenSame, PenActions, ResetPen,
    KeymapLink(u8), ShortcutSheetClose, ShortcutBinding(u8), AddShortcut, ResetShortcut, CaptureShortcut, CancelCapture, ConfirmCapture, EditorGestures,
    ColorWheel, ColorShapes, ColorPair, ColorHex, ColorForm(usize), ColorValues(usize), ColorValue(usize, usize), ColorIntensity,
    ColorRecent, ColorSwatches, ColorPick, ColorSearch, ColorSheet(usize),
    Brush(crate::brush_settings::BrushItem),
    LibraryDeleteDestination, LibraryDeleteMove, LibraryAddSearch, LibraryAddGroup(usize),
    LibraryImportDestination(usize), LibraryImportSelectAll(usize), LibraryImportBrushes(usize),
    LibraryRestoreMode, LibraryRestoreTiles, LibraryAboutField(usize),
    PaletteName,
    PaperChoices, PaperAction(usize), PaperImport, PaperName,
    Calibration(crate::calibration::CalibrationItem),
    ImportReportSavedImage, ImportReportRow(ImportReportGroup, usize),
    ImportReportLayers(ImportReportGroup, usize), ImportReportExtras(ImportReportGroup), ImportReportClearNotes,
    ImportSummaryGroup(GalleryImportGroupKind), ImportSummaryItems(GalleryImportGroupKind),
    ImportSummaryShowAll(GalleryImportGroupKind), ImportSummaryMutedRow,
}

mod color_form;
mod shortcuts;
mod workspace;

use color_form::ColorForm;

const EXPORT_PAGES: [ExportDialogPage; 3] = [ExportDialogPage::Size, ExportDialogPage::Color, ExportDialogPage::Presets];
const PRESET_OPERATIONS: [ExportDialogPresetOperation; 4] = [ExportDialogPresetOperation::Save, ExportDialogPresetOperation::Update,
    ExportDialogPresetOperation::Remove, ExportDialogPresetOperation::Reset];

fn search_toggle(view: &PreferencesView) -> PageButton<'_, DialogItem> {
    PageButton { item: FormPart { item: DialogItem::Search, target: FormTarget::Activate }, label: &view.search_label, icon: None,
        kind: PageButtonKind::Search { active: view.searching }, class: CapyButton::Header, enabled: true }
}

pub(crate) enum Activation {
    Action(UiAction),
    Sequence(Vec<UiAction>),
    Menu(ContextMenu),
    MenuAfter(UiAction, ContextMenu),
    Effect(ctk::Effect),
    Copy { text: String, target: CopyTarget },
}

pub fn page_dialog_dismissal(snap: &UiSnapshot) -> Option<UiAction> {
    OpenDialog::of(snap).and_then(|dialog| dialog.dismiss())
}

#[derive(Clone, Copy)]
pub(crate) enum OpenDialog<'a> {
    NewDrawing(&'a NewDrawingDialogView, (f32, SdrRendition)),
    Preferences(&'a PreferencesView),
    ToolPicker(&'a ToolPickerView),
    ToolbarManager(&'a ToolbarManagerView),
    CanvasSize(&'a CanvasSizeView),
    ImageSize(&'a ImageSizeView),
    Export(&'a ExportDialogPublished),
    Properties(&'a DocumentPropertiesPublished),
    Workspace(&'a WorkspaceView),
    ColorEditor(&'a ColorEditorDialogView, (f32, SdrRendition)),
    Refine(&'a SelectionRefineView),
    Separation(&'a FrequencySeparationView),
    Simplify(&'a SimplifyPathsView),
    ImportPrompt(&'a ImportPromptView),
    Source(&'a SourceDialogView),
    ColorChange(&'a ColorChangeDialogView),
    ProfileManager(&'a ProfileManagerView),
    PalettePrompt(&'a PalettePromptView),
    ToolbarPrompt(&'a layer_ui::ToolbarPromptView),
    PaperPicker(&'a PaperPickerDialogView),
    BrushLibrarySheet(&'a BrushLibrarySheetView),
    ImportReport(&'a ImportReportView),
    ImportSummary(&'a GalleryImportSummaryView),
    ImportFile(&'a GalleryImportFilePromptView),
}

fn menu<T: Copy + PartialEq>(title: &str, choices: impl IntoIterator<Item = (T, String, bool)>, current: T, action: impl Fn(T) -> UiAction) -> Activation {
    let items = choices.into_iter().map(|(value, label, enabled)| ContextMenuItem {
        page: None, icon: None, label, selected: Some(value == current), exclusive: true, action: Some(action(value)),
        enabled, hint: String::new(), bindings: Vec::new(), sections: Vec::new(),
    }).collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

fn choices<T: PartialEq>(title: &str, choices: &[ExportChoice<T>], current: &T, action: impl Fn(&T) -> UiAction) -> Activation {
    let selected = choices.iter().position(|choice| &choice.value == current).unwrap_or(usize::MAX);
    menu(title, choices.iter().enumerate().map(|(index, choice)| (index, choice.label.to_string(), true)), selected,
        |index| action(&choices[index].value))
}

fn new_drawing(action: NewDrawingAction) -> UiAction { UiAction::NewDrawing { action } }
fn preference(action: PreferenceAction) -> UiAction { UiAction::Preferences { action } }
fn customize(action: CustomizationAction) -> UiAction { UiAction::Customize { action } }
fn canvas_size(action: CanvasSizeAction) -> UiAction { UiAction::CanvasSize { action } }
fn image_size(action: ImageSizeAction) -> UiAction { UiAction::ImageSize { action } }
fn color_dialog(action: ColorEditorDialogAction) -> UiAction { UiAction::ColorEditor { action } }
fn color(action: ColorEditorAction) -> UiAction { color_dialog(ColorEditorDialogAction::Edit { action }) }
fn paper_color(action: ColorEditorAction) -> UiAction { new_drawing(NewDrawingAction::Color { action }) }
fn refine(action: SelectionAction) -> UiAction { UiAction::Selection { action } }
fn separation(action: FrequencySeparationAction) -> UiAction { UiAction::FrequencySeparation { action } }
fn simplify(action: SimplifyPathsAction) -> UiAction { UiAction::SimplifyPaths { action } }
fn palette(action: PalettePromptAction) -> UiAction { UiAction::PalettePrompt { action } }
fn paper(action: PaperPickerAction) -> UiAction { UiAction::PaperPicker { action } }
fn brush_library(action: BrushLibraryAction) -> UiAction { UiAction::BrushLibrary { action } }

pub(super) fn entry(label: &str) -> FormEntry<'_> { FormEntry { label, detail: "", icon: None, swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false } }

pub(super) fn row<'a>(id: DialogItem, label: &'a str, control: FormControl<'a, DialogItem>) -> FormBlock<'a, DialogItem> {
    FormBlock::Row(FormRow { id, label, description: "", control, enabled: true })
}

impl<'a> OpenDialog<'a> {
    pub(crate) fn of(snap: &'a UiSnapshot) -> Option<Self> { Self::stack(snap).next() }

    pub(crate) fn beneath(snap: &'a UiSnapshot) -> Option<Self> { Self::stack(snap).nth(1) }

    fn stack(snap: &'a UiSnapshot) -> impl Iterator<Item = Self> {
        let open: [fn(&'a UiSnapshot) -> Option<Self>; 24] = [
            |snap| snap.brush_settings.as_deref().and_then(|v| v.library.as_ref()?.sheet.as_ref()).map(Self::BrushLibrarySheet),
            |snap| snap.toolbar_prompt.as_deref().map(Self::ToolbarPrompt),
            |snap| snap.profile_manager.as_deref().map(Self::ProfileManager),
            |snap| snap.color_editor.as_deref().filter(|view| !view.picking).map(|view| Self::ColorEditor(view, crate::panels::color::snapshot_color_display(snap, None))),
            |snap| snap.palette_prompt.as_deref().map(Self::PalettePrompt),
            |snap| snap.paper_picker.as_deref().map(Self::PaperPicker),
            |snap| snap.document.new_drawing.as_ref().map(|view| Self::NewDrawing(view, crate::panels::color::snapshot_color_display(snap, None))),
            |snap| snap.preferences.as_ref().as_ref().map(Self::Preferences),
            |snap| snap.tool_picker.as_deref().map(Self::ToolPicker),
            |snap| snap.toolbar_manager.as_deref().map(Self::ToolbarManager),
            |snap| snap.document.layer_tools.canvas_size.as_ref().map(Self::CanvasSize),
            |snap| snap.document.layer_tools.image_size.as_ref().map(Self::ImageSize),
            |snap| snap.export_dialog.as_deref().map(Self::Export),
            |snap| snap.document_properties.as_deref().map(Self::Properties),
            |snap| snap.import_report.as_deref().map(Self::ImportReport),
            |snap| (snap.gallery.screen == ScreenMode::Gallery).then(|| snap.gallery.import_summary.as_ref()).flatten().map(Self::ImportSummary),
            |snap| (snap.gallery.screen == ScreenMode::Gallery).then(|| snap.gallery.import_file_prompt.as_ref()).flatten().map(Self::ImportFile),
            |snap| snap.workspace_manager.as_deref().filter(|view| view.dialog_open()).map(Self::Workspace),
            |snap| snap.document.layer_tools.selection_resize.as_ref().map(Self::Refine),
            |snap| snap.document.layer_tools.frequency_separation.as_ref().map(Self::Separation),
            |snap| snap.document.layer_tools.simplify_paths.as_ref().map(Self::Simplify),
            |snap| snap.import_prompt.as_deref().map(Self::ImportPrompt),
            |snap| snap.source_dialog.as_deref().map(Self::Source),
            |snap| snap.color_change_dialog.as_deref().map(Self::ColorChange),
        ];
        open.into_iter().filter_map(move |open| open(snap))
    }

    pub(crate) fn subpage(&self, single_pane: bool) -> bool { self.depth(single_pane) > 0 }

    fn color_form(&self) -> Option<ColorForm<'a>> {
        match *self {
            Self::ColorEditor(view, _) if view.form.editor.route != ColorEditorRoute::Swatches => Some(ColorForm { view: &view.form, edit: color, dialog: true, clear: None }),
            Self::NewDrawing(NewDrawingDialogView { drawer: Some(NewDrawingDrawerView::PaperColor(drawer)), copy, .. }, _) =>
                Some(ColorForm { view: drawer.form.as_deref()?, edit: paper_color, dialog: false, clear: drawer.transparent.then_some(&*copy.transparent) }),
            _ => None,
        }
    }

    pub(crate) fn depth(&self, single_pane: bool) -> u8 {
        match self {
            Self::NewDrawing(view, _) => match &view.drawer {
                None => 0,
                Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some() => 2,
                Some(_) => 1,
            },
            Self::Preferences(view) => u8::from(PreferencesLayout::in_panes(single_pane, view.navigation.subpage, view.page_requested).subpage),
            Self::ToolPicker(_) | Self::ToolbarManager(_) | Self::CanvasSize(_) | Self::ImageSize(_) | Self::Properties(_) | Self::Refine(_) | Self::Separation(_) | Self::Simplify(_)
                | Self::ImportPrompt(_) | Self::Source(_) | Self::ColorChange(_) | Self::ProfileManager(_) | Self::PalettePrompt(_) | Self::ToolbarPrompt(_)
                | Self::BrushLibrarySheet(_) | Self::ImportReport(_) | Self::ImportSummary(_) | Self::ImportFile(_) => 0,
            Self::Export(export) => u8::from(export.view.page != ExportDialogPage::Root),
            Self::Workspace(view) => u8::from(workspace::subpage(view, single_pane)),
            Self::ColorEditor(view, _) => u8::from(view.form.editor.route == ColorEditorRoute::Swatches),
            Self::PaperPicker(view) => u8::from(view.rename.is_some()),
        }
    }

    pub(crate) fn page_key(&self, single_pane: bool) -> u64 {
        match self {
            Self::NewDrawing(view, _) => ctk::hash_key((1u8, view.drawer.as_ref().map(std::mem::discriminant),
                matches!(&view.drawer, Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some()))),
            Self::Preferences(view) => ctk::hash_key(("preferences", view.page, self.subpage(single_pane), view.query.is_empty(),
                shortcuts::title(view), view.shortcut_page.category.as_deref(), view.modifier_editor.is_some())),
            Self::ToolPicker(view) => ctk::hash_key((3u8, view.name.is_some())),
            Self::ToolbarManager(_) => ctk::hash_key(4u8),
            Self::CanvasSize(_) => ctk::hash_key("canvas-size"),
            Self::ImageSize(_) => ctk::hash_key("image-size"),
            Self::Export(export) => ctk::hash_key(("export", export.id, export.view.page.tag(), export.view.page == ExportDialogPage::SavePreset)),
            Self::Properties(properties) => ctk::hash_key(("document-properties", properties.id)),
            Self::Workspace(view) => workspace::page_key(view, single_pane),
            Self::ColorEditor(..) => ctk::hash_key(("color-editor", self.subpage(single_pane))),
            Self::Refine(_) => ctk::hash_key("selection-refine"),
            Self::Separation(_) => ctk::hash_key("frequency-separation"),
            Self::Simplify(_) => ctk::hash_key("simplify-paths"),
            Self::ImportPrompt(prompt) => ctk::hash_key(("import-prompt", prompt.id(), matches!(prompt, ImportPromptView::Package { .. }))),
            Self::Source(view) => ctk::hash_key(("source-edit", view.id)),
            Self::ColorChange(view) => ctk::hash_key(("color-change", view.id)),
            Self::ProfileManager(view) => ctk::hash_key(("profile-manager", view.search.is_some())),
            Self::PalettePrompt(view) => ctk::hash_key(("palette-prompt", view.name.is_some())),
            Self::ToolbarPrompt(view) => ctk::hash_key(("toolbar-prompt", view.name.is_some())),
            Self::PaperPicker(view) => ctk::hash_key(("paper-picker", view.rename.is_some())),
            Self::BrushLibrarySheet(sheet) => ctk::hash_key(("brush-library-sheet", std::mem::discriminant(*sheet))),
            Self::ImportReport(_) => ctk::hash_key("import-report"),
            Self::ImportSummary(_) => ctk::hash_key("import-summary"),
            Self::ImportFile(_) => ctk::hash_key("gallery-import-file"),
        }
    }

    pub(crate) fn field_values(&self) -> Vec<(DialogItem, FormValue<'a>)> {
        match *self {
            Self::NewDrawing(view, _) => match &view.drawer {
                None => vec![
                    (DialogItem::Name, FormValue::Text(&view.name)),
                    (DialogItem::Width, FormValue::Number(&view.numeric, view.values[0])),
                    (DialogItem::Height, FormValue::Number(&view.numeric, view.values[1])),
                    (DialogItem::Resolution, FormValue::Number(&view.resolution_numeric, f64::from(view.setup.resolution))),
                ],
                Some(NewDrawingDrawerView::Presets(browser)) => std::iter::once((DialogItem::PresetSearch, FormValue::Search(&browser.query)))
                    .chain(browser.save.as_ref().map(|save| (DialogItem::PresetName, FormValue::Text(&save.name)))).collect(),
                Some(NewDrawingDrawerView::Paper { relief, .. }) => vec![(DialogItem::Relief, FormValue::Number(&relief.numeric, relief.value))],
                Some(NewDrawingDrawerView::PaperColor(_)) => self.color_form().map(|form| form.field_values().collect()).unwrap_or_default(),
            },
            Self::Preferences(view) => std::iter::once((DialogItem::Search, FormValue::Search(&view.query)))
                .chain(shortcuts::field_values(view))
                .chain(view.pages.iter().filter(|page| page.id == view.page).flat_map(|page| &page.groups).flat_map(|group| &group.rows)
                    .filter_map(|row| match &row.kind {
                        PreferenceKind::Number { control, value } if row.visible =>
                            Some((DialogItem::Preference(row.id), FormValue::Number(control, f64::from(*value)))),
                        PreferenceKind::Swatches { custom, editing: true, .. } if row.visible =>
                            Some((DialogItem::Preference(row.id), if view.custom_swatch == Some(row.id) { FormValue::Draft(custom) } else { FormValue::Text(custom) })),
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
            Self::Export(export) => {
                let view = &export.view;
                match view.page {
                    ExportDialogPage::Root => view.show_quality.then(|| (DialogItem::ExportQuality, FormValue::Number(&view.numeric.quality, f64::from(view.fields.jpeg_quality))))
                        .into_iter().collect(),
                    ExportDialogPage::Size => [(DialogItem::ExportWidth, view.show_size, view.bounds[0]), (DialogItem::ExportHeight, view.show_size, view.bounds[1])]
                        .into_iter().filter(|(_, shown, _)| *shown).map(|(item, _, value)| (item, FormValue::Number(&view.numeric.dimension, f64::from(value))))
                        .chain(view.show_ppi.then(|| (DialogItem::ExportPpi, FormValue::Number(&view.numeric.ppi, f64::from(view.ppi))))).collect(),
                    ExportDialogPage::SavePreset => vec![(DialogItem::ExportPresetName, FormValue::Text(&view.name))],
                    ExportDialogPage::Color | ExportDialogPage::Presets => Vec::new(),
                }
            }
            Self::Properties(_) | Self::ImportPrompt(_) | Self::Source(_) | Self::ColorChange(_) | Self::ImportReport(_) | Self::ImportSummary(_) | Self::ImportFile(_) => Vec::new(),
            Self::ProfileManager(view) => view.search.iter().map(|(query, _)| (DialogItem::ProfileSearch, FormValue::Search(query))).collect(),
            Self::Workspace(view) => workspace::field_values(view),
            Self::PalettePrompt(view) => view.name.as_deref().map(|name| (DialogItem::PaletteName, FormValue::Draft(name))).into_iter().collect(),
            Self::ToolbarPrompt(view) => view.name.as_deref().map(|name| (DialogItem::PromptName, FormValue::Draft(name))).into_iter().collect(),
            Self::PaperPicker(view) => view.rename.as_ref().map(|rename| (DialogItem::PaperName, FormValue::Text(&rename.name))).into_iter().collect(),
            Self::ColorEditor(view, _) if self.subpage(false) => vec![(DialogItem::ColorSearch, FormValue::Search(&view.form.editor.search))],
            Self::ColorEditor(..) => self.color_form().map(|form| form.field_values().collect()).unwrap_or_default(),
            Self::Refine(_) | Self::Separation(_) | Self::Simplify(_) => Vec::new(),
            Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { query, .. }) => vec![(DialogItem::LibraryAddSearch, FormValue::Search(query))],
            Self::BrushLibrarySheet(_) => Vec::new(),
        }
    }

    pub(crate) fn swipe(&self, single_pane: bool) -> Option<(bool, UiAction)> {
        match self {
            Self::Refine(_) | Self::Separation(_) | Self::Simplify(_) => self.header(DialogHeaderAction::Cancel, single_pane).map(|action| (true, action)),
            _ => self.swipe_back(single_pane).map(|action| (false, action)),
        }
    }

    fn swipe_back(&self, single_pane: bool) -> Option<UiAction> {
        if !self.subpage(single_pane) { return None; }
        match self {
            Self::Preferences(view) if shortcuts::back(view).is_none() && view.keymap.import.is_none() => self.header(DialogHeaderAction::Back, single_pane),
            Self::Export(export) if export.view.page != ExportDialogPage::SavePreset => self.header(DialogHeaderAction::Back, single_pane),
            Self::Workspace(view) if view.prompt.is_none() => workspace::header(view, DialogHeaderAction::Back),
            _ => None,
        }
    }

    pub(crate) fn dismiss_sheet(&self) -> Option<UiAction> {
        match self { Self::Preferences(view) => shortcuts::back(view).map(preference), _ => None }
    }

    pub(crate) fn escape(&self, single_pane: bool, focused: Option<(DialogItem, String)>) -> Option<UiAction> {
        let search_item = match self {
            Self::NewDrawing(..) => Some(DialogItem::PresetSearch),
            Self::Preferences(_) => focused.as_ref().map(|(item, _)| *item).filter(|item| matches!(item, DialogItem::Search | DialogItem::ShortcutSearch | DialogItem::PickerSearch)),
            Self::ToolPicker(_) | Self::ToolbarManager(_) => Some(DialogItem::ToolSearch),
            Self::CanvasSize(_) | Self::ImageSize(_) | Self::Refine(_) | Self::Separation(_) | Self::Simplify(_) | Self::PalettePrompt(_) | Self::ToolbarPrompt(_) | Self::PaperPicker(_) => None,
            Self::Export(_) | Self::Properties(_) | Self::ImportPrompt(_) | Self::Source(_) | Self::ColorChange(_) | Self::ImportReport(_) | Self::ImportSummary(_) | Self::ImportFile(_) => None,
            Self::ProfileManager(_) => Some(DialogItem::ProfileSearch),
            Self::Workspace(view) => return Some(workspace::escape(view, single_pane, focused)),
            Self::ColorEditor(..) => Some(DialogItem::ColorSearch),
            Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { .. }) => Some(DialogItem::LibraryAddSearch),
            Self::BrushLibrarySheet(_) => None,
        };
        let search = focused.filter(|(item, _)| Some(*item) == search_item).map(|(_, text)| text);
        let sheet = matches!(self, Self::Preferences(view) if shortcuts::back(view).is_some());
        let escape = layer_ui::dialog_escape(self.subpage(single_pane) || sheet, search.is_some(), search.is_some_and(|text| !text.is_empty()));
        match (self, escape) {
            (Self::NewDrawing(..), DialogEscape::ClearSearch) => Some(new_drawing(NewDrawingAction::Search { query: String::new() })),
            (Self::NewDrawing(..), _) => Some(new_drawing(NewDrawingAction::Back)),
            (Self::Preferences(_), DialogEscape::ClearSearch) => Some(preference(match search_item {
                Some(DialogItem::ShortcutSearch) => PreferenceAction::SearchShortcuts { query: String::new() },
                Some(DialogItem::PickerSearch) => PreferenceAction::SearchActionPicker { query: String::new() },
                _ => PreferenceAction::Search { query: String::new() },
            })),
            (Self::Preferences(_), DialogEscape::Back) => self.header(DialogHeaderAction::Back, single_pane),
            (Self::Preferences(_), DialogEscape::Cancel) => Some(UiAction::CloseSettings),
            (Self::ToolPicker(_), DialogEscape::ClearSearch) => Some(customize(CustomizationAction::PickerSearch { query: String::new() })),
            (Self::ToolPicker(_) | Self::ToolbarManager(_) | Self::CanvasSize(_) | Self::ImageSize(_) | Self::Workspace(_) | Self::Refine(_) | Self::Separation(_) | Self::Simplify(_), _) =>
                self.header(DialogHeaderAction::Cancel, single_pane),
            (Self::Export(export), _) => self.header(if export.view.page == ExportDialogPage::Root { DialogHeaderAction::Cancel } else { DialogHeaderAction::Back },
                single_pane),
            (Self::Properties(_), _) => self.header(DialogHeaderAction::Close, single_pane),
            (Self::ImportReport(_), _) => self.header(DialogHeaderAction::Close, single_pane),
            (Self::ImportSummary(_), _) => self.header(DialogHeaderAction::Close, single_pane),
            (Self::ImportFile(_), _) => self.header(DialogHeaderAction::Cancel, single_pane),
            (Self::ColorEditor(..), DialogEscape::ClearSearch) => Some(color(ColorEditorAction::Search { text: String::new() })),
            (Self::ColorEditor(..), DialogEscape::Back) => Some(color(ColorEditorAction::Back)),
            (Self::ColorEditor(..), DialogEscape::Cancel) => Some(color_dialog(ColorEditorDialogAction::Cancel)),
            (Self::ImportPrompt(_) | Self::Source(_) | Self::ColorChange(_), _) => self.header(DialogHeaderAction::Cancel, single_pane),
            (Self::ProfileManager(_), DialogEscape::ClearSearch) => Some(saved_profile(SavedProfileAction::Search { query: String::new() })),
            (Self::ProfileManager(_), _) => Some(saved_profile(SavedProfileAction::Close)),
            (Self::PalettePrompt(_), _) => Some(palette(PalettePromptAction::Cancel)),
            (Self::ToolbarPrompt(_), _) => Some(customize(CustomizationAction::CancelToolbar)),
            (Self::PaperPicker(_), _) => Some(paper(PaperPickerAction::Cancel)),
            (Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { .. }), DialogEscape::ClearSearch) =>
                Some(brush_library(BrushLibraryAction::UpdateAddBrushesQuery { query: String::new() })),
            (Self::BrushLibrarySheet(_), _) => Some(brush_library(BrushLibraryAction::CloseSheet)),
        }
    }

    fn dismiss(&self) -> Option<UiAction> {
        match self {
            Self::Workspace(view) => workspace::header(view, DialogHeaderAction::Cancel),
            _ => self.header(DialogHeaderAction::Cancel, true),
        }
    }

    fn header(&self, action: DialogHeaderAction, single_pane: bool) -> Option<UiAction> {
        match (self, action) {
            (Self::NewDrawing(..), DialogHeaderAction::Back) => Some(new_drawing(NewDrawingAction::Back)),
            (Self::NewDrawing(view, _), DialogHeaderAction::Cancel) => Some(new_drawing(view.close_action())),
            (Self::NewDrawing(view, _), DialogHeaderAction::Primary | DialogHeaderAction::Close) => Some(new_drawing(match &view.drawer {
                None => NewDrawingAction::Create,
                Some(NewDrawingDrawerView::Presets(browser)) if browser.save.is_some() => NewDrawingAction::SavePreset,
                Some(NewDrawingDrawerView::Presets(_)) => NewDrawingAction::UsePreset,
                Some(NewDrawingDrawerView::Paper { .. }) => NewDrawingAction::UsePaper,
                Some(NewDrawingDrawerView::PaperColor(_)) => NewDrawingAction::UsePaperColor,
            })),
            (Self::Preferences(view), DialogHeaderAction::Back) if shortcuts::back(view).is_some() => shortcuts::back(view).map(preference),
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
            (Self::Export(export), action) => {
                let save_preset = export.view.page == ExportDialogPage::SavePreset;
                Some(match action {
                    DialogHeaderAction::Back if save_preset => export_action(export, ExportDialogAction::PresetCancel),
                    DialogHeaderAction::Back => export_action(export, ExportDialogAction::Back),
                    DialogHeaderAction::Primary if save_preset => export_action(export, ExportDialogAction::SavePreset),
                    DialogHeaderAction::Primary => UiAction::RespondExportDialog { id: export.id, export: true },
                    DialogHeaderAction::Cancel | DialogHeaderAction::Close => UiAction::RespondExportDialog { id: export.id, export: false },
                })
            }
            (Self::Properties(properties), _) => Some(UiAction::RespondDocumentProperties { id: properties.id, appearance: false }),
            (Self::Workspace(_), _) => None,
            (Self::ColorEditor(..), DialogHeaderAction::Back) => Some(color(ColorEditorAction::Back)),
            (Self::ColorEditor(..), DialogHeaderAction::Cancel) => Some(color_dialog(ColorEditorDialogAction::Cancel)),
            (Self::ColorEditor(..), _) => Some(color_dialog(ColorEditorDialogAction::Apply)),
            (Self::Refine(_), DialogHeaderAction::Primary) => Some(refine(SelectionAction::ApplyResize)),
            (Self::Refine(_), _) => Some(refine(SelectionAction::CancelResize)),
            (Self::Separation(_), DialogHeaderAction::Primary) => Some(separation(FrequencySeparationAction::Apply)),
            (Self::Separation(_), _) => Some(separation(FrequencySeparationAction::Cancel)),
            (Self::Simplify(_), DialogHeaderAction::Primary) => Some(simplify(SimplifyPathsAction::Apply)),
            (Self::Simplify(_), _) => Some(simplify(SimplifyPathsAction::Cancel)),
            (Self::ImportPrompt(prompt), DialogHeaderAction::Primary) => Some(UiAction::ImportPrompt { id: prompt.id(), action: ImportPromptAction::Use }),
            (Self::ImportPrompt(prompt), _) => Some(UiAction::ImportPrompt { id: prompt.id(), action: ImportPromptAction::Cancel }),
            (Self::Source(view), DialogHeaderAction::Primary) => view.ready.then(|| UiAction::SourceDialog { id: view.id, action: SourceDialogAction::Apply }),
            (Self::Source(view), _) => Some(UiAction::SourceDialog { id: view.id, action: SourceDialogAction::Cancel }),
            (Self::ColorChange(view), DialogHeaderAction::Primary) => view.ready.then(|| color_change(view, ColorChangeDialogAction::Apply)),
            (Self::ColorChange(view), _) => Some(color_change(view, ColorChangeDialogAction::Cancel)),
            (Self::ProfileManager(_), _) => Some(saved_profile(SavedProfileAction::Close)),
            (Self::PalettePrompt(view), DialogHeaderAction::Primary | DialogHeaderAction::Close) => view.can_confirm.then(|| palette(PalettePromptAction::Confirm)),
            (Self::PalettePrompt(_), _) => Some(palette(PalettePromptAction::Cancel)),
            (Self::ToolbarPrompt(view), DialogHeaderAction::Primary | DialogHeaderAction::Close) => view.can_confirm.then(|| customize(CustomizationAction::ConfirmToolbar)),
            (Self::ToolbarPrompt(_), _) => Some(customize(CustomizationAction::CancelToolbar)),
            (Self::PaperPicker(view), DialogHeaderAction::Primary | DialogHeaderAction::Close) =>
                view.rename.as_ref().is_none_or(|rename| rename.can_confirm).then(|| paper(PaperPickerAction::Apply)),
            (Self::PaperPicker(_), _) => Some(paper(PaperPickerAction::Cancel)),
            (Self::BrushLibrarySheet(sheet), DialogHeaderAction::Primary | DialogHeaderAction::Close) => match sheet {
                BrushLibrarySheetView::DeleteSet { set, expected_generation, .. } => Some(brush_library(BrushLibraryAction::DeleteSet {
                    set: *set,
                    mode: DeleteSetMode::DeleteOwnReturnBuiltins,
                    expected_generation: Some(*expected_generation),
                })),
                BrushLibrarySheetView::AddBrushes { destination, selected_ids, .. } => {
                    (!selected_ids.is_empty()).then(|| brush_library(BrushLibraryAction::ConfirmAddBrushes {
                        destination: *destination,
                        ids: std::sync::Arc::from(selected_ids.as_slice()),
                    }))
                }
                BrushLibrarySheetView::RestoreLayout { .. } => Some(brush_library(BrushLibraryAction::RestoreBuiltinLayout)),
                BrushLibrarySheetView::Import { can_confirm, .. } => {
                    (*can_confirm).then(|| brush_library(BrushLibraryAction::ConfirmImportSheet))
                }
                BrushLibrarySheetView::RestoreBackup { can_confirm, .. } => {
                    (*can_confirm).then(|| brush_library(BrushLibraryAction::ConfirmRestoreBackupSheet))
                }
                BrushLibrarySheetView::RestoreTiles { rows, can_confirm, .. } => (*can_confirm).then(|| {
                    let changes = rows.iter().filter(|r| r.checked).map(|r| (r.set, r.add)).collect();
                    brush_library(BrushLibraryAction::ConfirmRestoreTiles { changes })
                }),
                BrushLibrarySheetView::AboutBrush { .. } => Some(brush_library(BrushLibraryAction::CloseSheet)),
                BrushLibrarySheetView::ExportAbr { target, .. } => Some(brush_library(BrushLibraryAction::ConfirmExportAbr { target: target.clone() })),
            },
            (Self::BrushLibrarySheet(_), _) => Some(brush_library(BrushLibraryAction::CloseSheet)),
            (Self::ImportReport(_), _) => Some(UiAction::ImportReport { action: ImportReportAction::Close }),
            (Self::ImportSummary(_), _) => Some(UiAction::Gallery { action: GalleryAction::ImportSummaryClose }),
            (Self::ImportFile(view), DialogHeaderAction::Primary | DialogHeaderAction::Close) => Some(UiAction::Gallery { action: view.confirm.clone() }),
            (Self::ImportFile(view), _) => Some(UiAction::Gallery { action: view.cancel.clone() }),
        }
    }

    pub(crate) fn context_menu(&self, part: FormPart<DialogItem>) -> Option<ContextMenu> {
        use DialogItem as D;
        use FormTarget as T;
        let command = |label: &str, action| ContextMenuItem::command(label.to_owned(), action);
        match (self, part.item, part.target) {
            (Self::PaperPicker(view), D::PaperChoices, T::Option(index)) => {
                let tile = view.picker.tiles.get(index).filter(|tile| !tile.actions.is_empty())?;
                let items = tile.actions.iter().enumerate().map(|(action, item)| command(&item.label, paper(PaperPickerAction::Tile { index, action }))).collect();
                Some(ContextMenu { title: tile.label.to_string(), sections: vec![items] })
            }
            (Self::NewDrawing(view, _), D::PresetTiles, T::Option(index)) => {
                let Some(NewDrawingDrawerView::Presets(browser)) = &view.drawer else { return None };
                let tile = browser.tiles.get(index).filter(|tile| tile.own)?;
                Some(ContextMenu { title: tile.name.clone(), sections: vec![vec![
                    command(&view.copy.rename, new_drawing(NewDrawingAction::RenamePreset { index })),
                    command(&view.copy.delete, new_drawing(NewDrawingAction::DeletePreset { index })),
                ]] })
            }
            (Self::NewDrawing(view, _), D::PaperColors, T::Option(index)) => {
                let Some(NewDrawingDrawerView::PaperColor(drawer)) = &view.drawer else { return None };
                let choice = drawer.palette.get(index)?;
                Some(ContextMenu { title: choice.name.to_string(), sections: vec![vec![command(&view.copy.delete, new_drawing(NewDrawingAction::RemovePaperColor { index }))]] })
            }
            _ => None,
        }
    }

    pub(crate) fn activate(&self, part: FormPart<DialogItem>, single_pane: bool, fields: &FormHost<DialogItem>, library: Library<'_>) -> Option<Activation> {
        use DialogItem as D;
        use FormTarget as T;
        let action = |action| Some(Activation::Action(new_drawing(action)));
        match (self, part.item, part.target) {
            (Self::Workspace(view), D::Header(header), _) => workspace::header(view, header).map(Activation::Action),
            (Self::Workspace(view), _, _) => workspace::activate(view, part, single_pane, fields),
            (Self::Export(export), D::PromptHeader(DialogHeaderAction::Primary), _) =>
                export.view.name_valid.then(|| Activation::Action(export_action(export, ExportDialogAction::SavePreset))),
            (Self::Export(export), D::PromptHeader(_), _) => Some(Activation::Action(export_action(export, ExportDialogAction::PresetCancel))),
            (_, D::Header(header), _) => self.header(header, single_pane).map(Activation::Action),
            (_, item, target) if let Some(activation) = self.color_form().and_then(|form| form.activate(item, target)) => Some(activation),
            (Self::NewDrawing(view, _), item, target) => {
                let setup = &view.setup;
                match (item, target, &view.drawer) {
                    (D::Link, _, _) => action(NewDrawingAction::Linked { linked: !view.linked }),
                    (D::Unit, _, _) => Some(menu(&view.copy.unit, view.units.iter().map(|c| (c.value, c.label.to_string(), true)), setup.unit,
                        |unit| new_drawing(NewDrawingAction::Unit { unit }))),
                    (D::Orientation, T::Option(index), _) => action(NewDrawingAction::Orientation {
                        orientation: if index == 0 { Orientation::Portrait } else { Orientation::Landscape } }),
                    (D::Resolution, T::Activate, _) => Some(menu(&view.copy.common_resolutions,
                        view.resolutions.iter().map(|c| (c.value, format!("{} · {}", c.label, c.purpose), c.enabled)), setup.resolution,
                        |value| new_drawing(NewDrawingAction::Resolution { value: f64::from(value) }))),
                    (D::Space, _, _) => Some(menu(&view.copy.space, view.spaces.iter().map(|c| (c.value, c.label.to_string(), true)), setup.color.space,
                        |space| new_drawing(NewDrawingAction::Space { space }))),
                    (D::Depth, _, _) => Some(menu(&view.copy.depth, view.depths.iter().map(|c| (c.value, c.label.to_string(), true)), setup.color.depth,
                        |depth| new_drawing(NewDrawingAction::Depth { depth }))),
                    (D::Blending, _, _) => Some(menu(&view.copy.blending, view.blendings.iter().map(|c| (c.value, c.label.to_string(), true)), setup.blend_space,
                        |blending| new_drawing(NewDrawingAction::Blending { blending }))),
                    (D::Presets | D::Preview, _, _) => action(NewDrawingAction::Presets),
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
                    (D::Transparent, T::Option(index), Some(NewDrawingDrawerView::PaperColor(_))) => action(NewDrawingAction::Transparent { transparent: index == 1 }),
                    (D::PaperColors, T::Option(index), Some(NewDrawingDrawerView::PaperColor(drawer))) =>
                        action(NewDrawingAction::PaperColorValue { color: drawer.palette.get(index)?.color }),
                    (D::PaperColors, T::Activate, _) => action(NewDrawingAction::AddPaperColor),
                    (D::PaperImport, _, _) => action(NewDrawingAction::ImportPaper),
                    _ => None,
                }
            }
            (Self::Preferences(view), item, target) if let Some(activation) = shortcuts::activate(view, item, target) => Some(activation),
            (Self::Preferences(view), D::Search, T::Activate) => Some(Activation::Action(preference(PreferenceAction::ToggleSearch { open: !view.searching }))),
            (Self::Preferences(view), D::Pages, T::Option(index)) => Some(Activation::Action(preference(PreferenceAction::Page { page: view.pages.get(index)?.id }))),
            (Self::Preferences(view), D::Results, T::Option(index)) => Some(Activation::Action(preference(view.search_results.get(index)?.action.clone()))),
            (Self::Preferences(view), D::Preference(id), target) => {
                let row = view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.id == id)?;
                let edit = |value| Some(Activation::Action(preference(PreferenceAction::Edit { id, value })));
                match (&row.kind, target) {
                    (PreferenceKind::Switch { active }, _) => edit(PreferenceValue::Bool(!active)),
                    (PreferenceKind::Choice { options, selected, presentation: ChoicePresentation::Dropdown, .. }, T::Activate | T::Row) => Some(menu(&row.title,
                        options.iter().enumerate().map(|(index, label)| (index as u32, label.clone(), true)), *selected,
                        |choice| preference(PreferenceAction::Edit { id, value: PreferenceValue::Choice(choice) }))),
                    (PreferenceKind::Choice { .. }, T::Option(index)) => edit(PreferenceValue::Choice(index as u32)),
                    (PreferenceKind::Swatches { swatches, .. }, T::Option(index)) if swatches.get(index)?.custom =>
                        Some(Activation::Action(preference(PreferenceAction::EditCustom { id }))),
                    (PreferenceKind::Swatches { swatches, .. }, T::Option(index)) => edit(PreferenceValue::Text(swatches.get(index)?.value.clone())),
                    (PreferenceKind::Action { action, .. }, _) => Some(Activation::Action((**action).clone())),
                    (PreferenceKind::Link { link, .. }, _) => Some(Activation::Action(UiAction::Invoke { command: link.command() })),
                    (PreferenceKind::Info { value }, T::Activate) => Some(Activation::Copy { text: value.clone(), target: CopyTarget::Preference(id) }),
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
            (Self::Export(export), item, target) => export_activation(export, item, target, library),
            (Self::Properties(properties), D::PropertiesAppearance, _) =>
                Some(Activation::Action(UiAction::RespondDocumentProperties { id: properties.id, appearance: true })),
            (Self::PaperPicker(_), D::PaperChoices, T::Option(index)) => Some(Activation::Action(paper(PaperPickerAction::Pick { index }))),
            (Self::PaperPicker(view), D::PaperAction(action), _) => Some(Activation::Action(paper(PaperPickerAction::Tile { index: view.selected?, action }))),
            (Self::PaperPicker(_), D::PaperImport, _) => Some(Activation::Action(paper(PaperPickerAction::Import))),
            (Self::ColorEditor(view, _), item, target) => {
                let edit = |action| Some(Activation::Action(color(action)));
                let editor = &view.form.editor;
                match (item, target) {
                    (D::ColorRecent, T::Option(index)) => edit(ColorEditorAction::Color { color: view.recent.get(index)?.color }),
                    (D::ColorSwatches, _) => edit(ColorEditorAction::ToggleSwatches),
                    (D::ColorPick, _) => Some(Activation::Action(color_dialog(ColorEditorDialogAction::Pick))),
                    (D::ColorSheet(section), T::Option(index)) =>
                        edit(ColorEditorAction::Color { color: view.sheet.as_ref()?.sections.get(section)?.tiles.get(index)?.color }),
                    (D::ColorSheet(section), T::Activate) => {
                        let palette = view.sheet.as_ref()?.sections.get(section)?.palette?;
                        let action = ColorLibraryAction::Store { palette, name: String::new(), color: editor.value };
                        Some(Activation::Action(UiAction::Color { action: ColorAction::Library { action } }))
                    }
                    _ => None,
                }
            }
            (Self::ImportPrompt(ImportPromptView::Interpret { id, label, choices, selected, purpose, .. }), D::InterpretProfile, _) =>
                Some(with_library(menu(label, choices.iter().enumerate().map(|(index, name)| (index, name.clone(), true)), *selected,
                    |index| UiAction::ImportPrompt { id: *id, action: ImportPromptAction::Pick { index } }), purpose, library, ProfileTarget::Interpret { id: *id })),
            (Self::Source(SourceDialogView { id, profile: Some((label, choices, selected)), .. }), D::SourceProfile, _) =>
                Some(menu(label, choices.iter().enumerate().map(|(index, name)| (index, name.clone(), true)), *selected,
                    |index| UiAction::SourceDialog { id: *id, action: SourceDialogAction::Pick { index } })),
            (Self::ColorChange(view), item, _) => color_change_activation(view, item),
            (Self::ProfileManager(view), item, target) => profile_manager_activation(view, item, target),
            (Self::Preferences(_), D::ProfileLibrary, _) => Some(Activation::Action(saved_profile(SavedProfileAction::Manage))),
            (Self::ImportPrompt(prompt @ ImportPromptView::Package { .. }), D::PackageCopy | D::PackageExport, _) => Some(Activation::Action(UiAction::ImportPrompt {
                id: prompt.id(), action: ImportPromptAction::Package { action: if part.item == D::PackageCopy { PackageAction::CopyOriginal } else { PackageAction::ExportPreview } },
            })),
            (Self::BrushLibrarySheet(sheet), item, target) => match (sheet, item, target) {
                (BrushLibrarySheetView::DeleteSet { destination_label, destination, destinations, .. }, D::LibraryDeleteDestination, _) => {
                    let current = destination.and_then(|key| destinations.iter().position(|d| d.key == key)).unwrap_or(usize::MAX);
                    let loc = library.1;
                    Some(menu(destination_label, destinations.iter().enumerate().map(|(i, d)| {
                        (i, format!("{} › {}", layer_ui::brush_library::library_tool_label(d.tool, loc), d.label), true)
                    }), current, |i| brush_library(BrushLibraryAction::SetDeleteSetDestination { destination: Some(destinations[i].key) })))
                }
                (BrushLibrarySheetView::DeleteSet { set, destination: Some(dest), expected_generation, .. }, D::LibraryDeleteMove, _) => {
                    Some(Activation::Action(brush_library(BrushLibraryAction::DeleteSet {
                        set: *set,
                        mode: DeleteSetMode::MoveTo { destination: *dest },
                        expected_generation: Some(*expected_generation),
                    })))
                }
                (BrushLibrarySheetView::AddBrushes { groups, .. }, D::LibraryAddGroup(gi), T::Option(index)) => {
                    let id = groups.get(gi)?.brushes.get(index)?.id;
                    Some(Activation::Action(brush_library(BrushLibraryAction::ToggleAddBrushesCandidate { id })))
                }
                (BrushLibrarySheetView::Import { files, destination_field_label, .. }, D::LibraryImportDestination(fi), _) => {
                    let file = files.get(fi)?;
                    let current = file.destination_options.iter().position(|o| o.selected).unwrap_or(usize::MAX);
                    let file_index = file.file_index;
                    Some(menu(destination_field_label, file.destination_options.iter().enumerate().map(|(i, o)| (i, o.label.clone(), o.enabled)), current,
                        |i| brush_library(BrushLibraryAction::SetImportDestination { file_index, destination: file.destination_options[i].destination.clone() })))
                }
                (BrushLibrarySheetView::Import { files, .. }, D::LibraryImportSelectAll(fi), _) => {
                    let file = files.get(fi)?;
                    Some(Activation::Action(brush_library(BrushLibraryAction::SetImportFileAll { file_index: file.file_index, selected: !file.all_selected })))
                }
                (BrushLibrarySheetView::Import { files, .. }, D::LibraryImportBrushes(fi), T::Option(index)) => {
                    let file = files.get(fi)?;
                    Some(Activation::Action(brush_library(BrushLibraryAction::ToggleImportBrush { file_index: file.file_index, uid: file.brushes.get(index)?.uid })))
                }
                (BrushLibrarySheetView::RestoreBackup { .. }, D::LibraryRestoreMode, T::Option(index)) => {
                    let mode = match index { 0 => layer_ui::RestoreBackupMode::Merge, 1 => layer_ui::RestoreBackupMode::Replace, _ => return None };
                    Some(Activation::Action(brush_library(BrushLibraryAction::SetRestoreBackupMode { mode })))
                }
                (BrushLibrarySheetView::RestoreTiles { rows, .. }, D::LibraryRestoreTiles, T::Option(index)) =>
                    Some(Activation::Action(brush_library(BrushLibraryAction::ToggleRestoreTile { set: rows.get(index)?.set }))),
                _ => None,
            },
            (Self::ImportReport(view), item, target) => import_report_activation(view, item, target),
            (Self::ImportSummary(view), item, target) => import_summary_activation(view, item, target),
            _ => None,
        }
    }

    pub(crate) fn scrub(&self, item: DialogItem, phase: PointerPhase, pixels: f32, modifiers: KeyModifiers) -> Option<UiAction> {
        let form = self.color_form()?;
        match phase {
            PointerPhase::Move => form.scrub(item, pixels, modifiers),
            phase => form.end_scrub(item, phase == PointerPhase::Cancel),
        }
    }

    pub(crate) fn step(&self, item: DialogItem, steps: f32, modifiers: KeyModifiers) -> Option<UiAction> {
        self.color_form()?.step(item, steps, modifiers)
    }

    pub(crate) fn contact(&self, item: DialogItem, phase: PointerPhase, point: [f32; 2], start: [f32; 2], rect: Rect) -> Option<UiAction> {
        if !matches!(phase, PointerPhase::Down | PointerPhase::Move) { return None; }
        self.color_form()?.contact(item, point, start, rect)
    }

    pub(crate) fn clipboard(&self, command: ctk::text_edit::ClipboardCommand) -> Option<ctk::Effect> {
        let Self::ColorEditor(view, _) = self else { return None };
        match command {
            ctk::text_edit::ClipboardCommand::Copy => Some(ctk::Effect::WriteClipboardText(view.form.editor.hex.clone())),
            ctk::text_edit::ClipboardCommand::Paste => Some(ctk::Effect::ReadClipboardText(PAGE_DIALOG_NODE_ID)),
            ctk::text_edit::ClipboardCommand::Cut => None,
        }
    }

    pub(crate) fn paste(&self, text: String) -> Option<UiAction> {
        matches!(self, Self::ColorEditor(..)).then(|| color(ColorEditorAction::Text { text, row: None }))
    }

    pub(crate) fn key(&self, item: DialogItem, key: &ctk::KeyPress) -> Option<UiAction> {
        match self { Self::Preferences(_) => shortcuts::search_key(item, key), _ => None }
    }

    pub(crate) fn commit(&self, item: DialogItem, event: &TextFieldEvent, fields: &FormHost<DialogItem>) -> Option<UiAction> {
        if let Self::Workspace(view) = self { return workspace::commit(view, item, event, fields); }
        if let (Self::ProfileManager(_), DialogItem::ProfileSearch, TextFieldEvent::Edited(query)) = (self, item, event) {
            return Some(saved_profile(SavedProfileAction::Search { query: query.clone() }));
        }
        if let (Self::Preferences(view), DialogItem::Preference(id)) = (self, item) {
            return preference_swatch_commit(view, id, event);
        }
        match (self, event) {
            (Self::ToolPicker(view), TextFieldEvent::Submitted(_)) => return view.can_confirm.then(|| customize(CustomizationAction::ConfirmTools)),
            (Self::Export(export), TextFieldEvent::Submitted(_)) => return export.view.name_valid.then(|| export_action(export, ExportDialogAction::SavePreset)),
            (Self::NewDrawing(..), TextFieldEvent::Submitted(_)) if matches!(item, DialogItem::Name | DialogItem::PresetName) => return self.header(DialogHeaderAction::Primary, false),
            _ => {}
        }
        if let Some(action) = shortcuts::commit(item, event) { return Some(action); }
        if let (Self::ColorEditor(..), DialogItem::ColorSearch, TextFieldEvent::Edited(text)) = (self, item, event) {
            return Some(color(ColorEditorAction::Search { text: text.clone() }));
        }
        if let Some(action) = self.color_form().and_then(|form| form.commit(item, event)) { return Some(action); }
        if let (Self::PaperPicker(_), DialogItem::PaperName) = (self, item) {
            return match event {
                TextFieldEvent::Edited(text) => Some(paper(PaperPickerAction::Name { text: text.clone() })),
                TextFieldEvent::Submitted(_) => self.header(DialogHeaderAction::Primary, false),
                _ => None,
            };
        }
        if let Self::ToolbarPrompt(view) = self {
            return match event {
                TextFieldEvent::Edited(text) => Some(customize(CustomizationAction::ToolbarName { name: text.clone() })),
                TextFieldEvent::Submitted(_) => self.header(DialogHeaderAction::Primary, false),
                _ => None,
            }.filter(|_| view.name.is_some());
        }
        if let Self::PalettePrompt(view) = self {
            return match event {
                TextFieldEvent::Edited(text) => Some(palette(PalettePromptAction::Name { text: text.clone() })),
                TextFieldEvent::Submitted(_) => self.header(DialogHeaderAction::Primary, false),
                _ => None,
            }.filter(|_| view.name.is_some());
        }
        let TextFieldEvent::Edited(text) = event else { return None };
        let text = text.clone();
        match (self, item) {
            (Self::NewDrawing(..), DialogItem::Name) => Some(new_drawing(NewDrawingAction::Name { text })),
            (Self::NewDrawing(..), DialogItem::PresetSearch) => Some(new_drawing(NewDrawingAction::Search { query: text })),
            (Self::NewDrawing(..), DialogItem::PresetName) => Some(new_drawing(NewDrawingAction::PresetName { text })),
            (Self::Preferences(_), DialogItem::Search) => Some(preference(PreferenceAction::Search { query: text })),
            (Self::ToolPicker(_), DialogItem::ToolSearch) => Some(customize(CustomizationAction::PickerSearch { query: text })),
            (Self::ToolPicker(_), DialogItem::ToolName) => Some(customize(CustomizationAction::PickerName { name: text })),
            (Self::Export(export), DialogItem::ExportPresetName) => Some(export_action(export, ExportDialogAction::Name { value: text })),
            (Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { .. }), DialogItem::LibraryAddSearch) =>
                Some(brush_library(BrushLibraryAction::UpdateAddBrushesQuery { query: text })),
            _ => None,
        }
    }

    pub(crate) fn reorderable(&self, item: DialogItem) -> Option<usize> {
        match self { Self::Workspace(view) => workspace::reorderable(view, item).then_some(view.rows.len()), _ => None }
    }

    pub(crate) fn reorder(&self, from: usize, to: usize) -> Option<UiAction> {
        match self { Self::Workspace(view) => workspace::reorder(view, from, to), _ => None }
    }

    pub(crate) fn number(&self, item: DialogItem, value: f64) -> Option<UiAction> {
        match (self, item) {
            (Self::NewDrawing(..), DialogItem::Width) => Some(new_drawing(NewDrawingAction::Width { value })),
            (Self::NewDrawing(..), DialogItem::Height) => Some(new_drawing(NewDrawingAction::Height { value })),
            (Self::NewDrawing(..), DialogItem::Resolution) => Some(new_drawing(NewDrawingAction::Resolution { value })),
            (Self::NewDrawing(..), DialogItem::Relief) => Some(new_drawing(NewDrawingAction::PaperRelief { value })),
            (Self::Preferences(_), DialogItem::Preference(id)) => Some(preference(PreferenceAction::Edit { id, value: PreferenceValue::Number(value as f32) })),
            (Self::CanvasSize(_), DialogItem::Width) => Some(canvas_size(CanvasSizeAction::Width { value })),
            (Self::CanvasSize(_), DialogItem::Height) => Some(canvas_size(CanvasSizeAction::Height { value })),
            (Self::ImageSize(_), DialogItem::Width) => Some(image_size(ImageSizeAction::Width { value })),
            (Self::ImageSize(_), DialogItem::Height) => Some(image_size(ImageSizeAction::Height { value })),
            (Self::ImageSize(_), DialogItem::Resolution) => Some(image_size(ImageSizeAction::Resolution { value })),
            (Self::Export(export), DialogItem::ExportQuality) => Some(export_action(export, ExportDialogAction::Edit { action: ExportDraftAction::Quality(value as u8) })),
            (Self::Export(export), DialogItem::ExportWidth) => Some(export_action(export, ExportDialogAction::Bound { axis: 0, value: value as u32 })),
            (Self::Export(export), DialogItem::ExportHeight) => Some(export_action(export, ExportDialogAction::Bound { axis: 1, value: value as u32 })),
            (Self::Export(export), DialogItem::ExportPpi) => Some(export_action(export, ExportDialogAction::Ppi { value: value as u32 })),
            (Self::Refine(_), DialogItem::Radius) => Some(refine(SelectionAction::ResizeRadius { radius: value as f32 })),
            (Self::Separation(_), DialogItem::Radius) => Some(separation(FrequencySeparationAction::Radius { radius: value as f32 })),
            (Self::Simplify(_), DialogItem::Radius) => Some(simplify(SimplifyPathsAction::Tolerance { tolerance: value as f32 })),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page(
        &self, fields: &'a FormHost<DialogItem>, labels: (&'a str, &'a str, &'a str, &'a str), presentation: DialogPresentation,
        pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal, copied: Option<CopyTarget>,
        swatches: &'a crate::panels::PanelSharedData,
    ) -> Option<PageDialog<'a, DialogItem, PropertyTarget>> {
        let single_pane = presentation.single_pane();
        let (intent, title, natural, side, form) = match *self {
            Self::NewDrawing(view, display) => {
                let (title, form) = new_drawing_form(view, display, fields);
                (view.dialog, title, layer_ui::NEW_DRAWING_DIALOG_SIZE, None, form)
            }
            Self::Preferences(view) => {
                let pages = FormBlock::List { id: DialogItem::Pages, entries: view.pages.iter().map(|page| FormEntry {
                    icon: Some(page.id.icon()), selected: !single_pane && page.id == view.page, ..entry(&page.title)
                }).collect() };
                let search = view.searching.then(|| row(DialogItem::Search, "", FormControl::Field { field: fields.field(DialogItem::Search), placeholder: &view.search_placeholder, unit: "", steps: false }));
                let navigation = Form { blocks: search.into_iter().chain([pages]).collect() };
                let subpage = self.subpage(single_pane);
                let page_title = view.pages.iter().find(|page| page.id == view.page).map_or(view.title.as_str(), |page| page.title.as_str());
                let title = match () {
                    _ if subpage => view.navigation.title.as_deref().unwrap_or(page_title),
                    _ if single_pane => &view.title,
                    _ => page_title,
                };
                let (side, form) = if single_pane && !subpage {
                    (None, navigation)
                } else if single_pane {
                    (None, preferences_form(view, fields, copied))
                } else {
                    (Some(PageSidebar { kind: PaneKind::Sidebar, title: &view.title, start: Some(search_toggle(view)), form: navigation }), preferences_form(view, fields, copied))
                };
                (view.dialog, title, layer_ui::PREFERENCES_DIALOG_SIZE, side, form)
            }
            Self::ToolPicker(view) => (view.dialog, &*view.title, layer_ui::TOOL_PICKER_DIALOG_SIZE, None, tool_picker_form(view, fields)),
            Self::ToolbarManager(view) => (view.dialog, &*view.title, layer_ui::TOOLBAR_MANAGER_DIALOG_SIZE, None, toolbar_manager_form(view)),
            Self::CanvasSize(view) => (view.dialog, &*view.title, [0.0; 2], None, canvas_size_form(view, fields)),
            Self::ImageSize(view) => (view.dialog, &*view.title, [0.0; 2], None, image_size_form(view, fields)),
            Self::Export(export) => {
                let (title, form) = export_form(&export.view, fields);
                (export.view.dialog, title, layer_ui::EXPORT_DIALOG_SIZE, None, form)
            }
            Self::Properties(properties) =>
                (properties.view.dialog, &*properties.view.title, layer_ui::DOCUMENT_PROPERTIES_DIALOG_SIZE, None, properties_form(&properties.view)),
            Self::ImportReport(view) =>
                (view.dialog, &*view.title, layer_ui::IMPORT_REPORT_DIALOG_SIZE, None, import_report_form(view)),
            Self::ImportSummary(view) =>
                (view.dialog, &*view.title, GALLERY_IMPORT_SUMMARY_DIALOG_SIZE, None, import_summary_form(view)),
            Self::Workspace(view) => workspace::page(view, fields, single_pane)?,
            Self::ColorEditor(view, display) => {
                let title = if view.sheet.is_some() && view.form.editor.route == ColorEditorRoute::Swatches { "" } else { &*view.form.copy.edit };
                (view.form.editor.dialog, title, layer_ui::COLOR_EDITOR_DIALOG_SIZE, None, color_editor_form(view, display, fields, copied))
            }
            Self::Refine(view) => (view.dialog, view.title, [0.0; 2], None, preview_form(fields, view.label, &view.numeric, view.radius)),
            Self::Separation(view) => (view.dialog, view.title, [0.0; 2], None, preview_form(fields, view.label, &view.numeric, view.radius)),
            Self::Simplify(view) => (view.dialog, &*view.title, [0.0; 2], None, preview_form(fields, &view.label, &view.numeric, view.tolerance)),
            Self::ImportPrompt(prompt) => import_prompt_form(prompt),
            Self::Source(view) => (view.dialog, &*view.title, [0.0; 2], None, source_form(view)),
            Self::ColorChange(view) => (view.dialog, &*view.title, [0.0; 2], None, color_change_form(view)),
            Self::ProfileManager(view) => (view.dialog, &*view.title, view.size, None, profile_manager_form(view, fields)),
            Self::PaperPicker(view) => match &view.rename {
                Some(rename) => (view.picker.dialog, rename.title.as_str(), layer_ui::PAPER_PICKER_DIALOG_SIZE, None, Form { blocks: vec![
                    row(DialogItem::PaperName, &rename.name_label, FormControl::Field { field: fields.field(DialogItem::PaperName), placeholder: &rename.name_label, unit: "", steps: false }),
                ] }),
                None => (view.picker.dialog, &*view.title, layer_ui::PAPER_PICKER_DIALOG_SIZE, None, paper_picker_form(view, fields)),
            },
            Self::ImportFile(view) => (view.dialog, view.title.as_str(), [0.0; 2], None, Form { blocks: vec![FormBlock::Note(view.message.as_str())] }),
            Self::ToolbarPrompt(view) => {
                let mut blocks: Vec<_> = (!view.message.is_empty()).then_some(FormBlock::Note(view.message.as_str())).into_iter().collect();
                blocks.extend(view.name.as_ref().map(|_| FormBlock::Row(FormRow { id: DialogItem::PromptName, label: "", description: "",
                    control: FormControl::Field { field: fields.field(DialogItem::PromptName), placeholder: &view.name_label, unit: "", steps: false }, enabled: true })));
                blocks.extend(view.error.as_deref().map(FormBlock::Error));
                (view.dialog, &*view.title, [0.0; 2], None, Form { blocks })
            }
            Self::PalettePrompt(view) => {
                let mut blocks: Vec<_> = view.name.as_ref().map(|_| FormBlock::Row(FormRow { id: DialogItem::PaletteName, label: "", description: "",
                    control: FormControl::Field { field: fields.field(DialogItem::PaletteName), placeholder: &view.name_label, unit: "", steps: false }, enabled: true }))
                    .into_iter().collect();
                blocks.extend((!view.message.is_empty()).then(|| FormBlock::Note(&view.message)));
                blocks.extend(view.error.as_deref().map(FormBlock::Error));
                (view.dialog, &*view.title, [0.0; 2], None, Form { blocks })
            }
            Self::BrushLibrarySheet(sheet) => match sheet {
                BrushLibrarySheetView::DeleteSet { has_brushes, title, body, destination_label, destination_name, no_destination_reason, .. } => {
                    let mut blocks = Vec::new();
                    if *has_brushes {
                        blocks.push(FormBlock::Note(body));
                        if let Some(reason) = no_destination_reason {
                            blocks.push(FormBlock::Note(reason));
                        } else {
                            blocks.push(row(DialogItem::LibraryDeleteDestination, destination_label, FormControl::Menu(destination_name)));
                        }
                    }
                    (DialogIntent::alert_editor(Some(DialogPrimary::Action), true), title.as_str(), [0.0; 2], None, Form { blocks })
                }
                BrushLibrarySheetView::AddBrushes { title, search_placeholder, groups, .. } => {
                    let mut blocks = vec![row(DialogItem::LibraryAddSearch, "", FormControl::Field {
                        field: fields.field(DialogItem::LibraryAddSearch),
                        placeholder: search_placeholder,
                        unit: "",
                        steps: false,
                    })];
                    blocks.push(FormBlock::Break);
                    for (gi, group) in groups.iter().enumerate() {
                        blocks.push(FormBlock::Heading(&group.heading));
                        blocks.push(FormBlock::Checks {
                            id: DialogItem::LibraryAddGroup(gi),
                            entries: group.brushes.iter().map(|b| FormEntry {
                                icon: Some(b.icon),
                                selected: b.selected,
                                ..entry(&b.label)
                            }).collect(),
                        });
                    }
                    (DialogIntent::editor(Some(DialogPrimary::Action)), title.as_ref(), layer_ui::TOOL_PICKER_DIALOG_SIZE, None, Form { blocks })
                }
                BrushLibrarySheetView::RestoreLayout { title, body, .. } => {
                    (DialogIntent::alert(), title.as_ref(), [0.0; 2], None, Form { blocks: vec![FormBlock::Note(body)] })
                }
                BrushLibrarySheetView::Import { title, mixed_note, capacity_error, files, destination_field_label, select_all_label, select_none_label, .. } => {
                    let mut blocks: Vec<_> = mixed_note.as_deref().map(FormBlock::Note).into_iter()
                        .chain(capacity_error.as_deref().map(FormBlock::Error)).collect();
                    for (fi, file) in files.iter().enumerate() {
                        if fi > 0 { blocks.push(FormBlock::Break); }
                        blocks.push(FormBlock::Heading(&file.source_name));
                        if let Some(reason) = &file.unreadable_reason { blocks.push(FormBlock::Error(reason)); continue; }
                        if let Some(reason) = &file.dropped_refusal { blocks.push(FormBlock::Error(reason)); }
                        for note in &file.notes { blocks.push(FormBlock::Note(note)); }
                        blocks.push(row(DialogItem::LibraryImportDestination(fi), destination_field_label, FormControl::Menu(&file.destination_label)));
                        blocks.push(row(DialogItem::LibraryImportSelectAll(fi), "", FormControl::Action(if file.all_selected { select_none_label } else { select_all_label })));
                        blocks.push(FormBlock::Checks {
                            id: DialogItem::LibraryImportBrushes(fi),
                            entries: file.brushes.iter().map(|b| {
                                let (image, marked) = match swatches.brush_swatch(b.swatch_id) {
                                    Some(layer_ui_kit::components::controls::BrushSwatchTexture::Bundled(t)) => (Some(t), true),
                                    Some(layer_ui_kit::components::controls::BrushSwatchTexture::Mask(t)) => (Some(t), false),
                                    None => (None, false),
                                };
                                FormEntry { icon: Some(b.icon), image, image_key: Some(u64::from(b.swatch_id)), mask: true, marked, selected: b.selected, ..entry(&b.label) }
                            }).collect(),
                        });
                    }
                    (DialogIntent::editor(Some(DialogPrimary::Action)), title.as_ref(), layer_ui::TOOL_PICKER_DIALOG_SIZE, None, Form { blocks })
                }
                BrushLibrarySheetView::RestoreBackup { title, body, source_name, mode, merge_label, merge_detail, replace_label, replace_detail, mixed_note, capacity_error, .. } => {
                    let detail = if *mode == layer_ui::RestoreBackupMode::Merge { merge_detail } else { replace_detail };
                    let blocks = [
                        Some(FormBlock::Heading(source_name)),
                        Some(FormBlock::Note(body)),
                        mixed_note.as_deref().map(FormBlock::Note),
                        capacity_error.as_deref().map(FormBlock::Error),
                        Some(FormBlock::Choices {
                            id: DialogItem::LibraryRestoreMode,
                            entries: vec![
                                FormEntry { selected: *mode == layer_ui::RestoreBackupMode::Merge, ..entry(merge_label) },
                                FormEntry { selected: *mode == layer_ui::RestoreBackupMode::Replace, ..entry(replace_label) },
                            ],
                        }),
                        Some(FormBlock::Note(detail)),
                    ].into_iter().flatten().collect();
                    (DialogIntent::editor(Some(DialogPrimary::Action)), title.as_ref(), layer_ui::DOCUMENT_PROPERTIES_DIALOG_SIZE, None, Form { blocks })
                }
                BrushLibrarySheetView::RestoreTiles { title, body, rows, skipped_note, .. } => {
                    let blocks = [Some(FormBlock::Note(body)), Some(FormBlock::Checks {
                        id: DialogItem::LibraryRestoreTiles,
                        entries: rows.iter().map(|r| FormEntry { selected: r.checked, ..entry(&r.label) }).collect(),
                    }), skipped_note.as_deref().map(FormBlock::Note)].into_iter().flatten().collect();
                    (DialogIntent::editor(Some(DialogPrimary::Action)), title.as_ref(), layer_ui::DOCUMENT_PROPERTIES_DIALOG_SIZE, None, Form { blocks })
                }
                BrushLibrarySheetView::AboutBrush { title, fields, empty_note } => {
                    let blocks = match empty_note {
                        Some(note) => vec![FormBlock::Note(note)],
                        None => fields.iter().enumerate().map(|(i, f)| row(DialogItem::LibraryAboutField(i), &f.label, FormControl::Value(&f.value))).collect(),
                    };
                    (DialogIntent::editor(Some(DialogPrimary::Close)), title.as_str(), layer_ui::DOCUMENT_PROPERTIES_DIALOG_SIZE, None, Form { blocks })
                }
                BrushLibrarySheetView::ExportAbr { title, body, notes, .. } => {
                    let mut blocks = Vec::with_capacity(1 + notes.len());
                    blocks.push(FormBlock::Note(body));
                    for note in notes { blocks.push(FormBlock::Note(note)); }
                    (DialogIntent::editor(Some(DialogPrimary::Action)), title.as_ref(), layer_ui::DOCUMENT_PROPERTIES_DIALOG_SIZE, None, Form { blocks })
                }
            },
        };
        let mut header = intent.header(self.subpage(single_pane));
        if let Self::Export(export) = self && export.view.page != ExportDialogPage::Root { header.end = Some(DialogHeaderAction::Close); }
        let done = |action| (single_pane || matches!(self, Self::ImportReport(_) | Self::ImportSummary(_))) && action == DialogHeaderAction::Close && intent.primary == Some(layer_ui::DialogPrimary::Close);
        let button = |action: DialogHeaderAction| {
            let item = FormPart { item: DialogItem::Header(action), target: FormTarget::Activate };
            let (label, enabled, class) = match self {
                _ if done(action) => (labels.3, true, CapyButton::Accent),
                Self::Workspace(view) => workspace::header_label(view, action, labels.0),
                _ => self.header_label(action, labels),
            };
            let kind = match action {
                DialogHeaderAction::Back => PageButtonKind::Back,
                DialogHeaderAction::Close if !done(action) => PageButtonKind::Close,
                DialogHeaderAction::Close | DialogHeaderAction::Cancel | DialogHeaderAction::Primary => PageButtonKind::Text,
            };
            PageButton { item, label, icon: None, kind, class, enabled }
        };
        let style = match self {
            Self::Preferences(_) => FormStyle::Preferences,
            Self::ColorEditor(..) => FormStyle::Picker,
            Self::NewDrawing(..) | Self::ToolbarPrompt(_) | Self::ImportFile(_) | Self::PalettePrompt(_) | Self::CanvasSize(_) | Self::ImageSize(_) | Self::ImportPrompt(_) | Self::Source(_) | Self::Refine(_) | Self::Separation(_) | Self::Simplify(_)
                | Self::BrushLibrarySheet(
                    BrushLibrarySheetView::DeleteSet { .. }
                        | BrushLibrarySheetView::RestoreLayout { .. }
                        | BrushLibrarySheetView::RestoreBackup { .. }
                        | BrushLibrarySheetView::RestoreTiles { .. }
                        | BrushLibrarySheetView::AboutBrush { .. }
                        | BrushLibrarySheetView::ExportAbr { .. },
                ) => FormStyle::Compact,
            _ => FormStyle::Sheet,
        };
        let proof = |properties: &'a DocumentPropertiesPublished| PageButton {
            item: FormPart { item: DialogItem::PropertiesAppearance, target: FormTarget::Activate }, label: &properties.view.proof,
            icon: None, kind: PageButtonKind::Text, class: CapyButton::Standard, enabled: true,
        };
        let (start, end) = match self {
            Self::Properties(_) if single_pane => (None, Some(button(DialogHeaderAction::Close))),
            Self::Properties(properties) => (Some(button(DialogHeaderAction::Close)), Some(proof(properties))),
            Self::Preferences(view) if single_pane && !self.subpage(single_pane) => (Some(search_toggle(view)), header.end.map(button)),
            _ => (header.start.map(button), header.end.map(button)),
        };
        let (start, end, footer) = match self {
            Self::Workspace(view) if workspace::footer(view) => (None, Some(button(DialogHeaderAction::Close)),
                PageFooter { lead: workspace::footer_lead(view), buttons: [start, end].into_iter().flatten().collect() }),
            Self::NewDrawing(view, _) => (start, end, new_drawing_footer(view, fields)),
            Self::Properties(properties) if single_pane => (start, end, PageFooter { lead: Form { blocks: Vec::new() }, buttons: vec![proof(properties)] }),
            Self::ColorEditor(view, _) => (start, end, color_editor_footer(view)),
            Self::ImportPrompt(ImportPromptView::Package { summary, .. }) => {
                let response = |item, label| PageButton { item: FormPart { item, target: FormTarget::Activate }, label, icon: None, kind: PageButtonKind::Text,
                    class: CapyButton::Standard, enabled: true };
                (start, end, PageFooter { lead: Form { blocks: Vec::new() }, buttons: std::iter::once(response(DialogItem::PackageCopy, &summary.copy_original))
                    .chain(summary.capabilities.export.then(|| response(DialogItem::PackageExport, &summary.export_preview))).collect() })
            }
            Self::PaperPicker(view) if view.rename.is_none() => (start, end, PageFooter { buttons: Vec::new(), lead: Form { blocks: view.picker.import.as_ref()
                .map(|import| cells(vec![cell(DialogItem::PaperImport, &import.label, FormControl::Action(&import.label), Caption::Hidden, 0.0)])).into_iter().collect() } }),
            Self::BrushLibrarySheet(BrushLibrarySheetView::DeleteSet { has_brushes: true, move_label, destination, .. }) => (
                start,
                end,
                PageFooter {
                    lead: Form { blocks: Vec::new() },
                    buttons: vec![PageButton {
                        item: FormPart { item: DialogItem::LibraryDeleteMove, target: FormTarget::Activate },
                        label: move_label,
                        icon: None,
                        kind: PageButtonKind::Text,
                        class: CapyButton::Standard,
                        enabled: destination.is_some(),
                    }],
                },
            ),
            Self::ImportReport(view) => {
                let lead = if (!view.saved_image_applicable || view.sections.is_empty()) && !view.can_clear_notes {
                    Form { blocks: Vec::new() }
                } else {
                    let mut clear = cell(
                        DialogItem::ImportReportClearNotes,
                        &view.clear_notes_label,
                        FormControl::FlatAction(&view.clear_notes_label),
                        Caption::Hidden,
                        0.0,
                    );
                    clear.row.enabled = view.can_clear_notes;
                    Form { blocks: vec![cells(vec![clear])] }
                };
                (start, end, PageFooter { lead, buttons: Vec::new() })
            }
            _ => (start, end, PageFooter::default()),
        };
        let subtitle: Option<&str> = match self {
            Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { set_label, .. }) => Some(set_label.as_ref()),
            Self::ImportReport(view) => Some(view.subtitle.as_str()),
            Self::ImportSummary(view) => Some(view.subtitle.as_str()),
            _ => None,
        };
        let name: &str = match self {
            Self::Preferences(view) => &view.title,
            Self::Export(export) => &export.view.copy.title,
            Self::NewDrawing(view, _) => &view.copy.title,
            Self::BrushLibrarySheet(BrushLibrarySheetView::AddBrushes { accessible_title, .. }) => accessible_title.as_str(),
            _ => title,
        };
        let height = match self {
            Self::ColorEditor(..) | Self::ImportReport(_) | Self::ImportSummary(_) => PageHeight::Content,
            Self::Workspace(_) if !footer.buttons.is_empty() => PageHeight::Content,
            Self::BrushLibrarySheet(
                BrushLibrarySheetView::RestoreBackup { .. }
                    | BrushLibrarySheetView::RestoreTiles { .. }
                    | BrushLibrarySheetView::AboutBrush { .. }
                    | BrushLibrarySheetView::ExportAbr { .. },
            ) => PageHeight::Content,
            _ => PageHeight::Natural,
        };
        Some(PageDialog {
            class: if matches!(self, Self::Workspace(_)) { CapyDialog::Manager } else { CapyDialog::Modal }, name, title, subtitle, intent, natural, height, presentation, start, end, footer, side, form, style,
            scroll: fields.scroll(), pool, scroll_key: PropertyTarget::Scroll(OverlayScroll::Dialog.key()), slider_key: PropertyTarget::FormSlider,
            scrollbars,
            page: fields.page(pool.id_for(PropertyTarget::DialogPage(PAGE_DIALOG_NODE_ID))),
            stack: match self {
                Self::Preferences(_) | Self::Export(_) | Self::Workspace(_) | Self::Refine(_) | Self::Separation(_) | Self::Simplify(_) => Some(ctk::StackTransition::Over),
                Self::NewDrawing(..) | Self::ColorEditor(..) => Some(ctk::StackTransition::Sheet),
                _ => None,
            }.map(|transition| (transition, fields.page_swipe())),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pages(
        &self, fields: &'a FormHost<DialogItem>, labels: (&'a str, &'a str, &'a str, &'a str), presentation: DialogPresentation,
        pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal, copied: Option<CopyTarget>,
        swatches: &'a crate::panels::PanelSharedData,
    ) -> Vec<PageDialog<'a, DialogItem, PropertyTarget>> {
        let prompt = match self {
            Self::Workspace(view) => workspace::prompt(view, fields, presentation, pool, scrollbars),
            Self::Export(export) => export_preset_prompt(export, fields, presentation, pool, scrollbars),
            Self::Preferences(view) => shortcuts::sheet(view, fields, presentation, pool, scrollbars)
                .or_else(|| shortcuts::import_prompt(view, fields, presentation, pool, scrollbars)),
            _ => None,
        };
        self.page(fields, labels, presentation, pool, scrollbars, copied, swatches).into_iter().chain(prompt).collect()
    }

    pub(crate) fn slider(&self, item: DialogItem) -> Option<(&'a NumericControl, f32)> {
        match (*self, item) {
            (Self::Refine(view), DialogItem::Radius) => Some((&view.numeric, view.radius)),
            (Self::Separation(view), DialogItem::Radius) => Some((&view.numeric, view.radius)),
            (Self::Simplify(view), DialogItem::Radius) => Some((&view.numeric, view.tolerance)),
            (Self::Preferences(view), DialogItem::Preference(id)) => view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows)
                .find_map(|row| match &row.kind {
                    PreferenceKind::Number { control, value } if row.id == id && control.kind == NumericKind::Slider => Some((control, *value)),
                    _ => None,
                }),
            _ => None,
        }
    }

    fn header_label(&self, action: DialogHeaderAction, (back, cancel, apply, close): (&'a str, &'a str, &'a str, &'a str)) -> (&'a str, bool, CapyButton) {
        match (*self, action) {
            (Self::NewDrawing(view, _), DialogHeaderAction::Back | DialogHeaderAction::Cancel) => (&view.copy.cancel, true, CapyButton::Standard),
            (_, DialogHeaderAction::Back) => (back, true, CapyButton::Standard),
            (Self::NewDrawing(view, _), _) => {
                let (label, enabled): (&str, bool) = match &view.drawer {
                    None => (&view.copy.create, view.can_create),
                    Some(NewDrawingDrawerView::Presets(browser)) => match &browser.save {
                        Some(save) => (&save.confirm, save.can_save),
                        None => (&view.copy.select, browser.can_select),
                    },
                    Some(NewDrawingDrawerView::Paper { .. }) => (&view.copy.use_texture, true),
                    Some(NewDrawingDrawerView::PaperColor(drawer)) => (&view.copy.use_color, drawer.form.as_ref().is_none_or(|form| form.error.is_none())),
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
            (Self::Export(export), DialogHeaderAction::Primary) if export.view.page == ExportDialogPage::SavePreset =>
                (&export.view.copy.common.save, export.view.name_valid, CapyButton::Accent),
            (Self::Export(export), DialogHeaderAction::Primary) => (&export.view.copy.choose_file, export.view.can_export, CapyButton::Accent),
            (Self::Export(export), _) => (&export.view.copy.common.cancel, true, CapyButton::Standard),
            (Self::Properties(properties), _) => (&properties.view.done, true, CapyButton::Standard),
            (Self::Workspace(_), _) => (cancel, true, CapyButton::Standard),
            (Self::ColorEditor(view, _), DialogHeaderAction::Cancel) => (&view.cancel, true, CapyButton::Standard),
            (Self::ColorEditor(view, _), _) => (&view.form.copy.use_color, true, CapyButton::Accent),
            (Self::Refine(_) | Self::Separation(_) | Self::Simplify(_), DialogHeaderAction::Primary) => (apply, true, CapyButton::Standard),
            (Self::Refine(_) | Self::Separation(_) | Self::Simplify(_), _) => (cancel, true, CapyButton::Standard),
            (Self::ImportPrompt(ImportPromptView::Interpret { confirm, .. } | ImportPromptView::ChooseFile { confirm, .. }), DialogHeaderAction::Primary) =>
                (confirm, true, CapyButton::Accent),
            (Self::ImportPrompt(ImportPromptView::Interpret { cancel, .. } | ImportPromptView::ChooseFile { cancel, .. }), _) => (cancel, true, CapyButton::Standard),
            (Self::ImportPrompt(ImportPromptView::Package { summary, .. }), _) => (&summary.close, true, CapyButton::Standard),
            (Self::Source(view), DialogHeaderAction::Primary) => (&view.apply, view.ready, CapyButton::Accent),
            (Self::Source(view), _) => (&view.cancel, true, CapyButton::Standard),
            (Self::ColorChange(view), DialogHeaderAction::Primary) => (&view.apply, view.ready, CapyButton::Accent),
            (Self::ColorChange(view), _) => (&view.cancel, true, CapyButton::Standard),
            (Self::ProfileManager(view), _) => (&view.close, !view.busy, CapyButton::Standard),
            (Self::PalettePrompt(view), DialogHeaderAction::Cancel) => (&view.cancel_label, true, CapyButton::Standard),
            (Self::ToolbarPrompt(view), DialogHeaderAction::Cancel) => (&view.cancel_label, true, CapyButton::Standard),
            (Self::ToolbarPrompt(view), _) => (&view.confirm_label, view.can_confirm, if view.destructive { CapyButton::Destructive } else { CapyButton::Accent }),
            (Self::PaperPicker(view), DialogHeaderAction::Cancel) => (&view.cancel_label, true, CapyButton::Standard),
            (Self::PaperPicker(view), _) => match &view.rename {
                Some(rename) => (&rename.confirm_label, rename.can_confirm, CapyButton::Accent),
                None => (&view.apply_label, view.selected.is_some(), CapyButton::Accent),
            },
            (Self::PalettePrompt(view), _) => (&view.confirm_label, view.can_confirm, if view.destructive { CapyButton::Destructive } else { CapyButton::Accent }),
            (Self::BrushLibrarySheet(_), DialogHeaderAction::Cancel) => (cancel, true, CapyButton::Standard),
            (Self::BrushLibrarySheet(sheet), _) => match sheet {
                BrushLibrarySheetView::DeleteSet { delete_label, .. } => (delete_label, true, CapyButton::Destructive),
                BrushLibrarySheetView::AddBrushes { confirm_label, selected_count, .. } => (confirm_label, *selected_count > 0, CapyButton::Accent),
                BrushLibrarySheetView::RestoreLayout { confirm_label, .. } => (confirm_label, true, CapyButton::Accent),
                BrushLibrarySheetView::Import { confirm_label, can_confirm, .. } => (confirm_label, *can_confirm, CapyButton::Accent),
                BrushLibrarySheetView::RestoreBackup { confirm_label, can_confirm, .. } => (confirm_label, *can_confirm, CapyButton::Accent),
                BrushLibrarySheetView::RestoreTiles { confirm_label, can_confirm, .. } => (confirm_label, *can_confirm, CapyButton::Accent),
                BrushLibrarySheetView::AboutBrush { .. } => (close, true, CapyButton::Standard),
                BrushLibrarySheetView::ExportAbr { confirm_label, .. } => (confirm_label, true, CapyButton::Accent),
            },
            (Self::ImportReport(view), _) => (&view.done_label, true, CapyButton::Standard),
            (Self::ImportSummary(view), _) => (&view.done_label, true, CapyButton::Accent),
            (Self::ImportFile(view), DialogHeaderAction::Cancel) => (&view.cancel_label, true, CapyButton::Standard),
            (Self::ImportFile(view), _) => (&view.confirm_label, true, CapyButton::Accent),
        }
    }
}

fn export_action(export: &ExportDialogPublished, action: ExportDialogAction) -> UiAction { UiAction::ExportDialog { id: export.id, action } }

fn export_activation(export: &ExportDialogPublished, item: DialogItem, target: FormTarget, library: Library<'_>) -> Option<Activation> {
    use DialogItem as D;
    use ExportDialogAction as A;
    let (view, copy) = (&export.view, &export.view.copy);
    let act = |action| Some(Activation::Action(export_action(export, action)));
    let edit = |action| export_action(export, A::Edit { action });
    match (item, target) {
        (D::ExportOutput, _) => match choices(&copy.output, &view.outputs, &view.output, |value| export_action(export, A::Output { value: *value })) {
            Activation::Menu(model) => Some(Activation::MenuAfter(export_action(export, A::OutputContact), model)),
            other => Some(other),
        },
        (D::ExportFormat, _) => Some(choices(&copy.format, &view.formats, &view.fields.format, |value| edit(ExportDraftAction::Format(*value)))),
        (D::ExportFlatten, _) => act(A::Flatten { enabled: !view.flatten }),
        (D::ExportMetadata, _) => Some(menu(&view.metadata.label, view.metadata.choices.iter().map(|choice| (choice.value, choice.label.to_string(), true)),
            view.fields.metadata.keep, |value| export_action(export, A::MetadataKeep { value }))),
        (D::ExportRemoveLocation, _) => act(A::RemoveLocation { enabled: !view.fields.metadata.remove_location }),
        (D::ExportRendition, FormTarget::Option(index)) => act(A::Rendition { sdr: view.renditions.get(index)?.value }),
        (D::ExportClip, _) => act(A::Edit { action: ExportDraftAction::ClipHdrRange(!view.clip) }),
        (D::ExportPage(index), _) => act(A::Navigate { page: *EXPORT_PAGES.get(usize::from(index))? }),
        (D::ExportFit, _) => Some(menu(&copy.size, [(false, copy.original_size.to_string(), true), (true, copy.fit_bounds.to_string(), true)],
            view.show_size, |enabled| export_action(export, A::Fit { enabled }))),
        (D::ExportEnlarge, _) => act(A::Enlarge { enabled: !view.enlarge }),
        (D::ExportResolution, _) => Some(choices(&copy.resolution, &view.resolutions, &view.fields.resolution,
            |value| edit(ExportDraftAction::Resolution(value.clone())))),
        (D::ExportProfile, _) => Some(choices(&copy.profile, &view.profiles, &view.fields.profile, |index| export_action(export, A::PickProfile { index: *index })))
            .map(|menu| if view.profile_import { with_library(menu, &layer_ui::profile_library::ProfilePickerPurpose::Output, library, ProfileTarget::Export { id: export.id }) } else { menu }),
        (D::ExportDepth, _) => Some(choices(&copy.depth, &view.depths, &view.fields.depth, |value| edit(ExportDraftAction::Depth(*value)))),
        (D::ExportBackground, _) => Some(choices(&copy.background, &view.backgrounds, &view.fields.background, |value| edit(ExportDraftAction::Background(*value)))),
        (D::ExportDither, _) => act(A::Dither { enabled: !view.dither }),
        (D::ExportPrintProfile, _) => act(A::UsePrintProfile),
        (D::ExportConversion, _) => act(A::Conversion { open: !view.conversion_open }),
        (D::ExportIntent, _) => Some(choices(&copy.intent, &view.intents, &view.fields.encoding.conversion.intent, |value| export_action(export, A::Intent { value: *value }))),
        (D::ExportPreset, _) => Some(menu(&copy.preset, view.preset_names.iter().zip(&view.preset_enabled).enumerate()
            .map(|(index, (name, enabled))| (index, name.clone(), *enabled)), view.preset, |index| export_action(export, A::Preset { index }))),
        (D::ExportPresetOperation(index), _) => act(A::BeginPreset { operation: *PRESET_OPERATIONS.get(usize::from(index))? }),
        _ => None,
    }
}

fn property_row((title, detail): &(String, String)) -> FormBlock<'_, DialogItem> {
    FormBlock::Row(FormRow { id: DialogItem::PropertyRow, label: title, description: detail, control: FormControl::Value(""), enabled: true })
}

fn source_form(view: &SourceDialogView) -> Form<'_, DialogItem> {
    let [width, height] = view.extent;
    let current = view.current.as_ref().map(|(label, description)| FormBlock::Row(FormRow { id: DialogItem::PropertyRow, label, description,
        control: FormControl::Value(""), enabled: true }));
    let profile = view.profile.as_ref().map(|(label, choices, selected)|
        row(DialogItem::SourceProfile, label, FormControl::Menu(choices.get(*selected).map_or("", String::as_str))));
    Form { blocks: [Some(FormBlock::Note(&view.body)), current, profile, view.explanation.as_deref().map(FormBlock::Note),
        Some(FormBlock::Comparison { labels: [&view.labels[0], &view.labels[1]], textures: view.ready.then(|| [0, 1].map(|index| crate::TextureNamespace::Comparison.texture(index))),
            aspect: width as f32 / height.max(1) as f32 }),
        view.error.as_deref().map(FormBlock::Error)].into_iter().flatten().collect() }
}

fn saved_profile(action: SavedProfileAction) -> UiAction { UiAction::SavedProfile { action } }

pub(crate) type Library<'a> = (&'a [SavedProfile], &'a layer_ui::Localizer);

fn with_library(activation: Activation, purpose: &layer_ui::profile_library::ProfilePickerPurpose, (saved, localizer): Library<'_>, target: ProfileTarget) -> Activation {
    let Activation::Menu(mut menu) = activation else { return activation };
    menu.sections.extend(layer_ui::saved_profiles::library_sections(purpose, None, saved, target, localizer));
    Activation::Menu(menu)
}

fn profile_manager_activation(view: &ProfileManagerView, item: DialogItem, target: FormTarget) -> Option<Activation> {
    match (item, target) {
        (DialogItem::ProfileAdd, _) => Some(Activation::Action(saved_profile(SavedProfileAction::Add { target: None }))),
        (DialogItem::ProfileRows, FormTarget::Toggle(index)) => view.rows.get(index)
            .map(|row| Activation::Action(saved_profile(SavedProfileAction::Show { id: row.id.clone(), visible: !row.visible }))),
        (DialogItem::ProfileRows, FormTarget::Option(index)) => view.rows.get(index).map(|row| {
            let item = |label: &str, selected, action| ContextMenuItem { page: None, icon: None, label: label.to_owned(), selected, exclusive: false,
                action: Some(saved_profile(action)), enabled: !view.busy, hint: String::new(), bindings: Vec::new(), sections: Vec::new() };
            Activation::Menu(ContextMenu { title: row.name.clone(), sections: vec![
                vec![item(&view.show, Some(row.visible), SavedProfileAction::Show { id: row.id.clone(), visible: !row.visible })],
                vec![item(&view.remove, None, SavedProfileAction::Remove { id: row.id.clone() })],
            ] })
        }),
        _ => None,
    }
}

fn profile_manager_form<'a>(view: &'a ProfileManagerView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    let search = view.search.as_ref().map(|(_, placeholder)| row(DialogItem::ProfileSearch, "",
        FormControl::Field { field: fields.field(DialogItem::ProfileSearch), placeholder, unit: "", steps: false }));
    let rows = (!view.rows.is_empty()).then(|| FormBlock::Ordered { id: DialogItem::ProfileRows, rows: view.rows.iter().map(|row| FormOrdered {
        entry: FormEntry { detail: &row.description, enabled: !view.busy, ..entry(&row.name) },
        toggle: Some(FormToggle { icon: if row.visible { "layer-pin-symbolic" } else { "layer-pin-outline-symbolic" }, label: &view.shown, on: Some(row.visible), enabled: !view.busy, ink: ToggleInk::Plain }),
        grip: false,
        editor: None,
    }).collect(), drag: None });
    Form { blocks: [Some(FormBlock::Note(&view.help)), search, rows, view.empty.as_deref().map(FormBlock::Note),
        Some(FormBlock::Row(FormRow { id: DialogItem::ProfileAdd, label: "", description: "", control: FormControl::Action(&view.add), enabled: !view.busy })),
        view.error.as_deref().map(FormBlock::Error)].into_iter().flatten().collect() }
}

fn color_change(view: &ColorChangeDialogView, action: ColorChangeDialogAction) -> UiAction { UiAction::ColorChangeDialog { id: view.id, action } }

fn color_change_activation(view: &ColorChangeDialogView, item: DialogItem) -> Option<Activation> {
    use ColorChangeDialogAction as A;
    let (choices, action): (_, fn(usize) -> A) = match item {
        DialogItem::Space => (&view.space, |index| A::Space { index }),
        DialogItem::Depth => (&view.depth, |index| A::Depth { index }),
        DialogItem::ChangeResult => (&view.result, |index| A::Result { index }),
        DialogItem::ChangeIntent => (&view.intent, |index| A::Intent { index }),
        DialogItem::ChangeDither => return view.dither.as_ref().filter(|dither| dither.3)
            .map(|dither| Activation::Action(color_change(view, A::Dither { enabled: !dither.2 }))),
        _ => return None,
    };
    let ColorChangeChoices { label, choices, selected } = choices.as_ref()?;
    Some(menu(label, choices.iter().enumerate().map(|(index, name)| (index, name.clone(), true)), *selected, |index| color_change(view, action(index))))
}

fn color_change_choice(id: DialogItem, choices: &Option<ColorChangeChoices>) -> Option<FormBlock<'_, DialogItem>> {
    choices.as_ref().map(|ColorChangeChoices { label, choices, selected }| {
        let value = choices.get(*selected).map_or("", String::as_str);
        row(id, label, if matches!(id, DialogItem::ChangeResult | DialogItem::ChangeIntent) { FormControl::MenuBelow(value) } else { FormControl::Menu(value) })
    })
}

fn color_change_form(view: &ColorChangeDialogView) -> Form<'_, DialogItem> {
    let [width, height] = view.extent;
    let choice = color_change_choice;
    let dither = view.dither.as_ref().map(|(label, description, on, enabled)|
        FormBlock::Row(FormRow { id: DialogItem::ChangeDither, label, description, control: FormControl::Switch(*on), enabled: *enabled }));
    Form { blocks: [Some(FormBlock::Note(&view.body)), choice(DialogItem::Space, &view.space), choice(DialogItem::Depth, &view.depth),
        choice(DialogItem::ChangeResult, &view.result), choice(DialogItem::ChangeIntent, &view.intent), dither, Some(FormBlock::Note(&view.detail)),
        Some(FormBlock::Comparison { labels: [&view.labels[0], &view.labels[1]], textures: view.ready.then(|| [0, 1].map(|index| crate::TextureNamespace::Comparison.texture(index))),
            aspect: width as f32 / height.max(1) as f32 }),
        view.status.as_deref().map(FormBlock::Note)].into_iter().flatten().collect() }
}

fn import_prompt_form(prompt: &ImportPromptView) -> (layer_ui::DialogIntent, &str, [f32; 2], Option<PageSidebar<'_, DialogItem>>, Form<'_, DialogItem>) {
    match prompt {
        ImportPromptView::Interpret { dialog, title, help, label, choices, selected, .. } => (*dialog, title, [0.0; 2], None, Form { blocks: vec![
            FormBlock::Note(help),
            row(DialogItem::InterpretProfile, label, FormControl::Menu(choices.get(*selected).map_or("", String::as_str))),
        ] }),
        ImportPromptView::Package { summary, preview, .. } => {
            let image = preview.map(|[width, height]| FormBlock::Image { texture: Some(crate::TextureNamespace::Comparison.texture(2)), aspect: width as f32 / height.max(1) as f32 });
            let blocks = summary.body.as_deref().map(FormBlock::Note).into_iter().chain(image).collect();
            (summary.dialog, &summary.status, [0.0; 2], None, Form { blocks })
        }
        ImportPromptView::ChooseFile { dialog, title, name, .. } => (*dialog, title, [0.0; 2], None, Form { blocks: vec![FormBlock::Note(name)] }),
    }
}

fn properties_form(view: &layer_ui::DocumentPropertiesView) -> Form<'_, DialogItem> {
    let sources = (!view.sources.is_empty()).then(|| FormBlock::Heading(&view.source_images));
    Form { blocks: view.rows.iter().map(property_row).chain(sources).chain(view.sources.iter().map(property_row)).collect() }
}

fn import_report_activation(view: &ImportReportView, item: DialogItem, target: FormTarget) -> Option<Activation> {
    use DialogItem as D;
    let act = |action| Some(Activation::Action(UiAction::ImportReport { action }));
    match (item, target) {
        (D::ImportReportSavedImage, FormTarget::Option(0)) if view.has_saved_image_actions => act(ImportReportAction::StartCompare),
        (D::ImportReportSavedImage, FormTarget::Option(1)) if view.has_saved_image_actions => act(ImportReportAction::UseFlattenedImage),
        (D::ImportReportRow(group, index), _) => {
            let row = view.sections.iter().find(|s| s.group == group)?.rows.get(index)?;
            (!row.layers.is_empty()).then(|| Activation::Action(UiAction::ImportReport { action: ImportReportAction::ToggleRow { group, index } }))
        }
        (D::ImportReportLayers(group, index), FormTarget::Option(layer_index)) => {
            let layer = view.sections.iter().find(|s| s.group == group)?.rows.get(index)?.layers.get(layer_index)?.layer?;
            act(ImportReportAction::SelectLayer { layer })
        }
        (D::ImportReportClearNotes, _) if view.can_clear_notes => act(ImportReportAction::ClearNotes),
        _ => None,
    }
}

fn import_report_form(view: &ImportReportView) -> Form<'_, DialogItem> {
    use DialogItem as D;
    let mut blocks = Vec::new();
    if view.has_saved_image_actions {
        blocks.push(FormBlock::Row(FormRow {
            id: D::ImportReportSavedImage,
            label: &view.saved_image_label,
            description: "",
            control: FormControl::Actions(vec![
                FormAction { label: &view.compare_label, icon: "", text: true, flat: false, enabled: true },
                FormAction { label: &view.use_flattened_label, icon: "", text: true, flat: false, enabled: true },
            ]),
            enabled: true,
        }));
    } else if view.saved_image_applicable && !view.file_had_saved_image {
        blocks.push(FormBlock::Row(FormRow {
            id: D::ImportReportSavedImage,
            label: &view.no_saved_image_label,
            description: "",
            control: FormControl::WrappedValue(""),
            enabled: false,
        }));
    }
    for section in &view.sections {
        if !blocks.is_empty() {
            blocks.push(FormBlock::Break);
        }
        blocks.push(FormBlock::GroupHeader {
            warning: section.group == ImportReportGroup::NotImported,
            heading: &section.heading,
            hint: &section.subtitle,
        });
        for (row_index, item) in section.rows.iter().enumerate() {
            if item.layers.is_empty() {
                blocks.push(FormBlock::Row(FormRow {
                    id: D::ImportReportRow(section.group, row_index),
                    label: &item.title,
                    description: "",
                    control: FormControl::WrappedValue(&item.count_label),
                    enabled: true,
                }));
            } else {
                blocks.push(FormBlock::Row(FormRow {
                    id: D::ImportReportRow(section.group, row_index),
                    label: &item.title,
                    description: "",
                    control: FormControl::ExpanderDetail { value: &item.count_label, open: item.expanded, warning: false },
                    enabled: true,
                }));
                if item.expanded {
                    blocks.push(FormBlock::Links {
                        id: D::ImportReportLayers(section.group, row_index),
                        entries: item.layers.iter().map(|layer| FormEntry {
                            detail: &layer.detail,
                            enabled: layer.layer.is_some(),
                            ..entry(&layer.name)
                        }).collect(),
                    });
                }
            }
        }
        if let Some(extras) = section.extras_line.as_deref() {
            blocks.push(FormBlock::Row(FormRow {
                id: D::ImportReportExtras(section.group),
                label: extras,
                description: "",
                control: FormControl::WrappedValue(""),
                enabled: false,
            }));
        }
    }
    Form { blocks }
}

fn import_summary_activation(view: &GalleryImportSummaryView, item: DialogItem, target: FormTarget) -> Option<Activation> {
    use DialogItem as D;
    let act = |action| Some(Activation::Action(UiAction::Gallery { action }));
    match (item, target) {
        (D::ImportSummaryGroup(group), _) => act(GalleryAction::ImportSummaryToggleGroup { group }),
        (D::ImportSummaryShowAll(group), _) => act(GalleryAction::ImportSummaryShowAll { group }),
        (D::ImportSummaryItems(group), FormTarget::Option(index)) => {
            let entry = view.groups.iter().find(|g| g.kind == group)?.items.get(index)?;
            let target = entry.target.clone()?;
            act(GalleryAction::ImportSummaryOpenDrawing {
                target,
                open_report: entry.open_report,
            })
        }
        _ => None,
    }
}

fn import_summary_form(view: &GalleryImportSummaryView) -> Form<'_, DialogItem> {
    use DialogItem as D;
    let mut blocks = Vec::new();
    for group in &view.groups {
        blocks.push(FormBlock::Row(FormRow {
            id: D::ImportSummaryGroup(group.kind),
            label: &group.heading,
            description: "",
            control: FormControl::ExpanderDetail {
                value: &group.count_label,
                open: group.expanded,
                warning: group.warning,
            },
            enabled: true,
        }));
        if group.expanded {
            let has_links = group.items.iter().any(|item| item.target.is_some());
            if has_links {
                blocks.push(FormBlock::Links {
                    id: D::ImportSummaryItems(group.kind),
                    entries: group
                        .items
                        .iter()
                        .map(|item| FormEntry {
                            detail: &item.detail,
                            enabled: item.target.is_some(),
                            ..entry(&item.label)
                        })
                        .collect(),
                });
            } else {
                for item in &group.items {
                    blocks.push(FormBlock::Row(FormRow {
                        id: D::ImportSummaryMutedRow,
                        label: &item.label,
                        description: &item.detail,
                        control: FormControl::WrappedValue(""),
                        enabled: false,
                    }));
                }
            }
            if let Some(show_all) = group.show_all_label.as_deref() {
                blocks.push(FormBlock::Row(FormRow {
                    id: D::ImportSummaryShowAll(group.kind),
                    label: "",
                    description: "",
                    control: FormControl::Actions(vec![FormAction {
                        label: show_all,
                        icon: "",
                        text: true,
                        flat: false,
                        enabled: true,
                    }]),
                    enabled: true,
                }));
            }
        }
    }
    Form { blocks }
}

fn chosen<'a, T: PartialEq>(choices: &'a [ExportChoice<T>], current: &T) -> &'a str {
    choices.iter().find(|choice| &choice.value == current).map_or("", |choice| &choice.label)
}

fn export_form<'a>(view: &'a layer_ui::ExportDialogView, fields: &'a FormHost<DialogItem>) -> (&'a str, Form<'a, DialogItem>) {
    use DialogItem as D;
    let copy = &view.copy;
    let number = |item| FormControl::Field { field: fields.field(item), placeholder: "", unit: "", steps: true };
    let shown = |shown: bool, block: FormBlock<'a, DialogItem>| shown.then_some(block);
    let note = |text: Option<&'a str>| text.filter(|text| !text.is_empty()).map(FormBlock::Note);
    let described = |id, label: &'a str, description: &'a str, control| FormBlock::Row(FormRow { id, label, description, control, enabled: true });
    let flat = |id, label: &'a str, control| FormBlock::Flat(FormRow { id, label, description: "", control, enabled: true });
    let (title, blocks): (&str, Vec<Option<FormBlock<'a, DialogItem>>>) = match view.page {
        ExportDialogPage::Root => {
            let preset = view.preset_names.get(view.preset).map_or("", String::as_str);
            let rendition = view.renditions.iter().map(|choice| FormOption { label: &choice.label, face: OptionFace::Label, selected: choice.value == view.preview_sdr, enabled: true }).collect();
            let [width, height] = view.source_extent;
            let mut root_blocks = vec![
                shown(view.show_output, row(D::ExportOutput, &copy.output, FormControl::MenuBelow(chosen(&view.outputs, &view.output)))),
                shown(view.show_conversion, row(D::ExportFormat, &copy.format, FormControl::MenuBelow(chosen(&view.formats, &view.fields.format)))),
                shown(view.show_flatten, row(D::ExportFlatten, &copy.flatten, FormControl::Switch(view.flatten))),
                shown(view.show_metadata, row(D::ExportMetadata, &view.metadata.label,
                    FormControl::MenuBelow(view.metadata.choices.iter().find(|choice| choice.value == view.fields.metadata.keep).map_or("", |choice| &choice.label)))),
                shown(view.show_location, row(D::ExportRemoveLocation, &view.metadata.remove_location, FormControl::Switch(view.fields.metadata.remove_location))),
                shown(view.show_quality, flat(D::ExportQuality, &copy.quality, number(D::ExportQuality))),
                note(view.metadata.note.as_deref().filter(|_| view.show_metadata_note)),
                shown(view.show_comparison, FormBlock::Comparison { labels: [&view.comparison_labels[0], &view.comparison_labels[1]],
                    textures: view.preview_ready.then(|| [0, 1].map(|index| crate::TextureNamespace::Comparison.texture(index))), aspect: width as f32 / height.max(1) as f32 }),
                shown(view.show_rendition, cells(vec![cell(D::ExportRendition, &copy.preview_rendition, FormControl::Options(rendition), Caption::Hidden, 1.0)])),
                note(view.compression_note.then_some(&*copy.compression_note)),
            ];
            if view.show_psd_changes {
                root_blocks.push(Some(FormBlock::Break));
                root_blocks.push(Some(FormBlock::Heading(&view.psd_changes_title)));
                if let Some(empty) = view.psd_changes_empty.as_deref() {
                    root_blocks.push(Some(FormBlock::Row(FormRow {
                        id: D::ExportPsdChange(0),
                        label: empty,
                        description: "",
                        control: FormControl::WrappedValue(""),
                        enabled: true,
                    })));
                } else {
                    for (index, line) in view.psd_changes.iter().enumerate() {
                        root_blocks.push(Some(FormBlock::Row(FormRow {
                            id: D::ExportPsdChange(index),
                            label: line,
                            description: "",
                            control: FormControl::WrappedValue(""),
                            enabled: true,
                        })));
                    }
                }
                root_blocks.push(Some(FormBlock::Break));
            }
            root_blocks.extend([
                shown(view.show_size_page, described(D::ExportPage(0), &copy.size, &view.size_subtitle, FormControl::Next)),
                shown(view.show_color, described(D::ExportPage(1), &view.color_title, &view.color_subtitle, FormControl::Next)),
                Some(described(D::ExportPage(2), &copy.preset, preset, FormControl::Next)),
                shown(view.show_clip, FormBlock::Break),
                shown(view.show_clip, described(D::ExportClip, &copy.clip_hdr, &copy.clip_help, FormControl::Switch(view.clip))),
                view.error.as_deref().filter(|error| !error.is_empty()).map(FormBlock::Error),
            ]);
            (&copy.title, root_blocks)
        }
        ExportDialogPage::Size => {
            let fit: &str = if view.show_size { &copy.fit_bounds } else { &copy.original_size };
            (&copy.image_size, vec![
                Some(row(D::ExportFit, &copy.size, FormControl::MenuBelow(fit))),
                shown(view.show_size, row(D::ExportEnlarge, &copy.enlarge, FormControl::Switch(view.enlarge))),
                Some(row(D::ExportResolution, &copy.resolution, FormControl::MenuBelow(chosen(&view.resolutions, &view.fields.resolution)))),
                shown(view.show_size, flat(D::ExportWidth, &copy.maximum_width, number(D::ExportWidth))),
                shown(view.show_size, flat(D::ExportHeight, &copy.maximum_height, number(D::ExportHeight))),
                shown(view.show_ppi, flat(D::ExportPpi, &copy.ppi, number(D::ExportPpi))),
                note(Some(&view.size_summary)),
            ])
        }
        ExportDialogPage::Color => (&copy.color_transparency, vec![
            shown(view.show_conversion, row(D::ExportProfile, &copy.profile, FormControl::MenuBelow(chosen(&view.profiles, &view.fields.profile)))),
            shown(view.show_depth, FormBlock::Row(FormRow { id: D::ExportDepth, label: &copy.depth, description: "",
                control: FormControl::MenuBelow(chosen(&view.depths, &view.fields.depth)), enabled: view.depth_enabled })),
            shown(view.show_background, row(D::ExportBackground, &copy.background, FormControl::MenuBelow(chosen(&view.backgrounds, &view.fields.background)))),
            shown(view.show_print_profile, FormBlock::Row(FormRow { id: D::ExportPrintProfile, label: &copy.use_print_profile, description: "",
                control: FormControl::Action(view.print_profile_name.as_deref().unwrap_or(&copy.use_print_profile)), enabled: view.profile_ready })),
            shown(view.show_dither, described(D::ExportDither, &copy.reduce_banding, &copy.dither_gradients, FormControl::Switch(view.dither))),
            note(view.jpeg_note.then_some(&*copy.jpeg_note)),
            note(view.precision_note.as_deref()),
            shown(view.show_conversion, FormBlock::Break),
            shown(view.show_conversion, row(D::ExportConversion, &copy.conversion, FormControl::Expander(view.conversion_open))),
            shown(view.show_conversion && view.conversion_open, row(D::ExportIntent, &copy.intent, FormControl::MenuBelow(chosen(&view.intents, &view.fields.encoding.conversion.intent)))),
        ]),
        ExportDialogPage::Presets | ExportDialogPage::SavePreset => {
            let preset = view.preset_names.get(view.preset).map_or("", String::as_str);
            let shown_operations = [view.preset_save, view.preset_update, view.preset_remove, view.preset_reset];
            let tips = [&copy.save_preset_help, &copy.update_preset_help, &copy.remove_preset_help, &copy.reset_preset_help];
            let operations = view.preset_labels.iter().zip(shown_operations).zip(tips).enumerate().filter(|(_, ((_, shown), _))| *shown)
                .map(|(index, ((label, _), tip))| Some(FormBlock::Row(FormRow { id: D::ExportPresetOperation(index as u8), label: "", description: "",
                    control: FormControl::Button { label, icon: None, destructive: PRESET_OPERATIONS[index] == ExportDialogPresetOperation::Remove, tip },
                    enabled: !view.preset_busy })));
            let status = view.preset_status.as_deref().map(|status| FormBlock::Row(FormRow { id: D::ExportPresetStatus, label: status, description: "",
                control: FormControl::Status { text: "", problem: view.preset_error }, enabled: true }));
            (&copy.presets, [Some(row(D::ExportPreset, &copy.preset, FormControl::MenuBelow(preset))), Some(FormBlock::Break), status]
                .into_iter().chain(operations).collect())
        }
    };
    (title, Form { blocks: blocks.into_iter().flatten().collect() })
}

fn export_preset_prompt<'a>(
    export: &'a ExportDialogPublished, fields: &'a FormHost<DialogItem>, presentation: DialogPresentation, pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal,
) -> Option<PageDialog<'a, DialogItem, PropertyTarget>> {
    let (view, copy) = (&export.view, &export.view.copy);
    if view.page != ExportDialogPage::SavePreset { return None; }
    let button = |action, label, enabled, class| PageButton { item: FormPart { item: DialogItem::PromptHeader(action), target: FormTarget::Activate }, label, icon: None,
        kind: PageButtonKind::Text, class, enabled };
    let form = Form { blocks: [Some(FormBlock::Row(FormRow { id: DialogItem::ExportPresetName, label: "", description: "",
        control: FormControl::Field { field: fields.field(DialogItem::ExportPresetName), placeholder: &copy.preset_name, unit: "", steps: false }, enabled: true })),
        view.preset_status.as_deref().filter(|status| !status.is_empty()).map(FormBlock::Error)].into_iter().flatten().collect() };
    let layer = layer_ui_kit::components::header::ids::page_dialog_node(1);
    Some(PageDialog {
        class: CapyDialog::Modal, name: &copy.save_preset_title, title: &copy.save_preset_title, subtitle: None, intent: copy.preset_dialog, natural: [0.0; 2], height: PageHeight::Natural, presentation,
        start: Some(button(DialogHeaderAction::Cancel, &copy.common.cancel, true, CapyButton::Standard)),
        end: Some(button(DialogHeaderAction::Primary, &copy.common.save, view.name_valid, CapyButton::Accent)),
        footer: PageFooter::default(), side: None, form, style: FormStyle::Compact,
        scroll: fields.layer_scroll(), pool, scroll_key: PropertyTarget::Scroll(OverlayScroll::PresetPrompt.key()), slider_key: PropertyTarget::FormSlider,
        scrollbars, page: ctk::DialogPage { key: ctk::hash_key(("export-preset", export.id)), direction: std::cmp::Ordering::Equal,
            transform: pool.id_for(PropertyTarget::DialogPage(layer)) }, stack: None,
    })
}

fn paper_picker_form<'a>(view: &'a PaperPickerDialogView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    let tiles = view.picker.tiles.iter().enumerate().map(|(index, tile)| {
        let image_key = tile.id.as_deref().map(|id| crate::TileImage::Paper.key(id));
        FormEntry {
            image: image_key.and_then(|key| fields.image(key)), image_key, selected: view.selected == Some(index), ..entry(&tile.label)
        }
    }).collect();
    let actions = view.selected.and_then(|index| view.picker.tiles.get(index)).map_or(&[][..], |tile| &tile.actions);
    let mut blocks: Vec<_> = actions.iter().enumerate().map(|(index, action)| row(DialogItem::PaperAction(index), "", FormControl::Action(&action.label))).collect();
    blocks.push(FormBlock::Tiles { id: DialogItem::PaperChoices, entries: tiles, size: TileSize::Medium });
    Form { blocks }
}

fn color_editor_form<'a>(view: &'a ColorEditorDialogView, display: (f32, SdrRendition), fields: &'a FormHost<DialogItem>, copied: Option<CopyTarget>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let (editor, copy) = (&view.form.editor, &view.form.copy);
    let field = |item, placeholder: &'a str| FormControl::Field { field: fields.field(item), placeholder, unit: "", steps: false };
    let chip = |color, label: &'a str, selected| FormChip { swatch: FormSwatch::rgb(color, None), label, selected, icon: None, ink: None };
    if let Some(sheet) = view.sheet.as_ref().filter(|_| editor.route == ColorEditorRoute::Swatches) {
        let mut blocks = vec![cells(vec![cell(D::ColorSearch, &copy.swatch_search, field(D::ColorSearch, &copy.swatch_search), Caption::Hidden, 1.0)])];
        blocks.extend(sheet.empty.as_deref().map(FormBlock::Note));
        for (index, section) in sheet.sections.iter().enumerate() {
            blocks.push(cells(vec![cell(D::ColorSheet(index), &section.title, FormControl::Status { text: &section.count, problem: false }, Caption::Before, 1.0)]));
            blocks.push(FormBlock::Swatches { id: D::ColorSheet(index), chips: section.tiles.iter().map(|tile| chip(tile.color, &tile.detail, tile.current)).collect(), layout: SwatchLayout::Grid,
                add: (section.can_add && section.palette.is_some()).then_some((&*view.add_current, true)), editor: None });
        }
        return Form { blocks };
    }
    let form = ColorForm { view: &view.form, edit: color, dialog: true, clear: None };
    let recent = (!view.recent.is_empty()).then(|| FormBlock::Swatches { id: D::ColorRecent, chips: view.recent.iter().map(|recent| chip(recent.color, &recent.detail, false)).collect(),
        add: None, layout: SwatchLayout::Grid, editor: None });
    Form { blocks: vec![FormBlock::Panes { lead: form.lead(display), main: form.values(fields, None, recent.into_iter().collect(), copied), minimum: layer_ui::COLOR_EDITOR_PANES }] }
}

fn color_editor_footer(view: &ColorEditorDialogView) -> PageFooter<'_, DialogItem> {
    let shown = view.sheet.is_none() || view.form.editor.route != ColorEditorRoute::Swatches;
    let toggle = FormAction { label: &view.form.copy.all_swatches, icon: "layer-pan-up-symbolic", text: false, flat: false, enabled: true };
    PageFooter { lead: Form { blocks: shown.then(|| cells(vec![cell(DialogItem::ColorRecent, "", FormControl::Value(""), Caption::Hidden, 1.0),
        cell(DialogItem::ColorSwatches, &view.form.copy.all_swatches, FormControl::Actions(vec![toggle]), Caption::Hidden, 0.0)])).into_iter().collect() }, buttons: Vec::new() }
}

fn tool_picker_form<'a>(view: &'a ToolPickerView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let field = |item, placeholder: &'a str| FormControl::Field { field: fields.field(item), placeholder, unit: "", steps: false };
    let mut blocks: Vec<_> = view.name.as_ref().map(|_| row(D::ToolName, &view.name_label, field(D::ToolName, &view.name_label))).into_iter().collect();
    blocks.push(row(D::ToolSearch, "", field(D::ToolSearch, &view.search_hint)));
    blocks.push(FormBlock::Break);
    blocks.push(FormBlock::Checks { id: D::ToolChoices, entries: view.choices.iter().map(|choice| FormEntry {
        detail: &choice.description, icon: Some(choice.icon), selected: choice.selected, enabled: !view.disabled.contains(&choice.control),
        ..entry(&choice.label)
    }).collect() });
    blocks.push(FormBlock::Note(&view.selected_label));
    blocks.extend(view.error.as_deref().map(FormBlock::Error));
    Form { blocks }
}

fn toolbar_manager_form(view: &ToolbarManagerView) -> Form<'_, DialogItem> {
    let list = if view.toolbars.is_empty() { FormBlock::Note(&view.empty_label) } else {
        FormBlock::Choices { id: DialogItem::Toolbars, entries: view.toolbars.iter().map(|toolbar| FormEntry {
            detail: &toolbar.subtitle, icon: Some(toolbar.icon), selected: view.selected == Some(toolbar.panel), ..entry(&toolbar.title)
        }).collect() }
    };
    Form { blocks: vec![
        FormBlock::Note(&view.description),
        list,
        FormBlock::Break,
        FormBlock::Row(FormRow { id: DialogItem::DeleteToolbar, label: "", description: "", control: FormControl::Action(&view.delete_label),
            enabled: view.delete_action.is_some() }),
    ] }
}

fn preview_form<'a>(fields: &FormHost<DialogItem>, label: &'a str, numeric: &'a NumericControl, radius: f32) -> Form<'a, DialogItem> {
    Form { blocks: vec![row(DialogItem::Radius, label, FormControl::Slider { numeric, value: fields.slider_value(DialogItem::Radius, radius) })] }
}

fn number_row<'a>(fields: &'a FormHost<DialogItem>, id: DialogItem, label: &'a str) -> FormBlock<'a, DialogItem> {
    row(id, label, FormControl::Field { field: fields.field(id), placeholder: "", unit: "", steps: true })
}

fn canvas_size_form<'a>(view: &'a CanvasSizeView, fields: &'a FormHost<DialogItem>) -> Form<'a, DialogItem> {
    use DialogItem as D;
    let unit = view.units.iter().find(|choice| choice.unit == view.unit).map_or("", |choice| choice.label.as_ref());
    let anchors = view.anchors.iter().map(|choice| {
        let selected = choice.anchor == view.anchor;
        FormOption { label: &choice.label, face: if selected { OptionFace::Icon("layer-rectangle-fill-symbolic") } else { OptionFace::Label }, selected, enabled: true }
    }).collect();
    Form { blocks: vec![
        number_row(fields, D::Width, &view.labels[0]),
        number_row(fields, D::Height, &view.labels[1]),
        FormBlock::Inline { cells: vec![
            FormRow { id: D::Unit, label: &view.unit_label, description: "", control: FormControl::Menu(unit), enabled: true }.into(),
            FormRow { id: D::Relative, label: &view.relative_label, description: "", control: FormControl::Check(view.relative), enabled: true }.into(),
        ], spacing: CellSpacing::Group },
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
        FormBlock::Inline { cells: vec![
            FormRow { id: D::Unit, label: &view.unit_label, description: "", control: FormControl::Menu(unit), enabled: true }.into(),
            FormRow { id: D::Constrain, label: &view.constrain_label, description: "", control: FormControl::Check(view.constrain), enabled: true }.into(),
        ], spacing: CellSpacing::Group },
        number_row(fields, D::Resolution, &view.resolution_label),
        row(D::Resample, &view.resample_label, FormControl::Menu(resample)),
        FormBlock::Note(&view.message),
    ] }
}

fn current<T: PartialEq>(choices: &[layer_ui::NewDrawingChoice<T>], value: T) -> &str {
    choices.iter().find(|choice| choice.value == value).map_or("", |choice| choice.label.as_ref())
}

pub(super) fn cell<'a>(id: DialogItem, label: &'a str, control: FormControl<'a, DialogItem>, caption: Caption, grow: f32) -> FormCell<'a, DialogItem> {
    FormCell { row: FormRow { id, label, description: "", control, enabled: true }, caption, grow, attached: false }
}

pub(super) fn cells(cells: Vec<FormCell<'_, DialogItem>>) -> FormBlock<'_, DialogItem> { FormBlock::Inline { cells, spacing: CellSpacing::Tight } }

fn new_drawing_form<'a>(view: &'a NewDrawingDialogView, display: (f32, SdrRendition), fields: &'a FormHost<DialogItem>) -> (&'a str, Form<'a, DialogItem>) {
    use DialogItem as D;
    let copy = &view.copy;
    let sheet = |extent: [u32; 2]| Some(extent[0] as f32 / extent[1].max(1) as f32);
    let affixed = |item, prefix: &'a str, unit: &'a str, chars, menu| FormControl::Affixed { field: fields.field(item), prefix, unit, chars, menu };
    match &view.drawer {
        None => {
            let setup = &view.setup;
            let sizes = [f32::MAX, 0.0].map(|width| {
                let layout = layer_ui::new_drawing_layout(width);
                PreviewSize { bounds: layout.preview.map(|v| v as f32), fit: layout.fit.map(|v| v as f32) }
            });
            let lead = Form { blocks: vec![FormBlock::Preview { id: D::Preview, note: &view.page.capacity, sizes, entry: FormEntry {
                detail: &view.page.orientation_label, swatch: Some(FormSwatch::rgb(view.sheet.color, sheet(view.sheet.extent))), ..entry(&view.page.preset) } }] };
            let orientation = [(copy.portrait.as_ref(), "layer-portrait-symbolic", Orientation::Portrait), (copy.landscape.as_ref(), "layer-landscape-symbolic", Orientation::Landscape)]
                .map(|(label, icon, value)| FormOption { label, face: OptionFace::Icon(icon), selected: view.page.orientation == value, enabled: true }).into();
            let link = if view.linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
            let attached = |cell: FormCell<'a, DialogItem>| FormCell { attached: true, ..cell };
            let spans = layer_ui::NEW_DRAWING_COLOR_SPANS.map(f32::from);
            let mut blending = cell(D::Blending, &copy.blending, FormControl::Menu(current(&view.blendings, setup.blend_space)), Caption::Above, spans[2]);
            blending.row.enabled = view.blending_note.is_none() && view.blendings.len() > 1;
            let mut paper_color = cell(D::PaperColor, &copy.paper_color, FormControl::Tile(FormEntry { swatch: Some(FormSwatch::rgb(view.sheet.color, None)),
                ..entry(&view.page.paper_color) }), Caption::Hidden, 1.0);
            paper_color.row.enabled = view.paper_color_enabled;
            let texture_key = view.sheet.texture.as_deref().map(|id| crate::TileImage::Paper.key(id));
            let texture = texture_key.and_then(|key| fields.image(key));
            let main = Form { blocks: vec![
                cells(vec![cell(D::Name, &copy.name, FormControl::Field { field: fields.field(D::Name), placeholder: &view.untitled, unit: "", steps: false }, Caption::Before, 1.0)]),
                FormBlock::Heading(&copy.size),
                cells(vec![
                    cell(D::Width, &copy.width_name, affixed(D::Width, &copy.width, "", 6, false), Caption::Hidden, 0.0),
                    attached(cell(D::Link, &copy.link, FormControl::Toggle { icon: link, on: view.linked }, Caption::Hidden, 0.0)),
                    attached(cell(D::Height, &copy.height_name, affixed(D::Height, &copy.height, "", 6, false), Caption::Hidden, 0.0)),
                    cell(D::Unit, &copy.unit, FormControl::Menu(current(&view.units, setup.unit)), Caption::Hidden, 0.0),
                    cell(D::Unit, "", FormControl::Value(""), Caption::Hidden, 1.0),
                    cell(D::Orientation, &view.page.orientation_label, FormControl::Options(orientation), Caption::Hidden, 0.0),
                ]),
                FormBlock::Inline { spacing: CellSpacing::Group, cells: vec![
                    cell(D::Resolution, &copy.resolution, affixed(D::Resolution, "", &copy.resolution_unit, 4, true), Caption::Before, 0.0),
                    cell(D::Resolutions, &copy.common_resolutions, FormControl::Status { text: &view.page.size, problem: view.page.problem }, Caption::Hidden, 1.0),
                ] },
                FormBlock::Heading(&copy.color),
                cells(vec![
                    cell(D::Space, &copy.space, FormControl::Menu(current(&view.spaces, setup.color.space)), Caption::Above, spans[0]),
                    cell(D::Depth, &copy.depth, FormControl::Menu(current(&view.depths, setup.color.depth)), Caption::Above, spans[1]),
                    blending,
                ]),
                FormBlock::Heading(&copy.paper),
                cells(vec![
                    cell(D::Paper, &copy.paper, FormControl::Tile(FormEntry { detail: view.page.relief.as_deref().unwrap_or(""), image: texture, image_key: texture_key,
                        icon: texture.is_none().then_some("layer-none-symbolic"), ..entry(&view.page.texture) }), Caption::Hidden, 1.0),
                    paper_color,
                ]),
            ] };
            (&copy.title, Form { blocks: vec![FormBlock::Panes { lead, main, minimum: layer_ui::NEW_DRAWING_PANES }] })
        }
        Some(NewDrawingDrawerView::Presets(browser)) => {
            let tabs = browser.tabs.iter().map(|tab| FormEntry { selected: tab.selected, enabled: browser.tabs_enabled, ..entry(&tab.label) }).collect();
            let own = browser.tiles.iter().any(|tile| tile.selected && tile.own);
            let mut blocks = vec![
                cells(vec![cell(D::PresetSearch, &copy.search, FormControl::Field { field: fields.field(D::PresetSearch), placeholder: &copy.search, unit: "", steps: false }, Caption::Hidden, 1.0)]),
                FormBlock::Chips { id: D::PresetTabs, entries: tabs },
            ];
            blocks.extend(browser.empty.as_deref().map(FormBlock::Note));
            blocks.push(FormBlock::Tiles { id: D::PresetTiles, size: TileSize::Large, entries: browser.tiles.iter().map(|tile| FormEntry {
                detail: &tile.dimensions, swatch: Some(FormSwatch::rgb(tile.sheet.color, sheet(tile.sheet.extent))),
                selected: tile.selected, enabled: tile.enabled, ..entry(&tile.name)
            }).collect() });
            blocks.push(FormBlock::Row(FormRow { id: D::DeletePreset, label: "", description: "", control: FormControl::Action(&copy.delete), enabled: own }));
            ("", Form { blocks })
        }
        Some(NewDrawingDrawerView::Paper { tiles, .. }) => (&copy.paper, Form { blocks: vec![
            FormBlock::Tiles { id: D::PaperTiles, size: TileSize::Medium, entries: tiles.iter().map(|tile| {
                let image_key = tile.id.as_deref().map(|id| crate::TileImage::Paper.key(id));
                FormEntry {
                    selected: tile.selected, image: image_key.and_then(|key| fields.image(key)), image_key, ..entry(&tile.label)
                }
            }).collect() },
        ] }),
        Some(NewDrawingDrawerView::PaperColor(drawer)) => {
            let modes = [(copy.color.as_ref(), "layer-solid-symbolic", false), (copy.transparent.as_ref(), "layer-transparent-symbolic", true)]
                .map(|(label, icon, transparent)| FormOption { label, face: OptionFace::Icon(icon), selected: drawer.transparent == transparent, enabled: true }).into();
            let well = cell(D::Transparent, &copy.sheet_mode, FormControl::Options(modes), Caption::Hidden, 0.0);
            let palette = [
                cells(vec![cell(D::PaperColors, &copy.paper_colors, FormControl::Status { text: &drawer.count, problem: false }, Caption::Before, 1.0)]),
                FormBlock::Swatches { id: D::PaperColors, layout: SwatchLayout::Grid, editor: None, add: Some((&copy.add_paper_color, drawer.can_add)),
                    chips: drawer.palette.iter().map(|choice| FormChip { swatch: FormSwatch::rgb(choice.color, None), label: &choice.name, selected: choice.selected, icon: None, ink: None }).collect() },
            ];
            let Some(form) = OpenDialog::NewDrawing(view, display).color_form() else {
                return (&copy.paper_color, Form { blocks: std::iter::once(cells(vec![well])).chain(palette).collect() });
            };
            (&copy.paper_color, Form { blocks: vec![FormBlock::Panes { lead: form.lead(display), main: form.values(fields, Some(well), palette.into(), None), minimum: layer_ui::COLOR_EDITOR_PANES }] })
        }
    }
}

fn new_drawing_footer<'a>(view: &'a NewDrawingDialogView, fields: &'a FormHost<DialogItem>) -> PageFooter<'a, DialogItem> {
    use DialogItem as D;
    let lead = |cells: Vec<FormCell<'a, DialogItem>>| Form { blocks: vec![FormBlock::Inline { cells, spacing: CellSpacing::Tight }] };
    let copy = &view.copy;
    match &view.drawer {
        None => PageFooter { lead: lead(vec![cell(D::Presets, &copy.presets, FormControl::Action(&copy.presets), Caption::Hidden, 0.0)]), buttons: Vec::new() },
        Some(NewDrawingDrawerView::Presets(browser)) => match &browser.save {
            Some(save) => PageFooter { buttons: Vec::new(), lead: lead(vec![
                cell(D::PresetName, &copy.preset_name, FormControl::Field { field: fields.field(D::PresetName), placeholder: &copy.preset_name, unit: "", steps: false }, Caption::Hidden, 1.0),
                cell(D::PresetGroup, &copy.preset_category, FormControl::Menu(current(&save.groups, save.group)), Caption::Hidden, 0.0),
            ]) },
            None => {
                let aspect = browser.summary_sheet.extent[0] as f32 / browser.summary_sheet.extent[1].max(1) as f32;
                let summary = FormEntry { detail: &browser.summary.details, swatch: Some(FormSwatch::rgb(browser.summary_sheet.color, Some(aspect))),
                    ..entry(&browser.summary.name) };
                PageFooter { lead: lead(vec![cell(D::PresetTiles, &browser.summary.name, FormControl::Summary(summary), Caption::Hidden, 1.0)]), buttons: vec![PageButton {
                    item: FormPart { item: D::SavePreset, target: FormTarget::Activate }, label: &browser.save_label, icon: None, kind: PageButtonKind::Text,
                    class: CapyButton::Standard, enabled: true,
                }] }
            }
        },
        Some(NewDrawingDrawerView::Paper { relief, .. }) => {
            let mut relief_cell = cell(D::Relief, &copy.relief, FormControl::Affixed { field: fields.field(D::Relief), prefix: "", unit: &copy.relief_unit, chars: 4, menu: false },
                Caption::Before, 0.0);
            relief_cell.row.enabled = relief.enabled;
            PageFooter { lead: lead(vec![cell(D::PaperImport, &copy.import, FormControl::Action(&copy.import), Caption::Hidden, 0.0), relief_cell]), buttons: Vec::new() }
        }
        Some(NewDrawingDrawerView::PaperColor(_)) => PageFooter::default(),
    }
}

fn preference_swatch_commit(view: &PreferencesView, id: layer_ui::PreferenceId, event: &TextFieldEvent) -> Option<UiAction> {
    let custom = view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.id == id).and_then(|row| match &row.kind {
        PreferenceKind::Swatches { custom, .. } => Some(custom),
        _ => None,
    })?;
    let text = match event {
        TextFieldEvent::Submitted(text) => text,
        TextFieldEvent::Blurred(text) if text.trim() != custom => text,
        _ => return None,
    };
    Some(preference(PreferenceAction::Edit { id, value: PreferenceValue::Text(text.trim().to_owned()) }))
}

fn preferences_form<'a>(view: &'a PreferencesView, fields: &'a FormHost<DialogItem>, copied: Option<CopyTarget>) -> Form<'a, DialogItem> {
    if let Some(form) = shortcuts::form(view, fields) { return form; }
    if !view.query.is_empty() {
        if view.search_results.is_empty() { return Form { blocks: vec![FormBlock::Note(&view.no_results)] }; }
        return Form { blocks: vec![FormBlock::List { id: DialogItem::Results, entries: view.search_results.iter()
            .map(|result| FormEntry { detail: &result.description, ..entry(&result.title) }).collect() }] };
    }
    let mut blocks = Vec::new();
    let groups: Vec<_> = view.pages.iter().filter(|page| page.id == view.page).flat_map(|page| &page.groups).collect();
    for (index, group) in groups.iter().enumerate() {
        if let Some([title, help, manage]) = view.profile_library.as_ref().filter(|_| index + 1 == groups.len()) {
            blocks.push(FormBlock::Heading(""));
            blocks.push(FormBlock::Row(FormRow { id: DialogItem::ProfileLibrary, label: title, description: help, control: FormControl::Action(manage), enabled: true }));
        }
        if !group.title.is_empty() { blocks.push(FormBlock::Heading(group.title.as_str())); }
        for pref in group.rows.iter().filter(|row| row.visible) {
            let id = DialogItem::Preference(pref.id);
            let mut tiles = None;
            let mut chips = None;
            let mut editor = None;
            let control = match &pref.kind {
                PreferenceKind::Switch { active } => FormControl::Switch(*active),
                PreferenceKind::Choice { options, selected, presentation: ChoicePresentation::Dropdown, .. } =>
                    FormControl::Menu(options.get(*selected as usize).map_or("", String::as_str)),
                PreferenceKind::Choice { options, selected, presentation: ChoicePresentation::Circles { alphas }, .. } => {
                    chips = Some((SwatchLayout::Inline, options.iter().zip(alphas).enumerate().map(|(index, (label, alphas))| FormChip {
                        swatch: FormSwatch::glass(*alphas), label, selected: index == *selected as usize, icon: None, ink: None,
                    }).collect()));
                    FormControl::Value("")
                }
                PreferenceKind::Choice { options, selected, icons, .. } => {
                    tiles = Some(options.iter().enumerate().map(|(index, label)| FormEntry {
                        selected: index == *selected as usize, icon: icons.get(index).map(String::as_str), ..entry(label)
                    }).collect());
                    FormControl::Value("")
                }
                PreferenceKind::Swatches { swatches, selected, inline, editing, placeholder, .. } => {
                    let layout = if *inline { SwatchLayout::Inline } else { SwatchLayout::Below };
                    editor = editing.then(|| FormSwatchEditor { placeholder, field: FormField {
                        item: id, field: fields.field(id), name: swatches.iter().find(|swatch| swatch.custom).map_or(&pref.title, |swatch| &swatch.label), invalid: false, readout: None,
                    } });
                    chips = Some((layout, swatches.iter().enumerate().map(|(index, swatch)| FormChip {
                        swatch: swatch.color.map_or(FormSwatch { color: ctk_scene::Color::TRANSPARENT, aspect: None, glass: None }, FormSwatch::hex),
                        label: &swatch.label, selected: index == *selected as usize, icon: swatch.icon.as_deref(),
                        ink: swatch.foreground.map(|hex| layer_ui_kit::color_from_hex(hex, 1.0)),
                    }).collect()));
                    FormControl::Value("")
                }
                PreferenceKind::Number { control, value } if control.kind == NumericKind::Slider =>
                    FormControl::Number { numeric: control, value: fields.slider_value(id, *value), field: fields.field(id) },
                PreferenceKind::Number { control, .. } => FormControl::Field { field: fields.field(id), placeholder: "", unit: &control.unit, steps: true },
                PreferenceKind::Info { value } => {
                    let done = copied == Some(CopyTarget::Preference(pref.id));
                    FormControl::Copyable(value, FormIcon { icon: if done { "layer-check-symbolic" } else { "layer-copy-symbolic" }, label: if done { &view.copied_label } else { &view.copy_label } })
                }
                PreferenceKind::Link { label, .. } => FormControl::Link(label),
                PreferenceKind::Action { label, .. } => FormControl::Action(label),
            };
            blocks.push(FormBlock::Row(FormRow { id, label: &pref.title, description: &pref.description, control, enabled: pref.enabled }));
            if let Some(entries) = tiles { blocks.push(FormBlock::Tiles { id, entries, size: TileSize::Icon }); }
            if let Some((layout, chips)) = chips { blocks.push(FormBlock::Swatches { id, chips, add: None, layout, editor }); }
        }
        shortcuts::trigger_rows(view, &group.title, &mut blocks);
    }
    let grouped: Vec<&str> = groups.iter().map(|group| group.title.as_str()).collect();
    shortcuts::trigger_blocks(view, &grouped, &mut blocks);
    Form { blocks }
}
