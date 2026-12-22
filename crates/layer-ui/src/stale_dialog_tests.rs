use super::{test_support::*, *};
use crate::brush_pack::{BrushExportTarget, RestoreBackupMode, StagedBrushBackup};
use crate::paper_library::BrushAssetCapacity;
use layer_core::authored::vector::{
    Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath,
    VectorObject,
};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::{DefaultBrushPreset, TiltAxes};
use psd_format::{BlendMode, LayerSpec, PixelData, PsdBuilder, TaggedBlock};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn sample_psd_bytes() -> Vec<u8> {
    let mut builder = PsdBuilder::new(8, 8);
    builder.push_layer(LayerSpec::new(
        "Background",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([200, 40, 40, 255].repeat(64)),
    ));
    let mut styled = LayerSpec::new(
        "Shadow Layer",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([40, 200, 40, 255].repeat(64)),
    );
    styled.extra_blocks.push(TaggedBlock::knockout(1));
    styled.fill_opacity = Some(128);
    builder.push_layer(styled);
    let mut hidden = LayerSpec::new(
        "Hidden Dissolve",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([40, 40, 200, 255].repeat(64)),
    );
    hidden.blend_mode = BlendMode::Dissolve;
    hidden.visible = false;
    builder.push_layer(hidden);
    builder.composite(PixelData::Rgba8([0, 220, 220, 255].repeat(64)));
    builder.to_bytes().unwrap()
}

fn open_psd_session(name: &str) -> UiSession<Recorder> {
    let en = Localizer::shared(UiLanguage::English);
    let bytes = sample_psd_bytes();
    let outcome = read_import_with_decoder(
        Cursor::new(bytes),
        ImportIntent::Open,
        PhotoOpenPolicy::default(),
        Arc::from(name),
        Default::default(),
        photo_decode_limits(),
        &AtomicBool::new(false),
        |_, _, _| Err("photo decoder unused".into()),
    )
    .unwrap();
    let ImportOutcome::Editable(imported) = outcome else { panic!("expected editable PSD") };
    let mut s = launched(
        UiSession::from_project_localized(
            Recorder::default(),
            imported.project,
            None,
            [1280, 800],
            Platform::Gtk,
            en,
        )
        .unwrap(),
    );
    let _ = s.finish_psd_open(
        imported.psd_source_name.unwrap_or_else(|| name.to_owned()),
        imported.saved_composite,
    );
    s
}

fn create_custom_toolbar(s: &mut UiSession<Recorder>, name: &str) -> Panel {
    let before: Vec<Panel> = s.state.workspace.layout.panels.iter().map(|p| p.id).collect();
    s.dispatch(UiAction::Customize { action: CustomizationAction::NewToolbar { group: None } }).unwrap();
    let id = s.tool_picker().unwrap().id;
    s.dispatch(UiAction::Customize { action: CustomizationAction::PickerName { id, name: name.into() } }).unwrap();
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::PickerSelect {
            id,
            control: ToolbarControl::Command { command: CommandId::Hand },
            selected: true,
        },
    })
    .unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmTools { id } }).unwrap();
    s.state.workspace.layout.panels.iter().map(|p| p.id).find(|id| !before.contains(id)).unwrap()
}

fn open_palette_prompt(s: &mut UiSession<Recorder>, command: PaletteCommand) {
    s.dispatch(UiAction::PaletteCommand { request: 1, command }).unwrap();
    let request = s
        .state
        .requests
        .iter()
        .rev()
        .find(|r| matches!(r.kind, HostRequestKind::PaletteCommand { .. }))
        .unwrap()
        .id;
    s.dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Open { request } }).unwrap();
}

fn open_color_editor_for_slot(s: &mut UiSession<Recorder>, slot: ColorSlot) {
    s.dispatch(UiAction::ColorSlotMenu { slot, library: false }).unwrap();
    let request = s
        .state
        .requests
        .iter()
        .rev()
        .find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. }))
        .unwrap()
        .id;
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
}

