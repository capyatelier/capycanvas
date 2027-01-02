//! Shared application behavior, with native widgets supplied by each frontend.
//!
//! One synchronous `UiSession` owns the engine and presentation state. Hosts
//! dispatch typed actions, refresh changed regions, and feed pen records through
//! the separate input path. No toolkit, executor, callbacks, or pixel copies.

#![cfg_attr(test, allow(unused_must_use))]
mod numeric_labels;
pub use numeric_labels::NumericLabels;
pub use session::control_offers;
pub use session::control_offers::{
    ContactId, ControlInput, ControlOffers, ControlRef, ControlSurface, Offer, Offers,
    SliderBinding, SliderFallback, SettingResetBinding,
};
pub mod snapshot;
pub use snapshot::{NavigatorHandoff, PhoneWorkspacePage, UiSnapshot};
mod battery;
pub use battery::{Battery, BatteryCharge, BatteryReading};
mod document_delivery_copy;
pub use document_delivery_copy::{CLIPBOARD_IMAGE_BYTES, DocumentDeliveryCopy, DocumentDeliveryMessage};
macro_rules! variants {
    ($(#[$attr:meta])* $vis:vis enum $name:ident { $($(#[$variant_attr:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$attr])* $vis enum $name { $($(#[$variant_attr])* $variant),+ }
        impl $name {
            pub const ALL: [Self; [$(stringify!($variant)),+].len()] = [$(Self::$variant),+];
        }
    };
}
pub(crate) use variants;

pub mod localization;
pub use fluent_bundle::FluentArgs;
pub use localization::{LanguagePreference, LanguageRequest, LanguageTransition, Localizer, LocalizerPreparation, MessageId, UiLanguage, resolve_language, resolve_launch_language, launch_localization, BootstrapView, bootstrap_view, launch_bootstrap_view, file_open_failure, gpu_unsupported, x11_unsupported};
#[cfg(test)]
mod localization_catalog_tests;
#[cfg(test)]
mod localization_inventory;

mod search;
pub mod fonts;
pub mod device_fonts;
pub mod font_files;
pub mod font_replacements;
pub mod font_pictures;
mod camera;
mod zoom_tool;
pub use zoom_tool::{ZoomDirection, ZoomDrag, ZoomToolAction, ZoomToolSettings};
mod document_tabs;
pub mod gallery;
pub use gallery::*;
mod phone;
pub use session::surfaces::{
    BubbleSurfacePart, DropSurface, OpenSurface, PopupPressState, SteerKey, SteerKeys, SteerTarget,
    SurfaceEntry, SurfaceId, SurfaceKind, SurfaceOwner, SurfacePreset, steer_bubble,
    steer_column_divider, steer_column_stack, steer_fonts, steer_header_switch, steer_header_tool,
    steer_bar_strip, steer_panel_switch, steer_phone_bar,
    steer_quick_menu_drag, steer_tile,
};
mod dialog_presentation;
mod menu_presentation;
pub use menu_presentation::{MenuAnchor, MenuPresentation, MenuTarget};
pub use dialog_presentation::{dialog_ui, DialogFrame, DialogRole, DialogPresentation, DialogEscape, DialogPrimary, DialogIntent, DialogHeader, DialogHeaderAction, dialog_escape, alert_responses_stacked, AlertMetrics, AlertLayout, ALERT_RESPONSE_GAP, alert_dialog_padding, alert_dialog_short, alert_dialog_sheet, alert_dialog_layout, dialog_presentation_for_phone, dialog_presentation_in, dialog_panes_fit, calibration_extent, fit_floating_bounds, floating_dialog_width, comparison_layout, ComparisonLayout, color_editor_layout, ColorEditorLayout, preferences_content_width, NewDrawingLayout, new_drawing_layout, NEW_DRAWING_DIALOG_SIZE, NEW_DRAWING_PANES, NEW_DRAWING_COLOR_SPANS, COLOR_EDITOR_PANES, PREFERENCES_DIALOG_SIZE, SHORTCUT_SHEET_SIZE, TOOL_PICKER_DIALOG_SIZE, TOOLBAR_MANAGER_DIALOG_SIZE, EXPORT_DIALOG_SIZE, DOCUMENT_PROPERTIES_DIALOG_SIZE, WORKSPACE_MANAGER_DIALOG_SIZE, WORKSPACE_TOOLBARS_DIALOG_SIZE, COLOR_EDITOR_DIALOG_SIZE, PAPER_PICKER_DIALOG_SIZE};
pub use phone::{
    CommandSearchPlacement, PHONE_SLIDER_TOUCH_HIT, PhoneAction, PhoneBarView, PhoneCanvasPanel,
    PhoneEdgeMask, PhoneEdgeSliderHitGeometry,
    PhoneGridLayout, PhoneGridTile, PhoneLayout, PhoneMenu, PhoneMenuClose, PhoneMenuEllipsis,
    PhoneMenuNavigation, PhoneMenuPageView, PhoneMenuRoute, PhoneMenuRow, PhoneMenuSwitcher,
    PhoneMenuView, PhonePagerNeighbors, PhonePagerPending, PhoneSheetIdentity, PhoneSheetKind, PhoneSheetLayout,
    PhoneSheetPolicy, PhoneState, PhoneTileKind, PhoneTileView, PhoneWindowInsets,
    PhoneWindowMetrics, PhoneWorkspaceSwitchEvent, PhoneWorkspaceSwitchOutcome, SheetFit, SystemBars, next_phone_serial,
    phone_grid_cell_position, phone_grid_shape, phone_pager_eligible, phone_pager_neighbors,
    phone_window,
};
pub use document_tabs::{DocumentTabDrag, DocumentTabHit, DocumentTabSlide, DocumentTabs, drawing_after_close};
mod document_sessions;
pub use document_sessions::{DocumentSessionError, DocumentTransportRefusal, document_storage_retained, document_recovery_unavailable, DocumentAdmission, DocumentBudget, DocumentSessions, DocumentTabLabel, DrawingSelector, ParkedDocument, RetainedClipboard, TrimWait, StoragePressure};
mod document_creation;
pub mod svg_text;
pub use svg_text::{
    SvgExportReport, SvgShapeNotice, SvgShapeReason, SvgTextDecision, SvgTextMode,
    decide_text_export, draw_is_emoji_only, emoji_cluster_set, format_svg_export_changes,
    inspect_artwork_svg_text, inspect_svg_text,
};
mod new_drawing;
pub use new_drawing::*;
pub use document_creation::{BlendingChoice, DocumentBackground, MAX_NEW_DOCUMENT_RESOLUTION, NewDocumentAction, NewDocumentBlending, NewDocumentOptions, NewDocumentSettings, NewDocumentError};
mod document_workflow;
pub use document_workflow::{CandidateIdentity, ColorWorkflow, ColorPreparation, SourceWorkflow, DocumentColorDither, document_color_dither, document_color_suggested_depth, color_comparison_needed};

pub mod paper_library;
pub mod profile_library;
pub mod saved_profiles;
mod import_prompt;
mod source_dialog;
mod color_change_dialog;
pub use color_change_dialog::{ColorChangeChoice, ColorChangeChoices, ColorChangeDecision, ColorChangeDialogAction, ColorChangeDialogView};
pub use source_dialog::{SourceDecision, SourceDialogAction, SourceDialogView};
pub use import_prompt::{ImportDecision, ImportPromptAction, ImportPromptView};
pub mod proof_workflow;
pub mod proof_panel;
pub mod color_management;
pub mod parameter_pad;

mod package_view;
pub use package_view::{PackageView, PackagePresentation, PackageViewSummary, PackageCapabilities, PackageDisposition, PackageAction, PackageOutput, PackageCause};

mod import_policy;
mod asset_store;
pub use asset_store::{AssetWriter,AssetStore,AssetResolver,AssetBinding,AssetResolveFn};
pub use import_policy::{AssetWriteFuture,AssetWriteFn,DropFileKind,FileDropHint, FileDropRefusal, FileDropTarget, ImageImportBatch, PreparedImages, ImportIntent, ImportSource, ImportOutcome, ImportedDocument, photo_decode_limits, photo_name, read_import, read_import_backing, read_import_with_decoder, read_import_with_decoder_and_fonts, read_import_with_fonts, read_import_with_layered_decoder, read_import_with_layered_decoder_and_fonts};

pub mod recovery;
pub use session::layer_gestures::LayerGesture;
pub use session::session_recovery;
pub use session::saving::{
    AnswerEffect, BeginSource, Doubt, EditorStamp, FileOutcome, LeaveProof, Place, SaveKey,
    SavePurpose, SaveStatus,
};
pub use session::session_destination::{
    DestinationDoubt, DoubtReason, DoubtTarget, Expected, FileObservation, FingerprintWriter,
    MAX_UNVERIFIED_FINGERPRINTS, SaveTargetDecision, before_write, icloud_placeholder_path,
    icloud_placeholder_stem, observe_limit, verified_write,
};
pub use session_recovery::{SavedGuideChoice,SessionCapture,SessionRestore,SessionDocumentState,SessionStamp,SessionCamera,SessionManifest,SessionDrawing,SessionRestoreAttempt,SessionRecovery,RecoveryStep,RestoreChoice,RestoreCause,RestoreTicket,DestinationFingerprint,CHECKPOINT_INTERVAL_MS,MAX_SESSION_DRAWING_ID};
mod workspace_update;
pub use workspace_update::*;
mod eyedropper;
pub use eyedropper::{COLOR_SAMPLE_WIDTHS, ColorLoupe, ColorPickerAction, ColorPickerState, ColorPickerStyle, LOUPE_RADIUS, PickerPreview, finger_loupe_offset};
mod export;
pub use export::{
    ExportBackground, ExportChoice, ExportChoices, ExportDraft, ExportDraftAction, ExportForm,
    ExportFormat, ExportMetadataView, ExportNumericControls, ExportProfile, ExportProfileCaption,
    ExportRecipe, ExportResolution, ExportSize, MetadataChoice, PsdRepeatCheck,
    check_psd_export_repeat, format_psd_export_change, format_psd_export_changes,
};
pub use layer_color::photo::{ExportMetadata, MetadataKeep};
mod export_presets;
pub use export_presets::{ExportPresets, ExportPresetAction, ExportPresetView};
mod export_dialog;
pub use export_dialog::*;
pub use layer_core::{FigurePaint, FigureShape, RulerKind};
pub use layer_render::{BRUSH_THUMB_SHAPE, BrushThumbShape};
mod navigator;
pub use navigator::NavigatorGeometry;
pub use session::tonal_selection::{TonalAction, TonalOptions};
pub use session::{ReadingFieldView, TextAction, TextLayout, TextLayoutJob, TextLayoutReply, TextFlow, TextLook, TextMove, TextReach, TextSide, TextSpan, TextTypingView, TextWrite, Typesetter};
pub use session::{CanvasNotice, LaunchMark, LaunchReadiness, LaunchView, LAUNCH_CAPTION_DELAY_MS, LAUNCH_REVEAL_MS,
    LAUNCH_MARK_SIZE, LAUNCH_MARK_MAX_FRACTION, LAUNCH_CAPTION_GAP, LAUNCH_CAPTION_SIZE, LAUNCH_CAPTION_COLOR_ROLE,
    LAUNCH_BAR_WIDTH_RATIO, LAUNCH_BAR_HEIGHT, LAUNCH_TRACK_ALPHA, LAUNCH_FILL_ALPHA, LAUNCH_DOWNLOAD_END, LAUNCH_WASM_END, LAUNCH_PROGRESS_CAP, launch_bar_fraction, launch_mark_size, ThumbnailRequests, occurrence_token, occurrence_handle, object_token, object_handle, SourceUse, FilterPreviewCache, FilterPreviewStatus, FilterPreviewUpdate};
mod curve_editor;
pub use curve_editor::{CurveEditorView, CurveEditorTarget, CurveEditorAction};
pub use session::pressure_calibration::{PressureCalibrationAction, PressureCalibrationView};
pub use session::tilt_calibration::{PenDeviceInfo, TiltCalibrationAction, TiltCalibrationView};
mod color;
mod tool_settings;
pub mod brush_library;
mod library_destinations;
mod row_group;
pub use row_group::GroupRow;
pub use library_destinations::{BrushMenuRow, LibraryDestination, LibraryDestinations, LibrarySetDestination, SetListKey, SetListPurpose, SetListRow, SetListView};
pub use session::import_capacity_error;
pub mod brush_pack;
pub mod brush_recipes;
pub use brush_library::{
    AboutBrushField, BrushHistoryPatch, BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt,
    BrushLibrarySheetView, BrushLibraryView, BrushMeta, BrushSetFamily, BrushSwipeAction,
    BrushSwipeTone, LibraryBrushRow, LibraryHeading, LibraryPage, LibraryRename, LibrarySideRow, RowPlace,
    LibraryKey, LibrarySetRow, LibrarySource, OwnLibrary, OwnSet, ResolvedLibrary, RowMark, RowSteps, SetKey, SideDrop, LIBRARY_TOOLS,
    MAX_RECENT_BRUSHES, OWN_SET_FIRST, SET_NAME_LIMIT,
};
pub use brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushPack, BrushExportTarget, BrushImportNote, BrushImportRefusal,
    BrushLibraryHostRequest, ImportPackFilePlan, PackWorkspaceTiles, RestoreBackupMode,
    StagedBrushBackup,
};
mod brush_mode_pictures;
mod brush_pictures;
mod brush_settings;
mod brush_previews;
pub use brush_mode_pictures::BrushModePicture;
pub use brush_pictures::{BrushPictureGroup, BrushPictureGroupView, BrushPictureImport, BrushPictureLibrary, BrushPictureTile, BrushPicturesView};
pub use brush_previews::{BrushPreview, PreviewSample, PREVIEW_CANVAS, PREVIEW_PRESSURE_MIN, PREVIEW_PRESSURE_SCALE, PREVIEW_SIZE, PREVIEW_TILT_ANGLE, PREVIEW_WET_MIX, PROCREATE_PREVIEW_CANVAS, TOOL_PREVIEW_FIRST, bundled_brush_preview, tool_preview_id, tool_preview_ids};
pub(crate) use brush_settings::SettingHome;
pub use brush_settings::{
    tool_action_label, BrushCurveKey, BrushMenuAction, BrushPenAddableSetting, BrushPenBindingView, BrushPenInputView, BrushPenSectionView,
    BrushPenPart, BrushPenUnusedInput, BrushRowMenuItem, BrushSettingDynamic, BrushSettingRow,
    BrushNameCheck, BrushSettingsAction, BrushSettingsChoice, BrushSettingsColor, BrushSettingsFold, BrushSettingsGroup, BrushSettingsItem, BrushSettingsMore,
    BrushSettingsToolAction,
    BrushSettingsSection, BrushSettingsView, BrushTextureWellView, BrushTipShape,
    BrushTipShapeOption, BrushTipWellView, BrushType, BrushTypeOption, PictureColorTarget, TipTarget,
    BrushTypeView, BrushValues, CurveChoice, CurveOverrides, PenInput, same_curve_points, SavedBrushImages, SavedBrushTexture, SavedBrushTip,
    BRUSH_SETTINGS_COLUMN_WIDTH, BRUSH_SETTINGS_HEIGHT, BRUSH_SETTINGS_MIN_WIDTH,
    BRUSH_SETTINGS_SIDEBAR_WIDTH, BRUSH_SETTINGS_STRIP_HEIGHT,
    BRUSH_SETTINGS_WIDTH, DOCUMENT_PAPER_TEXTURE,
};
pub use layer_core::{BrushTipOrder, WatercolorDrying};
mod toolbar_components;
pub use toolbar_components::*;
mod tool_panel;
pub use tool_panel::*;
mod toolbar_transport;
pub use toolbar_transport::*;
mod toolbar_preview;
pub use toolbar_preview::*;
mod tools;
pub use color::{
    COLOR_FORM_FAMILIES, ColorEditor, ColorEditorAction, ColorEditorError, ColorEditorMemory, ColorEditorRoute, ColorEditorTarget, ColorEditorView, ColorForm, ColorFormChoice,
    ColorHexNote, ColorHexNoteKind, ColorRowView, ColorScrubSpeed, ColorShapeChoice, ColorStripCorner, ColorStripPlacement, ColorStripView, ColorValueName, ColorValueView,
    ColorValidationCopy, ColorPreview, ColorUiRequest, color_preview, color_validation_localized, color_ui_localized,
    ColorLibrary, ColorLibraryAction, ColorPalette, ColorReorderPreview, SavedColor,
    PaletteChoiceView, PaletteCommand, PaletteExport, PaletteFileRequest, PaletteFormat, PaletteGridLayout, palette_file, PaletteMenuItem, PaletteMenuTarget, PalettePanelView,
    PaletteTileView, SwatchSectionView, SwatchSheetView, selected_swatch,
    HdrIntensityArc, ColorBubbleArc, ColorBubbleLayout, ColorAction, ColorContactKind, ColorContactScope, ColorHeld, ColorHold, CompareShares, ColorStageContact, ColorEditContext, ColorMenuContext, ColorComponentView, ColorHueStop, ColorArcCaption, BareColorWheel, ColorPanelFit, ColorPanelLayout, ColorPanelView, ColorReadout, ColorReadoutArc, ColorReadoutMark, ColorShape, ColorSlot, ColorSpace, ColorState,
    ColorSwatchView, PaintPairView, PaintSwatchView, ColorWheelGeometry, ColorWheelPart, okhsv_hue_parameters, render_color_field, render_hue_guide_in, render_hue_ring_f16_in,
};
pub use tool_settings::{
    is_second_tip_setting, is_working_setting, ToolActionGroup, ToolActionGroupView, ToolActionRow, ToolActionRowView,
    ToolSetting, ToolSettingAction, ToolSettingDetails, WORKING_SETTINGS,
};
pub use tools::{
    OwnBrush, Tool, ToolFamily, ToolGroup, ToolPanels, ToolSetItem, ToolSetView, ToolSetPresentation, ToolMemory, ToolPreviewMetrics, TOOL_PREVIEW_METRICS, tool_set_columns, brush_catalog, brush_label_localized,
    brush_categories, brush_categories_localized, brush_catalog_localized, brush_ids, preset, OWN_BRUSH_FIRST, SetRows, SetStrip, TOOL_SET_COLUMNS, TOOL_SET_ROWS,
};
mod cursor;
mod customization;
mod header;
pub use header::*;
mod header_drag;
pub use header_drag::*;
mod bubbles;
pub use bubbles::*;
mod drawers;
mod drawer_geometry;
mod panel_bridges;
pub use panel_bridges::{PackedContourCommand, PanelBridge, PanelBridgeReceiver, PanelVectorSurface, PanelVectorCache};
pub use drawers::{
    ColumnDrawerMeasurement, ContentDrawer, DrawerAnchor, PhoneDrawerAnchor, DrawerConnection, DrawerDismissal, DrawerOpener,
    DrawerFrameQuery, DrawerFrame, DrawerColorBudget, DrawerColorLayout, DrawerColorMeasure, DrawerColorMetrics, DrawerMenuMeasurement, DrawerMeasure, DrawerPicker, DrawerPlacement, DrawerScale, DrawerSource, DrawerTabs, DrawerTileMeasurement, PhoneSheetScale, SELECT_DRAWER_WIDTH, TileAnchor, drawer_frame,
};
mod interaction;
mod layout;
mod panel_measurements;
#[cfg(test)]
mod tab_measurement_tests;
#[cfg(test)]
mod stale_controls_tests;
#[cfg(test)]
mod setting_word_tests;
mod measurement_shape;
pub use panel_measurements::{HeightRequest,PanelHeightForWidth,PanelMeasurementIdentity,PanelMeasurementRequest,PanelMetricContext,PanelBodyMeasurement,PanelMeasurementReport,PanelMeasurementBatch};
mod tab_drag;
pub use tab_drag::{TabDragOffset, TabDragOffsets, TabDragPreview};
mod numeric;
mod session;
mod session_gate;
pub use session_gate::Gated;
mod layer_relationships;
pub use layer_relationships::{LayerAttachmentControl, LayerConnection, LayerRelation, LayerRelationKind};
pub use session::{ToolSlotId, ToolVariant, ToolSlotMemory, DrawerPickerSource, DrawerPickerSetKey, DrawerPickerRowKey, DrawerPickerSet, DrawerPickerSetStart, DrawerPickerRow, DrawerPickerView, GradientToolSettings, GradientDestination, GradientEdit, GradientControls, GradientTrack, GradientStopContact};
pub use session::{BRUSH_GUIDES_SETTING_ID, BarMode, LOADING_MIN_SHOWN_NS, BRUSH_LOADING_SHOW_DELAY_NS, BrushLoadingView, CANVAS_BAR_REAPPEAR_MS, CanvasBarActionState, CanvasBarContext, CanvasBarDropdown, CanvasBarEditorGroup, CanvasBarFace, CanvasBarMenuId, CanvasBarItem, CanvasBarKind, CanvasBarLayout, CanvasBarPresentation, CanvasBarMenu, CanvasBarMeasure, CanvasBarPlacement, CanvasBarRow, CanvasBarSetting, CanvasBarSide, CanvasBarSlot, CanvasBarView, ColorDotRole, ColorTrackKind, FittedBarRect, LevelsBarModel, LevelsMarker, LevelsMarkerRole, SELECTION_BAR_KEY, SettingsBarEntry, SettingsBarFit, fit_settings_bar_in, format_bar_count, is_bar_divider_id, is_settings_bar_key, nearest_settings_bar_position, option_setting_id, place_canvas_bar, place_settings_bar, place_settings_bar_at, place_settings_bar_box, property_menu_id, resolve_bar_entries, setting_face, settings_bar_area, settings_bar_slot_area, tool_option_face, tool_option_icon, COMMAND_SEARCH_RESULT_LIMIT, COMMAND_SEARCH_STYLE, CommandSearchStyle, CommandDescriptor, CommandFocus, CommandParameter, CommandSearchAction, CommandSearchView, ToolCategory};
pub(crate) use session::{CANVAS_BAR_MARGIN, TWO_ROW_OUTER_PADDING, max_two_row_settings_bar_height, short_label};
pub mod keymaps;
pub mod credits;
pub use credits::{CREDITS_FILE_NAME, CREDITS_SCHEMA, CreditDetailView, CreditEntry, CreditRowView, CreditSection, CreditsDocument, CreditsPageView, CreditsStatus, parse_credits};
pub mod quick_menus;
pub use quick_menus::*;
mod settings;
mod saved_state;
pub use saved_state::lenient;
mod shortcut_page;
mod shortcuts;
mod theme;
mod glass;
pub use glass::{BlurStyle, GlassColor, GlassContrast, GlassPalette, Transparency};
mod workspace;
mod workspace_manager_ui;
mod workspace_manager_view;
pub use session::{FillScope, FillGestureView, FillPillView, ImageLayerDestination, ImagePlacementContext, LayerAction, LayerCanvasTool, LayerDropBand, LayerDropHint, LayerDropPosition, LayerDropProbe, LayerDropReceipt, LayerDropSurface, LayerEditTarget, LayerFooterButton, LayerFooterSlot, LayersView, RegionSource, SELECTION_MODEL_FILE_NAME, image_drop_position, layer_footer_overflow, layer_footer_overflow_for};
pub use workspace_manager_ui::{ManagedWorkspace, WorkspaceChoice, WorkspaceCommand};
pub use workspace_manager_view::{WORKSPACE_TOOLBAR_PANES, FocusTarget, ManagerAction, ManagerButton, ManagerChoice, ManagerCopy, input_action as workspace_input_action, ManagerDetails, ManagerLayout, ManagerPage, ManagerPrompt,
    ManagerStatus, PackageKind, SwitcherEdit, WorkspaceInput, WorkspacePin, WorkspaceRow, WorkspaceView};