fn add_shaky_vector_layer(s: &mut UiSession<Recorder>) -> layer_core::authored::OccurrenceHandle {
    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    let handle = s.engine.document().working.occurrence.unwrap();
    let anchors: Vec<Anchor> = (0..36)
        .map(|i| {
            let t = f64::from(i);
            Anchor::corner([10.0 + t * 4.0, 20.0 + if i % 2 == 0 { 0.8 } else { -0.8 }])
        })
        .collect();
    let stroke = Stroke::new(Paint::color(RgbColor::BLACK), 4.0);
    let item = PathItem::new(
        ItemId(5),
        Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
    );
    let updated = VectorObject::from_records(vec![Record::Path(item)]);
    let edit = s.engine.document().vector_object_edit(handle, updated).unwrap();
    s.layer_edit(edit).unwrap();
    s.frame(1, 1).unwrap();
    invoke(s, CommandId::ScaleRotate);
    handle
}

fn open_new_drawing(s: &mut UiSession<Recorder>, untitled: u64) {
    invoke(s, CommandId::NewDocument);
    s.dispatch(UiAction::OpenNewDrawing { screen: None, untitled }).unwrap();
}

#[test]
fn stale_dialog_01_palette_prompt_rename_confirm_cannot_delete_replacement_palette() {
    let mut s = session(Platform::Gtk);
    for name in ["Palette A", "Palette B"] {
        s.dispatch(UiAction::Color {
            action: ColorAction::Library {
                action: ColorLibraryAction::CreatePalette { name: name.into() },
            },
        })
        .unwrap();
    }
    let id_a = s.state.color_library.palettes.iter().find(|p| p.name == "Palette A").unwrap().id;
    let id_b = s.state.color_library.palettes.iter().find(|p| p.name == "Palette B").unwrap().id;

    open_palette_prompt(&mut s, PaletteCommand::RenamePalette { id: id_a });
    let prompt_a_id = s.palette_prompt_view().unwrap().id;

    open_palette_prompt(&mut s, PaletteCommand::RemovePalette { id: id_b });
    assert!(s.palette_prompt_view().unwrap().destructive);
    assert_ne!(s.palette_prompt_view().unwrap().id, prompt_a_id);

    let change = s.dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Confirm { id: prompt_a_id } }).unwrap();
    assert!(s.state.color_library.palettes.iter().any(|p| p.id == id_b), "stale Rename Confirm must not delete Palette B");
    assert_eq!(change.regions, 0);
    assert!(s.palette_prompt_view().is_some(), "replacement Remove prompt must remain open");

    let cancel = s.dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Cancel { id: prompt_a_id } }).unwrap();
    assert_eq!(cancel.regions, 0);
    assert!(s.palette_prompt_view().is_some());
}

#[test]
fn stale_dialog_02_toolbar_prompt_rename_confirm_cannot_delete_replacement_toolbar() {
    let mut s = session(Platform::Gtk);
    let panel_a = create_custom_toolbar(&mut s, "Toolbar A");
    let panel_b = create_custom_toolbar(&mut s, "Toolbar B");

    s.dispatch(UiAction::Customize { action: CustomizationAction::RenameToolbar { panel: panel_a } }).unwrap();
    let prompt_a_id = s.toolbar_prompt().unwrap().id;

    s.dispatch(UiAction::Customize { action: CustomizationAction::DeleteToolbar { panel: panel_b } }).unwrap();
    assert!(s.toolbar_prompt().unwrap().destructive);
    assert_ne!(s.toolbar_prompt().unwrap().id, prompt_a_id);

    let change = s.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmToolbar { id: prompt_a_id } }).unwrap();
    assert!(s.state.workspace.layout.panels.iter().any(|p| p.id == panel_b), "stale Rename ConfirmToolbar must not delete Toolbar B");
    assert_eq!(change.regions, 0);
    assert!(s.toolbar_prompt().is_some(), "replacement Delete prompt must remain open");

    let cancel = s.dispatch(UiAction::Customize { action: CustomizationAction::CancelToolbar { id: prompt_a_id } }).unwrap();
    assert_eq!(cancel.regions, 0);
    assert!(s.toolbar_prompt().is_some());
}

#[test]
fn stale_dialog_03_brush_library_sheet_cannot_switch_mode_or_commit_replacement_backup() {
    let mut s = session(Platform::Gtk);
    let capacity = BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 };
    s.open_brush_restore_sheet(StagedBrushBackup {
        token: 10,
        source_name: "backup-1.capybrushes".into(),
        asset_count: 1,
        asset_bytes: 1024,
        capacity,
        mixed_other_files: false,
    });
    let sheet_1_id = s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet.as_ref().unwrap().id();

    s.open_brush_restore_sheet(StagedBrushBackup {
        token: 20,
        source_name: "backup-2.capybrushes".into(),
        asset_count: 1,
        asset_bytes: 1024,
        capacity,
        mixed_other_files: false,
    });
    assert_ne!(s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet.as_ref().unwrap().id(), sheet_1_id);
    let before_requests = s.state.requests.len();

    let mode_change = s
        .dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::SetRestoreBackupMode { id: sheet_1_id, mode: RestoreBackupMode::Replace },
        })
        .unwrap();
    assert_eq!(mode_change.regions, 0);
    assert!(matches!(
        s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet,
        Some(BrushLibrarySheetView::RestoreBackup { mode: RestoreBackupMode::Merge, .. })
    ));

    let confirm_change = s
        .dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::ConfirmRestoreBackupSheet { id: sheet_1_id },
        })
        .unwrap();
    assert_eq!(confirm_change.regions, 0);
    assert_eq!(s.state.requests.len(), before_requests, "stale ConfirmRestoreBackupSheet must not commit replacement backup");
    assert!(s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet.is_some());

    let close_change = s
        .dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CloseSheet { id: sheet_1_id } })
        .unwrap();
    assert_eq!(close_change.regions, 0);
    assert!(s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet.is_some());

    let target_a = BrushExportTarget::Brush { id: DefaultBrushPreset::Pencil as u32 };
    let target_b = BrushExportTarget::Brush { id: DefaultBrushPreset::Paintbrush as u32 };
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PromptExportAbr { target: target_a.clone() } }).unwrap();
    let export_a_id = s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet.as_ref().unwrap().id();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PromptExportAbr { target: target_b } }).unwrap();
    let export_reqs = s.state.requests.len();
    let stale_export = s
        .dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::ConfirmExportAbr { id: export_a_id, target: target_a } })
        .unwrap();
    assert_eq!(stale_export.regions, 0);
    assert_eq!(s.state.requests.len(), export_reqs);
    assert!(matches!(
        s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sheet,
        Some(BrushLibrarySheetView::ExportAbr { .. })
    ));
}

#[test]
fn stale_dialog_04_color_editor_apply_and_edit_cannot_overwrite_replacement_slot() {
    let mut s = session(Platform::Gtk);
    let initial_bg = s.state.colors.background;
    let red = RgbColor::new(RgbSpace::Srgb, [1.0, 0.0, 0.0, 1.0]).unwrap();

    open_color_editor_for_slot(&mut s, ColorSlot::Foreground);
    let fg_id = s.color_editor_view().unwrap().id;

    open_color_editor_for_slot(&mut s, ColorSlot::Background);
    assert_ne!(s.color_editor_view().unwrap().id, fg_id);
    let bg_before_hex = s.color_editor_view().unwrap().form.editor.hex;

    let edit_change = s
        .dispatch(UiAction::ColorEditor {
            action: ColorEditorDialogAction::Edit { id: fg_id, action: ColorEditorAction::Color { color: red } },
        })
        .unwrap();
    assert_eq!(edit_change.regions, 0);
    assert_eq!(s.color_editor_view().unwrap().form.editor.hex, bg_before_hex);

    let apply_change = s
        .dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Apply { id: fg_id } })
        .unwrap();
    assert_eq!(apply_change.regions, 0);
    assert_eq!(s.state.colors.background, initial_bg, "stale Foreground Apply must not overwrite Background");
    assert!(s.color_editor_view().is_some(), "replacement Background ColorEditor must remain open");
}