mod stats;
mod readout;
pub use readout::{byte_share, byte_size, Chip, Meter, MeterRow, MeterSection, MeterSegment, MeterTone, Tip, TipLine};
pub use session::{HistogramAction, HistogramMenuKind, HistogramToggleKind, HistogramView};
pub use session::{
    AdjustmentChoice, ApplicationLink, ApplicationMenu, MenuPageId, ZoomMenu, NAVIGATOR_COMMANDS, clipboard_document, clipboard_placed_document, ClipboardCapture, CloseDecision,
    LARGE_CLIP_PIXELS, PasteMode, PixelClip, PlacedItem, clipboard_color_changes,
    DEFAULT_DOCUMENT_EXTENT,
    ChooserFolder, DocumentColorOperation, DocumentIdleReason, ExportRepeat, DocumentHostError, DocumentHostErrorCopy, HostRequestFailure, DocumentExport, DocumentFileState, DocumentLocation, DocumentRequest, document_name, EffectAction, FilterCategoryChoice, pending_close_confirm,
    FilterPickerAction, FilterPickerState, FilterScope, LayerPropertiesView, PropertyDisclosure, LayerDrawerSizing,
    MAX_NEW_DOCUMENT_DIMENSION, LayerPaper, PaperPickerView, PaperTileView, FontRowView, PropertyControl, PropertyKind, PropertyPageView, PropertyActionView, PropertyHeaderPart, CURVE_PICK_RADIUS_FINGER, CURVE_PICK_RADIUS_PRECISE, CurveAxis, CurveAxisView, CurveControls, CurveCoordinateControl, CurveDomain, curve_pick_radius, new_drawing, new_document_spec,
};
pub use stats::{StatRow, StatsView, stroke_recording_label};

pub use camera::{Camera, Fit, MIN_ZOOM, TouchGesture, WORK_AREA_FIT_FRACTION};
pub use layer_core::PortableId;
pub use cursor::{BrushOutline, CanvasCursor, CanvasSystemCursor, CursorShape};
pub use customization::{ToolbarNameRefusal,
    workspace_name_valid, workspace_name_validation, ContextMenu, ContextMenuItem, ContextTarget, CustomizationAction, CustomizationState,
    PanelConfig, PanelContent, PanelControl, PanelView, TabPresentation,
    PhoneGridInsertPreview, TabStyle, TileStyle, TileView, ToolChoice, ToolPickerView, ToolbarManagerView, ToolbarPromptView, ToolbarTile,
    canonical_tool_choice, tool_choice_localized,
};
pub use interaction::{
    NavigationMode, control_takes_key, settings_search_key,
    ChromeEvent, ChromeFacts, GlidePanStep, InputReply, Modifiers, PenButton, PointerButton, PointerKind, ScrollAmount, ScrollResult,
    TouchCancelReason, TouchPolicy, UiInput,
};
pub use content_input::{PencilGesture, PencilPreferredAction, PencilSettings};
pub use layout::{
    Axis, BarEntry, Bounds, CollapsedColumn, CollapsedColumnPlacement, CollapsedGroup, OpenColumn,
    ColumnIcon, ColumnStack, CompactEdgeStrip, Divider, DockBand, DockItem,
    DividerDrag, DividerGive, DockLayout, DockNode, DockTarget, LayoutOrigin, LayoutResolveInput, Edge, EdgeAlignment, EdgeContact, EdgeGrab, EdgeGrabProgress, EdgeMotion, EdgeTarget, EDGE_GRAB_CATCH_UP_MS,
    EDGE_GRAB_DISTANCE, quick_menu_edge_grab_at, FloatingGroup, FloatingResizeHandle,
    FloatingToolbarLayout, GroupPlacement, PANEL_EXPANSION_MS, Panel,
    NoticePlacement, PanelMeasurement, PanelScrollMeasurement, ResizeEdge, ResolvedLayout,
    SettingsBarPosition, SettingsPresentation, WorkspacePreset,
};
pub use layer_render::CAPY_CORNER_CURVE;
pub use layout::{
    DropHint, COLUMN_MAX_WIDTH, BRUSH_SETS_MIN_WIDTH, LAYERS_MIN_WIDTH, LAYER_EDGE_INSET, PANEL_CONTENT_INSET,
    PANEL_CONTROL_SPACING, PANEL_GROUP_SPACING, PANEL_COMPOUND_SPACING, PanelKind, SURFACE_RADIUS, TAB_BAR_HEIGHT,
    PanelControlMetrics, PANEL_CONTROL_METRICS, LEGACY_CSS_CORNER_FIT, FieldMetrics, FIELD_METRICS, squircle_radius,
    SegmentedMetrics, SEGMENTED_METRICS, BoxedListMetrics, BOXED_LIST_METRICS,
    TILE_GAP, TILE_SIZE, TOOLBAR_DIVIDER_SIZE, DIVIDER_LENGTH, TOOLBAR_DIVIDER_INSET, TOOLBAR_PADDING,
    TOOL_PANEL_MIN_WIDTH, PANEL_MIN_WIDTH, TabHit, TileLayout, tile_corner_radius, tile_layout, toolbar_content_height,
    toolbar_tile_layout,
};
pub use numeric::{
    NumericControl, NumericError, WorkspaceValidationError, NumericKind, NumericMapping, NumericOperation, NumericRequest, NumericSliderSnap, NumericValue,
};
pub use session::{NOTICE_TIMEOUT_NS, NOTICE_WITH_ACTIONS_TIMEOUT_NS, Notice, NoticeAction, NoticeActionId, refusal_message};
pub use session::{GuideLook, RulerAction};
pub use session::{ScreenDetails, ScreenState};
pub use session::{CanvasAnchor, CanvasAnchorChoice, CanvasSizeAction, CanvasSizeUnit, CanvasSizeView, CanvasUnitChoice};
pub use session::{ImageResample, ImageResampleChoice, ImageSizeAction, ImageSizeView};
pub use session::{ColorChipView, ColorEditTarget, ColorEditorDialogAction, ColorEditorDialogView, ColorEditorField, ColorEditorFormView, ColorPickStrip, PalettePromptAction, PalettePromptView, PaperPickerAction, PaperPickerDialogView, PaperRenameView, NewDrawingAction, NewDrawingChoice, NewDrawingCopy, NewDrawingDialogView, NewDrawingDrawerView, NewDrawingOrder, PaperChoice, PaperColorChoice, PaperColorDrawerView, PaperReliefView, PresetBrowserView, PresetSaveView, PresetTabView, PresetTileView, ResolutionChoice, SheetView};
pub use session::{BalloonAction, BalloonFitChoice, BalloonShape, CorrectLineAction, CorrectLineMode, FrequencySeparationAction, FrequencySeparationView, SimplifyPathsAction, TextShapeAction};
pub use session::{DocumentSwitch, HdrView, LayerControls, PreparedWorkspace, ProofMode, StrokeLifecycle, UiSession, WorkspaceAccess, SelectionBrushOptions, EdgeSnapOptions, SelectionMenu, SelectionAction, RefineKind, SelectionRefineView, SelectionDisplayOptions, MaskEditingView, SelectionTool, SelectionConstraint, SelectionOptions, SelectionMode};
pub use settings::{
    ChoicePresentation, DeviceClass, DrawingHand, FingerDrawing, HostRequest, HostRequestKind, Platform,
    PreferenceAction,
    PreferenceGroup, PreferenceId, PreferenceKind, PreferencePage, PreferenceReset, PreferenceRow,
    PreferenceSearchResult, PreferenceValue, PreferencesState, build_version, PreferencesView, PreferencesNavigation, PreferencesRoute, PreferencesLayout, SavedAddedFolder, Settings, BROWSER_SETTINGS_KEY,
    SettingsPage, ShortcutEditor, Swatch, ZenIcon, MissingProfilePolicy, PhotoOpenPolicy,
    EraserEnd, ModifierKeyAction, ModifierKeyEditor, VectorEraser,
};
pub use shortcut_page::{
    ActionPickerView, MODIFIER_SECTION, ModifierKeyRow, PenButtonEditor, PickerAction, PickerSection, ShortcutCategoryView,
    ShortcutContextChoice, ShortcutEmpty, ShortcutPageView, ShortcutShow, ShortcutShowChoice, TriggerRow,
};
pub use shortcuts::{
    BindingScope, GAMEPAD_BUTTONS, GESTURE_TRIGGERS, GalleryKey, GestureTrigger, HoldKey, KeyChord, NativeKeyBinding, MODIFIER_CAPTURE, PENCIL_DOUBLE_TAP_TRIGGER, PENCIL_IPAD_SETTING_ACTION, PENCIL_SQUEEZE_TRIGGER, RIGHT_MOUSE_BUTTON, ShortcutAction, ShortcutCapture, ShortcutCaptureIcon, ShortcutDefinition, ShortcutKeyInput, ShortcutRow, ShownConflict, TextEditAction, shortcut_definitions, shortcut_key, DEAD_KEY,
    TextEditMenuItem, text_edit_context_menu, text_edit_menu, text_edit_menu_localized,
};
pub use theme::{
    ACCENTS, DEFAULT_ACCENT, HexColor, LaunchColors, THEME_HINT_KEY, TRANSPARENCY_CHECKER, TRANSPARENCY_CHECKER_CELL,
    Theme, ThemePalette,
};
pub use workspace::{
    LayoutEdit, LayoutHead, LayoutHistory, LayoutRead, LayoutRevision, LayoutChange, LayoutPanelAction, LayoutPanelName, EditingState, WorkspaceCapture, WorkspaceState, WorkspaceWorkingState,
    counter, durable_layout, layout_change_description,
};

/// Logical units; rendering still uses the entire physical window viewport.
pub const HEADER_HEIGHT: f32 = 48.0;
pub const WORKSPACE_SPACING: f32 = 6.0;
pub const STATUS_HEIGHT: f32 = 28.0;
pub const APP_NAME: &str = UiLanguage::English.app_name();
/// Shared UI typography in points, including panels, menus and status text.
pub const UI_TEXT_PT: u8 = 11;
pub const UI_TEXT_PX: f32 = UI_TEXT_PT as f32 * 4. / 3.;

use serde::{Deserialize, Serialize};

pub const BRUSH_SIZE_TILE: [f32; 2] = [TILE_SIZE, 44.];
pub const BRUSH_SIZE_LABEL_INSET: f32 = 2.;
pub const BRUSH_SIZE_LABEL_TOP: f32 = 24.;
pub fn brush_size_tile(label: [f32; 2]) -> [f32; 2] {
    [BRUSH_SIZE_TILE[0].max(label[0] + 2. * BRUSH_SIZE_LABEL_INSET), BRUSH_SIZE_TILE[1].max(BRUSH_SIZE_LABEL_TOP + label[1] + BRUSH_SIZE_LABEL_INSET)]
}
pub const BRUSH_SIZES: &[f32] = &[
    0.7, 1., 1.5, 2., 2.5, 3., 4., 5., 6., 7., 8., 10., 12., 15., 17., 20., 25.,
    30., 40., 50., 60., 70., 80., 100., 120., 150., 170., 200., 250., 300., 400.,
    500., 600., 700., 800., 1000., 1200., 1500., 1700., 2000.,
];