#[test]
fn stale_dialog_05_import_report_across_psd_switch_cannot_flatten_or_clear_other_doc() {
    let doc_a = open_psd_session("A.psd");
    let mut doc_b = open_psd_session("B.psd");
    doc_b.inherit_window_state(&doc_a).unwrap();

    let report_a_id = doc_a.import_report_view().unwrap().id;
    let epoch_a = doc_a.state().document_file.epoch;
    let shadow_a = doc_a.state().layers.iter().find(|l| l.label == "Shadow Layer").unwrap().id;
    let layers_before = doc_b.engine.document().scene().order().len();
    assert_eq!(layers_before, 3);
    assert!(doc_b.import_report_view().unwrap().can_clear_notes);
    assert_ne!(doc_b.import_report_view().unwrap().id, report_a_id);

    let flatten = doc_b
        .dispatch(UiAction::ImportReport { action: ImportReportAction::UseFlattenedImage { id: report_a_id } })
        .unwrap();
    assert_eq!(doc_b.engine.document().scene().order().len(), 3, "stale UseFlattenedImage must not flatten Doc B");
    assert_eq!(flatten.regions, 0);
    assert!(doc_b.import_report_view().is_some());

    let clear = doc_b
        .dispatch(UiAction::ImportReport { action: ImportReportAction::ClearNotes { id: report_a_id } })
        .unwrap();
    assert_eq!(clear.regions, 0);
    assert!(doc_b.engine.document().has_import_notes());

    let dismiss = doc_b
        .dispatch(UiAction::ImportReport {
            action: ImportReportAction::DismissLayerNote { layer: shadow_a, document_epoch: epoch_a },
        })
        .unwrap();
    assert_eq!(dismiss.regions, 0);
    assert!(doc_b.engine.document().has_import_notes());
}

#[test]
fn stale_dialog_06_paper_picker_cannot_mutate_other_layer_or_double_apply_from_rename() {
    let mut doc_a = session(Platform::Gtk);
    let preview: Arc<[u8]> = vec![128; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into();
    let imported_id = "0123456789abcdef".repeat(4);
    let entry = crate::paper_library::PaperEntry {
        id: imported_id,
        name: "Scan".into(),
        bytes: 1,
        preview,
    };
    doc_a.set_paper_library(vec![entry.clone()]).unwrap();
    let paper_a = occurrence_token(doc_a.engine.document().bottom_paper().unwrap());
    doc_a.dispatch(UiAction::SelectLayer { id: paper_a }).unwrap();
    doc_a.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Open { layer: paper_a } }).unwrap();
    let picker_a_id = doc_a.paper_picker_view().unwrap().id;

    let mut s = session(Platform::Gtk);
    s.inherit_window_state(&doc_a).unwrap();
    s.set_paper_library(vec![entry]).unwrap();
    let paper_b = occurrence_token(s.engine.document().bottom_paper().unwrap());
    s.dispatch(UiAction::SelectLayer { id: paper_b }).unwrap();
    s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Open { layer: paper_b } }).unwrap();
    let picker_b_id = s.paper_picker_view().unwrap().id;
    assert_ne!(picker_b_id, picker_a_id);
    let selected_before = s.paper_picker_view().unwrap().selected;

    let pick = s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Pick { id: picker_a_id, index: 0 } }).unwrap();
    assert_eq!(s.paper_picker_view().unwrap().selected, selected_before, "stale Pick from Doc A must not mutate Doc B PaperPicker");
    assert_eq!(pick.regions, 0);

    let apply = s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Apply { id: picker_a_id } }).unwrap();
    assert_eq!(apply.regions, 0);
    assert!(s.paper_picker_view().is_some());

    let scan_idx = s.paper_picker_view().unwrap().picker.tiles.iter().position(|t| t.label.as_ref() == "Scan").unwrap();
    s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Pick { id: picker_b_id, index: scan_idx } }).unwrap();
    s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Tile { id: picker_b_id, index: scan_idx, action: 0 } }).unwrap();
    assert!(s.paper_picker_view().unwrap().rename.is_some());
    let rename_id = s.paper_picker_view().unwrap().id;
    assert_ne!(rename_id, picker_b_id);
    s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Name { id: rename_id, text: "Scan 2".into() } }).unwrap();
    s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Apply { id: rename_id } }).unwrap();
    assert!(s.paper_picker_view().unwrap().rename.is_none());

    let second_apply = s.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Apply { id: rename_id } }).unwrap();
    assert_eq!(second_apply.regions, 0);
    assert!(s.paper_picker_view().is_some(), "stale Rename Apply must not commit and close outer PaperPicker");
}

#[test]
fn stale_dialog_07_canvas_size_across_doc_switch_cannot_resize_other_doc() {
    let mut doc_a = session(Platform::Gtk);
    invoke(&mut doc_a, CommandId::CanvasSize);
    let id_a = doc_a.canvas_size_view().unwrap().id;
    let mut doc_b = session(Platform::Gtk);
    doc_b.inherit_window_state(&doc_a).unwrap();
    invoke(&mut doc_b, CommandId::CanvasSize);
    assert_ne!(doc_b.canvas_size_view().unwrap().id, id_a);
    let size_before = doc_b.engine.document().composition().size;

    let edit = doc_b.dispatch(UiAction::CanvasSize { id: id_a, action: CanvasSizeAction::Width { value: 200.0 } }).unwrap();
    assert_eq!(edit.regions, 0);
    let apply = doc_b.dispatch(UiAction::CanvasSize { id: id_a, action: CanvasSizeAction::Apply }).unwrap();
    assert_eq!(apply.regions, 0);
    assert_eq!(doc_b.engine.document().composition().size, size_before);
    assert!(doc_b.canvas_size_view().is_some());
}

#[test]
fn stale_dialog_08_image_size_across_doc_switch_cannot_resize_other_doc() {
    let mut doc_a = session(Platform::Gtk);
    invoke(&mut doc_a, CommandId::ImageSize);
    let id_a = doc_a.image_size_view().unwrap().id;
    let mut doc_b = session(Platform::Gtk);
    doc_b.inherit_window_state(&doc_a).unwrap();
    invoke(&mut doc_b, CommandId::ImageSize);
    assert_ne!(doc_b.image_size_view().unwrap().id, id_a);
    let size_before = doc_b.engine.document().composition().size;

    let edit = doc_b.dispatch(UiAction::ImageSize { id: id_a, action: ImageSizeAction::Width { value: 200.0 } }).unwrap();
    assert_eq!(edit.regions, 0);
    let apply = doc_b.dispatch(UiAction::ImageSize { id: id_a, action: ImageSizeAction::Apply }).unwrap();
    assert_eq!(apply.regions, 0);
    assert_eq!(doc_b.engine.document().composition().size, size_before);
    assert!(doc_b.image_size_view().is_some());
}

#[test]
fn stale_dialog_09_selection_refine_stale_grow_cannot_commit_replacement_shrink() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::GrowSelection);
    let grow_id = s.state.layer_tools.selection_resize.as_ref().unwrap().id;

    invoke(&mut s, CommandId::ShrinkSelection);
    let shrink_id = s.state.layer_tools.selection_resize.as_ref().unwrap().id;
    assert_ne!(shrink_id, grow_id);
    let shrink_radius = s.state.layer_tools.selection_resize.as_ref().unwrap().radius;

    let resize = s.dispatch(UiAction::Selection { action: SelectionAction::ResizeRadius { id: grow_id, radius: 12.0 } }).unwrap();
    assert_eq!(resize.regions, 0);
    assert_eq!(s.state.layer_tools.selection_resize.as_ref().unwrap().radius, shrink_radius);

    let apply = s.dispatch(UiAction::Selection { action: SelectionAction::ApplyResize { id: grow_id } }).unwrap();
    assert_eq!(apply.regions, 0);
    assert!(
        s.dispatch(UiAction::Selection { action: SelectionAction::ResizeRadius { id: shrink_id, radius: 4.0 } }).is_ok(),
        "stale Grow ApplyResize must not start applying Shrink"
    );
    assert_eq!(s.state.layer_tools.selection_resize.as_ref().unwrap().radius, 4.0);
}

#[test]
fn stale_dialog_10_frequency_separation_across_doc_switch_cannot_separate_other_doc() {
    let mut doc_a = session(Platform::Gtk);
    invoke(&mut doc_a, CommandId::BlendPerceptual);
    invoke(&mut doc_a, CommandId::FrequencySeparation);
    let id_a = doc_a.frequency_separation_view().unwrap().id;

    let mut doc_b = session(Platform::Gtk);
    doc_b.inherit_window_state(&doc_a).unwrap();
    invoke(&mut doc_b, CommandId::BlendPerceptual);
    invoke(&mut doc_b, CommandId::FrequencySeparation);
    assert_ne!(doc_b.frequency_separation_view().unwrap().id, id_a);
    let layers_before = doc_b.engine.document().scene().order().len();

    let radius = doc_b
        .dispatch(UiAction::FrequencySeparation { id: id_a, action: FrequencySeparationAction::Radius { radius: 11.0 } })
        .unwrap();
    assert_eq!(radius.regions, 0);
    let apply = doc_b
        .dispatch(UiAction::FrequencySeparation { id: id_a, action: FrequencySeparationAction::Apply })
        .unwrap();
    assert_eq!(apply.regions, 0);
    assert_eq!(doc_b.engine.document().scene().order().len(), layers_before);
    assert!(doc_b.frequency_separation_view().is_some());
}