#[derive(Clone, Debug, Serialize)]
pub struct BrushSizePreset {
    pub value: f32,
    pub label: String,
    pub preview_diameter: f32,
}
pub(crate) fn step_brush_size(value: f32, steps: f32) -> Option<f32> {
    let steps = steps.round();
    if !steps.is_finite() { return None; }
    if steps == 0. { return Some(value); }
    let index = if steps > 0. {
        BRUSH_SIZES.partition_point(|&size| size <= value) as f32 + steps - 1.
    } else {
        BRUSH_SIZES.partition_point(|&size| size < value) as f32 + steps
    };
    let bounds = NumericControl::brush_size();
    Some(if index < 0. { bounds.min as f32 } else { BRUSH_SIZES.get(index as usize).copied().unwrap_or(bounds.max as f32) })
}
pub fn brush_size_presets() -> impl Iterator<Item = BrushSizePreset> {
    BRUSH_SIZES.iter().map(|&value| BrushSizePreset {
        value, label: value.to_string(), preview_diameter: value.clamp(1., TILE_SIZE - 4.),
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct BrushChoice {
    pub id: u32,
    pub group: ToolGroup,
    pub label: std::sync::Arc<str>,
    pub category: std::sync::Arc<str>,
    pub icon: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolbarControl {
    ToolSlot { slot: ToolSlotId },
    Command { command: CommandId },
    Brush { id: u32 },
    BrushSet { set: SetKey },
    Size { tenths: u16 },
    Color,
    ColorPicker,
    BrushSizeSlider,
    BrushStrengthSlider,
    ToolOptions { #[serde(default, deserialize_with = "crate::lenient::fields")] style: ToolOptionsStyle },
    Panel { panel: Panel },
    Divider,
    AlphaLock,
    ClipToLayerBelow,
    SwapColors,
    PreviousTool,
}
pub const TOOLBAR_CONTROLS: &[ToolbarControl] = &[
    ToolbarControl::Command {
        command: CommandId::Brush,
    },
    ToolbarControl::Command {
        command: CommandId::Eraser,
    },
    ToolbarControl::Command {
        command: CommandId::Lasso,
    },
    ToolbarControl::Command {
        command: CommandId::Move,
    },
    ToolbarControl::Command {
        command: CommandId::Undo,
    },
    ToolbarControl::Command {
        command: CommandId::Redo,
    },
    ToolbarControl::Color,
];

#[derive(Clone, Copy, Debug)]
pub struct MenuSpec {
    pub id: ApplicationMenu,
    pub sections: &'static [&'static [CommandId]],
}
pub const VIEW_MENU: MenuSpec = MenuSpec {
    id: ApplicationMenu::View,
    sections: &[
        &[CommandId::SoftProofSetup, CommandId::SoftProof, CommandId::GamutWarning, CommandId::SdrRendition, CommandId::PreviewSdr],
        &[CommandId::ZoomIn, CommandId::ZoomOut, CommandId::FitCanvas, CommandId::ActualPixels],
        &[CommandId::FitWidth, CommandId::FillView, CommandId::ZoomSelection],
        &[CommandId::RotateLeft, CommandId::RotateRight, CommandId::ResetRotation, CommandId::KeepCanvasUpright],
        &[CommandId::ResetView, CommandId::PreviousView],
        &[CommandId::FlipHorizontal, CommandId::FlipVertical],
        &[CommandId::ShowRulers, CommandId::SnapRulers],
        &[CommandId::ShowCanvasActionBar, CommandId::ShowToolSettingsBar, CommandId::ZenMode, CommandId::Fullscreen],
        &[CommandId::ResetLayout, CommandId::PutBackBubbles],
    ],
};
/// GTK-first until the document transport is available on the other hosts.
pub const FILE_MENU: MenuSpec = MenuSpec {
    id: ApplicationMenu::File,
    sections: &[
        &[
            CommandId::Gallery,
            CommandId::NewDocument,
            CommandId::OpenDocument,
            CommandId::ImportImage,
            CommandId::ImportBrushes,
            CommandId::NewWindow,
        ],
        &[
            CommandId::SaveDocument,
            CommandId::SaveDocumentAs,
            CommandId::ExportDocument,
            CommandId::ExportAgain,
        ],
        &[
            CommandId::DocumentProperties,
            CommandId::ImportReport,
            CommandId::RepairSourceProfile,
            CommandId::Drawings,
            CommandId::CloseDocument,
        ],
    ],
};
pub const WORKSPACE_MENU_LABEL: &str = "Window";

#[derive(Clone, Debug, Serialize)]
pub struct PanelChoice {
    pub id: Panel,
    pub label: std::sync::Arc<str>,
    pub kind: PanelKind,
}
#[derive(Clone, Debug, Serialize)]
pub struct BrushCategory {
    pub id: ToolGroup,
    pub label: std::sync::Arc<str>,
    pub icon: &'static str,
    pub brushes: Vec<BrushChoice>,
}
#[derive(Clone, Debug, Serialize)]
pub struct UiCatalog {
    pub native_copy: NativeCopy,
    pub panel_metrics: PanelControlMetrics,
    pub tool_preview_metrics: ToolPreviewMetrics,
    pub tool_action_groups: Vec<ToolActionGroupView>,
    pub tool_action_rows: Vec<ToolActionRowView>,
    pub profile_copy: color_feature_copy::ProfileCopy,
    pub export_copy: color_feature_copy::ExportCopy,
    pub document_color_copy: color_feature_copy::DocumentColorCopy,
    pub proof_copy: color_feature_copy::ProofCopy,
    pub document_delivery_copy: DocumentDeliveryCopy,
    pub command_search_style: CommandSearchStyle,
    pub canvas_bar_reappear_ms: u32,
    pub app_name: &'static str,
    pub text_size_pt: u8,
    pub panel_expansion_ms: u32,
    pub panels: Vec<PanelChoice>,
    /// Primary drawing tools for hosts that also expose a compact tool chooser.
    pub tool_commands: &'static [CommandId],
    pub new_document: session::NewDocumentSpec,
    pub document_spaces: Vec<(layer_core::color::RgbSpace, &'static str)>,
    pub layer_commands: &'static [CommandId],
    pub brush_categories: Vec<BrushCategory>,
    pub brush_sizes: Vec<BrushSizePreset>,
    pub brush_size_tile: [f32; 2],
    pub brush_size: NumericControl,
    pub opacity: NumericControl,
    pub layer_opacity: NumericControl,
    pub rotation: NumericControl,
    pub navigator_commands: &'static [CommandId],
    /// Blend mode labels in code order, for hosts that show a flat list.
    pub layer_blends: Vec<std::sync::Arc<str>>,
}
pub fn ui_catalog() -> UiCatalog {
    ui_catalog_localized(&Localizer::shared(UiLanguage::English))
}
pub fn ui_catalog_localized(localization: &Localizer) -> UiCatalog {
    UiCatalog {
        native_copy: NativeCopy::new(localization),
        panel_metrics: PANEL_CONTROL_METRICS,
        tool_preview_metrics: TOOL_PREVIEW_METRICS,
        tool_action_groups: ToolActionGroupView::catalog(localization),
        tool_action_rows: ToolActionRowView::catalog(),
        profile_copy: color_feature_copy::ProfileCopy::new(localization),
        export_copy: color_feature_copy::ExportCopy::new(localization),
        document_color_copy: color_feature_copy::DocumentColorCopy::new(localization),
        proof_copy: color_feature_copy::ProofCopy::new(localization),
        document_delivery_copy: DocumentDeliveryCopy::new(localization),
        command_search_style: COMMAND_SEARCH_STYLE,
        canvas_bar_reappear_ms: CANVAS_BAR_REAPPEAR_MS,
        app_name: localization.language().app_name(),
        text_size_pt: UI_TEXT_PT,
        panel_expansion_ms: PANEL_EXPANSION_MS,
        panels: Panel::ALL
            .into_iter()
            .map(|id| PanelChoice {
                id,
                label: id.localized_label(localization),
                kind: id.kind(),
            })
            .collect(),
        new_document: session::new_document_spec(localization),
        document_spaces: layer_core::color::RgbSpace::ALL.map(|space| (space, space.name())).into(),
        layer_commands: &CommandId::LAYERS,
        tool_commands: &CommandId::TOOLS,
        brush_categories: tools::brush_categories_localized(localization).collect(),
        brush_sizes: brush_size_presets().collect(),
        brush_size_tile: BRUSH_SIZE_TILE,
        brush_size: NumericControl::brush_size(),
        opacity: NumericControl::percent(),
        layer_opacity: NumericControl::layer_opacity(),
        rotation: NumericControl::rotation(),
        navigator_commands: &NAVIGATOR_COMMANDS,
        layer_blends: layer_core::LayerBlend::ALL
            .iter()
            .map(|b| session::effects::blend_label(*b, localization))
            .collect(),
    }
}
pub use layer_core::FillAreas;

macro_rules! command_ids {
    ($($name:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum CommandId {
            $($name),*
        }
        impl CommandId {
            pub const ALL: [Self; [$(stringify!($name)),*].len()] = [$(Self::$name),*];
        }
    };
}
command_ids! {
    SearchCommands,
    PenPressure,
    PenTilt,
    DrawingBrush,
    Sculpt,
    SdrRendition,
    PreviewSdr,
    SoftProofSetup,
    SoftProof,
    GamutWarning,
    Histogram,
    Waveform,
    ImportImage,
    PasteImage,
    DocumentProperties,
    ImportReport,
    AssignProfile,
    ConvertColorSpace,
    ChangeBitDepth,
    RepairSourceProfile,
    RasterizeSource,
    RasterizeLayer,
    ConvertToObject,
    NewDocument,
    OpenDocument,
    SaveDocument,
    SaveDocumentAs,
    ExportDocument,
    ExportAgain,
    CloseDocument,
    Pen,
    Pencil,
    Brush,
    Eraser,
    Airbrush,
    Blend,
    Liquify,
    LiquifyReset,
    LiquifyAdjust,
    Lasso,
    Select,
    RectangleSelect,
    EllipseSelect,
    PolygonSelect,
    ColorSelect,
    SelectionBrush,
    TonalSelect,
    QuickMask,
    ReturnToArtwork,
    NewSelectionLayer,
    SaveSelectionLayer,
    Reselect,
    SelectionOutline,
    MaskOverlay,
    MaskOverlayProtected,
    ResetMaskColors,
    SwapMaskColors,
    FillSelectionMask,
    ClearSelectionMask,
    SelectionBrushPressure,
    SelectionSnap,
    SelectionNew,
    SelectionAdd,
    SelectionSubtract,
    SelectionIntersect,
    SelectionAntialias,
    SelectionConstrainAngles,
    SelectionFixedRatio,
    SelectionFixedSize,
    SelectionFromCenter,
    FigureSquare,
    CompleteSelection,
    CancelSelection,
    SelectionVisible,
    SelectionEditing,
    SelectionReference,
    Move,
    ScaleRotate,
    TransformAgain,
    TransformSnapping,
    ApplyTransform,
    CancelTransform,
    PlacementOriginalSize,
    Hand,
    Zoom,
    CenterZoomClicks,
    RotateView,
    Eyedropper,
    Gradient,
    Figure,
    Ruler,
    ShowRulers,
    SnapRulers,
    DeleteRuler,
    PauseRuler,
    CenterRuler,
    NewSymmetryRuler,
    NewPerspectiveRuler,
    AutoSelect,
    Fill,
    Undo,
    Redo,
    ClearLayer,
    FillSelection,
    FlatAllAreas,
    SelectAll,
    Deselect,
    InvertSelection,
    UndoWorkspace,
    RedoWorkspace,
    NewToolbar,
    ManageToolbars,
    CustomizeWorkspaceUi,
    FitCanvas,
    FitWidth,
    FillView,
    ZoomSelection,
    ResetRotation,
    KeepCanvasUpright,
    ResetView,
    PreviousView,
    SaveView,
    RestoreView,
    NextDrawing,
    PreviousDrawing,
    ZoomIn,
    ZoomOut,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
    ToggleTheme,
    Settings,
    EditBrush,
    BrushLibrary,
    NewBrushSet,
    ImportBrushes,
    ExportBrushSet,
    ResetBrush,
    AddLayer,
    NewVectorLayer,
    Text,
    Balloon,
    NewText,
    BendText,
    TextOnPath,
    FlipTextSide,
    ConvertToPointText,
    ConvertToTextBox,
    ConvertToPaths,
    DistortText,
    DeleteLayer,
    RaiseLayer,
    EditPoints,
    CorrectLine,
    JoinPaths,
    ClosePath,
    SplitPath,
    ReversePath,
    MakeCompoundPath,
    ReleaseCompoundPath,
    GroupObjects,
    UngroupObjects,
    SimplifyPaths,
    DuplicateVectorPaths,
    SmoothPoints,
    CornerPoints,
    FinishPath,
    CancelPath,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    SpaceEvenlyAcross,
    SpaceEvenlyDown,
    AlignToCanvas,
    LowerLayer,
    ResetLayout,
    PutBackBubbles,
    ZenMode,
    OneFingerDrag,
    Fullscreen,
    NewWindow,
    CloseWindow,
    KeyboardShortcuts,
    QuickMenus,
    About,
    Website,
    SourceCode,
    Drawings,
    Gallery,
    ShowCanvasActionBar,
    ShowToolSettingsBar,
    TransformFlipHorizontal,
    TransformFlipVertical,
    TransformRotateLeft,
    TransformRotateRight,
    ResetTransform,
    RemoveSelectionPoint,
    MaskSelection,
    TransformFree,
    TransformUniform,
    TransformDistort,
    TransformPerspective,
    TransformNearest,
    TransformBilinear,
    TransformBicubic,
    TransformWarp,
    WarpGridThree,
    WarpGridFour,
    WarpGridFive,
    WarpSplitVertical,
    WarpSplitHorizontal,
    WarpSplitCross,
    WarpSelectPoints,
    WarpResetGrid,

    UseReferenceBelow,
    ClearSelected,
    ClearOutside,
    CopySelectionToLayer,
    CutSelectionToLayer,
    ActualPixels,
    DiscardPaintEdits,
    LoadSelectionLayer,
    InvertSelectionLayer,
    InvertLayerMask,
    LayerMaskEnabled,
    ApplyLayerMask,
    EditLayerMask,
    EditLayerContent,
    LassoFill,
    EncloseFill,
    PaintUnfilled,
    FillAreasTransparent,
    FillAreasTransparentOrWhite,
    FillAreasAnyColour,
    FillConnected,
    FillEverywhere,
    SmoothRegionEdges,
    StopAtColors,
    CloseGapsAuto,
    CloseGapsOff,
    EdgesLineMiddle,
    EdgesExact,
    EdgesGrowShrink,
    CanvasSize,
    CropCanvasToSelection,
    GrowSelection,
    ShrinkSelection,
    FeatherSelection,
    BorderSelection,
    SmoothSelection,
    TransformSelectionOutline,
    Crop,
    CropRatioFree,
    CropRatioOriginal,
    CropRatioSquare,
    CropRatioFourFive,
    CropRatioTwoThree,
    CropRatioFiveSeven,
    CropRatioSixteenNine,
    CropSwapOrientation,
    CropOverlayThirds,
    CropOverlayGrid,
    CropOverlayDiagonal,
    CropOverlayGolden,
    CropCycleOverlay,
    CropStraighten,
    CropDeleteCroppedPixels,
    StraightenToGuide,
    ImageSize,
    RotateImageLeft,
    RotateImageRight,
    RotateImage180,
    FlipImageHorizontal,
    FlipImageVertical,
    Trim,
    RevealAll,
    CropFitContent,
    TransformLanczos,
    MoveLeaveCopy,
    ObjectAllLayers,
    Copy,
    Cut,
    CopyMerged,
    CopyPixels,
    PasteAsNewImage,
    PasteInPlace,
    PasteAtView,
    PasteAtCursor,
    PasteInto,
    MergeDown,
    MergeVisible,
    FlattenImage,
    StampVisible,
    MergeGroup,
    CloneSourceArm,
    Clone,
    CloneAligned,
    CloneFlipHorizontal,
    CloneFlipVertical,
    CloneResetOffset,
    ColorMixOklab,
    ColorMixLinear,
    ColorMixClassic,
    ColorMixPaint,
    TaperAuto,
    TaperOff,
    TaperFixed,
    TaperProportional,
    EraseTouchedPart,
    EraseWholePaths,
    EraseToIntersection,
    ScaleOutlineWidths,
    Heal,
    SpotHeal,
    BlendPerceptual,
    BlendLinear,
    NewDodgeBurnLayer,
    FrequencySeparation,
    EditLastStroke,
    RefineEdge,
    EdgeRefine,
    EdgeKeep,
    EdgeRemove,
    EdgeViewOriginal,
    EdgeViewOverlay,
    EdgeViewBelow,
    EdgeViewBlack,
    EdgeViewWhite,
    EdgeViewMask,
    EdgeRemoveFringe,
}
impl CommandId {
    pub fn available_on(self, platform: Platform) -> bool {
        match self {
            Self::Fullscreen => matches!(platform, Platform::Gtk | Platform::Mac | Platform::Windows) || platform.web(),
            Self::NewWindow | Self::CloseWindow => platform.native_windows(),
            Self::OneFingerDrag => platform.touch_gestures(),
            Self::KeepCanvasUpright => platform.touch_primary() || platform.web() || platform == Platform::Windows,
            _ => true,
        }
    }
    /// Polygon construction spans several contacts; these follow it live.
    pub fn follows_construction(self) -> bool {
        matches!(self, Self::CompleteSelection | Self::CancelSelection | Self::RemoveSelectionPoint | Self::FinishPath | Self::CancelPath)
    }
    pub fn follows_navigation(self) -> bool {
        matches!(
            self,
            Self::FitCanvas
                | Self::FitWidth
                | Self::FillView
                | Self::ActualPixels
                | Self::RotateLeft
                | Self::RotateRight
                | Self::ResetRotation
                | Self::ResetView
                | Self::FlipHorizontal
                | Self::FlipVertical
                | Self::SaveView
                | Self::ZoomSelection
                | Self::PreviousView
                | Self::RestoreView
                | Self::ZoomIn
                | Self::ZoomOut
        )
    }
    /// Retained on/off commands can be presented as checkable menu items.
    pub fn is_toggle(self) -> bool {
        matches!(
            self,
            Self::FillConnected | Self::FillEverywhere | Self::SmoothRegionEdges | Self::StopAtColors | Self::CloseGapsAuto | Self::CloseGapsOff | Self::EdgesLineMiddle | Self::EdgesExact | Self::EdgesGrowShrink | Self::CenterZoomClicks | Self::QuickMask | Self::SelectionOutline | Self::MaskOverlay | Self::MaskOverlayProtected | Self::SelectionBrushPressure | Self::SelectionSnap | Self::SelectionNew | Self::SelectionAdd | Self::SelectionSubtract | Self::SelectionIntersect | Self::SelectionAntialias | Self::SelectionConstrainAngles
                | Self::SelectionFixedRatio | Self::SelectionFixedSize | Self::SelectionFromCenter | Self::FigureSquare
                | Self::SelectionVisible | Self::SelectionEditing | Self::SelectionReference
                | Self::CropRatioFree | Self::CropRatioOriginal | Self::CropRatioSquare | Self::CropRatioFourFive
                | Self::CropRatioTwoThree | Self::CropRatioFiveSeven | Self::CropRatioSixteenNine
                | Self::CropOverlayThirds | Self::CropOverlayGrid | Self::CropOverlayDiagonal | Self::CropOverlayGolden
                | Self::CropStraighten | Self::CropDeleteCroppedPixels
                | Self::EdgeRefine | Self::EdgeKeep | Self::EdgeRemove | Self::EdgeRemoveFringe
                | Self::EdgeViewOriginal | Self::EdgeViewOverlay | Self::EdgeViewBelow | Self::EdgeViewBlack | Self::EdgeViewWhite | Self::EdgeViewMask
                | Self::TransformSnapping | Self::AlignToCanvas | Self::TransformFree | Self::TransformUniform | Self::TransformDistort | Self::TransformPerspective
                | Self::TransformNearest | Self::TransformBilinear | Self::TransformBicubic | Self::TransformLanczos
                | Self::ColorMixOklab | Self::ColorMixLinear | Self::ColorMixClassic | Self::ColorMixPaint
                | Self::TaperAuto | Self::TaperOff | Self::TaperFixed | Self::TaperProportional
                | Self::EraseTouchedPart | Self::EraseWholePaths | Self::EraseToIntersection | Self::ScaleOutlineWidths
                | Self::SmoothPoints | Self::CornerPoints
                | Self::TransformWarp | Self::WarpGridThree | Self::WarpGridFour | Self::WarpGridFive
                | Self::WarpSplitVertical | Self::WarpSplitHorizontal | Self::WarpSplitCross | Self::WarpSelectPoints
                | Self::ZenMode
                | Self::ShowCanvasActionBar
                | Self::ShowToolSettingsBar
                | Self::KeepCanvasUpright
                | Self::Fullscreen
                | Self::ToggleTheme
                | Self::FlipHorizontal
                | Self::FlipVertical
                | Self::ShowRulers
                | Self::SnapRulers
                | Self::PauseRuler
                | Self::EditLastStroke
                | Self::LayerMaskEnabled
                | Self::MoveLeaveCopy
                | Self::ObjectAllLayers
                | Self::BlendPerceptual
                | Self::BlendLinear
                | Self::PreviewSdr
                | Self::SoftProof
                | Self::GamutWarning
                | Self::CloneSourceArm
                | Self::CloneAligned
                | Self::CloneFlipHorizontal
                | Self::CloneFlipVertical
        )
    }
    pub fn icon(self) -> Option<&'static str> {
        Some(match self {
            Self::SearchCommands => "search",
            Self::PenPressure | Self::PenTilt => "pen",
            Self::DrawingBrush => "drawing-tools",
            Self::Sculpt => "sculpt",
            Self::SdrRendition | Self::PreviewSdr | Self::SoftProofSetup | Self::SoftProof | Self::GamutWarning => "image",
            Self::Histogram => "stats",
            Self::Waveform => "waveform",
            Self::ImportImage | Self::RasterizeSource | Self::RasterizeLayer | Self::ConvertToObject => "image",
            Self::AssignProfile | Self::ConvertColorSpace | Self::ChangeBitDepth | Self::DocumentProperties | Self::ImportReport | Self::RepairSourceProfile => "info",
            Self::NewDocument => "new-document",
            Self::OpenDocument => "open-document",
            Self::SaveDocument => "save-document",
            Self::SaveDocumentAs => "save-as",
            Self::ExportDocument | Self::ExportAgain => "export-document",
            Self::CloseDocument => "close-document",
            Self::Pen => "pen",
            Self::Pencil => "pencil",
            Self::Brush => "brush",
            Self::Eraser => "eraser",
            Self::Airbrush => "airbrush",
            Self::Blend => "blend",
            Self::Liquify => "liquify",
            Self::LiquifyReset => "reset",
            Self::LiquifyAdjust => "opacity",
            Self::Lasso => "lasso",
            Self::Select => "select",
            Self::RectangleSelect => "rectangle-select",
            Self::EllipseSelect => "ellipse-select",
            Self::PolygonSelect => "polygon-select",
            Self::ColorSelect => "color-select",
            Self::SelectionBrush => "selection-brush",
            Self::TonalSelect => "tonal-select",
            Self::QuickMask => "mask",
            Self::ReturnToArtwork => "brush",
            Self::NewSelectionLayer => "add-layer",
            Self::SaveSelectionLayer => "save-document",
            Self::Reselect => "select-all",
            Self::SelectionOutline => "select",
            Self::MaskOverlay => "eye",
            Self::MaskOverlayProtected => "mask",
            Self::ResetMaskColors => "color",
            Self::SwapMaskColors => "swap",
            Self::FillSelectionMask => "fill-selection",
            Self::ClearSelectionMask => "clear-selection",

            Self::SelectionBrushPressure => "pen",
            Self::SelectionSnap => "ruler-snap",
            Self::SelectionNew => "selection-new",
            Self::SelectionAdd => "selection-add",
            Self::SelectionSubtract => "selection-subtract",
            Self::SelectionIntersect => "selection-intersect",
            Self::SelectionAntialias => "select",
            Self::SelectionConstrainAngles => "ruler",
            Self::SelectionFixedRatio => "rectangle-select",
            Self::SelectionFixedSize => "rectangle-select",
            Self::SelectionFromCenter => "select",
            Self::FigureSquare => "aspect-ratio",
            Self::CompleteSelection => "check",
            Self::CancelSelection => "close",
            Self::CloneSourceArm => "cursor-sight",
            Self::Clone => "clone",
            Self::Heal => "heal",
            Self::SpotHeal => "spot-heal",
            Self::CloneAligned => "link",
            Self::CloneFlipHorizontal => "flip-horizontal",
            Self::CloneFlipVertical => "flip-vertical",
            Self::CloneResetOffset => "reset",
            Self::SelectionVisible => "eye",
            Self::SelectionEditing => "layers",
            Self::SelectionReference => "reference",

            Self::Move => "move-layer",
            Self::EditPoints => "edit-points",
            Self::CorrectLine => "correct-line",
            Self::Text | Self::NewText => "text",
            Self::Balloon => "balloon",
            Self::BendText => "text-bend",
            Self::TextOnPath => "text-path",
            Self::FlipTextSide => "text-flip-side",
            Self::ConvertToPointText => "text-to-point",
            Self::ConvertToTextBox => "text-to-box",
            Self::ConvertToPaths => "text-to-paths",
            Self::DistortText => "distort",
            Self::JoinPaths => "join-paths",
            Self::ClosePath => "close-path",
            Self::SplitPath => "split-path",
            Self::ReversePath => "reverse-path",
            Self::MakeCompoundPath => "make-compound-path",
            Self::ReleaseCompoundPath => "release-compound-path",
            Self::GroupObjects => "folder",
            Self::UngroupObjects => "folder-open",
            Self::SimplifyPaths => "simplify-paths",
            Self::DuplicateVectorPaths => "copy",
            Self::SmoothPoints => "smooth-points",
            Self::CornerPoints => "corner-points",
            Self::ScaleRotate | Self::TransformAgain => "transform",
            Self::TransformSnapping => "ruler-snap",
            Self::ApplyTransform => "check",
            Self::CancelTransform => "close",
            Self::PlacementOriginalSize => "actual-pixels",
            Self::Hand => "hand",
            Self::PreviousDrawing => "new-window",
            Self::NextDrawing => "new-window",
            Self::RestoreView => "fit",
            Self::SaveView => "fit",
            Self::PreviousView => "undo",
            Self::ResetView => "fit",
            Self::ResetRotation | Self::KeepCanvasUpright => "rotate-left",
            Self::ZoomSelection => "search",
            Self::FillView => "fit",
            Self::FitWidth => "fit",
            Self::RotateView => "rotate-right",
            Self::Zoom => "search",
            Self::CenterZoomClicks | Self::ScaleOutlineWidths => return None,
            Self::EraseTouchedPart => "erase-touched-part",
            Self::EraseWholePaths => "erase-whole-path",
            Self::EraseToIntersection => "erase-to-intersection",
            Self::Eyedropper => "eyedropper",
            Self::Gradient => "gradient",
            Self::Figure => "figure",
            Self::Ruler | Self::ShowRulers => "ruler",
            Self::SnapRulers => "ruler-snap",
            Self::DeleteRuler => "delete",
            Self::PauseRuler => "pause",
            Self::CenterRuler => "cursor-sight",
            Self::NewSymmetryRuler => "ruler-symmetry",
            Self::NewPerspectiveRuler => "ruler-perspective",
            Self::AutoSelect => "auto-select",
            Self::Fill => "fill",
            Self::Undo | Self::UndoWorkspace => "undo",
            Self::Redo | Self::RedoWorkspace => "redo",
            Self::ClearLayer => "clear",
            Self::FillSelection | Self::FlatAllAreas => "fill-selection",
            Self::SelectAll => "select-all",
            Self::Deselect => "deselect",
            Self::InvertSelection => "invert-selection",
            Self::NewToolbar => "new-toolbar",
            Self::ManageToolbars | Self::CustomizeWorkspaceUi => "toolbar",
            Self::FitCanvas => "fit",
            Self::ZoomIn => "plus",
            Self::ZoomOut => "minus",
            Self::RotateLeft => "rotate-left",
            Self::RotateRight => "rotate-right",
            Self::FlipHorizontal => "flip-horizontal",
            Self::FlipVertical => "flip-vertical",
            Self::ZenMode => ZenIcon::LookingUp.icon(),
            Self::OneFingerDrag => "finger-draw",
            Self::Fullscreen => "fullscreen-enter",
            Self::Settings => "settings",
            Self::EditBrush => "settings",
            Self::BrushLibrary => "paint",
            Self::NewBrushSet => "plus",
            Self::ImportBrushes => "open-document",
            Self::ExportBrushSet => "export-document",
            Self::ResetBrush => "reset",
            Self::ToggleTheme => "appearance",
            Self::AddLayer => "add-layer",
            Self::NewVectorLayer => "add-vector-layer",
            Self::DeleteLayer => "delete",
            Self::RaiseLayer | Self::BringForward => "up",
            Self::BringToFront => "bring-to-front",
            Self::FinishPath => "check",
            Self::CancelPath => "close",
            Self::SendBackward => "down",
            Self::SendToBack => "send-to-back",
            Self::AlignLeft => "align-left",
            Self::AlignCenter => "align-center",
            Self::AlignRight => "align-right",
            Self::AlignTop => "align-top",
            Self::AlignMiddle => "align-middle",
            Self::AlignBottom => "align-bottom",
            Self::SpaceEvenlyAcross => "space-across",
            Self::SpaceEvenlyDown => "space-down",
            Self::AlignToCanvas => "align-canvas",
            Self::LowerLayer => "down",
            Self::ResetLayout => "reset-layout",
            Self::PutBackBubbles => "toolbar",
            Self::NewWindow | Self::Drawings => "new-window",
            Self::Gallery => "gallery",
            Self::CloseWindow => "close",
            Self::ShowCanvasActionBar | Self::ShowToolSettingsBar => "toolbar",
            Self::TransformFlipHorizontal => "flip-horizontal",
            Self::TransformFlipVertical => "flip-vertical",
            Self::TransformRotateLeft => "rotate-left",
            Self::TransformRotateRight => "rotate-right",
            Self::ResetTransform => "reset",
            Self::RemoveSelectionPoint => "back",
            Self::MaskSelection => "mask",
            Self::TransformFree => "scale",
            Self::TransformUniform => "link",
            Self::TransformDistort => "distort",
            Self::TransformPerspective => "perspective",
            Self::TransformNearest => "mosaic",
            Self::TransformBilinear => "blur",
            Self::TransformBicubic => "sharpen",
            Self::TransformWarp | Self::WarpGridThree | Self::WarpGridFour | Self::WarpGridFive
            | Self::WarpSplitVertical | Self::WarpSplitHorizontal | Self::WarpSplitCross | Self::WarpResetGrid => "warp",
            Self::WarpSelectPoints => "edit-points",
            Self::KeyboardShortcuts => "keyboard",
            Self::QuickMenus => "toolbar",
            Self::About => "info",
            Self::Website => "website",
            Self::SourceCode => "source-code",
            Self::UseReferenceBelow => "reference",
            Self::ClearSelected => "clear-selection",
            Self::ClearOutside => "clear-outside",
            Self::CopySelectionToLayer => "copy-to-layer",
            Self::CutSelectionToLayer => "cut-to-layer",
            Self::ActualPixels => "actual-pixels",
            Self::DiscardPaintEdits => "reset",
            Self::LoadSelectionLayer => "selection-load",
            Self::InvertSelectionLayer | Self::InvertLayerMask => "invert-selection",
            Self::LayerMaskEnabled => "eye",
            Self::ApplyLayerMask | Self::EditLayerMask => "mask",
            Self::EditLayerContent => "brush",
            Self::LassoFill | Self::EncloseFill => "lasso-fill",
            Self::PaintUnfilled => "selection-brush",
            Self::FillAreasTransparent => "transparent",
            Self::FillAreasTransparentOrWhite => "black_white",
            Self::FillAreasAnyColour => "colors",
            Self::FillConnected | Self::FillEverywhere => "fill",
            Self::StopAtColors => "alpha-lock",
            Self::CloseGapsAuto => "close-gap",
            Self::CloseGapsOff => "none",
            Self::EdgesLineMiddle => "edge-width",
            Self::EdgesExact => "edge-keeping",
            Self::EdgesGrowShrink => "expand",
            Self::SmoothRegionEdges => "edge-smooth",
            Self::CanvasSize => "canvas-size",
            Self::CropCanvasToSelection | Self::Crop => "crop",
            Self::GrowSelection => "selection-grow",
            Self::ShrinkSelection => "selection-shrink",
            Self::FeatherSelection => "feather",
            Self::BorderSelection => "selection-border",
            Self::SmoothSelection => "edge-smooth",
            Self::TransformSelectionOutline => "transform-outline",
            Self::CropRatioFree
            | Self::CropRatioOriginal
            | Self::CropRatioSquare
            | Self::CropRatioFourFive
            | Self::CropRatioTwoThree
            | Self::CropRatioFiveSeven
            | Self::CropRatioSixteenNine => "aspect-ratio",
            Self::CropSwapOrientation => "swap-orientation",
            Self::CropOverlayThirds
            | Self::CropOverlayGrid
            | Self::CropOverlayDiagonal
            | Self::CropOverlayGolden
            | Self::CropCycleOverlay => "crop-guides",
            Self::CropStraighten | Self::StraightenToGuide => "straighten",
            Self::CropDeleteCroppedPixels => "crop-delete",
            Self::ImageSize => "image-size",
            Self::RotateImageLeft => "image-rotate-left",
            Self::RotateImageRight => "image-rotate-right",
            Self::RotateImage180 => "image-rotate-180",
            Self::FlipImageHorizontal => "image-flip-horizontal",
            Self::FlipImageVertical => "image-flip-vertical",
            Self::Trim => "trim",
            Self::RevealAll => "reveal-all",
            Self::CropFitContent => "fit-content",
            Self::TransformLanczos => "lanczos",
            Self::MoveLeaveCopy => "leave-copy",
            Self::ObjectAllLayers => "layers",
            Self::Copy => "copy",
            Self::Cut => "cut",
            Self::CopyMerged => "copy-merged",
            Self::CopyPixels => "copy",
            Self::PasteImage => "paste",
            Self::PasteAsNewImage => "new-document",
            Self::PasteInPlace | Self::PasteAtView | Self::PasteAtCursor => "paste-in-place",
            Self::PasteInto => "paste-into",
            Self::MergeDown => "merge-down",
            Self::MergeVisible => "merge-visible",
            Self::FlattenImage => "flatten",
            Self::StampVisible => "stamp-visible",
            Self::MergeGroup => "merge-group",
            Self::ColorMixOklab => "color-mix-oklab",
            Self::ColorMixLinear => "color-mix-linear",
            Self::ColorMixClassic => "color-mix-classic",
            Self::ColorMixPaint => "color-mix-paint",
            Self::TaperAuto => "taper-auto",
            Self::TaperOff => "none",
            Self::TaperFixed => "taper-fixed",
            Self::TaperProportional => "taper-proportional",
            Self::BlendPerceptual | Self::BlendLinear => "blend",
            Self::NewDodgeBurnLayer => "dodge-burn",
            Self::FrequencySeparation => "frequency-separation",
            Self::EditLastStroke => "brush-stroke",
            Self::RefineEdge => "refine-edge",
            Self::EdgeRefine => "selection-brush",
            Self::EdgeKeep => "selection-add",
            Self::EdgeRemove => "selection-subtract",
            Self::EdgeViewOriginal => "image",
            Self::EdgeViewOverlay => "over-paint",
            Self::EdgeViewBelow => "layers",
            Self::EdgeViewBlack | Self::EdgeViewWhite => "rectangle",
            Self::EdgeViewMask => "mask",
            Self::EdgeRemoveFringe => "edge-keeping",
        })
    }
    pub const TOOLS: [Self; 39] = [
        Self::SelectionBrush,
        Self::TonalSelect,
        Self::DrawingBrush,
        Self::Sculpt,
        Self::Pen,
        Self::Pencil,
        Self::Brush,
        Self::Eraser,
        Self::Airbrush,
        Self::Blend,
        Self::Liquify,
        Self::Clone,
        Self::Heal,
        Self::SpotHeal,
        Self::Lasso,
        Self::LassoFill,
        Self::EncloseFill,
        Self::PaintUnfilled,
        Self::Select,
        Self::RectangleSelect,
        Self::EllipseSelect,
        Self::PolygonSelect,
        Self::ColorSelect,
        Self::Move,
        Self::ScaleRotate,
        Self::EditPoints,
        Self::CorrectLine,
        Self::Crop,
        Self::Hand,
        Self::Zoom,
        Self::RotateView,
        Self::Eyedropper,
        Self::Gradient,
        Self::Figure,
        Self::Text,
        Self::Balloon,
        Self::Ruler,
        Self::AutoSelect,
        Self::Fill,
    ];
    pub const LAYERS: [Self; 6] = [
        Self::AddLayer,
        Self::NewVectorLayer,
        Self::NewText,
        Self::DeleteLayer,
        Self::RaiseLayer,
        Self::LowerLayer,
    ];
    pub fn message_id(self) -> MessageId {
        match self {
            Self::SearchCommands => MessageId::COMMAND_SEARCH_COMMANDS,
            Self::PenPressure => MessageId::COMMAND_PEN_PRESSURE,
            Self::PenTilt => MessageId::COMMAND_PEN_TILT,
            Self::DrawingBrush => MessageId::COMMAND_DRAWING_BRUSH,
            Self::Sculpt => MessageId::COMMAND_SCULPT,
            Self::SdrRendition => MessageId::COMMAND_SDR_RENDITION,
            Self::PreviewSdr => MessageId::COMMAND_PREVIEW_SDR,
            Self::SoftProofSetup => MessageId::COMMAND_SOFT_PROOF_SETUP,
            Self::SoftProof => MessageId::COMMAND_SOFT_PROOF,
            Self::GamutWarning => MessageId::COMMAND_GAMUT_WARNING,
            Self::Histogram => MessageId::COMMAND_HISTOGRAM,
            Self::Waveform => MessageId::COMMAND_WAVEFORM,
            Self::ImportImage => MessageId::COMMAND_IMPORT_IMAGE,
            Self::PasteImage => MessageId::COMMAND_PASTE_IMAGE,
            Self::DocumentProperties => MessageId::COMMAND_DOCUMENT_PROPERTIES,
            Self::ImportReport => MessageId::COMMAND_IMPORT_REPORT,
            Self::AssignProfile => MessageId::COMMAND_ASSIGN_PROFILE,
            Self::ConvertColorSpace => MessageId::COMMAND_CONVERT_COLOR_SPACE,
            Self::ChangeBitDepth => MessageId::COMMAND_CHANGE_BIT_DEPTH,
            Self::RepairSourceProfile => MessageId::COMMAND_REPAIR_SOURCE_PROFILE,
            Self::RasterizeSource => MessageId::COMMAND_RASTERIZE_SOURCE,
            Self::RasterizeLayer => MessageId::COMMAND_RASTERIZE_LAYER,
            Self::ConvertToObject => MessageId::COMMAND_CONVERT_TO_OBJECT,
            Self::NewDocument => MessageId::COMMAND_NEW_DOCUMENT,
            Self::OpenDocument => MessageId::COMMAND_OPEN_DOCUMENT,
            Self::SaveDocument => MessageId::COMMAND_SAVE_DOCUMENT,
            Self::SaveDocumentAs => MessageId::COMMAND_SAVE_DOCUMENT_AS,
            Self::ExportDocument => MessageId::COMMAND_EXPORT_DOCUMENT,
            Self::ExportAgain => MessageId::COMMAND_EXPORT_AGAIN,
            Self::CloseDocument => MessageId::COMMAND_CLOSE_DOCUMENT,
            Self::Pen => MessageId::COMMAND_PEN,
            Self::Pencil => MessageId::COMMAND_PENCIL,
            Self::Brush => MessageId::COMMAND_BRUSH,
            Self::Eraser => MessageId::COMMAND_ERASER,
            Self::Airbrush => MessageId::COMMAND_AIRBRUSH,
            Self::Blend => MessageId::COMMAND_BLEND,
            Self::Liquify => MessageId::COMMAND_LIQUIFY,
            Self::LiquifyReset => MessageId::COMMAND_LIQUIFY_RESET,
            Self::LiquifyAdjust => MessageId::COMMAND_LIQUIFY_ADJUST,
            Self::Lasso => MessageId::COMMAND_LASSO,
            Self::Select => MessageId::COMMAND_SELECT,
            Self::RectangleSelect => MessageId::COMMAND_RECTANGLE_SELECT,
            Self::EllipseSelect => MessageId::COMMAND_ELLIPSE_SELECT,
            Self::PolygonSelect => MessageId::COMMAND_POLYGON_SELECT,
            Self::ColorSelect => MessageId::COMMAND_COLOR_SELECT,
            Self::SelectionBrush => MessageId::COMMAND_SELECTION_BRUSH,
            Self::TonalSelect => MessageId::COMMAND_TONAL_SELECT,
            Self::QuickMask => MessageId::COMMAND_QUICK_MASK,
            Self::ReturnToArtwork => MessageId::COMMAND_RETURN_TO_ARTWORK,
            Self::NewSelectionLayer => MessageId::COMMAND_NEW_SELECTION_LAYER,
            Self::SaveSelectionLayer => MessageId::COMMAND_SAVE_SELECTION_LAYER,
            Self::Reselect => MessageId::COMMAND_RESELECT,
            Self::SelectionOutline => MessageId::COMMAND_SELECTION_OUTLINE,
            Self::MaskOverlay => MessageId::COMMAND_MASK_OVERLAY,
            Self::MaskOverlayProtected => MessageId::COMMAND_MASK_OVERLAY_PROTECTED,
            Self::ResetMaskColors => MessageId::COMMAND_RESET_MASK_COLORS,
            Self::SwapMaskColors => MessageId::COMMAND_SWAP_MASK_COLORS,
            Self::FillSelectionMask => MessageId::COMMAND_FILL_SELECTION_MASK,
            Self::ClearSelectionMask => MessageId::COMMAND_CLEAR_SELECTION_MASK,
            Self::SelectionBrushPressure => MessageId::COMMAND_SELECTION_BRUSH_PRESSURE,
            Self::SelectionSnap => MessageId::COMMAND_SELECTION_SNAP,
            Self::SelectionNew => MessageId::COMMAND_SELECTION_NEW,
            Self::SelectionAdd => MessageId::COMMAND_SELECTION_ADD,
            Self::SelectionSubtract => MessageId::COMMAND_SELECTION_SUBTRACT,
            Self::SelectionIntersect => MessageId::COMMAND_SELECTION_INTERSECT,
            Self::SelectionAntialias => MessageId::COMMAND_SELECTION_ANTIALIAS,
            Self::SelectionConstrainAngles => MessageId::COMMAND_SELECTION_CONSTRAIN_ANGLES,
            Self::SelectionFixedRatio => MessageId::COMMAND_SELECTION_FIXED_RATIO,
            Self::SelectionFixedSize => MessageId::COMMAND_SELECTION_FIXED_SIZE,
            Self::SelectionFromCenter => MessageId::COMMAND_SELECTION_FROM_CENTER,
            Self::FigureSquare => MessageId::COMMAND_FIGURE_SQUARE,
            Self::CompleteSelection => MessageId::COMMAND_COMPLETE_SELECTION,
            Self::CancelSelection => MessageId::COMMAND_CANCEL_SELECTION,
            Self::CloneSourceArm => MessageId::COMMAND_CLONE_SOURCE_ARM,
            Self::Clone => MessageId::COMMAND_CLONE,
            Self::Heal => MessageId::COMMAND_HEAL,
            Self::SpotHeal => MessageId::COMMAND_SPOT_HEAL,
            Self::CloneAligned => MessageId::COMMAND_CLONE_ALIGNED,
            Self::CloneFlipHorizontal => MessageId::COMMAND_CLONE_FLIP_HORIZONTAL,
            Self::CloneFlipVertical => MessageId::COMMAND_CLONE_FLIP_VERTICAL,
            Self::CloneResetOffset => MessageId::COMMAND_CLONE_RESET_OFFSET,
            Self::SelectionVisible => MessageId::COMMAND_SELECTION_VISIBLE,
            Self::SelectionEditing => MessageId::COMMAND_SELECTION_EDITING,
            Self::SelectionReference => MessageId::COMMAND_SELECTION_REFERENCE,
            Self::Move => MessageId::TOOL_OPERATION_MOVE,
            Self::EditPoints => MessageId::COMMAND_EDIT_POINTS,
            Self::CorrectLine => MessageId::COMMAND_CORRECT_LINE,
            Self::Text => MessageId::COMMAND_TEXT,
            Self::Balloon => MessageId::COMMAND_BALLOON,
            Self::NewText => MessageId::COMMAND_NEW_TEXT,
            Self::BendText => MessageId::COMMAND_BEND_TEXT,
            Self::TextOnPath => MessageId::COMMAND_TEXT_ON_PATH,
            Self::FlipTextSide => MessageId::COMMAND_FLIP_TEXT_SIDE,
            Self::ConvertToPointText => MessageId::COMMAND_CONVERT_TO_POINT_TEXT,
            Self::ConvertToTextBox => MessageId::COMMAND_CONVERT_TO_TEXT_BOX,
            Self::ConvertToPaths => MessageId::COMMAND_CONVERT_TO_PATHS,
            Self::DistortText => MessageId::COMMAND_DISTORT_TEXT,
            Self::JoinPaths => MessageId::COMMAND_JOIN_PATHS,
            Self::ClosePath => MessageId::COMMAND_CLOSE_PATH,
            Self::SplitPath => MessageId::COMMAND_SPLIT_PATH,
            Self::ReversePath => MessageId::COMMAND_REVERSE_PATH,
            Self::MakeCompoundPath => MessageId::COMMAND_MAKE_COMPOUND_PATH,
            Self::ReleaseCompoundPath => MessageId::COMMAND_RELEASE_COMPOUND_PATH,
            Self::GroupObjects => MessageId::COMMAND_GROUP_OBJECTS,
            Self::UngroupObjects => MessageId::RESOURCES_LAYER_MENU_UNGROUP,
            Self::SimplifyPaths => MessageId::COMMAND_SIMPLIFY_PATHS,
            Self::DuplicateVectorPaths => MessageId::COMMAND_DUPLICATE_VECTOR_PATHS,
            Self::SmoothPoints => MessageId::COMMAND_SMOOTH_POINTS,
            Self::CornerPoints => MessageId::COMMAND_CORNER_POINTS,
            Self::ScaleRotate => MessageId::COMMAND_SCALE_ROTATE,
            Self::TransformAgain => MessageId::COMMAND_TRANSFORM_AGAIN,
            Self::TransformSnapping => MessageId::COMMAND_TRANSFORM_SNAPPING,
            Self::ApplyTransform => MessageId::COMMAND_APPLY_TRANSFORM,
            Self::CancelTransform => MessageId::COMMAND_CANCEL_TRANSFORM,
            Self::PlacementOriginalSize => MessageId::COMMAND_PLACEMENT_ORIGINAL_SIZE,
            Self::Hand => MessageId::COMMAND_HAND,
            Self::PreviousDrawing => MessageId::COMMAND_PREVIOUS_DRAWING,
            Self::NextDrawing => MessageId::COMMAND_NEXT_DRAWING,
            Self::RestoreView => MessageId::COMMAND_RESTORE_VIEW,
            Self::SaveView => MessageId::COMMAND_SAVE_VIEW,
            Self::PreviousView => MessageId::COMMAND_PREVIOUS_VIEW,
            Self::ResetView => MessageId::COMMAND_RESET_VIEW,
            Self::ResetRotation => MessageId::COMMAND_RESET_ROTATION,
            Self::KeepCanvasUpright => MessageId::COMMAND_KEEP_CANVAS_UPRIGHT,
            Self::ZoomSelection => MessageId::COMMAND_ZOOM_SELECTION,
            Self::FillView => MessageId::COMMAND_FILL_VIEW,
            Self::FitWidth => MessageId::COMMAND_FIT_WIDTH,
            Self::RotateView => MessageId::COMMAND_ROTATE_VIEW,
            Self::Zoom => MessageId::COMMAND_ZOOM,
            Self::CenterZoomClicks => MessageId::COMMAND_CENTER_ZOOM_CLICKS,
            Self::Eyedropper => MessageId::COMMAND_EYEDROPPER,
            Self::Gradient => MessageId::COMMAND_GRADIENT,
            Self::Figure => MessageId::COMMAND_FIGURE,
            Self::Ruler => MessageId::COMMAND_RULER,
            Self::ShowRulers => MessageId::COMMAND_SHOW_RULERS,
            Self::SnapRulers => MessageId::COMMAND_SNAP_RULERS,
            Self::DeleteRuler => MessageId::COMMAND_DELETE_RULER,
            Self::PauseRuler => MessageId::COMMAND_PAUSE_RULER,
            Self::CenterRuler => MessageId::COMMAND_CENTER_RULER,
            Self::NewSymmetryRuler => MessageId::COMMAND_NEW_SYMMETRY_RULER,
            Self::NewPerspectiveRuler => MessageId::COMMAND_NEW_PERSPECTIVE_RULER,
            Self::AutoSelect => MessageId::COMMAND_AUTO_SELECT,
            Self::Fill => MessageId::COMMAND_FILL,
            Self::Undo => MessageId::COMMAND_UNDO,
            Self::Redo => MessageId::COMMAND_REDO,
            Self::ClearLayer => MessageId::COMMAND_CLEAR_LAYER,
            Self::FillSelection => MessageId::COMMAND_FILL_SELECTION,
            Self::FlatAllAreas => MessageId::COMMAND_FLAT_ALL_AREAS,
            Self::SelectAll => MessageId::COMMAND_SELECT_ALL,
            Self::Deselect => MessageId::COMMAND_DESELECT,
            Self::InvertSelection => MessageId::COMMAND_INVERT_SELECTION,
            Self::UndoWorkspace => MessageId::COMMAND_UNDO_WORKSPACE,
            Self::RedoWorkspace => MessageId::COMMAND_REDO_WORKSPACE,
            Self::NewToolbar => MessageId::COMMAND_NEW_TOOLBAR,
            Self::ManageToolbars => MessageId::COMMAND_MANAGE_TOOLBARS,
            Self::CustomizeWorkspaceUi => MessageId::COMMAND_CUSTOMIZE_WORKSPACE_UI,
            Self::FitCanvas => MessageId::COMMAND_FIT_CANVAS,
            Self::ZoomIn => MessageId::COMMAND_ZOOM_IN,
            Self::ZoomOut => MessageId::COMMAND_ZOOM_OUT,
            Self::RotateLeft => MessageId::COMMAND_ROTATE_LEFT,
            Self::RotateRight => MessageId::COMMAND_ROTATE_RIGHT,
            Self::FlipHorizontal => MessageId::COMMAND_FLIP_HORIZONTAL,
            Self::FlipVertical => MessageId::COMMAND_FLIP_VERTICAL,
            Self::Settings => MessageId::COMMAND_SETTINGS,
            Self::EditBrush => MessageId::COMMAND_EDIT_BRUSH,
            Self::BrushLibrary => MessageId::COMMAND_BRUSH_LIBRARY,
            Self::NewBrushSet => MessageId::COMMAND_NEW_BRUSH_SET,
            Self::ImportBrushes => MessageId::COMMAND_IMPORT_BRUSHES,
            Self::ExportBrushSet => MessageId::COMMAND_EXPORT_BRUSH_SET,
            Self::ResetBrush => MessageId::COMMAND_RESET_BRUSH,
            Self::ToggleTheme => MessageId::COMMAND_TOGGLE_THEME,
            Self::AddLayer => MessageId::COMMAND_ADD_LAYER,
            Self::NewVectorLayer => MessageId::COMMAND_NEW_VECTOR_LAYER,
            Self::DeleteLayer => MessageId::COMMAND_DELETE_LAYER,
            Self::RaiseLayer => MessageId::COMMAND_RAISE_LAYER,
            Self::BringToFront => MessageId::COMMAND_BRING_TO_FRONT,
            Self::FinishPath => MessageId::COMMAND_FINISH_PATH,
            Self::CancelPath => MessageId::COMMAND_CANCEL_PATH,
            Self::BringForward => MessageId::COMMAND_BRING_FORWARD,
            Self::SendBackward => MessageId::COMMAND_SEND_BACKWARD,
            Self::SendToBack => MessageId::COMMAND_SEND_TO_BACK,
            Self::AlignLeft => MessageId::COMMAND_ALIGN_LEFT,
            Self::AlignCenter => MessageId::COMMAND_ALIGN_CENTER,
            Self::AlignRight => MessageId::COMMAND_ALIGN_RIGHT,
            Self::AlignTop => MessageId::COMMAND_ALIGN_TOP,
            Self::AlignMiddle => MessageId::COMMAND_ALIGN_MIDDLE,
            Self::AlignBottom => MessageId::COMMAND_ALIGN_BOTTOM,
            Self::SpaceEvenlyAcross => MessageId::COMMAND_SPACE_EVENLY_ACROSS,
            Self::SpaceEvenlyDown => MessageId::COMMAND_SPACE_EVENLY_DOWN,
            Self::AlignToCanvas => MessageId::COMMAND_ALIGN_TO_CANVAS,
            Self::LowerLayer => MessageId::COMMAND_LOWER_LAYER,
            Self::ResetLayout => MessageId::COMMAND_RESET_LAYOUT,
            Self::PutBackBubbles => MessageId::COMMAND_PUT_BACK_BUBBLES,
            Self::ZenMode => MessageId::COMMAND_ZEN_MODE,
            Self::OneFingerDrag => MessageId::SETTINGS_FINGER_TOOL,
            Self::Fullscreen => MessageId::COMMAND_FULLSCREEN,
            Self::NewWindow => MessageId::COMMAND_NEW_WINDOW,
            Self::CloseWindow => MessageId::COMMAND_CLOSE_WINDOW,
            Self::Drawings => MessageId::COMMAND_DRAWINGS,
            Self::Gallery => MessageId::COMMAND_GALLERY,
            Self::ShowCanvasActionBar => MessageId::COMMAND_SHOW_CANVAS_ACTION_BAR,
            Self::ShowToolSettingsBar => MessageId::COMMAND_SHOW_TOOL_SETTINGS_BAR,
            Self::TransformFlipHorizontal => MessageId::COMMAND_TRANSFORM_FLIP_HORIZONTAL,
            Self::TransformFlipVertical => MessageId::COMMAND_TRANSFORM_FLIP_VERTICAL,
            Self::TransformRotateLeft => MessageId::COMMAND_TRANSFORM_ROTATE_LEFT,
            Self::TransformRotateRight => MessageId::COMMAND_TRANSFORM_ROTATE_RIGHT,
            Self::ResetTransform => MessageId::COMMAND_RESET_TRANSFORM,
            Self::RemoveSelectionPoint => MessageId::COMMAND_REMOVE_SELECTION_POINT,
            Self::MaskSelection => MessageId::COMMAND_MASK_SELECTION,
            Self::TransformFree => MessageId::COMMAND_TRANSFORM_FREE,
            Self::TransformUniform => MessageId::COMMAND_TRANSFORM_UNIFORM,
            Self::TransformDistort => MessageId::COMMAND_TRANSFORM_DISTORT,
            Self::TransformPerspective => MessageId::COMMAND_TRANSFORM_PERSPECTIVE,
            Self::TransformNearest => MessageId::COMMAND_TRANSFORM_NEAREST,
            Self::TransformBilinear => MessageId::COMMAND_TRANSFORM_BILINEAR,
            Self::TransformBicubic => MessageId::COMMAND_TRANSFORM_BICUBIC,
            Self::TransformWarp => MessageId::COMMAND_TRANSFORM_WARP,
            Self::WarpGridThree => MessageId::COMMAND_WARP_GRID_THREE,
            Self::WarpGridFour => MessageId::COMMAND_WARP_GRID_FOUR,
            Self::WarpGridFive => MessageId::COMMAND_WARP_GRID_FIVE,
            Self::WarpSplitVertical => MessageId::COMMAND_WARP_SPLIT_VERTICAL,
            Self::WarpSplitHorizontal => MessageId::COMMAND_WARP_SPLIT_HORIZONTAL,
            Self::WarpSplitCross => MessageId::COMMAND_WARP_SPLIT_CROSS,
            Self::WarpSelectPoints => MessageId::COMMAND_WARP_SELECT_POINTS,
            Self::WarpResetGrid => MessageId::COMMAND_WARP_RESET_GRID,

            Self::KeyboardShortcuts => MessageId::COMMAND_KEYBOARD_SHORTCUTS,
            Self::QuickMenus => MessageId::COMMAND_QUICK_MENUS,
            Self::About => MessageId::COMMAND_ABOUT,
            Self::Website => MessageId::COMMAND_WEBSITE,
            Self::SourceCode => MessageId::COMMAND_SOURCE_CODE,
            Self::UseReferenceBelow => MessageId::COMMAND_USE_REFERENCE_BELOW,
            Self::ClearSelected => MessageId::COMMAND_CLEAR_SELECTED,
            Self::ClearOutside => MessageId::COMMAND_CLEAR_OUTSIDE,
            Self::CopySelectionToLayer => MessageId::COMMAND_COPY_SELECTION_TO_LAYER,
            Self::CutSelectionToLayer => MessageId::COMMAND_CUT_SELECTION_TO_LAYER,
            Self::ActualPixels => MessageId::COMMAND_ACTUAL_PIXELS,
            Self::DiscardPaintEdits => MessageId::COMMAND_DISCARD_PAINT_EDITS,
            Self::LoadSelectionLayer => MessageId::COMMAND_LOAD_SELECTION_LAYER,
            Self::InvertSelectionLayer => MessageId::COMMAND_INVERT_SELECTION_LAYER,
            Self::InvertLayerMask => MessageId::COMMAND_INVERT_LAYER_MASK,
            Self::LayerMaskEnabled => MessageId::COMMAND_LAYER_MASK_ENABLED,
            Self::ApplyLayerMask => MessageId::COMMAND_APPLY_LAYER_MASK,
            Self::EditLayerMask => MessageId::COMMAND_EDIT_LAYER_MASK,
            Self::EditLayerContent => MessageId::COMMAND_EDIT_LAYER_CONTENT,
            Self::LassoFill => MessageId::COMMAND_LASSO_FILL,
            Self::EncloseFill => MessageId::COMMAND_ENCLOSE_FILL,
            Self::PaintUnfilled => MessageId::COMMAND_PAINT_UNFILLED,
            Self::FillAreasTransparent => MessageId::COMMAND_FILL_AREAS_TRANSPARENT,
            Self::FillAreasTransparentOrWhite => MessageId::COMMAND_FILL_AREAS_TRANSPARENT_OR_WHITE,
            Self::FillAreasAnyColour => MessageId::COMMAND_FILL_AREAS_ANY_COLOUR,
            Self::FillConnected => MessageId::COMMAND_FILL_CONNECTED,
            Self::FillEverywhere => MessageId::COMMAND_FILL_EVERYWHERE,
            Self::SmoothRegionEdges => MessageId::COMMAND_SMOOTH_REGION_EDGES,
            Self::StopAtColors => MessageId::COMMAND_STOP_AT_COLORS,
            Self::CloseGapsAuto => MessageId::COMMAND_CLOSE_GAPS_AUTO,
            Self::CloseGapsOff => MessageId::COMMAND_CLOSE_GAPS_OFF,
            Self::EdgesLineMiddle => MessageId::COMMAND_EDGES_LINE_MIDDLE,
            Self::EdgesExact => MessageId::COMMAND_EDGES_EXACT,
            Self::EdgesGrowShrink => MessageId::COMMAND_EDGES_GROW_SHRINK,
            Self::CanvasSize => MessageId::COMMAND_CANVAS_SIZE,
            Self::CropCanvasToSelection => MessageId::COMMAND_CROP_CANVAS_TO_SELECTION,
            Self::GrowSelection => MessageId::COMMAND_GROW_SELECTION,
            Self::ShrinkSelection => MessageId::COMMAND_SHRINK_SELECTION,
            Self::FeatherSelection => MessageId::COMMAND_FEATHER_SELECTION,
            Self::BorderSelection => MessageId::COMMAND_BORDER_SELECTION,
            Self::SmoothSelection => MessageId::COMMAND_SMOOTH_SELECTION,
            Self::TransformSelectionOutline => MessageId::COMMAND_TRANSFORM_SELECTION_OUTLINE,
            Self::Crop => MessageId::COMMAND_CROP,
            Self::CropRatioFree => MessageId::COMMAND_CROP_RATIO_FREE,
            Self::CropRatioOriginal => MessageId::COMMAND_CROP_RATIO_ORIGINAL,
            Self::CropRatioSquare => MessageId::COMMAND_CROP_RATIO_SQUARE,
            Self::CropRatioFourFive => MessageId::COMMAND_CROP_RATIO_FOUR_FIVE,
            Self::CropRatioTwoThree => MessageId::COMMAND_CROP_RATIO_TWO_THREE,
            Self::CropRatioFiveSeven => MessageId::COMMAND_CROP_RATIO_FIVE_SEVEN,
            Self::CropRatioSixteenNine => MessageId::COMMAND_CROP_RATIO_SIXTEEN_NINE,
            Self::CropSwapOrientation => MessageId::COMMAND_CROP_SWAP_ORIENTATION,
            Self::CropOverlayThirds => MessageId::COMMAND_CROP_OVERLAY_THIRDS,
            Self::CropOverlayGrid => MessageId::COMMAND_CROP_OVERLAY_GRID,
            Self::CropOverlayDiagonal => MessageId::COMMAND_CROP_OVERLAY_DIAGONAL,
            Self::CropOverlayGolden => MessageId::COMMAND_CROP_OVERLAY_GOLDEN,
            Self::CropCycleOverlay => MessageId::COMMAND_CROP_CYCLE_OVERLAY,
            Self::CropStraighten => MessageId::COMMAND_CROP_STRAIGHTEN,
            Self::CropDeleteCroppedPixels => MessageId::COMMAND_CROP_DELETE_CROPPED_PIXELS,
            Self::StraightenToGuide => MessageId::COMMAND_STRAIGHTEN_TO_GUIDE,
            Self::ImageSize => MessageId::COMMAND_IMAGE_SIZE,
            Self::RotateImageLeft => MessageId::COMMAND_ROTATE_IMAGE_LEFT,
            Self::RotateImageRight => MessageId::COMMAND_ROTATE_IMAGE_RIGHT,
            Self::RotateImage180 => MessageId::COMMAND_ROTATE_IMAGE180,
            Self::FlipImageHorizontal => MessageId::COMMAND_FLIP_IMAGE_HORIZONTAL,
            Self::FlipImageVertical => MessageId::COMMAND_FLIP_IMAGE_VERTICAL,
            Self::Trim => MessageId::COMMAND_TRIM,
            Self::RevealAll => MessageId::COMMAND_REVEAL_ALL,
            Self::CropFitContent => MessageId::COMMAND_CROP_FIT_CONTENT,
            Self::TransformLanczos => MessageId::COMMAND_TRANSFORM_LANCZOS,
            Self::MoveLeaveCopy => MessageId::COMMAND_MOVE_LEAVE_COPY,
            Self::ObjectAllLayers => MessageId::COMMAND_OBJECT_ALL_LAYERS,
            Self::Copy => MessageId::COMMAND_COPY,
            Self::Cut => MessageId::COMMAND_CUT,
            Self::CopyMerged => MessageId::COMMAND_COPY_MERGED,
            Self::CopyPixels => MessageId::COMMAND_COPY_PIXELS,
            Self::PasteAsNewImage => MessageId::COMMAND_PASTE_AS_NEW_IMAGE,
            Self::PasteInPlace => MessageId::COMMAND_PASTE_IN_PLACE,
            Self::PasteAtView => MessageId::COMMAND_PASTE_AT_VIEW,
            Self::PasteAtCursor => MessageId::COMMAND_PASTE_AT_CURSOR,
            Self::PasteInto => MessageId::COMMAND_PASTE_INTO,
            Self::MergeDown => MessageId::COMMAND_MERGE_DOWN,
            Self::MergeVisible => MessageId::COMMAND_MERGE_VISIBLE,
            Self::FlattenImage => MessageId::COMMAND_FLATTEN_IMAGE,
            Self::StampVisible => MessageId::COMMAND_STAMP_VISIBLE,
            Self::MergeGroup => MessageId::COMMAND_MERGE_GROUP,
            Self::ColorMixOklab => MessageId::COMMAND_COLOR_MIX_OKLAB,
            Self::ColorMixLinear => MessageId::COMMAND_COLOR_MIX_LINEAR,
            Self::ColorMixClassic => MessageId::COMMAND_COLOR_MIX_CLASSIC,
            Self::ColorMixPaint => MessageId::COMMAND_COLOR_MIX_PAINT,
            Self::TaperAuto => MessageId::COMMAND_TAPER_AUTO,
            Self::TaperOff => MessageId::COMMAND_TAPER_OFF,
            Self::TaperFixed => MessageId::COMMAND_TAPER_FIXED,
            Self::TaperProportional => MessageId::COMMAND_TAPER_PROPORTIONAL,
            Self::EraseTouchedPart => MessageId::COMMAND_ERASE_TOUCHED_PART,
            Self::EraseWholePaths => MessageId::COMMAND_ERASE_WHOLE_PATHS,
            Self::EraseToIntersection => MessageId::COMMAND_ERASE_TO_INTERSECTION,
            Self::ScaleOutlineWidths => MessageId::COMMAND_SCALE_OUTLINE_WIDTHS,
            Self::BlendPerceptual => MessageId::COMMAND_BLEND_PERCEPTUAL,
            Self::BlendLinear => MessageId::COMMAND_BLEND_LINEAR,
            Self::NewDodgeBurnLayer => MessageId::COMMAND_NEW_DODGE_BURN_LAYER,
            Self::FrequencySeparation => MessageId::COMMAND_FREQUENCY_SEPARATION,
            Self::EditLastStroke => MessageId::COMMAND_EDIT_LAST_STROKE,
            Self::RefineEdge => MessageId::COMMAND_REFINE_EDGE,
            Self::EdgeRefine => MessageId::COMMAND_EDGE_REFINE,
            Self::EdgeKeep => MessageId::COMMAND_EDGE_KEEP,
            Self::EdgeRemove => MessageId::COMMAND_EDGE_REMOVE,
            Self::EdgeViewOriginal => MessageId::COMMAND_EDGE_VIEW_ORIGINAL,
            Self::EdgeViewOverlay => MessageId::COMMAND_EDGE_VIEW_OVERLAY,
            Self::EdgeViewBelow => MessageId::COMMAND_EDGE_VIEW_BELOW,
            Self::EdgeViewBlack => MessageId::COMMAND_EDGE_VIEW_BLACK,
            Self::EdgeViewWhite => MessageId::COMMAND_EDGE_VIEW_WHITE,
            Self::EdgeViewMask => MessageId::COMMAND_EDGE_VIEW_MASK,
            Self::EdgeRemoveFringe => MessageId::COMMAND_EDGE_REMOVE_FRINGE,
        }
    }

    pub fn localized_label(self, localization: &Localizer) -> std::sync::Arc<str> {
        localization.text(self.message_id())
    }

    pub fn label(self) -> std::sync::Arc<str> {
        self.localized_label(&Localizer::shared(UiLanguage::English))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommandState {
    pub id: CommandId,
    /// Use a native checkable menu item only for retained on/off commands.
    pub checkable: bool,
    pub icon: Option<&'static str>,
    pub label: std::sync::Arc<str>,
    pub enabled: bool,
    /// Why a disabled command is unavailable; always serialized, as null when
    /// enabled. Retained controls keep it steady during canvas input, as they
    /// keep `enabled`.
    pub disabled_reason: Option<std::sync::Arc<str>>,
    pub selected: bool,
    pub shortcut: String,
    pub tooltip: String,
    pub bindings: Vec<NativeKeyBinding>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushState {
    pub preset: u32,
    pub base: u32,
    pub tool: Tool,
    pub diameter: f32,
    pub opacity: f32,
    /// Display-encoded sRGB; conversion to linear paint happens in Rust.
    pub color: [f32; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerSwipeAction {
    pub id: &'static str,
    pub label: std::sync::Arc<str>,
    pub enabled: bool,
    pub action: LayerAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerState {
    pub id: u64,
    pub selection_layer: bool,
    pub quick_mask: bool,
    pub can_rename: bool,
    pub has_thumbnail: bool,
    pub content_icon: Option<String>,
    pub label: String,
    pub description: String,
    pub can_delete: bool,
    pub swipe_actions: Vec<LayerSwipeAction>,
    pub visible: bool,
    pub visibility_blocked: bool,
    pub adjustment_effect: bool,
    pub opacity: f32,
    pub selected: bool,
    pub mask_selected: bool,
    pub content_selected: bool,
    /// Checked-selection precedence is shared across native hosts.
    pub selection_icon: &'static str,
    pub load_selection_tooltip: &'static str,
    /// Content/mask target, independent of the selected row set.
    pub editing: bool,
    pub drawing: bool,
    pub has_mask: bool,
    pub mask_enabled: bool,
    pub mask_linked: bool,
    pub alpha_locked: bool,
    pub locked: bool,
    pub position_locked: bool,
    pub pixels_locked: bool,
    pub relationship: Option<LayerRelation>,
    pub right_swipe: Option<LayerAction>,
    pub pass_through: bool,
    pub reference: bool,
    pub group: bool,
    pub object: bool,
    pub can_drop_below: bool,
    pub bottom_paper: bool,
    pub drag_from_handle: bool,
    pub drag_from_body: &'static [PointerKind],
    pub depth: u32,
    pub collapsed: bool,
    pub blend: u32,
    pub blend_label: String,
    pub paint_revision: u64,
    pub mask_revision: u64,
    pub mask_id: Option<u64>,
    pub fill_color: Option<LayerFillColor>,
    pub paper: Option<LayerPaper>,
    pub import_note_label: Option<std::sync::Arc<str>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LayerRowControl { Visibility, Selection, Content, Load, Link, Mask, Paper }

impl LayerRowControl {
    pub fn label(self, row: &LayerState) -> MessageId {
        use MessageId as M;
        match self {
            Self::Visibility => match (row.selection_layer, row.visible) {
                (true, true) => M::NATIVE_LAYERS_HIDE_SELECTION, (true, false) => M::NATIVE_LAYERS_SHOW_SELECTION,
                (false, true) => M::NATIVE_LAYERS_HIDE, (false, false) => M::NATIVE_LAYERS_SHOW,
            },
            Self::Selection => M::NATIVE_LAYERS_SELECT_ROW_HELP,
            Self::Content if row.group && row.collapsed => M::NATIVE_LAYERS_EXPAND,
            Self::Content if row.group => M::NATIVE_LAYERS_COLLAPSE,
            Self::Content => M::NATIVE_LAYERS_EDIT_CONTENT,
            Self::Load => M::RESOURCES_SELECTION_MENU_LOAD_SELECTION,
            Self::Link if row.mask_linked => M::NATIVE_LAYERS_UNLINK_MASK,
            Self::Link => M::NATIVE_LAYERS_LINK_MASK_TO_LAYER,
            Self::Mask => M::NATIVE_LAYERS_EDIT_MASK,
            Self::Paper => M::RESOURCES_PAPER_CHOOSE,
        }
    }

    pub fn action(self, row: &LayerState) -> Option<UiAction> {
        let id = row.id;
        let action = match self {
            Self::Visibility => LayerAction::Visibility { id, value: !row.visible },
            Self::Selection => LayerAction::ToggleSelection { id },
            Self::Content if row.group => LayerAction::Collapse { id },
            Self::Content => LayerAction::SelectContent { id },
            Self::Paper if row.paper.as_ref().is_some_and(|paper| paper.editable) => return Some(UiAction::PaperPicker { action: PaperPickerAction::Open { layer: id } }),
            Self::Paper if row.paper.is_some() => LayerAction::Select { id, mask: false },
            Self::Link if row.has_mask && !row.locked => LayerAction::LinkMask { id, value: !row.mask_linked },
            Self::Mask if row.has_mask => LayerAction::Select { id, mask: true },
            Self::Load if row.selection_layer => return Some(UiAction::Selection { action: SelectionAction::LoadLayer {
                id, mode: SelectionMode::New, inverted: false,
            }}),
            _ => return None,
        };
        Some(UiAction::Layer { action })
    }
}

impl LayerState {
    pub fn can_drag(&self, kind: PointerKind, handle: bool, at_rest: bool) -> bool {
        at_rest && if handle { self.drag_from_handle } else { self.drag_from_body.contains(&kind) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayerSwipePolicy {
    reveal_width: f32,
    can_reveal: bool,
    can_toggle: bool,
}
impl LayerSwipePolicy {
    pub fn new(action_count: usize, can_reveal: bool, can_toggle: bool, row_width: f32) -> Self {
        Self { reveal_width: (PANEL_CONTROL_METRICS.layer_swipe_action_width * action_count as f32).min(row_width.max(0.)),
            can_reveal: can_reveal && action_count != 0, can_toggle }
    }
    pub fn for_layer(layer: &LayerState, row_width: f32) -> Self {
        Self::new(layer.swipe_actions.len(), layer.swipe_actions.iter().any(|a| a.enabled), layer.right_swipe.is_some(), row_width)
    }
    pub fn reveal_width(self) -> f32 { self.reveal_width }
    pub fn can_reveal(self) -> bool { self.can_reveal }
    pub fn can_swipe_right(self, origin: f32) -> bool { origin > 0. || self.can_toggle }
    pub fn offset(self, origin: f32, dx: f32) -> f32 {
        let min = if origin <= 0. && self.can_toggle { -PANEL_CONTROL_METRICS.layer_swipe_action_width } else { 0. };
        (origin.max(0.) - dx).clamp(min, self.reveal_width)
    }
    pub fn release(self, origin: f32, offset: f32, released: bool) -> (f32, bool) {
        let threshold = PANEL_CONTROL_METRICS.layer_swipe_action_width * PANEL_CONTROL_METRICS.layer_swipe_threshold;
        let toggle = released && self.can_toggle && offset <= -threshold;
        let open = released && offset >= if origin > 0. { origin - threshold } else { threshold };
        (if open { self.reveal_width } else { 0. }, toggle)
    }
}

#[cfg(test)]
#[test]
fn layer_swipe_policy_uses_native_button_count_and_open_origin() {
    let policy = LayerSwipePolicy::new(3, true, true, 300.);
    let button = PANEL_CONTROL_METRICS.layer_swipe_action_width;
    let threshold = button * PANEL_CONTROL_METRICS.layer_swipe_threshold;
    assert_eq!(policy.reveal_width(), 3. * button);
    assert_eq!(LayerSwipePolicy::new(1, true, false, 300.).reveal_width(), button);
    assert_eq!(LayerSwipePolicy::new(3, true, false, 130.).reveal_width(), 130.);
    assert!(!LayerSwipePolicy::new(3, false, false, 300.).can_reveal());
    assert_eq!(policy.offset(0., -500.), 3. * button);
    assert_eq!(policy.release(0., threshold - 1., true), (0., false));
    assert_eq!(policy.release(0., threshold, true), (3. * button, false));
    let open = policy.reveal_width();
    assert_eq!(policy.release(open, policy.offset(open, threshold - 1.), true), (open, false));
    assert_eq!(policy.release(open, policy.offset(open, threshold + 1.), true), (0., false));
    assert_eq!(policy.offset(open, 500.), 0.);
    assert_eq!(policy.offset(0., 500.), -button);
    assert_eq!(policy.release(0., -threshold, true), (0., true));
    assert_eq!(policy.release(0., -threshold, false), (0., false));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerContextTarget {
    pub document_epoch: u64,
    pub layer: u64,
    pub mask: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerContextReceipt {
    pub request: u64,
    pub document_revision: u64,
    pub target: LayerContextTarget,
    pub menu: ContextMenu,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PropertyColorTarget {
    pub document_epoch: u64,
    pub property_epoch: u64,
    pub layer: u64,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientColorTarget {
    pub document_epoch: u64,
    pub destination: GradientDestination,
    pub index: usize,
    pub original: layer_core::GradientDefinition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerFillColor {
    pub key: String,
    pub color: layer_core::color::RgbColor,
    pub opaque: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DocumentTab {
    pub id: String,
    pub title: String,
    pub location: String,
    pub active: bool,
    pub modified: bool,
    pub width: u32,
    pub height: u32,
}

impl DocumentTab {
    pub fn active_or_first(tabs: &[Self]) -> Option<&Self> {
        tabs.iter().find(|tab| tab.active).or_else(|| tabs.first())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ActionTileState {
    pub alpha_lock_enabled: bool,
    pub clip_enabled: bool,
    pub previous_tool_enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct UiState {
    #[serde(skip)]
    pub(crate) tile_actions: ActionTileState,
    pub fill_gesture:Option<FillGestureView>,
    pub pressure_calibration: Option<PressureCalibrationView>,
    pub tilt_calibration: Option<Box<TiltCalibrationView>>,
    #[serde(skip)]
    pub tool_slots: Gated<ToolSlotMemory>,
    #[serde(skip)]
    pub(crate) library_faces: brush_library::LibraryFaces,
    pub set_list: Option<std::sync::Arc<SetListView>>,
    pub histogram: HistogramView,
    pub waveform: HistogramView,
    pub tonal_histogram: HistogramView,
    #[serde(skip)]
    pub(crate) localization: std::sync::Arc<Localizer>,
    pub command_search: Option<CommandSearchView>,
    pub text_typing: Option<TextTypingView>,
    /// Temporary viewing choices, excluded from document and workspace saving.
    pub soft_proof: bool,
    pub preview_sdr: bool,
    pub display_headroom: f32,
    pub gallery_available: bool,
    pub screen: ScreenState,
    pub gamut_warning: bool,
    pub revision: u64,
    /// Observed native/browser window state; never stored in workspace preferences.
    pub fullscreen: bool,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default)]
    pub high_contrast: bool,
    pub workspace: Gated<WorkspaceState>,
    pub phone: PhoneState,
    pub workspace_ready: bool,
    pub brush: BrushState,
    pub colors: ColorState,
    pub color_library: ColorLibrary,
    pub color_picker: ColorPickerState,
    pub tool_settings: Vec<ToolSetting>,
    pub key_settings: Option<Vec<&'static str>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub brush_changed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed_choices: Vec<(&'static str, std::sync::Arc<str>, UiAction)>,
    pub brush_settings: Option<BrushSettingsView>,
    pub tool_extra: Vec<ToolOption>,
    pub toolbar_context_generation: u64,
    pub tool_actions: Vec<ToolSettingAction>,
    pub tool_set: ToolSetView,
    pub tool_panels: ToolPanels,
    pub canvas_bar: Option<CanvasBarView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_bar: Option<CanvasBarView>,
    pub layers: Vec<LayerState>,
    pub layer_tools: LayersView,
    pub new_drawing: Option<NewDrawingDialogView>,
    pub adjustments: Vec<AdjustmentChoice>,
    pub filter_picker: FilterPickerState,
    pub filter_categories: Vec<FilterCategoryChoice>,
    pub filter_catalog_revision: u64,
    pub layer_properties: LayerPropertiesView,
    pub tabs: Vec<DocumentTab>,
    pub document_file: DocumentFileState,
    /// Retained control presentation. Enabled states stay steady during canvas
    /// input; use `UiSession::command` for live execution availability.
    pub commands: Vec<CommandState>,
    pub settings: Settings,
    /// Resolved appearance for widgets, previews and GPU canvas surround.
    pub theme: Theme,
    pub palette: ThemePalette,
    /// Settings are applied individually; dismissal only closes the view.
    pub settings_open: bool,
    pub preferences: PreferencesState,
    pub customization: CustomizationState,
    pub platform: Platform,
    pub requests: Vec<HostRequest>,
    /// File and renderer errors. Canvas gesture refusals use `notice`.
    pub host_error: Option<String>,
    /// A transient refusal or hint, published under `regions::HOST`.
    pub notice: Option<Notice>,
    pub camera: Camera,
}

impl UiState {
    pub fn hdr_display_available(&self) -> bool { self.display_headroom > 1. }

    pub fn command_available(&self, id: CommandId) -> bool {
        id.available_on(self.platform) && (id != CommandId::Gallery || self.gallery_available)
    }
}

static NEXT_DIALOG_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

pub(crate) fn next_dialog_id() -> u32 {
    let id = NEXT_DIALOG_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if id == 0 {
        NEXT_DIALOG_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    } else {
        id
    }
}

/// The same payload works for buttons, menus, shortcuts, and accessibility.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiAction {
    Phone { action: PhoneAction },
    Gallery { action: GalleryAction },
    GallerySidebar { open: bool },
    GallerySidebarWidth { width: f32 },
    SetGalleryAddedFolders { folders: Vec<SavedAddedFolder> },
    SetGalleryLastView { view: gallery::LastView },
    SetGalleryOrder { order: std::collections::BTreeMap<String, Vec<String>> },
    SetGalleryFiles { files: gallery::GalleryFiles },
    TextEdit { action: TextEditAction },
    Text { action: TextAction },
    DrawingTabOrder { redo: bool },
    FileDrop { id: u32, intent: ImportIntent },
    ColorSlotMenu { slot: ColorSlot, library: bool },
    LayerContextMenu { request: u64, target: LayerContextTarget },
    LayerDropPreview { probe: LayerDropProbe },
    LayerGesture {
        document_epoch: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document_revision: Option<u64>,
        surface: u64,
        gesture: LayerGesture,
    },
    LayerEdit {
        target: LayerEditTarget,
        action: Box<UiAction>,
    },
    PropertyColorMenu { target: PropertyColorTarget },
    PropertyColorValue { target: PropertyColorTarget, color: layer_core::color::RgbColor },
    GradientColorMenu { target: GradientColorTarget },
    GradientColorValue { target: GradientColorTarget, color: layer_core::color::RgbColor },
    PaletteCommand { request: u64, command: PaletteCommand },
    CurveEditor { target: CurveEditorTarget, action: CurveEditorAction },
    PressureCalibration { id: u32, action: PressureCalibrationAction },
    TiltCalibration { id: u32, action: TiltCalibrationAction },
    PenInput { device: PenDeviceInfo, sample: Option<[f64;9]> },
    ChooseToolVariant { anchor: DrawerAnchor, variant: ToolVariant },
    Histogram { action: HistogramAction },
    PrintProof { document_epoch: u64, drawing: Option<String>, edit: proof_panel::PrintProofEdit },
    CommandSearch { action: CommandSearchAction },
    Selection { action: SelectionAction },
    CanvasSize { id: u32, action: CanvasSizeAction },
    ImageSize { id: u32, action: ImageSizeAction },
    OpenNewDrawing { #[serde(default)] screen: Option<ScreenInfo>, untitled: u64 },
    NewDrawing { id: u32, action: NewDrawingAction },
    ColorEditor { action: ColorEditorDialogAction },
    PalettePrompt { action: PalettePromptAction },
    PaperPicker { action: PaperPickerAction },
    FrequencySeparation { id: u32, action: FrequencySeparationAction },
    SimplifyPaths { id: u32, action: SimplifyPathsAction },
    TextShape { id: u32, action: TextShapeAction },
    Balloon { action: BalloonAction },
    CorrectLine { action: CorrectLineAction },
    ChooseSnappedShape { index: usize },
    ReleaseFingerObject,
    Ruler { action: RulerAction },
    Tonal { action: TonalAction },
    TransformReference { reference: CanvasAnchor },
    ActivateHeaderItem {
        id: u32,
    },
    MeasureHeader {
        height: f32,
        items: Vec<HeaderItemBounds>,
        #[serde(default)]
        menu: Option<HeaderMenuPresentation>,
    },
    WorkspaceManager {
        command: WorkspaceCommand,
    },
    WindowFullscreen {
        fullscreen: bool,
    },
    ShowClippedColors {
        visible: bool,
    },
    Navigator {
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
    },
    FilterPicker {
        action: FilterPickerAction,
    },
    Effect {
        action: EffectAction,
    },
    Layer {
        action: LayerAction,
    },
    /// Native caption controls reserve left/right widths and a height in DIPs.
    MeasureTitlebar {
        insets: [f32; 3],
    },
    /// Runtime clearance for native bottom-edge window controls, in DIPs.
    MeasureWorkspaceBottom {
        inset: f32,
    },
    MeasurePanels {
        measurements: PanelMeasurementBatch,
    },
    MeasureDrawerTiles {
        measurements: Vec<DrawerTileMeasurement>,
    },
    MeasureColumnDrawers {
        measurements: Vec<ColumnDrawerMeasurement>,
    },
    MeasureColumnScroll {
        column: u32,
        offset: f32,
    },
    DragWorkspace {
        item: DockItem,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        #[serde(default)]
        tabs: std::sync::Arc<[TabHit]>,
        #[serde(default)]
        drop_under: DropSurface,
    },
    /// Freeze the displayed tab slots and clip after recognizing a panel drag.
    BeginTabDrag {
        tabs: std::sync::Arc<[TabHit]>,
        clip: Bounds,
    },
    ResizeFloating {
        group: u32,
        edge: ResizeEdge,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
    },
    /// Double-click a drag handle: toggle a docked panel's tab / refit its
    /// toolbar, or restore a float before cycling its layout / panel header.
    DoubleClickPanelHandle {
        group: u32,
        viewport: [f32; 2],
    },
    /// Double-click the canvas-facing divider to restore component defaults.
    ResetColumnWidth {
        id: u32,
        viewport: [f32; 2],
    },
    Customize {
        action: CustomizationAction,
    },
    DoubleClickTool {
        control: ToolbarControl,
    },
    ActivateTile {
        panel: Panel,
        tile: u32,
    },
    RestoreWorkspace {
        workspace: Box<WorkspaceState>,
    },
    Invoke {
        command: CommandId,
    },
    ZoomTool { action: ZoomToolAction },
    /// Zoom about the work-area centre, clamped to the camera limits.
    SetZoom {
        zoom: f32,
    },
    SetRotation {
        rotation: f32,
    },
    SetRotationFromSlider {
        rotation: f32,
    },
    SetZoomLocked {
        locked: bool,
    },
    SetRotationLocked {
        locked: bool,
    },
    SetRotationSnapping {
        enabled: bool,
    },
    SelectBrush {
        id: u32,
    },
    SelectEraserBrush {
        id: u32,
    },
    BrushSettings {
        action: BrushSettingsAction,
    },
    BrushLibrary {
        action: BrushLibraryAction,
    },
    Bubble {
        action: BubbleAction,
    },
    SelectToolGroup {
        group: ToolGroup,
    },
    SelectBrushSet {
        group: ToolGroup,
    },
    ToggleOtherBrushes,
    SelectLibrarySet {
        set: SetKey,
    },
    CycleTool {
        family: ToolFamily,
    },
    PreviousTool,
    SetBrushSize {
        value: f32,
    },
    SetBrushOpacity {
        value: f32,
    },
    SetBrushStrength {
        value: f32,
    },
    SetColor {
        rgba: [f32; 4],
    },
    Color {
        action: ColorAction,
    },
    ColorEdit {
        context: ColorEditContext,
        action: ColorAction,
    },
    ColorContact {
        phase: ContactPhase,
    },
    ScopedColorContact {
        scope: ColorContactScope,
        phase: ContactPhase,
        action: Option<ColorAction>,
    },
    SetToolSetting {
        id: String,
        value: f32,
    },
    ToolSettingContact {
        id: String,
        phase: ContactPhase,
        #[serde(default)]
        value: Option<f32>,
        #[serde(default)]
        gesture_id: u64,
    },
    StepToolSetting {
        id: String,
        steps: f32,
    },
    ResetToolSetting {
        id: String,
    },
    Control {
        input: ControlInput,
    },
    MeasureCanvasBar { measure: CanvasBarMeasure },
    RevealCanvasBar { context: CanvasBarContext, hold: u32 },
    /// Accept runs the notice's action; decline dismisses it. A notice that
    /// was replaced or cleared is rejected.
    Notice {
        id: u64,
        accept: bool,
        #[serde(default)]
        action: Option<NoticeActionId>,
    },
    ColorPicker {
        action: ColorPickerAction,
    },
    ToggleSliderBookmark {
        control: ToolbarControl,
    },
    SetColorSampleSize {
        width: u32,
    },
    SelectLayer {
        id: u64,
    },
    SetLayerVisibility {
        id: u64,
        visible: bool,
    },
    SetLayerOpacity {
        /// Omitted by the selected-layer control; resolved against live Rust
        /// document state, never a potentially stale frontend snapshot.
        #[serde(default)]
        id: Option<u64>,
        opacity: f32,
    },
    MovePanel {
        panel: Panel,
        target: DockTarget,
        viewport: [f32; 2],
    },
    MoveGroup {
        group: u32,
        target: DockTarget,
        viewport: [f32; 2],
    },
    MoveColumn {
        column: u32,
        target: DockTarget,
        viewport: [f32; 2],
    },
    MoveTile {
        panel: Panel,
        tile: u32,
        target: DockTarget,
        viewport: [f32; 2],
    },
    /// Select a tab while preserving an open configuration in the same group.
    SelectPanelTab {
        group: u32,
        panel: Panel,
    },
    DragDivider {
        id: u32,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
    },
    NudgeDivider {
        id: u32,
        forward: bool,
        viewport: [f32; 2],
    },
    SetTheme {
        theme: Option<Theme>,
    },
    SystemMotionChanged {reduced:bool},
    SystemContrastChanged { high_contrast: bool },
    SystemThemeChanged {
        theme: Theme,
        #[serde(default)]
        accent: Option<HexColor>,
    },
    NewDocumentPreferences {
        action: NewDocumentAction,
    },
    OpenSettings {
        page: SettingsPage,
    },
    Preferences {
        action: PreferenceAction,
    },
    RestoreSettings {
        settings: Box<Settings>,
    },
    /// Settings as a host saved them, possibly by another build.
    RestoreSavedSettings {
        saved: String,
    },
    PrepareExport { id: u32, owner: u64, recipe: ExportRecipe, location: DocumentLocation },
    ExportDialog { id: u32, action: ExportDialogAction },
    RespondExportDialog { id: u32, export: bool },
    RespondDocumentProperties { id: u32, appearance: bool },
    ImportReport { action: ImportReportAction },
    ImportPrompt { id: u32, action: ImportPromptAction },
    SourceDialog { id: u32, action: SourceDialogAction },
    ColorChangeDialog { id: u32, action: ColorChangeDialogAction },
    SavedProfile { action: saved_profiles::SavedProfileAction },
    CompleteRequest {
        id: u32,
        error: Option<String>,
    },
    CompleteRequestFailure {
        id: u32,
        reason: HostRequestFailure,
    },
    QuickMenu {
        action: QuickMenuAction,
    },
    CloseSurfaces {
        #[serde(with = "session::surfaces::serde_surface_ids")]
        ids: Vec<SurfaceId>,
    },
    CloseSettings,
}

impl UiAction {
    pub fn layer_edit(target: LayerEditTarget, action: Self) -> Self { Self::LayerEdit { target, action: Box::new(action) } }
    pub fn unscoped(&self) -> &Self { match self { Self::LayerEdit { action, .. } => action.unscoped(), other => other } }

    pub fn opens_preferences(&self) -> bool {
        match self.unscoped() {
            Self::OpenSettings { .. } | Self::Invoke { command: CommandId::Settings }
            | Self::Preferences { action: PreferenceAction::Reveal { .. } | PreferenceAction::Page { .. } | PreferenceAction::PageList } => true,
            Self::Preferences { action: PreferenceAction::OpenResult { action, .. } } => Self::Preferences { action: (**action).clone() }.opens_preferences(),
            Self::Control { input } => input.inner_action().is_some_and(Self::opens_preferences),
            Self::Phone { action: PhoneAction::MenuActivate { action, .. } } => action.opens_preferences(),
            _ => false,
        }
    }

    fn innermost(&self) -> &Self {
        match self.unscoped() {
            Self::Control { input } => input.inner_action().map_or(self, Self::innermost),
            Self::Phone { action: PhoneAction::MenuActivate { action, .. } } => action.innermost(),
            action => action,
        }
    }

    pub fn closes_drawing(&self) -> bool { matches!(self.innermost(), Self::Invoke { command: CommandId::CloseDocument }) }

    pub fn leaves_drawing(&self) -> bool {
        self.closes_drawing() || matches!(self.innermost(), Self::Gallery { action: gallery::GalleryAction::OpenScreen | gallery::GalleryAction::OpenDrawing { .. } | gallery::GalleryAction::OpenDrawingInNewTab { .. }
            | gallery::GalleryAction::OpenImportReport { .. } | gallery::GalleryAction::ImportSummaryOpenDrawing { .. }| gallery::GalleryAction::ConfirmDiscard { .. } })
    }

    pub fn same_control(&self, offered: &Self) -> bool {
        use BrushSettingsAction as B;
        use EffectAction as E;
        match self {
            Self::SetToolSetting { id, value } => match offered {
                Self::SetToolSetting { id: oid, value: ov } => id == oid && value.to_bits() == ov.to_bits(),
                Self::ToolSettingContact { id: oid, .. } => id == oid,
                _ => false,
            },
            Self::ToolSettingContact { id, .. } => matches!(offered, Self::ToolSettingContact { id: oid, .. } if id == oid),
            Self::StepToolSetting { id, .. } => matches!(offered, Self::StepToolSetting { id: oid, .. } if id == oid),
            Self::CurveEditor { target, .. } => matches!(offered, Self::CurveEditor { target: ot, .. } if target == ot),
            Self::BrushSettings { action } => match action {
                B::Rename { id, .. } => matches!(offered, Self::BrushSettings { action: B::Rename { id: oid, .. } } if id == oid),
                B::Open | B::Close | B::Section { .. } | B::More { .. } | B::Search { .. } | B::PadSize { .. }
                | B::Drag { .. } | B::Measure { .. } | B::Focus { .. } | B::ResetSetting { .. } | B::Undo | B::Redo
                | B::ResetAll | B::ShowInToolPanel { .. } | B::Duplicate | B::SaveAsNew | B::BeginRename | B::CancelRename
                | B::Delete | B::UpdateDefault | B::SetColor { .. } | B::SetPenCurve { .. } | B::ChooseCurve { .. }
                | B::EditPenCurve { .. } | B::UseSharedCurve { .. } | B::SetPenAmount { .. } | B::AddPenBinding { .. } | B::RemovePenBinding { .. }
                | B::OpenPenInput { .. } | B::TogglePenInput { .. } | B::OpenPenDynamics { .. } | B::PointTilt { .. } | B::SetTipShape { .. }
                | B::SelectTipImage { .. } | B::ToggleTipImage { .. } | B::SetTipOrder { .. } | B::ImportTip { .. }
                | B::SelectTextureImage { .. } | B::ClearTexture { .. } | B::ImportTexture { .. } | B::SetPictureColors { .. } | B::Pictures { .. } | B::PictureGroup { .. } | B::SetType { .. } | B::SetStampStyle { .. } | B::Menu { .. } => self == offered,
            },
            Self::Effect { action } => {
                let inner = match action { E::Gesture { action, .. } => action.as_ref(), other => other };
                match inner {
                    E::Gradient { target, .. } => matches!(offered, Self::Effect { action: E::Gradient { target: ot, .. } } if target == ot),
                    E::Number { layer, key, .. } => matches!(offered, Self::Effect { action: E::Number { layer: ol, key: ok, .. } } if layer == ol && key == ok),
                    E::Set { layer, key, value: layer_core::EffectValue::Number(_) } => {
                        matches!(offered, Self::Effect { action: E::Number { layer: ol, key: ok, .. } } if layer == ol && key == ok)
                            || matches!(offered, Self::Effect { action: o } if inner == o)
                    }
                    E::CurvePoint { layer, key, .. } | E::CurveSelectPoint { layer, key, .. }
                    | E::CurveRemoveAt { layer, key, .. } | E::CurveContact { layer, key, .. }
                    | E::CurveKey { layer, key, .. } | E::CurveNumber { layer, key, .. } => matches!(
                        offered,
                        Self::CurveEditor { target: CurveEditorTarget::Effect { layer: ol, key: ok }, .. } if layer == ol && key == ok
                    ),
                    E::LayerOpacity { layer, .. } => matches!(offered, Self::Effect { action: E::LayerOpacity { layer: ol, .. } } if layer == ol),
                    E::Set { .. } | E::ImportLookup { .. } | E::LookupPreset { .. } | E::AutoLevels { .. }
                    | E::TargetCurve { .. } | E::Calibrate { .. } | E::SelectPage { .. } | E::UseCurrentColor { .. }
                    | E::Gesture { .. } | E::Insert { .. } | E::InsertAttached { .. } | E::TryFilter { .. }
                    | E::TrialScope { .. } | E::ApplyTrial { .. } | E::DiscardTrial { .. }
                    | E::Reset { .. } | E::ImportPaper { .. } | E::AddPaper { .. } | E::RenamePaper { .. }
                    | E::DeletePaper { .. } => matches!(offered, Self::Effect { action: o } if inner == o),
                }
            }
            Self::Phone { .. } | Self::Gallery { .. } | Self::GallerySidebar { .. } | Self::GallerySidebarWidth { .. }
            | Self::SetGalleryAddedFolders { .. } | Self::SetGalleryLastView { .. } | Self::SetGalleryOrder { .. }
            | Self::SetGalleryFiles { .. } | Self::TextEdit { .. } | Self::Text { .. } | Self::Balloon { .. } | Self::CorrectLine { .. } | Self::DrawingTabOrder { .. } | Self::FileDrop { .. }
            | Self::ColorSlotMenu { .. } | Self::LayerContextMenu { .. } | Self::LayerDropPreview { .. }
            | Self::LayerGesture { .. } | Self::LayerEdit { .. } | Self::PropertyColorMenu { .. } | Self::PropertyColorValue { .. }
            | Self::GradientColorMenu { .. } | Self::GradientColorValue { .. } | Self::PaletteCommand { .. }
            | Self::PressureCalibration { .. } | Self::TiltCalibration { .. } | Self::PenInput { .. }
            | Self::ChooseToolVariant { .. } | Self::Histogram { .. } | Self::PrintProof { .. } | Self::CommandSearch { .. }
            | Self::Selection { .. } | Self::CanvasSize { .. } | Self::ImageSize { .. } | Self::OpenNewDrawing { .. } | Self::NewDrawing { .. }
            | Self::ColorEditor { .. } | Self::PalettePrompt { .. } | Self::PaperPicker { .. }
            | Self::FrequencySeparation { .. } | Self::SimplifyPaths { .. } | Self::TextShape { .. } | Self::ChooseSnappedShape { .. } | Self::ReleaseFingerObject | Self::Ruler { .. }
            | Self::Tonal { .. } | Self::TransformReference { .. } | Self::ActivateHeaderItem { .. }
            | Self::MeasureHeader { .. } | Self::WorkspaceManager { .. } | Self::WindowFullscreen { .. }
            | Self::ShowClippedColors { .. } | Self::Navigator { .. } | Self::FilterPicker { .. } | Self::Layer { .. }
            | Self::MeasureTitlebar { .. } | Self::MeasureWorkspaceBottom { .. } | Self::MeasurePanels { .. }
            | Self::MeasureDrawerTiles { .. } | Self::MeasureColumnDrawers { .. } | Self::MeasureColumnScroll { .. }
            | Self::DragWorkspace { .. } | Self::BeginTabDrag { .. } | Self::ResizeFloating { .. }
            | Self::DoubleClickPanelHandle { .. } | Self::ResetColumnWidth { .. } | Self::Customize { .. }
            | Self::DoubleClickTool { .. } | Self::ActivateTile { .. } | Self::RestoreWorkspace { .. }
            | Self::Invoke { .. } | Self::ZoomTool { .. } | Self::SetZoom { .. } | Self::SetRotation { .. }
            | Self::SetRotationFromSlider { .. } | Self::SetZoomLocked { .. } | Self::SetRotationLocked { .. }
            | Self::SetRotationSnapping { .. } | Self::SelectBrush { .. } | Self::SelectEraserBrush { .. }
            | Self::BrushLibrary { .. } | Self::Bubble { .. } | Self::SelectToolGroup { .. } | Self::SelectBrushSet { .. }
            | Self::ToggleOtherBrushes | Self::SelectLibrarySet { .. } | Self::CycleTool { .. } | Self::PreviousTool
            | Self::SetBrushSize { .. } | Self::SetBrushOpacity { .. } | Self::SetBrushStrength { .. }
            | Self::SetColor { .. } | Self::Color { .. } | Self::ColorEdit { .. } | Self::ColorContact { .. }
            | Self::ScopedColorContact { .. } | Self::ResetToolSetting { .. } | Self::Control { .. }
            | Self::MeasureCanvasBar { .. } | Self::RevealCanvasBar { .. } | Self::Notice { .. }
            | Self::ColorPicker { .. } | Self::ToggleSliderBookmark { .. } | Self::SetColorSampleSize { .. }
            | Self::SelectLayer { .. } | Self::SetLayerVisibility { .. } | Self::SetLayerOpacity { .. }
            | Self::MovePanel { .. } | Self::MoveGroup { .. } | Self::MoveColumn { .. } | Self::MoveTile { .. }
            | Self::SelectPanelTab { .. } | Self::DragDivider { .. } | Self::NudgeDivider { .. } | Self::SetTheme { .. }
            | Self::SystemMotionChanged { .. } | Self::SystemContrastChanged { .. } | Self::SystemThemeChanged { .. }
            | Self::NewDocumentPreferences { .. } | Self::OpenSettings { .. } | Self::Preferences { .. }
            | Self::RestoreSettings { .. } | Self::RestoreSavedSettings { .. } | Self::PrepareExport { .. }
            | Self::ExportDialog { .. } | Self::RespondExportDialog { .. } | Self::RespondDocumentProperties { .. }
            | Self::ImportReport { .. } | Self::ImportPrompt { .. } | Self::SourceDialog { .. }
            | Self::ColorChangeDialog { .. } | Self::SavedProfile { .. } | Self::CompleteRequest { .. }
            | Self::CompleteRequestFailure { .. } | Self::QuickMenu { .. } | Self::CloseSurfaces { .. } | Self::CloseSettings => self == offered,
        }
    }

    pub fn is_contact_action(&self) -> bool {
        match self {
            Self::ToolSettingContact { .. }
                | Self::Effect { action: EffectAction::Gesture { .. } | EffectAction::CurveContact { .. } }
                | Self::CurveEditor {
                    target: CurveEditorTarget::BrushInput { .. } | CurveEditorTarget::Effect { .. },
                    action: CurveEditorAction::Contact { .. },
                } => true,
            Self::Phone { action: PhoneAction::MenuActivate { action, .. } }
            | Self::LayerEdit { action, .. } => action.is_contact_action(),
            _ => false,
        }
    }

    pub fn admitted_without_control_offer(&self) -> bool {
        use {BrushSettingsAction as B, EffectAction as E, PhoneAction as P};
        match self {
            Self::Invoke { .. } | Self::CycleTool { .. } | Self::PreviousTool | Self::StepToolSetting { .. } | Self::SetBrushSize { .. }
            | Self::SelectBrush { .. } | Self::SelectEraserBrush { .. } | Self::SelectToolGroup { .. } | Self::SelectBrushSet { .. } | Self::ToggleOtherBrushes | Self::SelectLibrarySet { .. }
            | Self::MeasureHeader { .. } | Self::MeasureTitlebar { .. } | Self::MeasureWorkspaceBottom { .. } | Self::MeasurePanels { .. } | Self::MeasureDrawerTiles { .. }
            | Self::MeasureColumnDrawers { .. } | Self::MeasureColumnScroll { .. } | Self::MeasureCanvasBar { .. } | Self::RevealCanvasBar { .. } | Self::WindowFullscreen { .. }
            | Self::SystemMotionChanged { .. } | Self::SystemContrastChanged { .. } | Self::SystemThemeChanged { .. } | Self::SetTheme { .. } | Self::PenInput { .. } | Self::FileDrop { .. }
            | Self::Notice { .. } | Self::RestoreSettings { .. } | Self::RestoreSavedSettings { .. } | Self::RestoreWorkspace { .. } | Self::CompleteRequest { .. } | Self::CompleteRequestFailure { .. }
            | Self::PrepareExport { .. } | Self::SetGalleryAddedFolders { .. } | Self::SetGalleryLastView { .. } | Self::SetGalleryOrder { .. } | Self::SetGalleryFiles { .. }
            | Self::Gallery { .. } | Self::GallerySidebar { .. } | Self::GallerySidebarWidth { .. } | Self::TextEdit { .. } | Self::Text { .. } | Self::Balloon { .. } | Self::CorrectLine { .. } | Self::DrawingTabOrder { .. } | Self::WorkspaceManager { .. }
            | Self::Customize { .. } | Self::SelectPanelTab { .. } | Self::DragWorkspace { .. } | Self::BeginTabDrag { .. } | Self::ResizeFloating { .. } | Self::DoubleClickPanelHandle { .. }
            | Self::ResetColumnWidth { .. } | Self::MovePanel { .. } | Self::MoveGroup { .. } | Self::MoveColumn { .. } | Self::MoveTile { .. } | Self::DragDivider { .. } | Self::NudgeDivider { .. }
            | Self::Bubble { .. } | Self::ZoomTool { .. } | Self::SetZoom { .. } | Self::SetRotation { .. } | Self::SetRotationFromSlider { .. } | Self::SetZoomLocked { .. }
            | Self::SetRotationLocked { .. } | Self::SetRotationSnapping { .. } | Self::Navigator { .. } | Self::Color { .. } | Self::ColorEdit { .. } | Self::ColorContact { .. }
            | Self::ScopedColorContact { .. } | Self::ColorSlotMenu { .. } | Self::ColorPicker { action: ColorPickerAction::Toggle } | Self::PropertyColorMenu { .. } | Self::PropertyColorValue { .. }
            | Self::GradientColorMenu { .. } | Self::GradientColorValue { .. } | Self::PaletteCommand { .. } | Self::ShowClippedColors { .. } | Self::SetColor { .. } | Self::Layer { .. }
            | Self::SelectLayer { .. } | Self::SetLayerVisibility { .. } | Self::SetLayerOpacity { id: None, .. } | Self::LayerContextMenu { .. } | Self::LayerDropPreview { .. }
            | Self::LayerGesture { .. } | Self::Selection { .. } | Self::BrushLibrary { .. } | Self::FilterPicker { .. } | Self::Histogram { .. } | Self::PrintProof { .. }
            | Self::CommandSearch { .. } | Self::PressureCalibration { .. } | Self::TiltCalibration { .. } | Self::CurveEditor { target: CurveEditorTarget::Pressure { .. } | CurveEditorTarget::Tilt { .. }, .. }
            | Self::CanvasSize { .. } | Self::ImageSize { .. } | Self::OpenNewDrawing { .. } | Self::NewDrawing { .. } | Self::NewDocumentPreferences { .. } | Self::ColorEditor { .. } | Self::PalettePrompt { .. }
            | Self::PaperPicker { .. } | Self::FrequencySeparation { .. } | Self::SimplifyPaths { .. } | Self::TextShape { .. } | Self::ReleaseFingerObject | Self::OpenSettings { .. } | Self::Preferences { .. } | Self::CloseSettings
            | Self::ExportDialog { .. } | Self::RespondExportDialog { .. } | Self::RespondDocumentProperties { .. } | Self::ImportReport { .. } | Self::ImportPrompt { .. }
            | Self::SourceDialog { .. } | Self::ColorChangeDialog { .. } | Self::SavedProfile { .. } | Self::QuickMenu { .. } | Self::CloseSurfaces { .. } => true,
            Self::LayerEdit { action, .. } => action.admitted_without_control_offer(),
            Self::Phone { action } => match action {
                P::Capy | P::Menu | P::SettingsBar { .. } | P::SelectionToolBar | P::MenuSelect { .. } | P::MenuBack { .. } | P::MenuOpen { .. } | P::DismissSheet { .. } | P::BeginWorkspaceSwitch { .. }
                | P::ClearPendingWorkspaceSwitch | P::RemoveTool { .. } | P::InsertTools { .. } | P::MoveTool { .. } | P::Panel { .. } | P::Picker { .. }
                | P::Drawing { .. } | P::SwapSides | P::Metrics { .. } => true,
                P::Tool { .. } | P::ActivateTile { .. } | P::MenuActivate { .. } => false,
            },
            Self::Effect { action } => match action {
                E::Insert { .. } | E::InsertAttached { .. } | E::TryFilter { .. } | E::ImportPaper { .. } | E::AddPaper { .. } | E::RenamePaper { .. } | E::DeletePaper { .. } => true,
                E::Gesture { .. } | E::TrialScope { .. } | E::ApplyTrial { .. } | E::DiscardTrial { .. } | E::Set { .. } | E::Number { .. } | E::Reset { .. }
                | E::ImportLookup { .. } | E::LookupPreset { .. } | E::AutoLevels { .. } | E::TargetCurve { .. } | E::Calibrate { .. } | E::SelectPage { .. }
                | E::UseCurrentColor { .. } | E::LayerOpacity { .. } | E::Gradient { .. } | E::CurvePoint { .. } | E::CurveSelectPoint { .. } | E::CurveRemoveAt { .. }
                | E::CurveContact { .. } | E::CurveKey { .. } | E::CurveNumber { .. } => false,
            },
            Self::BrushSettings { action } => match action {
                B::Open | B::Close | B::Section { .. } | B::More { .. } | B::Search { .. } | B::PadSize { .. } | B::Drag { .. } | B::Measure { .. }
                | B::Focus { .. } | B::CancelRename | B::OpenPenInput { .. } | B::OpenPenDynamics { .. } | B::PointTilt { .. } | B::EditPenCurve { .. } | B::Pictures { .. } | B::PictureGroup { .. } | B::Menu { .. } => true,
                B::ResetSetting { .. } | B::Undo | B::Redo | B::ResetAll | B::ShowInToolPanel { .. } | B::Duplicate | B::SaveAsNew | B::BeginRename
                | B::Rename { .. } | B::Delete | B::UpdateDefault | B::SetColor { .. } | B::SetPenCurve { .. } | B::ChooseCurve { .. } | B::UseSharedCurve { .. }
                | B::SetPenAmount { .. } | B::AddPenBinding { .. } | B::RemovePenBinding { .. } | B::TogglePenInput { .. } | B::SetTipShape { .. }
                | B::SelectTipImage { .. } | B::ToggleTipImage { .. } | B::SetTipOrder { .. } | B::ImportTip { .. } | B::SelectTextureImage { .. } | B::ClearTexture { .. }
                | B::ImportTexture { .. } | B::SetPictureColors { .. } | B::SetType { .. } | B::SetStampStyle { .. } => false,
            },
            Self::Control { .. } | Self::ActivateTile { .. } | Self::ActivateHeaderItem { .. } | Self::DoubleClickTool { .. } | Self::ChooseToolVariant { .. } | Self::ToolSettingContact { .. }
            | Self::SetToolSetting { .. } | Self::ResetToolSetting { .. } | Self::ToggleSliderBookmark { .. } | Self::SetBrushOpacity { .. } | Self::SetBrushStrength { .. }
            | Self::SetLayerOpacity { id: Some(_), .. } | Self::ChooseSnappedShape { .. } | Self::Ruler { .. } | Self::TransformReference { .. } | Self::Tonal { .. } | Self::SetColorSampleSize { .. }
            | Self::ColorPicker { .. } | Self::CurveEditor { target: CurveEditorTarget::BrushInput { .. } | CurveEditorTarget::Effect { .. }, .. } => false,
        }
    }

    pub fn allowed_during_document_interaction(&self) -> bool {
        matches!(self,
            Self::PenInput { .. }
                | Self::SystemMotionChanged { .. }
                | Self::SystemContrastChanged { .. }
                | Self::RestoreSavedSettings { .. }
                | Self::CompleteRequest { .. }
                | Self::MeasurePanels { .. }
                | Self::MeasureCanvasBar { .. }
                | Self::RevealCanvasBar { .. }
                | Self::MeasureTitlebar { .. }
                | Self::MeasureWorkspaceBottom { .. }
                | Self::MeasureColumnDrawers { .. }
                | Self::MeasureDrawerTiles { .. }
                | Self::MeasureColumnScroll { .. }
                | Self::Phone { action: PhoneAction::Metrics { .. } }
        )
    }

    pub fn is_host_report(&self) -> bool {
        matches!(
            self,
            Self::PrepareExport { .. }
                | Self::Phone { action: PhoneAction::Metrics { .. } }
                | Self::PenInput { .. }
                | Self::LayerDropPreview { .. }
                | Self::CompleteRequest { .. }
                | Self::CompleteRequestFailure { .. }
                | Self::CloseSettings
                | Self::RestoreSettings { .. }
                | Self::RestoreSavedSettings { .. }
                | Self::SetGalleryAddedFolders { .. }
                | Self::SetGalleryLastView { .. }
                | Self::SetGalleryOrder { .. }
                | Self::SetGalleryFiles { .. }
                | Self::MeasureColumnDrawers { .. }
                | Self::MeasureDrawerTiles { .. }
                | Self::MeasureColumnScroll { .. }
                | Self::MeasurePanels { .. }
                | Self::MeasureCanvasBar { .. }
                | Self::RevealCanvasBar { .. }
                | Self::MeasureTitlebar { .. }
                | Self::MeasureHeader { .. }
                | Self::MeasureWorkspaceBottom { .. }
                | Self::SystemThemeChanged { .. }
                | Self::SystemMotionChanged { .. }
                | Self::SystemContrastChanged { .. }
                | Self::WindowFullscreen { .. }
        )
    }
}

pub trait WorkspaceAdmission {
    fn admitted_while_workspace_busy(&self) -> bool;
}

impl WorkspaceAdmission for UiAction {
    fn admitted_while_workspace_busy(&self) -> bool {
        self.is_host_report()
            || matches!(
                self,
                Self::WorkspaceManager { .. }
                    | Self::Invoke { command: CommandId::ApplyTransform | CommandId::CancelTransform }
                    | Self::DragWorkspace { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | Self::DragDivider { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
                    | Self::ResizeFloating { phase: ContactPhase::Up | ContactPhase::Cancel, .. }
            )
    }
}

impl WorkspaceAdmission for ContactPhase {
    fn admitted_while_workspace_busy(&self) -> bool {
        matches!(self, Self::Up | Self::Cancel)
    }
}

impl WorkspaceAdmission for layer_engine::PenPhase {
    fn admitted_while_workspace_busy(&self) -> bool {
        matches!(self, Self::Up | Self::Cancel)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactPhase {
    Down,
    Move,
    Up,
    Cancel,
}

/// Hosts refresh affected state fields and schedule canvas work or retained presentation.
#[must_use]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiChange {
    pub revision: u64,
    pub regions: u32,
    pub canvas_wake: bool,
    pub presentation_wake: bool,
    pub cancel_finger: Option<u64>,
    pub control_admitted: bool,
}
impl UiChange {
    pub fn needs_present(&self) -> bool { self.canvas_wake || self.presentation_wake }
    pub fn merged(self, later: UiChange) -> UiChange {
        UiChange {
            revision: self.revision.max(later.revision),
            regions: self.regions | later.regions,
            canvas_wake: self.canvas_wake || later.canvas_wake,
            presentation_wake: self.presentation_wake || later.presentation_wake,
            cancel_finger: later.cancel_finger.or(self.cancel_finger),
            control_admitted: self.control_admitted || later.control_admitted,
        }
    }
}
impl Serialize for UiChange {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut change = serializer.serialize_struct("UiChange", 3 + usize::from(self.cancel_finger.is_some()))?;
        if let Some(id) = self.cancel_finger { change.serialize_field("cancel_finger", &id)?; }
        change.serialize_field("revision", &self.revision)?;
        change.serialize_field("regions", &self.regions)?;
        change.serialize_field("canvas_wake", &self.needs_present())?;
        change.end()
    }
}
#[cfg(test)]
mod ui_change_tests {
    use super::*;
    #[test]
    fn presentation_demand_preserves_the_three_field_wire_contract() {
        for (canvas_wake, presentation_wake, wake) in [
            (false, false, false), (true, false, true), (false, true, true), (true, true, true),
        ] {
            let change = UiChange { revision: 7, regions: regions::SETTINGS, canvas_wake, presentation_wake, ..Default::default() };
            assert_eq!(change.needs_present(), wake);
            assert_eq!(serde_json::to_value(change).unwrap(), serde_json::json!({
                "revision": 7, "regions": regions::SETTINGS, "canvas_wake": wake,
            }));
        }
    }
}
pub mod regions {
    pub const LAYOUT: u32 = 1;
    pub const BRUSH: u32 = 2;
    pub const DOCUMENT: u32 = 4;
    pub const COMMANDS: u32 = 8;
    pub const SETTINGS: u32 = 16;
    pub const CAMERA: u32 = 32;
    pub const HOST: u32 = 64;
    pub const CUSTOMIZATION: u32 = 128;
    pub const COLOR_PREVIEW: u32 = 256;
    pub const COMMAND_SEARCH: u32 = 512;
    pub const CANVAS_BAR: u32 = 1024;
    pub const HISTOGRAM: u32 = 2048;
    pub const PRESSURE_CALIBRATION: u32 = 4096;
    pub const BUBBLES: u32 = 8192;
    pub const TILT_CALIBRATION: u32 = 16384;
    pub const CANVAS_BAR_GEOMETRY: u32 = 32768;
    pub const SETTINGS_BAR: u32 = 65536;
    pub const ALL: u32 = 131071;
}

#[cfg(test)]
pub(crate) fn icon_ships(icon: &str) -> bool {
    let icon = icon.strip_prefix("layer-").and_then(|name| name.strip_suffix("-symbolic")).unwrap_or(icon);
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/icons/layer-{icon}-symbolic.svg"))
        .is_file()
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    fn required_icons() -> std::collections::BTreeSet<&'static str> {
        CommandId::ALL
            .into_iter()
            .filter_map(CommandId::icon)
            .chain(CursorShape::CHOICES.map(CursorShape::icon))
            .chain(BrushOutline::CHOICES.map(BrushOutline::icon))
            .chain(ZenIcon::CHOICES.iter().map(|(icon, _)| icon.icon()))
            .chain(Panel::ALL.into_iter().map(Panel::icon))
            .chain(brush_categories().map(|c| c.icon))
            .chain(layer_core::bundled_effect_catalog().filters().iter().map(|e| e.icon.as_ref()))
            .collect()
    }

    #[test]
    fn bundled_filters_have_specific_icons_and_catalog_assets_ship() {
        for icon in required_icons() {
            assert!(icon_ships(icon), "{icon}: missing asset");
        }
        let mut meanings = std::collections::BTreeSet::new();
        for filter in layer_core::bundled_effect_catalog().filters() {
            assert_ne!(filter.icon.as_ref(), "adjustments", "{} must not use the picker icon", filter.program.id);
            assert!(meanings.insert(filter.icon.as_ref()), "Different filters need recognizable identities");
        }
    }

    #[test]
    fn workspace_restore_action_preserves_the_host_json_contract() {
        let workspace = WorkspaceState::default();
        let expected = serde_json::json!({
            "type": "restore_workspace",
            "workspace": workspace,
        });
        let action = UiAction::RestoreWorkspace {
            workspace: Box::new(workspace),
        };
        assert_eq!(serde_json::to_value(&action).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<UiAction>(expected).unwrap(),
            action
        );
    }

    #[test]
    fn command_icons_ship_and_editing_semantics_are_distinct() {
        assert_eq!(CommandId::ALL.into_iter().filter(|command| command.icon().is_none()).collect::<Vec<_>>(),
            [CommandId::CenterZoomClicks, CommandId::ScaleOutlineWidths]);
        for command in CommandId::ALL {
            if let Some(icon) = command.icon() { assert!(icon_ships(icon), "{command:?}: missing SVG"); }
        }
        // These actions previously shared misleading glyphs in both hosts.
        for commands in [
            &[
                CommandId::ClearLayer,
                CommandId::Eraser,
                CommandId::DeleteLayer,
            ][..],
            &[
                CommandId::Lasso,
                CommandId::SelectAll,
                CommandId::Deselect,
                CommandId::InvertSelection,
            ],
            &[CommandId::FitCanvas, CommandId::ScaleRotate, CommandId::TransformSelectionOutline],
            &[CommandId::GrowSelection, CommandId::ShrinkSelection, CommandId::FeatherSelection, CommandId::BorderSelection, CommandId::SmoothSelection],
            &[CommandId::Fill, CommandId::FillSelection],
            &[CommandId::Undo, CommandId::CancelTransform],
            &[CommandId::RotateLeft, CommandId::RotateImageLeft],
            &[CommandId::RotateRight, CommandId::RotateImageRight],
            &[CommandId::FlipHorizontal, CommandId::FlipImageHorizontal],
            &[CommandId::FlipVertical, CommandId::FlipImageVertical],
            &[CommandId::CanvasSize, CommandId::ImageSize, CommandId::CropFitContent, CommandId::FitCanvas],
            &[CommandId::TransformNearest, CommandId::TransformBilinear, CommandId::TransformBicubic, CommandId::TransformLanczos],
            &[CommandId::ColorMixOklab, CommandId::ColorMixLinear, CommandId::ColorMixClassic, CommandId::ColorMixPaint],
            &[CommandId::TaperAuto, CommandId::TaperOff, CommandId::TaperFixed, CommandId::TaperProportional],
        ] {
            let icons: std::collections::BTreeSet<_> = commands.iter().map(|c| c.icon()).collect();
            assert_eq!(
                icons.len(),
                commands.len(),
                "different operations need distinct symbols"
            );
        }
    }
}

pub fn normalize_search(text: &str) -> String { search::normalize(text) }

pub mod color_feature_copy;
pub mod color_comparison;
pub mod common_copy;
pub use common_copy::CommonCopy;
pub use keymaps::{shortcut_default_caption, modifier_hold_help};

pub mod native_copy;
pub use native_copy::{NativeCopy, NativeCaption, RecoveryCopy, ShortcutCopy};
pub mod document_properties;
pub use document_properties::{DocumentPropertiesPublished, DocumentPropertiesView, document_properties};
pub mod import_report;
pub use import_report::{
    IMPORT_REPORT_DIALOG_SIZE, ImportCompareBarView, ImportReportAction, ImportReportLayerEntry,
    ImportReportRowView, ImportReportSectionView, ImportReportView, LayerImportNoteView,
    PSD_ERROR_PLACE_NO_IMAGE, PSD_ERROR_TOO_LARGE, encode_psd_import_error,
    SVG_ERROR_PENDING_FONTS, encode_svg_import_error, format_import_report_short_summary, localize_psd_error,
    psd_import_error_message_id,
};
pub use layer_color::{DocumentInfo, InspectedDocumentInfo};
pub mod color_feature_error;
pub use color_feature_error::ColorFeatureError;

pub mod list_drop;