#[test]
fn stale_dialog_11_simplify_paths_across_doc_switch_cannot_simplify_other_doc() {
    let mut doc_a = session(Platform::Gtk);
    let _ha = add_shaky_vector_layer(&mut doc_a);
    invoke(&mut doc_a, CommandId::SimplifyPaths);
    let id_a = doc_a.simplify_paths_view().unwrap().id;

    let mut doc_b = session(Platform::Gtk);
    doc_b.inherit_window_state(&doc_a).unwrap();
    let hb = add_shaky_vector_layer(&mut doc_b);
    invoke(&mut doc_b, CommandId::SimplifyPaths);
    assert_ne!(doc_b.simplify_paths_view().unwrap().id, id_a);
    let anchors_before = doc_b.engine.document().scene().vector_layer(hb).unwrap().paths().next().unwrap().1.geometry.anchor_count();

    let tol = doc_b
        .dispatch(UiAction::SimplifyPaths { id: id_a, action: SimplifyPathsAction::Tolerance { tolerance: 8.0 } })
        .unwrap();
    assert_eq!(tol.regions, 0);
    let apply = doc_b
        .dispatch(UiAction::SimplifyPaths { id: id_a, action: SimplifyPathsAction::Apply })
        .unwrap();
    assert_eq!(apply.regions, 0);
    let anchors_after = doc_b.engine.document().scene().vector_layer(hb).unwrap().paths().next().unwrap().1.geometry.anchor_count();
    assert_eq!(anchors_after, anchors_before);
    assert!(doc_b.simplify_paths_view().is_some());
}

#[test]
fn stale_dialog_12_tool_picker_cannot_select_or_confirm_into_replacement_toolbar() {
    let mut s = session(Platform::Gtk);
    let panel_a = create_custom_toolbar(&mut s, "Bar A");
    let panel_b = create_custom_toolbar(&mut s, "Bar B");

    s.dispatch(UiAction::Customize { action: CustomizationAction::InsertTools { panel: panel_a, before: None } }).unwrap();
    let picker_a_id = s.tool_picker().unwrap().id;
    s.dispatch(UiAction::Customize { action: CustomizationAction::InsertTools { panel: panel_b, before: None } }).unwrap();
    assert_ne!(s.tool_picker().unwrap().id, picker_a_id);
    let tiles_b_before = s.state.workspace.layout.panels.iter().find(|p| p.id == panel_b).unwrap().tiles().len();

    let pick = s
        .dispatch(UiAction::Customize {
            action: CustomizationAction::PickerSelect {
                id: picker_a_id,
                control: ToolbarControl::Command { command: CommandId::Zoom },
                selected: true,
            },
        })
        .unwrap();
    assert_eq!(pick.regions, 0);

    let confirm = s.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmTools { id: picker_a_id } }).unwrap();
    assert_eq!(confirm.regions, 0);
    let tiles_b_after = s.state.workspace.layout.panels.iter().find(|p| p.id == panel_b).unwrap().tiles().len();
    assert_eq!(tiles_b_after, tiles_b_before);
    assert!(s.tool_picker().is_some());
}

#[test]
fn stale_dialog_13_calibration_cannot_overwrite_reopened_pressure_or_tilt_settings() {
    let mut s = session(Platform::Gtk);
    let original_pressure = s.state.settings.pressure_curve.clone();
    invoke(&mut s, CommandId::PenPressure);
    let p1_id = s.state.pressure_calibration.as_ref().unwrap().id;
    s.dispatch(UiAction::PressureCalibration { id: p1_id, action: PressureCalibrationAction::Sensitivity { lighter: true } }).unwrap();
    s.dispatch(UiAction::PressureCalibration { id: p1_id, action: PressureCalibrationAction::Cancel }).unwrap();
    invoke(&mut s, CommandId::PenPressure);
    assert_ne!(s.state.pressure_calibration.as_ref().unwrap().id, p1_id);

    let stale_sens = s
        .dispatch(UiAction::PressureCalibration { id: p1_id, action: PressureCalibrationAction::Sensitivity { lighter: true } })
        .unwrap();
    assert_eq!(stale_sens.regions, 0);
    let stale_apply = s
        .dispatch(UiAction::PressureCalibration { id: p1_id, action: PressureCalibrationAction::Apply })
        .unwrap();
    assert_eq!(stale_apply.regions, 0);
    assert_eq!(s.state.settings.pressure_curve, original_pressure);
    assert!(s.state.pressure_calibration.is_some());

    let pen1 = PenDeviceInfo { id: 1, key: "pen-1".into(), label: "Pen 1".into(), native_to_surface: TiltAxes::default() };
    let pen2 = PenDeviceInfo { id: 2, key: "pen-2".into(), label: "Pen 2".into(), native_to_surface: TiltAxes::default() };
    s.register_pen_device(&pen1);
    s.register_pen_device(&pen2);
    invoke(&mut s, CommandId::PenTilt);
    let t1_id = s.state.tilt_calibration.as_ref().unwrap().panel.id;
    s.cursor_input(Some(PenEvent { device_id: 1, tilt_radians: [0.4, 0.1], ..event(&s, 1, PenPhase::Hover, 0.0) }));
    s.dispatch(UiAction::TiltCalibration { id: t1_id, action: TiltCalibrationAction::Panel { action: PressureCalibrationAction::Cancel } }).unwrap();

    invoke(&mut s, CommandId::PenTilt);
    assert_ne!(s.state.tilt_calibration.as_ref().unwrap().panel.id, t1_id);
    s.cursor_input(Some(PenEvent { device_id: 2, tilt_radians: [0.4, 0.1], ..event(&s, 2, PenPhase::Hover, 0.0) }));
    let stale_axes = s
        .dispatch(UiAction::TiltCalibration {
            id: t1_id,
            action: TiltCalibrationAction::Axes { axes: TiltAxes { swap: true, ..Default::default() } },
        })
        .unwrap();
    assert_eq!(stale_axes.regions, 0);
    let stale_tilt_apply = s
        .dispatch(UiAction::TiltCalibration { id: t1_id, action: TiltCalibrationAction::Panel { action: PressureCalibrationAction::Apply } })
        .unwrap();
    assert_eq!(stale_tilt_apply.regions, 0);
    assert!(!s.state.settings.tilt_calibrations.contains_key("pen-2"));
    assert!(s.state.tilt_calibration.is_some());
}

#[test]
fn stale_dialog_14_new_drawing_cannot_create_or_dismiss_reopened_dialog() {
    let mut s = session(Platform::Gtk);
    open_new_drawing(&mut s, 2);
    let nd1_id = s.new_drawing_view().unwrap().id;
    s.dispatch(UiAction::NewDrawing { id: nd1_id, action: NewDrawingAction::Cancel }).unwrap();
    let req = s
        .state
        .requests
        .iter()
        .find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::New }))
        .unwrap()
        .id;
    s.complete_document_request(req, Ok(false)).unwrap();

    open_new_drawing(&mut s, 3);
    let nd2_id = s.new_drawing_view().unwrap().id;
    assert_ne!(nd2_id, nd1_id);
    let width_before = s.new_drawing_view().unwrap().values[0];

    let edit = s.dispatch(UiAction::NewDrawing { id: nd1_id, action: NewDrawingAction::Width { value: 320.0 } }).unwrap();
    assert_eq!(edit.regions, 0);
    assert_eq!(s.new_drawing_view().unwrap().values[0], width_before);

    let create = s.dispatch(UiAction::NewDrawing { id: nd1_id, action: NewDrawingAction::Create }).unwrap();
    assert_eq!(create.regions, 0);
    assert!(s.new_drawing_order().is_none(), "stale Create must not submit reopened NewDrawing");
    assert!(s.new_drawing_view().is_some());

    let cancel = s.dispatch(UiAction::NewDrawing { id: nd1_id, action: NewDrawingAction::Cancel }).unwrap();
    assert_eq!(cancel.regions, 0);
    assert!(s.new_drawing_view().is_some());

    s.dispatch(UiAction::NewDrawing { id: nd2_id, action: NewDrawingAction::Create }).unwrap();
    assert!(s.new_drawing_order().is_some());
    let dup_create = s.dispatch(UiAction::NewDrawing { id: nd2_id, action: NewDrawingAction::Create }).unwrap();
    assert_eq!(dup_create.regions, 0);
}
