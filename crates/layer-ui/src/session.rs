use crate::interaction::{Interaction, PointerContact};
use crate::layout::DividerDrag;
use crate::*;
use layer_core::{DefaultBrushPreset, Document, LayerKind, StrokeTool};
#[cfg(test)]
use layer_core::default_brush;
use layer_engine::{CanvasEngine, InputProducer, PenEvent, PenPhase, input_queue};
use layer_render::{CanvasRenderer, FrameDemand};
use layer_core::authored::{OccurrenceHandle, OccurrenceContent, SourceTarget};

pub fn occurrence_token(handle: OccurrenceHandle) -> u64 { u64::from(handle.index()) + 1 }
pub fn occurrence_handle(token: u64) -> Result<OccurrenceHandle, String> {
    let index = token.checked_sub(1).and_then(|index| u32::try_from(index).ok()).ok_or("Invalid layer identity")?;
    Ok(OccurrenceHandle::from_index(index))
}
#[path = "response_calibration.rs"]
pub(crate) mod response_calibration;
#[path = "tilt_calibration.rs"]
pub(crate) mod tilt_calibration;
#[path = "pressure_calibration.rs"]
pub(crate) mod pressure_calibration;
#[path = "art_layers.rs"]
mod art_layers;
#[path = "object_motion.rs"]
mod object_motion;
#[path = "color_picker_session.rs"]
mod color_picker_session;
#[path = "effect_analysis.rs"]
mod effect_analysis;
#[path = "histogram.rs"]
mod histogram;
pub use histogram::{HistogramAction, HistogramMenuKind, HistogramToggleKind, HistogramView};
#[path = "calibration.rs"]
pub(crate) mod calibration;
#[path="targeted_curve.rs"]
mod targeted_curve;
#[path = "navigation.rs"]
mod navigation;
#[path = "held_actions.rs"]
mod held_actions;
#[path = "color_history_session.rs"]
mod color_history_session;
use held_actions::{ERASER_END, merge_change};
#[path = "canvas_transition.rs"]
mod canvas_transition;
use canvas_transition::CanvasTransition;
pub use renderer_lifecycle::{CanvasNotice, LaunchMark, LaunchReadiness, LaunchView, LAUNCH_CAPTION_DELAY_MS, LAUNCH_REVEAL_MS,
    LAUNCH_MARK_SIZE, LAUNCH_MARK_MAX_FRACTION, LAUNCH_CAPTION_GAP, LAUNCH_CAPTION_SIZE, LAUNCH_CAPTION_COLOR_ROLE,
    launch_mark_size};
#[path = "session_bubbles.rs"]
mod session_bubbles;
#[path = "session_brush_settings.rs"]
mod session_brush_settings;
#[path = "zen_peek.rs"]
mod zen_peek;
#[path = "edge_contacts.rs"]
mod edge_contacts;
#[path = "tool_slots.rs"]
mod tool_slots;
pub use tool_slots::{ToolSlotId, ToolVariant, ToolSlotMemory};
use tool_slots::ToolControlGroup;
#[path = "gesture_input.rs"]
mod gesture_input;
#[path = "layer_gestures.rs"]
pub(super) mod layer_gestures;
#[path = "source_edit.rs"]
pub(crate) mod source_edit;
#[path = "document_color_edit.rs"]
mod document_color_edit;
pub use document_color_edit::ProofMode;
#[path = "screen_status.rs"]
mod screen_status;
pub use screen_status::{ScreenDetails, ScreenState};
pub(crate) use screen_status::screen_headroom_text;
#[path = "figures.rs"]
pub(crate) mod figures;
#[path = "operation.rs"]
pub(crate) mod operation;
#[path = "liquify.rs"]
mod liquify;
#[path = "crop.rs"]
mod crop;
#[path = "clone_source.rs"]
mod clone_source;
#[path = "tonal_selection.rs"]
pub(crate) mod tonal_selection;
#[path = "selection_tools.rs"]
pub(crate) mod selection_tools;
pub use selection_tools::{SelectionTool, SelectionConstraint, SelectionOptions, SelectionMode};
#[path = "painted_selections.rs"]
mod painted_selections;
#[path = "vector_lines.rs"]
mod vector_lines;
#[path = "vector_moves.rs"]
mod vector_moves;
#[path = "vector_paths.rs"]
mod vector_paths;
#[path = "vector_points.rs"]
mod vector_points;
#[path = "vector_properties.rs"]
mod vector_properties;
#[path = "transform_frame.rs"]
mod transform_frame;
#[path = "deferred_edits.rs"]
mod deferred_edits;
pub use deferred_edits::DocumentSwitch;
#[path = "finger_input.rs"]
mod finger_input;
pub use painted_selections::SelectionBrushOptions;
#[path = "selection_masks.rs"]
mod selection_masks;
#[path = "canvas_size.rs"]
mod canvas_size;
pub use canvas_size::{CanvasAnchor, CanvasAnchorChoice, CanvasSizeAction, CanvasSizeUnit, CanvasSizeView, CanvasUnitChoice};
#[path = "image_size.rs"]
mod image_size;
pub use image_size::{ImageResample, ImageResampleChoice, ImageSizeAction, ImageSizeView};
#[path = "new_drawing_dialog.rs"]
mod new_drawing_dialog;
#[path = "color_editor_dialog.rs"]
mod color_editor_dialog;
pub use color_editor_dialog::{ColorChipView, ColorEditTarget, ColorEditorDialogAction, ColorEditorDialogView};
pub use new_drawing_dialog::{NewDrawingAction, NewDrawingChoice, NewDrawingCopy, NewDrawingDialogView, NewDrawingDrawerView, NewDrawingOrder, PaperChoice, PaperColorChoice, PaperColorDrawerView, PaperReliefView, PresetBrowserView, PresetSaveView, PresetTabView, PresetTileView, ResolutionChoice, SheetView};
#[path = "image_geometry.rs"]
mod image_geometry;
#[path = "selection_properties.rs"]
mod selection_properties;
pub use selection_masks::{SelectionAction, SelectionDisplayOptions, MaskEditingView, SelectionMenu};
#[path = "region_tools.rs"]
mod region_tools;
pub use region_tools::{FillScope,FillGestureView,FillPillView};
#[path = "rulers.rs"]
pub(crate) mod rulers;
#[path = "canvas_bar.rs"]
mod canvas_bar;
#[path = "notices.rs"]
mod notices;
#[path = "selection_pixels.rs"]
mod selection_pixels;
#[path = "merges.rs"]
mod merges;
#[path = "layer_conversions.rs"]
mod layer_conversions;
#[path = "blending.rs"]
mod blending;
#[path = "retouch_layers.rs"]
mod retouch_layers;
pub use retouch_layers::{FrequencySeparationAction, FrequencySeparationView};
#[path = "selection_refine.rs"]
mod selection_refine;
pub use selection_refine::{RefineKind, SelectionRefineView};
#[path = "clipboard.rs"]
mod clipboard;
#[path = "object_editing.rs"]
mod object_editing;
pub use object_editing::{object_handle, object_token};
pub use source_edit::SourceUse;
pub use clipboard::{clipboard_document, clipboard_color_changes, ClipboardCapture, LARGE_CLIP_PIXELS, PasteMode, PixelClip};
pub use notices::{Notice, NoticeAction, NoticeActionId, refusal_message};
pub use canvas_bar::{CANVAS_BAR_REAPPEAR_MS, CanvasBarActionState, CanvasBarContext, CanvasBarDropdown, CanvasBarMenuId, CanvasBarItem, CanvasBarKind, CanvasBarMenu, CanvasBarLayout, CanvasBarPresentation, CanvasBarMeasure, CanvasBarPlacement, CanvasBarSide, CanvasBarView, place_canvas_bar};
pub use art_layers::{
    GradientToolSettings, ImageLayerDestination, ImagePlacementContext, LayerAction, LayerCanvasTool, LayerControls, LayerDropBand, LayerDropHint, LayerDropPosition, LayerDropProbe, LayerDropReceipt, LayerDropSurface, LayerFooterButton, LayerFooterSlot, LayersView, RegionSource, image_drop_position, layer_footer_overflow,
};
#[path = "application_menu.rs"]
mod application_menu;
#[path = "command_catalog.rs"]
mod command_catalog;
pub use command_catalog::{COMMAND_SEARCH_STYLE, CommandSearchStyle, CommandDescriptor, CommandFocus, CommandParameter, CommandSearchAction, CommandSearchView, ToolCategory};
#[path = "document_files.rs"]
mod document_files;
#[path = "session_recovery.rs"]
pub mod session_recovery;
#[path = "session_destination.rs"]
pub mod session_destination;
#[path = "workspace_session.rs"]
mod workspace_session;
pub use application_menu::{ApplicationLink, ApplicationMenu, MenuPageId, ZoomMenu, NAVIGATOR_COMMANDS, X11_SUPPORT_LINK};
pub use workspace_session::PreparedWorkspace;
#[path = "effects.rs"]
pub(crate) mod effects;
#[path = "filter_previews.rs"]
mod filter_previews;
pub use filter_previews::{FilterPreviewCache, FilterPreviewStatus, FilterPreviewUpdate};
#[path = "filter_loading.rs"]
mod filter_loading;
#[path = "renderer_lifecycle.rs"]
mod renderer_lifecycle;
pub use renderer_lifecycle::ThumbnailRequests;
pub use document_files::*;
pub use effects::{
    GradientDestination, GradientEdit, GradientControls, GradientTrack, GradientStopContact, AdjustmentChoice, EffectAction, FilterCategoryChoice, FilterPickerAction, FilterPickerState,
    LayerPropertiesView, LayerPaper, PaperPickerView, PaperTileView, PropertyDisclosure, LayerDrawerSizing, PropertyControl, PropertyKind, PropertyPageView, PropertyActionView, PropertyHeaderPart, CurveAxis, CurveAxisView, CurveControls, CurveCoordinateControl, CurveDomain,
};
pub use filter_loading::FilterLoadState;

#[derive(Clone, Copy)]
struct WorkspaceDrag {
    original: DockItem,
    item: DockItem,
    panel: Panel,
    source: Bounds,
    detach_bounds: Bounds,
    source_is_icon: bool,
    torn_off: bool,
    floating: Option<u32>,
    /// The retained drag presentation can overflow the workspace. Keep this
    /// size independent of content measurements and the fitted saved layout.
    preview: Option<Bounds>,
    offset: [f32; 2],
    press: [f32; 2],
    chrome_visible: bool,
    moved: bool,
    drawer: Option<DrawerAnchor>,
    position: [f32; 2],
    viewport: [f32; 2],
}
#[derive(Clone, Copy)]
struct FloatingResize {
    group: u32,
    edge: ResizeEdge,
    start: Bounds,
    press: [f32; 2],
}

#[derive(Clone, PartialEq)]
struct CustomizationLayoutKey {
    panels: Vec<(Panel, customization::PanelContent, bool)>,
    phone: Option<Vec<ToolbarTile>>,
    header_entries: Option<[Vec<u32>; 3]>,
    target_validity: Option<Result<(), String>>,
}
impl CustomizationLayoutKey {
    fn matches(&self, layout: &DockLayout) -> bool {
        self.panels.len() == layout.panels.len()
            && self.phone.as_ref().is_none_or(|phone| layout.phone.as_ref() == Some(phone))
            && self.panels.iter().zip(&layout.panels).all(|((id, content, visible), panel)|
                *id == panel.id && content == &panel.content && *visible == layout.panel_group(panel.id).is_some())
            && self.header_entries.as_ref().is_none_or(|zones| zones.iter().zip(&layout.header.zones).all(|(ids, entries)|
                ids.len() == entries.len() && ids.iter().zip(entries).all(|(id, entry)| *id == entry.id)))
    }
    fn new(layout: &DockLayout) -> Self {
        Self {
            panels: layout.panels.iter().map(|p| (p.id, p.content.clone(), layout.panel_group(p.id).is_some())).collect(),
            header_entries: Default::default(),
            phone: None,
            target_validity: None,
        }
    }
}
struct WorkspaceMenuCopy {
    panels: Vec<(Panel, customization::PanelContent)>,
    managed: bool,
    labels: Vec<(Panel, String)>,
    restored: [String; 2],
}
type CustomizationPromptCopy = (customization::ToolbarPrompt, CustomizationLayoutKey, String, Option<String>, std::sync::Arc<customization::ToolbarPromptView>);
#[derive(Default)]
struct CustomizationCopy {
    picker: Option<(customization::ToolPicker, CustomizationLayoutKey, std::sync::Arc<ToolPickerView>)>,
    prompt: Option<CustomizationPromptCopy>,
    manager: Option<(customization::ToolbarManager, CustomizationLayoutKey, std::sync::Arc<customization::ToolbarManagerView>)>,
    header_tools: Vec<(ToolbarControl, String)>,
    color_picker_buttons: Vec<(ToolbarControl, std::sync::Arc<str>)>,
    workspace_labels: Option<std::sync::Arc<WorkspaceMenuCopy>>,
}
#[derive(Clone, Copy, Default)]
struct IdleGates {
    document: bool,
    navigation: bool,
    workspace: bool,
}
/// A host-owned session: call inline or put the entire owner behind a host
/// worker's message boundary. It never creates threads or calls UI callbacks.
pub struct UiSession<R: CanvasRenderer> {
    asset_writer:std::sync::Mutex<crate::asset_store::DrawingAssets>,
    pressure_calibration: pressure_calibration::Calibration,
    tilt_calibration: Box<tilt_calibration::Calibration>,
    tilt_meter_changed: bool,
    pressure_meter_changed: bool,
    screen_headroom: std::cell::RefCell<Option<(UiLanguage, u32, std::sync::Arc<str>)>>,
    histogram_captions: [Option<histogram::HistogramCaptionKey>; 3],
    histogram: histogram::Statistics,
    effect_analyses: effect_analysis::Analyses,
    tonal_histogram: histogram::Statistics,
    auto_levels:Option<calibration::AutoLevels>,
    targeted_curve:Option<targeted_curve::TargetedCurve>,
    localization_generation: u64,
    renderer_generation: u64,
    preferences_revision: u64,
    panel_measurements: crate::panel_measurements::PanelMeasurementCache,
    panel_copy: Vec<(Panel, std::sync::Arc<customization::PanelCopy>)>,
    customization_copy: std::cell::RefCell<CustomizationCopy>,
    command_search: command_catalog::CommandSearch,
    engine: CanvasEngine<R>,
    state: UiState,
    last_toolbar_context: Option<ToolbarContext>,
    frame_commands_pending: bool,
    published_idle: IdleGates,
    pub(crate) brush_stamps: crate::toolbar_preview::StampRequests,
    canvas_bar: canvas_bar::CanvasBarState,
    notices: notices::Notices,
    pen: InputProducer<PenEvent>,
    pen_input: layer_engine::PenInput,
    finger: finger_input::FingerInput,
    input_pending: bool,
    host_requests_changed: bool,
    pen_contact: bool,
    discarded_contacts: Vec<u64>,
    rendering_suspended: bool,
    window_hidden: bool,
    frame_clock: Option<(u64, web_time::Instant)>,
    storage_activity:layer_core::package::session_store::CompactionActivity,
    drawing_switch_pending: bool,
    launch_finished: bool,
    launch_revealing: bool,
    workspace_attention: bool,
    host_attention: bool,
    touch: TouchGesture,
    navigation: navigation::Navigation,
    navigator_drag: Option<[f32; 2]>,
    effect_gesture: Option<effects::EffectGesture>,
    preview_target: u64,
    paper_preview: effects::PaperPreview,
    papers: crate::paper_library::PaperLibrary,
    pub(crate) profiles: crate::saved_profiles::SavedProfiles,
    object_motion: Option<object_motion::ObjectMotion>,
    property_editor:effects::PropertyEditorState,
    pub(crate) layer_drop_receipt: Option<std::sync::Arc<crate::LayerDropReceipt>>,
    pub(crate) layer_context_receipt: Option<std::sync::Arc<crate::LayerContextReceipt>>,
    sdr_gesture: Option<layer_core::color::hdr::SdrRendition>,
    last_proof_mode: Option<ProofMode>,
    proof_setup_pending: bool,
    filter_previews: filter_previews::Previews,
    eyedropper: crate::eyedropper::Eyedropper,
    region_tools: region_tools::RegionTools,
    canvas_transition: CanvasTransition,
    selection_tools: selection_tools::SelectionTools,
    tonal_tools: tonal_selection::TonalTools,
    painted_selections: painted_selections::PaintedSelections,
    vector_lines: vector_lines::VectorLines,
    vector_moves: vector_moves::VectorMoves,
    vector_paths: vector_paths::VectorPaths,
    vector_points: vector_points::VectorPoints,
    figure_options: figures::FigureOptions,
    brush_settings: Option<crate::brush_settings::BrushSettingsSession>,
    brush_pad: Option<crate::toolbar_preview::PadGeometry>,
    deferred_edits: std::collections::VecDeque<deferred_edits::DeferredEdit>,
    wet_waits: deferred_edits::WetWaits,
    switch_contacts: deferred_edits::SwitchContacts,
    selection_masks: selection_masks::SelectionMasks,
    canvas_size: Option<canvas_size::CanvasSizeDraft>,
    image_size: Option<image_size::ImageSizeDraft>,
    new_drawing: Option<new_drawing_dialog::NewDrawingDialog>,
    color_editor: Option<color_editor_dialog::ColorEditorDialog>,
    new_drawing_order: Option<NewDrawingOrder>,
    frequency_separation: Option<retouch_layers::SeparationDraft>,
    content_bounds: image_geometry::ContentBounds,
    conversion: Option<layer_conversions::PendingConversion>,
    rulers: rulers::RulerInteraction,
    retouch: clone_source::RetouchState,
    operation: operation::Operation,
    objects: object_editing::ObjectEditing,
    system_theme: Theme,
    system_accent: Option<HexColor>,
    platform_prediction_available: Option<bool>,
    logical_viewport: Option<[f32; 2]>,
    initial_fit: bool,
    restored_view: Option<(session_recovery::SessionCamera, u64)>,
    preparation_context: Option<layer_render::PreparationContext>,
    toolbar_brushes: Vec<layer_core::BrushSnapshot>,
    automatic_camera_revision: u64,
    workspace_view_revision: Option<u64>,
    divider_drag: Option<(u32, DividerDrag)>,
    edge_contacts: edge_contacts::EdgeContacts,
    floating_resize: Option<FloatingResize>,
    floating_auto_fit: Vec<(u32, Vec<Panel>)>,
    workspace_drag: Option<WorkspaceDrag>,
    bubble_state: session_bubbles::Bubbles,
    color_history: color_history_session::ColorHistories,
    zen_peek: zen_peek::ZenPeek,
    workspace_tab_drag: Option<crate::tab_drag::TabDrag>,
    workspace_drag_tabs: std::sync::Arc<[TabHit]>,
    workspace_model_revision: u64,
    workspace_content_revision: u64,
    workspace_history: workspace::WorkspaceHistory,
    workspace_transition: bool,
    workspace_read_only: bool,
    workspace_preview: Option<WorkspaceState>,
    pub(crate) managed_workspace: Option<ManagedWorkspace>,
    interaction: Interaction,
    cursor: cursor::Cursor,
    next_request: u32,
    layer_interaction: art_layers::LayerInteraction,
    layer_preview_revisions: art_layers::PreviewRevisions,
    effect_catalog: layer_core::EffectCatalog,
    pending_filters: Option<filter_loading::Pending>,
    tools: tools::ToolMemory,
    tool_origin: Option<(DrawerAnchor, tool_slots::ToolControlGroup)>,
    pending_tool_drawer: Option<(DrawerAnchor, DrawerAnchor, ToolVariant)>,
    files: document_files::DocumentFiles,
}

enum TransformChoice {
    Mode(operation::TransformMode),
    Interpolation(layer_core::Interpolation),
    Cells([u16; 2]),
}
fn transform_choice(command: CommandId) -> Option<TransformChoice> {
    use operation::TransformMode::*;
    use layer_core::Interpolation::*;
    let cells = layer_core::MeshMap::PRESETS;
    Some(match command {
        CommandId::TransformFree => TransformChoice::Mode(Free),
        CommandId::TransformDistort => TransformChoice::Mode(Distort),
        CommandId::TransformWarp => TransformChoice::Mode(Warp),
        CommandId::TransformNearest => TransformChoice::Interpolation(Nearest),
        CommandId::TransformBilinear => TransformChoice::Interpolation(Linear),
        CommandId::TransformBicubic => TransformChoice::Interpolation(Bicubic),
        CommandId::TransformLanczos => TransformChoice::Interpolation(Lanczos),
        CommandId::WarpGridThree => TransformChoice::Cells(cells[0]),
        CommandId::WarpGridFour => TransformChoice::Cells(cells[1]),
        CommandId::WarpGridFive => TransformChoice::Cells(cells[2]),
        _ => return None,
    })
}

pub(super) fn vector_eraser(command: CommandId) -> Option<crate::settings::VectorEraser> {
    use crate::settings::VectorEraser;
    Some(match command {
        CommandId::EraseTouchedPart => VectorEraser::TouchedPart,
        CommandId::EraseWholePaths => VectorEraser::WholePaths,
        CommandId::EraseToIntersection => VectorEraser::ToIntersection,
        _ => return None,
    })
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn asset_writer(&self)->AssetWriter {self.asset_writer.lock().unwrap().writer.clone()}
    pub fn storage_failed(&self,error:String) {self.asset_writer.lock().unwrap().store.fail(error);}
    pub fn image_import_writer(&self)->Result<AssetWriter,String> {
        let writer=self.asset_writer();
        if self.pasting_new_image() {writer.fork()}else {Ok(writer)}
    }
    pub fn install_asset_store(&self,resolver:crate::AssetResolver,binding:layer_core::package::session_store::DrawingStore)->Result<layer_core::package::session_store::DrawingStore,String> {
        let mut assets=self.asset_writer.lock().unwrap();
        let binding=assets.install(resolver,self.engine.document().memory().storage(),binding)?;
        self.engine.document().memory().bind_storage(binding.clone())?;Ok(binding)
    }
    pub fn bind_asset_writer(&self,writer:AssetWriter)->Result<(),String> {
        if let Some(binding)=writer.binding() {self.engine.document().memory().bind_storage(binding)?;}
        self.asset_writer.lock().unwrap().adopt(writer)
    }
    pub fn blank(renderer: R, viewport: [u32; 2], platform: Platform) -> Result<Self, String> {
        Self::blank_localized(renderer, viewport, platform, Localizer::shared(UiLanguage::English))
    }

    pub fn blank_localized(renderer: R, viewport: [u32; 2], platform: Platform, localization: std::sync::Arc<Localizer>) -> Result<Self, String> {
        Self::blank_on_screen(renderer, viewport, platform, localization, None)
    }

    pub fn blank_on_screen(renderer: R, viewport: [u32; 2], platform: Platform, localization: std::sync::Arc<Localizer>, screen: Option<ScreenInfo>) -> Result<Self, String> {
        let mut session = Self::new_localized(renderer, crate::startup_drawing(screen, &localization)?, viewport, platform, localization)?;
        session.mark_startup_drawing();
        Ok(session)
    }

    pub fn blank_with_settings(renderer: R, viewport: [u32; 2], platform: Platform, localization: std::sync::Arc<Localizer>,
        settings: Settings, screen: Option<ScreenInfo>) -> Result<Self, String> {
        let mut session = Self::blank_on_screen(renderer, viewport, platform, localization, screen)?;
        session.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) })?;
        Ok(session)
    }

    pub fn new(renderer: R, document: Document, viewport: [u32; 2], platform: Platform) -> Result<Self, String> {
        Self::new_localized(renderer, document, viewport, platform, Localizer::shared(UiLanguage::English))
    }

    pub fn localization(&self) -> &std::sync::Arc<Localizer> {
        &self.state.localization
    }

    pub fn paper_preview(&self, id: &str) -> Option<std::sync::Arc<[u8]>> { self.papers.preview(id) }
    pub fn localization_generation(&self) -> u64 { self.localization_generation }
    pub fn renderer_generation(&self) -> u64 { self.renderer_generation }
    pub fn preferences_revision(&self) -> u64 { self.preferences_revision }

    pub fn workspace_interaction_active(&self) -> bool {
        self.divider_drag.is_some() || self.floating_resize.is_some()
            || self.workspace_drag.is_some() || self.workspace_tab_drag.is_some()
    }

    pub fn chrome_in_motion(&self, native_animation_active: bool) -> bool {
        native_animation_active || self.workspace_transition
            || self.workspace_interaction_active() || self.bubble_state.chrome_in_motion()
            || self.interaction.axes.active()
            || self.interaction.pointer.is_some_and(|pointer| pointer.navigation.is_some_and(|contact| contact.dragged))
    }

    pub fn camera(&self) -> &crate::Camera { &self.state.camera }

    pub fn workspace_view_unchanged(&self) -> bool {
        self.workspace_interaction_active()
            && self.workspace_view_revision==Some(self.state.camera.revision)
    }

    fn sync_workspace_view(&mut self) {
        if self.workspace_interaction_active() {
            if self.workspace_view_revision.is_none() {self.workspace_view_revision=Some(self.state.camera.revision);}
        } else {self.workspace_view_revision=None;}
    }

    pub fn localization_input_busy(&self) -> bool {
        self.pressure_calibration.input_busy() || self.tilt_calibration.editor.input_busy() || !self.canvas_idle() || self.input_pending || self.touch.is_active()
            || self.interaction.pointer.is_some() || self.interaction.facts.held
            || self.interaction.facts.dragging || self.interaction.axes.active()
            || self.operation.dragging() || self.operation.nudging() || self.navigator_drag.is_some()
            || self.workspace_interaction_active()
    }

    pub fn set_localization(&mut self, localization: std::sync::Arc<Localizer>) -> bool {
        if self.localization().language() == localization.language() { return false; }
        self.state.localization = localization;
        self.localization_generation += 1;
        self.preferences_revision += 1;
        self.panel_copy.clear();
        *self.customization_copy.get_mut() = CustomizationCopy::default();
        self.refresh_document_file_localization();
        self.refresh_size_localization();
        self.refresh_new_drawing();
        self.refresh_pressure_calibration();
        self.refresh_tilt_calibration();
        self.refresh_brush_settings();
        self.state.preferences.set_localization(&self.state.settings, self.state.platform, &self.state.localization);
        self.state.customization.set_localization(&self.state.localization);
        self.state.filter_load.set_localization(&self.state.localization);
        let l = &self.state.localization;
        self.state.filter_picker.search_label = l.text(MessageId::RESOURCES_SEARCH_FILTERS);
        self.state.filter_picker.empty_label = l.text(MessageId::RESOURCES_NO_MATCHING_FILTERS);
        self.state.adjustments = effects::catalog(&self.effect_catalog, &self.state.filter_picker, l);
        self.state.filter_categories = effects::categories(&self.effect_catalog, l);
        self.refresh_layer_presentation();
        self.state.commands.clear();
        self.refresh_commands();
        self.refresh_shortcuts(true);
        self.refresh_command_search_localization();
        self.refresh_notice_localization();
        self.histogram_copy();
        self.refresh_screen_view();
        self.update_canvas_bar(None);
        self.state.revision += 1;
        self.workspace_model_revision = self.state.revision;
        self.workspace_content_revision = self.state.revision;
        true
    }

    pub fn new_localized(renderer: R, document: Document, viewport: [u32; 2], platform: Platform, localization: std::sync::Arc<Localizer>) -> Result<Self, String> {
        if (!document.artwork.objects.is_empty() || document.artwork.paint.iter().any(|(_, _, source)| source.base.is_some())) && !renderer.supports_tiled_sources() {
            return Err("This renderer does not support tiled photo documents".into());
        }
        let camera = Camera::new([document.composition().size[0], document.composition().size[1]], viewport);
        let (pen, input) = input_queue(8192);
        let mut engine = CanvasEngine::new(
            renderer,
            document,
            input,
            camera.view(),
            camera.input_transform(),
        )
        .map_err(|e| e.to_string())?;
        let mut colors = ColorState::default();
        colors.set_rgb_space(engine.document().composition().color.space)?;
        colors.set_document_depth(engine.document().composition().color.depth)?;
        let brush = tools::ToolMemory::default().brush_in(DefaultBrushPreset::Pencil as u32, engine.document().composition().color.space)?;
        engine.set_brush(brush.clone()).map_err(error)?;
        engine.set_paint_color(colors.definition());
        let effect_catalog = layer_core::bundled_effect_catalog().clone();
        effects::validate_catalog_labels(&effect_catalog, &localization)?;
        engine.set_pressure_curve(Settings::default().pressure_curve.into());
        let mut session = Self {
            asset_writer:Default::default(),
            pressure_calibration: Default::default(),
            tilt_calibration: Default::default(),
            tilt_meter_changed: false,
            pressure_meter_changed: false,
            screen_headroom: Default::default(),
            histogram_captions: Default::default(),
            histogram: Default::default(),
            effect_analyses: Default::default(),
            tonal_histogram: Default::default(),
            auto_levels:None,
            targeted_curve:None,
            localization_generation: 0,
            renderer_generation: 0,
            preferences_revision: 0,
            panel_copy: Default::default(),
            panel_measurements: Default::default(),
            customization_copy: Default::default(),
            command_search: Default::default(),
            engine,
            pen,
            input_pending: false,
            host_requests_changed: false,
            pen_contact: false,
            pen_input: Default::default(),
            finger: finger_input::FingerInput::new(platform),
            discarded_contacts: Vec::new(),
            rendering_suspended: false,
            window_hidden: false,
            frame_clock: None,
            storage_activity:Default::default(),
            drawing_switch_pending: false,
            launch_finished: false,
            launch_revealing: false,
            workspace_attention: false,
            host_attention: false,
            touch: TouchGesture::default(),
            navigation: Default::default(),
            navigator_drag: None,
            effect_gesture: None,
            preview_target: 0,
            paper_preview: Default::default(),
            papers: Default::default(),
            profiles: Default::default(),
            object_motion: None,
            property_editor:Default::default(),
            layer_drop_receipt: None,
            layer_context_receipt: None,
            sdr_gesture: None,
            last_proof_mode: None,
            proof_setup_pending: false,
            filter_previews: Default::default(),
            eyedropper: Default::default(),
            region_tools: Default::default(),
            canvas_transition: Default::default(),
            selection_tools: Default::default(),
            tonal_tools: Default::default(),
            painted_selections: Default::default(),
            vector_lines: Default::default(),
            vector_moves: Default::default(),
            vector_paths: Default::default(),
            vector_points: Default::default(),
            figure_options: Default::default(),
            brush_settings: None,
            brush_pad: None,
            deferred_edits: Default::default(),
            wet_waits: Default::default(),
            switch_contacts: Default::default(),
            selection_masks: Default::default(),
            canvas_size: None,
            image_size: None,
            new_drawing: None,
            color_editor: None,
            new_drawing_order: None,
            frequency_separation: None,
            content_bounds: Default::default(),
            conversion: None,
            rulers: Default::default(),
            retouch: Default::default(),
            operation: Default::default(),
            objects: Default::default(),
            system_theme: Theme::Light,
            system_accent: None,
            platform_prediction_available: None,
            logical_viewport: None,
            initial_fit: true,
            restored_view: None,
            preparation_context: None,
            toolbar_brushes: Vec::new(),
            automatic_camera_revision: 0,
            workspace_view_revision: None,
            divider_drag: None,
            edge_contacts: Default::default(),
            floating_resize: None,
            floating_auto_fit: Vec::new(),
            workspace_drag: None,
            bubble_state: Default::default(),
            color_history: Default::default(),
            zen_peek: Default::default(),
            workspace_tab_drag: None,
            workspace_drag_tabs: Default::default(),
            workspace_model_revision: 0,
            workspace_content_revision: 0,
            workspace_history: workspace::WorkspaceHistory::default(),
            workspace_transition: false,
            workspace_read_only: false,
            workspace_preview: None,
            managed_workspace: None,
            interaction: Interaction::default(),
            cursor: cursor::Cursor::default(),
            next_request: 1,
            layer_interaction: Default::default(),
            layer_preview_revisions: Default::default(),
            tools: tools::ToolMemory::default(),
            pending_tool_drawer: None,
            tool_origin: None,
            files: document_files::DocumentFiles::default(),
            state: UiState {
                fill_gesture:None,
                pressure_calibration: None,
                tilt_calibration: None,
                tool_slots: ToolSlotMemory::default(),
                localization: localization.clone(),
                soft_proof: false,
                preview_sdr: false,
                hdr_display_available: false,
                screen: Default::default(),
                gamut_warning: false,
                histogram: HistogramView::default(),
                waveform: {let mut view=HistogramView::default();view.logarithmic=true;view},
                tonal_histogram: HistogramView::default(),
                revision: 0,
                fullscreen: false,
                reduced_motion: false,
                high_contrast: false,
                workspace: WorkspaceState::for_platform(platform),
                phone: PhoneState { platform: Some(platform), ..Default::default() },
                workspace_ready: false,
                brush: BrushState {
                    preset: DefaultBrushPreset::Pencil as u32,
                    base: DefaultBrushPreset::Pencil as u32,
                    tool: Tool::Pencil,
                    diameter: brush.diameter,
                    opacity: brush.opacity,
                    color: colors.preview(colors.definition()),
                },
                colors,
                color_library: ColorLibrary::fresh(&localization.text(MessageId::CREATION_PALETTE_MY_COLORS)),
                color_picker: Default::default(),
                tool_settings: Vec::new(),
                key_settings: None,
                brush_changed: false,
                brush_settings: None,
                tool_extra: Vec::new(),
                toolbar_context_generation: 0,
                tool_actions: Vec::new(),
                tool_set: ToolSetView::default(),
                tool_panels: ToolPanels::default(),
                canvas_bar: None,
                layers: Vec::new(),
                layer_tools: LayersView::default(),
                new_drawing: None,
                adjustments: effects::catalog(&effect_catalog, &Default::default(), &localization),
                filter_picker: effects::FilterPickerState::new(&localization),
                filter_categories: effects::categories(&effect_catalog, &localization),
                filter_catalog_revision: 0,
                filter_load: FilterLoadState::default(),
                layer_properties: LayerPropertiesView::default(),
                tabs: Vec::new(),
                document_file: DocumentFileState::localized(&localization),
                commands: Vec::new(),
                settings: Settings::default(),
                theme: Theme::Light,
                palette: Settings::default().palette(Theme::Light, platform, None),
                command_search: None,
                settings_open: false,
                preferences: PreferencesState::default(),
                customization: CustomizationState::default(),
                platform,
                requests: Vec::new(),
                host_error: None,
                notice: None,
                camera,
            },
            effect_catalog,
            last_toolbar_context: None,
            frame_commands_pending: false,
            published_idle: IdleGates::default(),
            brush_stamps: Default::default(),
            canvas_bar: Default::default(),
            notices: Default::default(),
            pending_filters: None,
        };
        session.state.color_library.ensure_starters_localized(&session.state.localization);
        session.files.saved_rasters = document_files::SavedRasters::of(&session.engine.document().artwork);
        session.refresh_feedback_config();
        session.apply_brush()?;
        session.refresh_document();
        session.histogram_copy();
        session.refresh_commands();
        session.refresh_shortcuts(true);
        session.update_toolbar_context();
        session.engine.set_canvas_transition(layer_render::CanvasFade::WAITING);
        session.engine.flush_canvas_transition();
        Ok(session)
    }

    pub fn state(&self) -> &UiState {
        &self.state
    }
    pub fn color_edit_context(&self) -> ColorEditContext {
        let mask = self.selection_masks.target();
        let colors = if mask.is_some() { &self.selection_masks.colors } else { &self.state.colors };
        ColorEditContext {
            document: self.engine.document().owner,
            epoch: self.state.document_file.epoch,
            color: self.engine.document().composition().color,
            mask,
            slot: colors.slot,
            paint_slot: colors.paint_slot(),
            shape: colors.shape,
        }
    }
    pub fn color_wheel_context(&self) -> ColorEditContext {
        self.color_edit_context().for_wheel()
    }
    /// Only committed workspace topology is durable. A process interruption
    /// during a drag must restore its starting layout, not an intermediate tear-off.
    pub fn durable_workspace(&self) -> WorkspaceState {
        let workspace = self
            .workspace_history
            .gesture_start()
            .or(self.workspace_preview.as_ref())
            .unwrap_or(&self.state.workspace);
        let mut layout = durable_layout(&workspace.layout);
        self.state
            .customization
            .committed_header(&mut layout);
        WorkspaceState {
            version: workspace.version,
            layout,
            zen_mode: self.workspace_preview.as_ref().unwrap_or(&self.state.workspace).zen_mode,
        }
    }

    pub fn preferences(&self) -> Option<PreferencesView> {
        self.state.settings_open.then(|| {
            self.state.preferences.view(
                &self.state.settings,
                self.state.platform,
                self.platform_prediction_available(),
                self.system_accent,
                &self.state.localization,
            )
        })
    }
    fn platform_prediction_available(&self) -> bool {
        match self.state.platform {
            Platform::Ios => self.platform_prediction_available.unwrap_or(true),
            Platform::Android | Platform::Web | Platform::Windows => {
                self.platform_prediction_available.unwrap_or(false)
            }
            _ => false,
        }
    }
    fn refresh_feedback_config(&mut self) {
        self.engine
            .set_instant_feedback(
                self.state
                    .settings
                    .feedback_config_for(self.state.platform, self.platform_prediction_available()),
            )
            .expect("stored feedback settings are valid");
    }
    /// Transient host capability, independent of the user's saved preference.
    pub fn set_platform_prediction_available(&mut self, available: bool) -> UiChange {
        if self.platform_prediction_available == Some(available) {
            return self.changed(0, false);
        }
        self.platform_prediction_available = Some(available);
        self.refresh_feedback_config();
        self.changed(regions::SETTINGS, false)
    }
    pub fn context_menu(&self, target: ContextTarget) -> Result<ContextMenu, String> {
        let scope = crate::customization::MenuScope {
            header_editing: self.state.customization.header_editing, managed: self.managed_workspace.is_some(),
            settings: &self.state.settings, platform: self.state.platform, localization: self.localization(),
        };
        self.state.workspace.context_menu(target, scope, |target| Some(match target {
            ContextTarget::ToolVariants { anchor } => self.tool_variants_menu(anchor),
            ContextTarget::ColorSlot { .. } | ContextTarget::ColorWheel => self.color_menu_context().menu(target, self.localization()),
            ContextTarget::Bubble { id } => self.bubble_menu(id),
            ContextTarget::BubblePalettes { id } => self.bubble_palette_menu(id),
            _ => return None,
        }))
    }
    pub fn workspace_menu(&self) -> ContextMenu {
        let command = |id: CommandId| {
            let state = self.published_command(id);
            let mut item = ContextMenuItem::command(state.label.to_string(), UiAction::Invoke { command: id });
            item.enabled = state.enabled;
            item.hint = state.shortcut.clone();
            item
        };
        let mut menu = ContextMenu {
            title: self.localization().text(MessageId::WORKSPACE_MENU).to_string(),
            sections: vec![
                vec![
                    command(CommandId::UndoWorkspace),
                    command(CommandId::RedoWorkspace),
                ],
                self.workspace_panel_items(PanelKind::Content),
                self.workspace_panel_items(PanelKind::Tiles),
                vec![
                    command(CommandId::NewToolbar),
                    command(CommandId::ManageToolbars),
                ],
                [CommandId::Drawings, CommandId::NextDrawing, CommandId::PreviousDrawing].into_iter().filter(|id| id.available_on(self.state.platform)).map(command).collect(),
            ],
        };
        if let Some(workspace) = &self.managed_workspace {
            let undo = menu.sections.remove(0);
            let panels = menu.sections.remove(0);
            let toolbars = menu.sections.remove(0);
            let toolbar_actions = menu.sections.remove(0);
            let drawings = menu.sections.remove(0);
            let workspaces = workspace.menu(
                self.published_idle_gates().workspace,
                self.state.workspace.layout.starting_layout_available(&workspace.baseline, self.phone_layout().is_some()),
                self.localization(),
            );
            let toolbars =
                ContextMenuItem::submenu(&self.localization().text(MessageId::WORKSPACE_QUICK_ACCESS_TOOLBARS), vec![toolbars, toolbar_actions]);
            menu.sections = vec![undo, vec![workspaces, toolbars], panels, drawings];
        }
        // Keep the editor entry reachable above the long panel list, also
        // in the recovery menu on a short tablet-sized window.
        if self.phone_layout().is_none() {
            menu.sections.insert(0, vec![command(CommandId::CustomizeWorkspaceUi)]);
        }
        menu.with_shortcuts_localized(&self.state.settings, self.state.platform, self.localization())
    }
    fn workspace_panel_items(&self, kind: PanelKind) -> Vec<ContextMenuItem> {
        let layout = &self.state.workspace.layout;
        let managed = self.managed_workspace.is_some();
        let mut copy = self.customization_copy.borrow_mut();
        if copy.workspace_labels.as_ref().is_none_or(|previous| previous.managed != managed || previous.panels.len() != layout.panels.len() || !previous.panels.iter().zip(&layout.panels).all(|((id, content), panel)| *id == panel.id && content == &panel.content)) {
            let panels = layout.panels.iter().map(|panel| (panel.id, panel.content.clone())).collect();
            let labels = layout.panels.iter().map(|panel| (panel.id, if managed { panel.title_localized(self.localization()) } else { panel.menu_name(self.localization()) })).collect();
            let restored = [Panel::Toolbar, Panel::Commands].map(|panel| {
                let mut args = FluentArgs::new(); args.set("name", panel.localized_label(self.localization()).to_string());
                self.localization().format(if managed { MessageId::WORKSPACE_RESTORE_NAMED_TOOLBAR_MENU } else { MessageId::WORKSPACE_RESTORE_TOOLBAR_MENU }, &args)
            });
            copy.workspace_labels = Some(std::sync::Arc::new(WorkspaceMenuCopy { panels, managed, labels, restored }));
        }
        let labels = &copy.workspace_labels.as_ref().unwrap().labels;
        let restored = &copy.workspace_labels.as_ref().unwrap().restored;
        let mut items: Vec<_> = labels.iter().filter(|(panel, _)| panel.kind() == kind).map(|(panel, label)| {
            let selected = self.phone_layout().is_none() && layout.panel_group(*panel).is_some();
            let mut item = if self.phone_layout().is_some() {
                ContextMenuItem::command(label.clone(), UiAction::Phone { action: PhoneAction::Panel { panel: *panel } })
            } else { ContextMenuItem::edit(label, CustomizationAction::SetPanelVisible { panel: *panel, visible: !selected }) };
            item.selected = Some(selected);
            item
        }).collect();
        if kind == PanelKind::Tiles {
            items.extend([Panel::Toolbar, Panel::Commands].into_iter().zip(restored).filter(|(panel, _)| layout.panel(*panel).is_err()).map(|(panel, label)|
                ContextMenuItem::edit(label, CustomizationAction::RestoreBuiltinToolbar { panel, group: None })));
        }
        items
    }
    pub fn toolbar_prompt(&self) -> Option<crate::customization::ToolbarPromptView> {
        let p = self.state.customization.toolbar_prompt.as_ref()?;
        let shortcut = &self.state.commands.iter().find(|c| c.id == CommandId::UndoWorkspace).expect("workspace command").shortcut;
        let workspace = self.managed_workspace.as_ref().map(|w| w.name.clone());
        let mut copy = self.customization_copy.borrow_mut();
        if copy.prompt.as_ref().is_none_or(|(previous, layout, undo, name, _)| previous != p || !layout.matches(&self.state.workspace.layout) || undo != shortcut || name != &workspace) {
            let mut view = p.view_localized(&self.state.workspace.layout, shortcut, self.localization());
            if view.destructive && let Some(name) = &workspace {
                let mut args = FluentArgs::new(); args.set("message", view.message.as_str()); args.set("workspace", name.as_str());
                view.message = self.localization().format(MessageId::WORKSPACE_TOOLBAR_DELETE_IN_WORKSPACE, &args);
            }
            copy.prompt = Some((p.clone(), CustomizationLayoutKey::new(&self.state.workspace.layout), shortcut.clone(), workspace, std::sync::Arc::new(view)));
        }
        Some(copy.prompt.as_ref().unwrap().4.as_ref().clone())
    }
    pub fn toolbar_manager(&self) -> Option<crate::customization::ToolbarManagerView> {
        let manager = self.state.customization.toolbar_manager.as_ref()?;
        let mut copy = self.customization_copy.borrow_mut();
        if copy.manager.as_ref().is_none_or(|(previous, layout, _)| previous != manager || !layout.matches(&self.state.workspace.layout)) {
            copy.manager = Some((manager.clone(), CustomizationLayoutKey::new(&self.state.workspace.layout), std::sync::Arc::new(manager.view_localized(&self.state.workspace.layout, self.localization()))));
        }
        Some(copy.manager.as_ref().unwrap().2.as_ref().clone())
    }
    pub fn panel_view(&self, panel: Panel) -> Result<PanelView, String> {
        let copy = self.panel_copy.iter().find(|(id, _)| *id == panel).map(|(_, copy)| copy).ok_or("Unknown panel")?;
        customization::panel_view(&self.state, panel, copy)
    }
    pub fn tool_picker(&self) -> Option<ToolPickerView> {
        let picker = self.state.customization.picker.as_ref()?;
        let validity = picker.validate(&self.state.workspace.layout, self.localization());
        let mut copy = self.customization_copy.borrow_mut();
        if copy.picker.as_ref().is_none_or(|(previous, layout, _)| previous != picker || !layout.matches(&self.state.workspace.layout) || layout.target_validity.as_ref() != Some(&validity)) {
            let mut key = CustomizationLayoutKey::new(&self.state.workspace.layout);
            key.target_validity = Some(validity);
            if matches!(picker.destination, customization::ToolDestination::Header { .. }) {
                key.header_entries = Some(self.state.workspace.layout.header.zones.each_ref().map(|zone| zone.iter().map(|entry| entry.id).collect()));
            }
            if matches!(picker.destination, customization::ToolDestination::Phone { .. }) { key.phone = self.state.workspace.layout.phone.clone(); }
            copy.picker = Some((picker.clone(), key, std::sync::Arc::new(picker.view_localized(&self.state.workspace.layout, self.state.platform, self.localization()))));
        }
        Some(copy.picker.as_ref().unwrap().2.as_ref().clone())
    }
    pub(crate) fn retain_header_tool_labels(&self, model: &crate::HeaderLayout) {
        self.customization_copy.borrow_mut().header_tools.retain(|(control, _)| model.entries().any(|entry| entry.item == crate::HeaderItem::Tool { control: *control }));
    }
    pub(crate) fn header_tool_label(&self, control: ToolbarControl) -> String {
        if let ToolbarControl::Command { command } = control {
            if self.tools.command_preset(command).is_some()
                && let Some(view) = self.state.commands.iter().find(|c| c.id == command) {
                return view.tooltip.clone();
            }
            return self.command_label(command).to_string();
        }
        let mut copy = self.customization_copy.borrow_mut();
        if let Some((_, label)) = copy.header_tools.iter().find(|(id, _)| *id == control) { return label.clone(); }
        let label = customization::tool_choice_localized(control, self.localization()).label;
        copy.header_tools.push((control, label.clone()));
        label
    }

    pub fn color_picker_button_label(&self, control: ToolbarControl) -> std::sync::Arc<str> {
        if let Some((_, label)) = self.customization_copy.borrow().color_picker_buttons.iter().find(|(id, _)| *id == control) { return label.clone(); }
        let title = match control { ToolbarControl::ColorPicker => self.localization().text(MessageId::WORKSPACE_TOOL_COLOR_PICKER).to_string(), _ => self.header_tool_label(control) };
        let shortcut = self.state.settings.action_shortcut_localized(&UiAction::Invoke { command: CommandId::Eyedropper }, self.state.platform, self.localization());
        let mut args = FluentArgs::new(); args.set("tool", title); args.set("shortcut", shortcut.as_str());
        let label: std::sync::Arc<str> = self.localization().format(if shortcut.is_empty() {
            MessageId::WORKSPACE_COLOR_PICKER_BUTTON
        } else {
            MessageId::WORKSPACE_COLOR_PICKER_BUTTON_SHORTCUT
        }, &args).into();
        self.customization_copy.borrow_mut().color_picker_buttons.push((control, label.clone()));
        label
    }

    /// Hover is presentation input, separate from the paint queue and UI state.
    pub fn cursor_input(&mut self, event: Option<PenEvent>) {
        if event.is_some_and(|event|!event.is_finite()) {return;}
        let mut event = event.filter(|event| event.phase != PenPhase::Cancel);
        match &mut event {
            Some(event) => self.eraser_end(event),
            None if self.interaction.eraser_end => {
                self.interaction.eraser_end = false;
                self.release_hold(ERASER_END);
            }
            None => {}
        }
        self.engine.backend_mut().shader_input();
        if let Some(event)=event { self.prepare_tilt_input(event); }
        if let Some(event) =
            event.filter(|e| e.phase == PenPhase::Hover && self.engine.recording.is_active())
        {
            self.engine
                .record_raw_input(event, self.state.camera.input_transform());
        }
        self.cursor.place(event);
        self.warp_hover(event.filter(|e| e.phase == PenPhase::Hover).map(|e| self.state.camera.input_transform().map(e.surface_position)));
        if event.is_some_and(|e| e.phase == PenPhase::Hover) {
            self.sync_retouch_points();
        }
        if self.eyedropper.picking.previous.is_some() && !self.eyedropper.picking.finishing
            && self.eyedropper.picking.touch.is_none() {
            if let Some(e) = event.filter(|e| e.phase == PenPhase::Hover) {
                self.picker_position([e.surface_position.x, e.surface_position.y]);
            } else if event.is_none() {
                self.clear_picker_position();
                self.eyedropper.cancel();
                self.state.color_picker.preview = None;
            }
        }
    }

    /// Snapshot of shared cursor geometry. Render loops reuse a host-owned
    /// buffer through `update_canvas_cursor` instead.
    pub fn canvas_cursor(&mut self) -> Option<CanvasCursor> {
        let mut view = CanvasCursor::default();
        self.update_canvas_cursor(&mut view).then_some(view)
    }

    /// Refill a host-owned cursor buffer without discarding its capacity.
    /// All hosts consume the same GPU segments and outline geometry.
    pub fn update_canvas_cursor(&mut self, view: &mut CanvasCursor) -> bool {
        view.segments.clear();
        if self.eyedropper.picking.previous.is_some() { return false; }
        let Some(event) = self.cursor.event else {
            return false;
        };
        let erasing = self.state.brush.tool == Tool::Eraser || self.state.colors.transparent() || self.erasing_event(&event);
        let painting = self.layer_interaction.tool == LayerCanvasTool::Paint || self.selection_stroke_active();
        let blocked = if self.selection_masks.target().is_some() { self.mask_brush_reason().is_some() }
            else { self.layer_interaction.tool.draws()
            && if painting { self.engine.document().drawing_target().is_none() && !self.vector_brush_accepts(erasing) }
                else { (match self.layer_interaction.tool {
                    LayerCanvasTool::Figure { shape, .. } if self.figure_options.needs_path(shape) => self.state.colors.transparent(),
                    _ => false,
                }) || self.engine.document().drawing_content().is_none() && !self.vector_tool_accepts() } };
        if self.interaction.navigation.is_some()
            || self.layer_interaction.tool.navigation().is_some()
            || self.interaction.pointer.is_some_and(|p| !p.paint)
            || self.interaction.facts.popup_open
            || self.state.settings_open
            || self.touch.is_active() && !self.interaction.pointer.is_some_and(|p| self.finger.owns(p.id))
        {
            return false;
        }
        let scale = self.surface_scale();
        if blocked {
            view.center = [event.surface_position.x / scale, event.surface_position.y / scale];
            view.mode = CursorShape::Cross;
            view.cancel(scale);
            return true;
        }
        let screen = self.screen_pointer(&event);
        let marker = match self.state.settings.cursor_shape {
            CursorShape::Automatic if screen => CursorShape::None,
            CursorShape::Automatic => CursorShape::Tool,
            shape => shape,
        };
        let contact = self.interaction.pointer.is_some_and(|p| p.paint);
        let outline = painting && match self.state.settings.brush_outline {
            BrushOutline::Always => true,
            BrushOutline::HideWhilePainting => !contact || erasing
                || matches!(self.state.brush.tool, Tool::Blend | Tool::Liquify | Tool::Clone | Tool::Heal | Tool::SpotHeal),
            BrushOutline::Never => false,
        };
        let selection_brush = self.selection_stroke_active();
        let icon = if self.layer_interaction.tool == LayerCanvasTool::Paint && erasing { "eraser" }
            else if self.layer_interaction.tool == LayerCanvasTool::Paint { tools::icon(self.state.brush.base) }
            else { ToolVariant::active(&self.state).map_or("eyedropper", |tool| tool.icon_in(&self.state)) };
        let dabs = if !outline { Vec::new() }
        else if selection_brush || self.selection_masks.target().is_some() { self.selection_brush_cursor(event) }
        else if self.layer_interaction.tool == LayerCanvasTool::Paint {
            self.engine
                .cursor_contacts(event, &mut self.cursor.hover, self.cursor.origin_ns)
        } else {
            Vec::new()
        };
        let marker = match marker {
            CursorShape::Tool if !painting => CursorShape::Tool,
            _ if !painting => CursorShape::Cross,
            CursorShape::None if dabs.is_empty() && !screen => CursorShape::Sight,
            marker => marker,
        };
        self.cursor.view(
            self.engine.backend(),
            if selection_brush { &layer_core::BrushTip::AnalyticEllipse } else { &self.engine.brush().tip },
            if selection_brush { 0. } else { self.engine.brush().contact.and_then(|c|c.dry).map_or(0.,|d|d.corner) },
            &dabs,
            &self.state.camera,
            scale,
            marker,
            icon,
            view,
        );
        true
    }
    fn screen_pointer(&self, event: &PenEvent) -> bool {
        match event.tool {
            layer_engine::ToolKind::Finger => true,
            layer_engine::ToolKind::Mouse => false,
            _ if event.flags.contains(layer_engine::SampleFlags::INDIRECT_POINTER) => false,
            _ => self.finger.device != DeviceClass::Desktop || !matches!(self.state.platform, Platform::Mac | Platform::Web),
        }
    }
    pub(crate) fn switches_toolbar_drawer(&self, anchor: TileAnchor) -> bool {
        self
            .state
            .customization
            .drawer
            .as_ref()
            .and_then(|d| d.anchor.tile())
            .is_some_and(|old| old.panel == anchor.panel && old != anchor)
            && self
                .state
                .workspace
                .layout
                .panel(anchor.panel)
                .is_ok_and(|panel| {
                    panel.tiles().iter().any(|tile| {
                        tile.id == anchor.tile && tile.control.drawer_columns().is_some()
                    })
                })
    }

    fn shortcut_input_blocked(&self, editing: bool, command: bool) -> bool {
        editing || (self.state.customization.header_editing && !command)
            || self.state.settings_open || self.state.customization.blocks_shortcuts()
            || self.interaction.facts.popup_open || self.state.preferences.capture.is_some()
            || self.state.command_search.is_some()
    }

    pub fn native_paste_input(&mut self) -> Result<UiChange, String> {
        if self.shortcut_input_blocked(false, true) || !self.canvas_contact_idle() || !self.command_flags(CommandId::PasteImage).0 {
            return Ok(UiChange { revision: self.state.revision, ..Default::default() });
        }
        self.dispatch(UiAction::Invoke { command: CommandId::PasteImage })
    }

    /// Small event/reply boundary shared by native and Wasm hosts. Pen samples
    /// are only queued when `paint` is true, without serializing UiState.
    pub fn input(&mut self, input: UiInput) -> Result<InputReply, String> {
        self.storage_activity.touch();
        self.release_switch_contacts();
        if matches!(input, UiInput::Pointer { phase: ContactPhase::Down, .. }) {
            self.finish_launch_reveal();
            if let Some(session) = self.brush_settings.as_mut() {
                session.focused = false;
                session.undo_focus = false;
            }
        }
        let mut reply = match self.hold_switch_input(&input) {
            Some(reply) => reply,
            None => self.route_input(input)?,
        };
        if !self.touch.contacts.active() { self.finger.withdrawn = false; }
        if self.canvas_bar_presentation().map(|value| value.hold) != self.state.canvas_bar.as_ref().map(|_| self.canvas_bar_hold()) {
            reply.change = merge_change(reply.change, self.changed(0, false));
        }
        self.refresh_chrome();
        Ok(InputReply {
            chrome_hidden: self.interaction.hidden,
            keep_zen_button: self.interaction.hidden && (self.phone_layout().is_some() || self.state.settings.zen_show_capy),
            ..reply
        })
    }
    fn route_input(&mut self, mut input: UiInput) -> Result<InputReply, String> {
        if matches!(input, UiInput::LayerTouch { .. }) {
            return self.layer_touch_input(input);
        }
        if matches!(input, UiInput::ColorTouch { .. }) {
            return self.color_touch_input(input);
        }
        if matches!(input, UiInput::EdgeContact { .. } | UiInput::EdgeDoublePress { .. }) {
            return self.edge_contact_input(input);
        }
        if matches!(input, UiInput::Blur) {
            self.layer_interaction.touches = Default::default();
            self.forget_color_touches();
            self.cancel_edge_contact()?;
        }
        if let UiInput::Pointer {id,kind,phase,position,..}=&mut input
            && !position.iter().all(|v|v.is_finite()) {
            let previous=self.interaction.pointer.filter(|p|p.id==*id && p.kind==*kind).map(|p|p.position)
                .or_else(||(*kind==PointerKind::Touch).then(||self.touch.contacts.contact_position(*id)).flatten())
                .or_else(||self.eyedropper.picking.consumed.contains(&(*kind,*id))
                    .then(||self.eyedropper.picking.position.unwrap_or([0.;2])));
            if matches!(phase,ContactPhase::Up|ContactPhase::Cancel) && let Some(previous)=previous {
                *phase=ContactPhase::Cancel;*position=previous;
            } else {
                return Ok(InputReply::default());
            }
        }
        let touch_scope = match &input {
            UiInput::Pointer { kind: PointerKind::Touch, phase, .. } => Some((0, *phase)),
            UiInput::TrackpadTouch { phase, .. } => Some((1, *phase)),
            _ => None,
        };
        if let Some((surface, phase)) = touch_scope && !self.touch.contacts.in_scope(surface, phase.into()) {
            return Ok(InputReply::default());
        }
        self.engine.backend_mut().shader_input();
        let mut reply = InputReply::default();
        if self.finger_input(&input, &mut reply)? { return Ok(reply); }
        let gesture = self.recognize_touch_gesture(&input);
        let mut contact = None;
        if self.workspace_transition && !matches!(input, UiInput::ReleaseKeys) {
            reply.handled = true;
            return Ok(reply);
        }
        if self.workspace_read_only
            && matches!(
                &input,
                UiInput::Key { pressed: true, .. }
                    | UiInput::Pointer {
                        phase: ContactPhase::Down,
                        ..
                    }
                    | UiInput::Chrome {
                        event: ChromeEvent::Contact { .. },
                        ..
                    }
            )
        {
            reply.handled = true;
            return Ok(reply);
        }
        if let UiInput::Key { key, latin, pressed, repeat, .. } = &mut input {
            let key = shortcut_key(key, latin.as_deref()).to_ascii_lowercase();
            if *pressed {
                *repeat |= !self.interaction.keys.insert(key);
            } else {
                self.interaction.keys.remove(&key);
            }
        }
        if matches!(input,UiInput::Key {pressed:true,..}|UiInput::Pointer {phase:ContactPhase::Down,..}) {self.finish_fill_reveal();}
        self.fill_touch_input(&input);
        if let Some(change) = self.color_picker_input(&input)? {
            reply.handled = true;
            reply.change = change;
            return Ok(reply);
        }
        let mut released_chrome_pin = false;
        match input {
            UiInput::CursorLeave => {
                let preview = self.state.color_picker.preview.is_some();
                self.cursor_input(None);
                reply.change = self.changed(if preview { regions::COLOR_PREVIEW } else { 0 }, true);
            }
            UiInput::LayerTouch { .. } | UiInput::ColorTouch { .. } | UiInput::EdgeContact { .. } | UiInput::EdgeDoublePress { .. } => unreachable!(),
            UiInput::Chrome {
                event,
                facts,
                viewport,
            } => {
                valid_viewport(viewport)?;
                if let ChromeEvent::Contact { position, .. } = event
                    && !position.into_iter().all(f32::is_finite)
                {
                    return Ok(InputReply::default());
                }
                let was_hidden = self.interaction.hidden;
                self.interaction.facts = facts;
                self.interaction.viewport = Some(viewport);
                if let ChromeEvent::Contact { position, canvas } = event
                    && self.state.phone.menu
                    && !facts.content_drawer.is_some_and(|b| b.contains(position[0], position[1]))
                    && !facts.drawer_connection.is_some_and(|b| b.contains(position[0], position[1]))
                    && !self.phone_layout().and_then(|p| p.anchor_hit(&self.state.workspace.layout, crate::PhoneDrawerAnchor::Capy))
                        .is_some_and(|bounds| bounds.contains(position[0], position[1])) {
                    self.state.phone.menu = false;
                    reply.change = self.changed(regions::CUSTOMIZATION, false);
                    reply.handled |= canvas;
                }
                if matches!(event, ChromeEvent::Contact { .. }) {
                    released_chrome_pin =
                        std::mem::take(&mut self.interaction.keep_chrome_until_contact);
                }
                if let ChromeEvent::Contact {
                    position, canvas, ..
                } = event
                    && !facts.popup_open
                    && self.divider_drag.is_none()
                    && self.workspace_drag.is_none()
                {
                    let layout = self.layout(viewport);
                    let outside: Vec<_> = self
                        .state
                        .customization
                        .column_drawers
                        .iter()
                        .filter_map(|d| {
                            let DrawerAnchor::Column { column, group, .. } = d.anchor else {
                                return None;
                            };
                            if d.dismissal != DrawerDismissal::OutsideContact {
                                return None;
                            }
                            let strip = layout.collapsed.iter().find(|c| c.id == column)?;
                            if layout.dividers.iter().any(|divider| {
                                divider.bounds.contains(position[0], position[1])
                                    && layout.open_column_at_divider(divider.id) == Some(column)
                            }) {
                                return None;
                            }
                            let body = strip.open.as_ref().map(|p| p.bounds).or_else(|| {
                                self.state
                                    .customization
                                    .column_drawer_bounds
                                    .iter()
                                    .find(|m| m.group == group)
                                    .map(|m| m.bounds)
                            });
                            let connection = d
                                .placement(
                                    &self.state.workspace.layout,
                                    viewport,
                                    &vec![0.; d.columns.len()],
                                )
                                .and_then(|p| p.connection());
                            (!layout.collapsed.iter().any(|c| c.stack == strip.stack
                                    && c.bounds.contains(position[0], position[1]))
                                && !body.is_some_and(|b| b.contains(position[0], position[1]))
                                && !connection
                                    .is_some_and(|c| c.bounds.contains(position[0], position[1]))
                                && !facts
                                    .content_drawer
                                    .is_some_and(|b| b.contains(position[0], position[1]))
                                && !facts
                                    .drawer_connection
                                    .is_some_and(|b| b.contains(position[0], position[1])))
                            .then_some(column)
                        })
                        .collect();
                    let mut outside = outside;
                    for stack in &self.state.workspace.layout.column_stacks {
                        if !stack.auto_hide || stack.open_column.is_none() { continue; }
                        let inside = layout.collapsed.iter().filter(|c| c.stack == stack.column).any(|c| {
                            c.bounds.contains(position[0], position[1])
                                || c.open.as_ref().is_some_and(|o| o.bounds.contains(position[0], position[1])
                                    || o.connections.iter().any(|(_, c)| c.bounds.contains(position[0], position[1])))
                        }) || layout.dividers.iter().any(|d| d.bounds.contains(position[0], position[1])
                            && layout.open_column_at_divider(d.id) == stack.open_column)
                            || facts.content_drawer.is_some_and(|b| b.contains(position[0], position[1]))
                            || facts.drawer_connection.is_some_and(|b| b.contains(position[0], position[1]));
                        if !inside { outside.push(stack.column); }
                    }
                    for column in outside {
                        let change = self.dispatch(UiAction::Customize {
                            action: CustomizationAction::CloseColumn { column },
                        })?;
                        reply.change.regions |= change.regions;
                        reply.change.canvas_wake |= change.canvas_wake;
                        reply.change.presentation_wake |= change.presentation_wake;
                        reply.handled |= canvas;
                    }
                }
                if let ChromeEvent::Contact { position, .. } = event
                    && self.end_zen_peek(position)
                {
                    reply.change = merge_change(reply.change, self.changed(regions::LAYOUT, false));
                }
                if let ChromeEvent::Contact { position, .. } = event
                    && !facts.popup_open
                    && self.dismiss_bubble_parts(position)
                {
                    reply.change = merge_change(reply.change, self.changed(regions::BUBBLES, false));
                }
                if let ChromeEvent::Contact { position, canvas } = event
                    && let Some(drawer) = &self.state.customization.drawer
                    && drawer.dismissal == DrawerDismissal::OutsideContact
                    && !facts.popup_open
                    && !facts
                        .content_drawer
                        .is_some_and(|b| b.contains(position[0], position[1]))
                    && !facts
                        .drawer_connection
                        .is_some_and(|b| b.contains(position[0], position[1]))
                    && !self.phone_layout().and_then(|phone| match drawer.anchor {
                        DrawerAnchor::Phone { anchor } => phone.anchor_hit(&self.state.workspace.layout, anchor),
                        _ => None,
                    }).is_some_and(|bounds| bounds.contains(position[0], position[1]))
                    && !self
                        .state
                        .customization
                        .drawer_placement(
                            drawer,
                            &self.layout_resolve_input(),
                            viewport,
                            &vec![0.0; drawer.columns.len()],
                        )
                        .is_some_and(|p| p.anchor.contains(position[0], position[1]))
                {
                    let tile = self
                        .layout(viewport)
                        .tile_at(&self.state.workspace.layout, position)
                        .or_else(|| self.state.customization.drawer_tile_at(position));
                    // Preserve the open drawer until an eligible button in its
                    // toolbar activates on release (or the contact is cancelled).
                    let header_item = self
                        .state
                        .workspace
                        .layout
                        .header_presentation
                        .items
                        .iter()
                        .find(|m| m.bounds.contains(position[0], position[1]))
                        .and_then(|m| self.state.workspace.layout.header.entry(m.id).ok());
                    let switches_header = matches!(drawer.anchor, DrawerAnchor::Header { .. })
                        && header_item.is_some_and(|e| matches!(e.item, HeaderItem::Tool { control } if control.selectable() && control.drawer_columns().is_some()));
                    let switches_phone = matches!(drawer.anchor, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(_) | PhoneDrawerAnchor::ToolSettings })
                        && self.phone_layout().and_then(|phone| phone.anchor_at(&self.state.workspace.layout, position))
                            .and_then(|anchor| self.state.workspace.layout.anchor_control(DrawerAnchor::Phone { anchor }))
                            .is_some_and(|control| control.drawer_columns().is_some());
                    if !switches_header
                        && !switches_phone
                        && !tile.is_some_and(|anchor| self.switches_toolbar_drawer(anchor))
                    {
                        reply.change = merge_change(reply.change, self.dispatch(UiAction::Customize {
                            action: CustomizationAction::CloseExpanded,
                        })?);
                        // Canvas contact only dismisses; native chrome must keep
                        // its click/drag (menus, title-bar grabs, toolbar grips).
                        reply.handled |= canvas;
                    }
                }
                if let ChromeEvent::Contact { position, .. } = event
                    && self.state.customization.expanded.is_some()
                    && !facts.popup_open
                    && !facts.expanded_panel.is_some_and(|e| {
                        let tab = facts.contact_tab.is_some_and(|tab| {
                            self.state.workspace.layout.panel_group(tab) == Some(e.group)
                        });
                        e.contains(position) && (!e.header_contains(position) || tab)
                    })
                {
                    reply.change = merge_change(reply.change, self.dispatch(UiAction::Customize {
                        action: CustomizationAction::CloseExpanded,
                    })?);
                    reply.handled = true;
                }
                if let ChromeEvent::Contact { canvas: true, .. } = event {
                    contact = Some((was_hidden, facts.popup_open));
                }
            }
            UiInput::Key {
                key,
                latin,
                pressed,
                repeat,
                modifiers,
                editing,
                divider,
            } => {
                let previous_modifiers = self.interaction.modifiers;
                self.interaction.modifiers = modifiers;
                if key.eq_ignore_ascii_case("shift")
                    || key.eq_ignore_ascii_case("shift_l")
                    || key.eq_ignore_ascii_case("shift_r")
                {
                    self.interaction.modifiers.shift = pressed;
                }
                if key.eq_ignore_ascii_case("alt")
                    || key.eq_ignore_ascii_case("alt_l")
                    || key.eq_ignore_ascii_case("alt_r")
                {
                    self.interaction.modifiers.alt = pressed;
                }
                if key.eq_ignore_ascii_case("control")
                    || key.eq_ignore_ascii_case("control_l")
                    || key.eq_ignore_ascii_case("control_r")
                    || key.eq_ignore_ascii_case("meta")
                {
                    self.interaction.modifiers.command = pressed;
                }
                reply.change = self.refresh_selection_modifiers(previous_modifiers);
                if (matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { .. } | LayerCanvasTool::Selection { .. })
                    && !self.layer_interaction.path.is_empty())
                    || self.update_ruler_preview()
                    || self.update_transform_drag()?
                    || self.update_crop_drag()
                {
                    reply.change = merge_change(reply.change, self.changed(regions::DOCUMENT | regions::BRUSH, true));
                }
                // Native editors/IMEs own their text. Elsewhere in settings,
                // printable keys start search with the original case intact.
                if pressed
                    && self.state.settings_open
                    && settings_search_key(&key, modifiers, editing,
                        self.state.preferences.capture.is_some() || self.state.preferences.editing_shortcut.is_some())
                {
                    let query = format!("{}{key}", self.state.preferences.query);
                    reply.change = merge_change(reply.change, self.dispatch(UiAction::Preferences {
                        action: PreferenceAction::Search { query },
                    })?);
                    self.state.preferences.search_focus += 1;
                    reply.handled = true;
                    return Ok(reply);
                }
                let key = shortcut_key(&key, latin.as_deref()).to_ascii_lowercase();
                let name = KeyChord::new(&key, Modifiers::default()).key;
                let hold_allowed = !editing
                    && divider.is_none()
                    && !self.state.settings_open
                    && !self.interaction.facts.popup_open
                    && self.state.command_search.is_none();
                if pressed && !self.interaction.pressed.contains(&name) {
                    self.interaction.pressed.push(name.clone());
                } else if !pressed {
                    self.interaction.pressed.retain(|k| *k != name);
                    reply.change = merge_change(reply.change, self.release_navigation(&name)?);
                    reply.change = merge_change(reply.change, self.release_spring(&name));
                    let (change, changed) = self.sync_modifier_keys(hold_allowed)?;
                    reply.change = merge_change(reply.change, change);
                    reply.handled |= changed;
                }
                if hold_allowed && self.navigation_key(&key, pressed, &mut reply)? { return Ok(reply); }
                if self.object_nudge(&key, pressed, hold_allowed && self.state.preferences.capture.is_none(), modifiers)?
                    || self.vector_nudge(&key, pressed, hold_allowed && self.state.preferences.capture.is_none(), modifiers)?
                    || self.transform_nudge(&key, pressed, hold_allowed && self.state.preferences.capture.is_none(), modifiers)? {
                    self.refresh_commands();
                    reply.change = merge_change(reply.change, self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true));
                    reply.handled = true;
                    return Ok(reply);
                }
                if self.state.command_search.is_some() {
                    if !pressed {
                        self.settle_holds_into(&mut reply)?;
                    }
                    // Native search entry/list owns text, IME and navigation.
                    return Ok(reply);
                }
                if self.brush_settings.as_ref().is_some_and(|session| session.undo_focus) && self.brush_editable() {
                    let naming = self.brush_settings.as_ref().is_some_and(|session| session.naming);
                    if pressed && (!editing || (modifiers.command && !naming)) {
                        let chord = KeyChord::new(&key, modifiers);
                        let step = [(CommandId::Undo, BrushSettingsAction::Undo, false), (CommandId::Redo, BrushSettingsAction::Redo, true)]
                            .into_iter()
                            .find(|(command, _, _)| self.state.settings.action_keys(&UiAction::Invoke { command: *command }, self.state.platform).contains(&chord));
                        if let Some((_, action, redo)) = step {
                            if self.brush_settings.as_ref().is_some_and(|session| session.history.can(redo)) {
                                reply.change = merge_change(reply.change, self.dispatch(UiAction::BrushSettings { action })?);
                            }
                            reply.handled = true;
                            return Ok(reply);
                        }
                    }
                }
                if pressed && !editing && key == "escape" && self.cancel_warp_split() {
                    reply.change = merge_change(reply.change, self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true));
                    reply.handled = true;
                    return Ok(reply);
                }
                if pressed && !editing && self.state.preferences.capture.is_none() && (self.selection_key(&key)? || self.vector_path_key(&key)?) {
                    self.refresh_commands();
                    reply.change = merge_change(reply.change, self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true));
                    reply.handled = true;
                    return Ok(reply);
                }
                if pressed {
                    if self.state.preferences.capture.is_some() {
                        if !repeat {
                            self.state.preferences.record(
                                &self.state.settings,
                                KeyChord::new(&key, modifiers),
                                self.state.platform,
                                &self.state.localization,
                            );
                        }
                        reply.change = merge_change(reply.change, self.changed(regions::SETTINGS, false));
                        reply.handled = true;
                        return Ok(reply);
                    }
                    if key == "escape" && !editing && self.canvas_idle() && !self.interaction.facts.popup_open
                        && self.brush_settings.as_ref().is_some_and(|session| session.focused)
                    {
                        if let Some((input, epoch)) = self.brush_settings.as_ref().and_then(|session| session.curve_drag.as_ref().map(|drag| (drag.input, session.curve_epoch))) {
                            self.brush_input_curve_action(input, CurveEditorAction::Key { epoch, key_event: "Escape".into(), pressed: true, repeat: false, modifiers })?;
                            reply.change = merge_change(reply.change, self.changed(regions::BRUSH, false));
                        } else if self.brush_settings.as_ref().is_some_and(|session| session.naming) {
                            reply.change = merge_change(reply.change, self.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::CancelRename })?);
                        } else {
                            reply.change = merge_change(reply.change, self.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close })?);
                        }
                        reply.handled = true;
                        return Ok(reply);
                    }
                    if key == "escape" && !editing && self.canvas_idle() && !self.interaction.facts.popup_open && self.state.tilt_calibration.is_some() {
                        let epoch=self.state.tilt_calibration.as_ref().unwrap().panel.editor.controls.epoch;
                        self.tilt_curve_action(CurveEditorAction::Key{epoch,key_event:"Escape".into(),pressed:true,repeat:false,modifiers});
                        reply.change=merge_change(reply.change,self.changed(regions::TILT_CALIBRATION,false));reply.handled=true;return Ok(reply);
                    }
                    if key == "escape" && !editing && self.canvas_idle() && !self.interaction.facts.popup_open && self.state.pressure_calibration.is_some() {
                        let epoch=self.state.pressure_calibration.as_ref().unwrap().editor.controls.epoch;
                        self.pressure_curve_action(CurveEditorAction::Key {epoch,key_event:"Escape".into(),pressed:true,repeat:false,modifiers});
                        reply.change = merge_change(reply.change, self.changed(regions::PRESSURE_CALIBRATION, false));
                        reply.handled = true; return Ok(reply);
                    }
                    if key == "escape" && !editing {
                        if self.interaction.facts.popup_open {
                            reply.dismiss_popups = true;
                            reply.handled = true;
                            return Ok(reply);
                        }
                        let cancelled = self.cancel_layer_gesture()? | self.cancel_vector_stroke();
                        if cancelled || !self.canvas_contact_idle() {
                            if cancelled {
                                self.interaction.pointer = None;
                                reply.cancel_paint = true;
                                reply.change = merge_change(reply.change, self.changed(regions::DOCUMENT, true));
                                reply.change = merge_change(reply.change, self.dispatch(UiAction::Customize {
                                    action: CustomizationAction::CloseExpanded,
                                })?);
                            }
                            reply.handled = true;
                            return Ok(reply);
                        }
                        reply.dismiss_popups = true;
                        if let Some(change) = self.escape_one(modifiers)? {
                            reply.change = merge_change(reply.change, change);
                            reply.handled = true;
                            return Ok(reply);
                        }
                    }
                    let blocked = self.shortcut_input_blocked(editing, modifiers.command);
                    reply.handled |= !self.canvas_contact_idle();
                    // Explicit application chords can open search from a
                    // numeric/text editor. Plain typing still belongs to it.
                    if editing && modifiers.command && self.command_flags(CommandId::SearchCommands).0
                        && !self.interaction.facts.popup_open
                        && self.state.settings.action_keys(&UiAction::Invoke { command: CommandId::SearchCommands }, self.state.platform).contains(&KeyChord::new(&key, modifiers))
                    {
                        if !repeat {
                            self.set_command_focus(CommandFocus::Text);
                            reply.change = merge_change(reply.change, self.dispatch(UiAction::Invoke { command: CommandId::SearchCommands })?);
                        }
                        reply.handled = true;
                        return Ok(reply);
                    }
                    if !blocked {
                        if let Some(id) = divider.filter(|_| {
                            matches!(
                                key.as_str(),
                                "arrowleft" | "arrowup" | "arrowright" | "arrowdown"
                            )
                        }) {
                            let viewport = self
                                .logical_viewport
                                .or(self.interaction.viewport)
                                .ok_or("Workspace has no viewport")?;
                            reply.change = merge_change(reply.change, self.dispatch(UiAction::NudgeDivider {
                                id,
                                forward: matches!(key.as_str(), "arrowright" | "arrowdown"),
                                viewport,
                            })?);
                            reply.handled = true;
                        } else if hold_allowed && {
                            let (change, _) = self.sync_modifier_keys(true)?;
                            reply.change = merge_change(reply.change, change);
                            self.in_modifier_hold(&name)
                        } {
                            reply.handled = true;
                        } else {
                            let bindings = self.held_shortcut_matches(&key, modifiers, divider.is_none());
                            let matched = !bindings.is_empty();
                            let binding = bindings.into_iter().find(|b| self.binding_enabled(&b.action));
                            if binding.is_none() && !reply.handled
                                && key == "escape" && !repeat && modifiers == Modifiers::default()
                                && divider.is_none() && self.canvas_idle()
                                && self.state.workspace.zen_mode && self.command_flags(CommandId::ZenMode).0
                            {
                                reply.change = merge_change(reply.change, self.dispatch(UiAction::Invoke { command: CommandId::ZenMode })?);
                                reply.handled = true;
                            }
                            reply.handled |= matched;
                            if let Some(ShortcutDefinition { action: ShortcutAction::Action { action }, repeat: repeats, .. }) = binding
                                && (!repeat || repeats)
                            {
                                reply.change = merge_change(reply.change, self.dispatch_spring(name.clone(), *action, repeat)?);
                            }
                        }
                    }
                }
            }
            UiInput::PenButton { button, pressed } => self.pen_button(button, pressed, &mut reply)?,
            UiInput::StylusAction { action } => self.stylus_action(action, &mut reply)?,
            UiInput::Axes { pan, zoom } => self.navigation_axes(pan, zoom, &mut reply)?,
            UiInput::TrackpadTouch { position, .. } => {
                if !position.into_iter().all(f32::is_finite) { return Err("Invalid trackpad position".into()); }
                reply.handled = self.touch.contacts.suspends_navigation();
            }
            UiInput::Pointer {
                id,
                phase,
                kind,
                button,
                position,
                ..
            } => {
                if phase == ContactPhase::Down {
                    self.dismiss_notice();
                }
                if phase == ContactPhase::Down
                    && let Some(spring) = &mut self.interaction.spring
                {
                    spring.used = true;
                }
                if kind == PointerKind::Touch && phase == ContactPhase::Down
                    && self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch && p.id != id && p.navigation.is_some())
                {
                    self.interaction.pointer = None;
                }
                let finger_pan = kind == PointerKind::Touch && self.finger_mode() == FingerDrawing::MoveCanvas;
                let navigation_contact = kind == PointerKind::Touch && !finger_pan
                    && phase == ContactPhase::Down && self.interaction.pointer.is_none() && !self.touch.is_active()
                    && (matches!(self.navigation_mode(), Some(NavigationMode::Zoom | NavigationMode::ZoomOut | NavigationMode::Rotate))
                        || (self.finger_drawing() && self.navigation_mode().is_some()));
                let transform_contact = kind == PointerKind::Touch
                    && (self.interaction.pointer.is_some_and(|contact| contact.id == id && contact.kind == kind)
                        || (phase == ContactPhase::Down && self.interaction.pointer.is_none()
                            && !self.touch.is_active() && !finger_pan && self.object_touch_hit(position)));
                let finger_contact = kind == PointerKind::Touch && self.finger.owns(id);
                if kind == PointerKind::Touch && !transform_contact && !navigation_contact && !finger_contact {
                    if self.touch.contacts.decided() == Some(contact_gestures::Intent::Scrub) {
                        reply.handled = true;
                    } else if self.interaction.pointer.is_none() && !self.state.settings_open {
                        reply.change = if self.edge_swipe(id, phase, position) {
                            self.changed(regions::LAYOUT, false)
                        } else {
                            self.touch_navigation(phase, None)
                        };
                        reply.handled = true;
                    }
                } else {
                    let paint = self.pointer_contact_paints(kind, button, position);
                    let owned=self.interaction.pointer.is_some_and(|p|p.paint);
                    reply.handled |= owned;

                    if phase == ContactPhase::Down
                        && self.interaction.pointer.is_none()
                        && !self.state.settings_open
                        && (paint || self.navigation_idle())
                        && button != PointerButton::Other
                    {
                        if !finger_contact { self.touch.clear(); }
                        let navigation = (!paint).then(|| self.begin_navigation(button, position));
                        self.interaction.pointer = Some(PointerContact {
                            id,
                            kind,
                            paint,
                            position,
                            navigation,
                        });
                        if button == PointerButton::Primary && self.clone_source_contact(kind, position) {
                            self.begin_clone_source_contact(id, kind, position);
                        }
                    }
                    if let Some(mut contact) = self.interaction.pointer.filter(|p| p.id == id && p.kind == kind
                        && (!p.paint || (button==PointerButton::Primary && (phase!=ContactPhase::Down || !owned)))) {
                        reply.handled = true;
                        reply.paint = contact.paint;
                        if let Some(change) = self.clone_source_input(id, phase, position) {
                            reply.change = change;
                        } else if let Some(mut navigation) = contact.navigation {
                            reply.change = self.navigate_pointer(&mut navigation, contact.position, phase, position)?;
                            contact.navigation = Some(navigation);
                        }
                        self.interaction.pointer =
                            if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                                None
                            } else {
                                Some(PointerContact {
                                    position,
                                    ..contact
                                })
                            };
                    }
                }
            }
            UiInput::ReleaseKeys => reply.change = self.release_keys()?,
            UiInput::Blur => {
                self.state.phone.capy_drag = false;
                self.pen_input.clear();
                if self.cancel_picker() {
                    reply.change = self.changed(regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION | regions::COLOR_PREVIEW, true);
                }
                self.eyedropper.cancel();
                if !self.stroke_contact_active() && self.cancel_layer_contact()? {
                    reply.cancel_paint = true;
                    reply.change = self.changed(regions::DOCUMENT, true);
                }
                self.cursor_input(None);
                reply.cancel_paint |= self.interaction.pointer.take().is_some_and(|p| p.paint)
                    || self.input_pending
                    || self.engine.has_active_stroke();
                reply.change = merge_change(reply.change, self.release_keys()?);
                self.interaction.navigation = None;
                self.interaction.holds.clear();
                let released: Vec<_> = self.interaction.momentary.drain(..).map(|(_, restore)| restore).collect();
                self.interaction.restores.extend(released);
                self.interaction.axes.clear();
                self.interaction.facts.held = false;
                // A native DND grab can blur the window without ending the
                // drag. Only the host's drag-end/cancel lifecycle releases it.
                let divider = self.divider_drag.take();
                let floating = self.floating_resize.take();
                let workspace = self.workspace_drag.take();
                self.workspace_tab_drag = None;
                if divider.is_some()
                    || floating.is_some()
                    || workspace.is_some()
                {
                    self.workspace_history.cancel(&mut self.state.workspace);
                    self.sync_work_area();
                    self.refresh_commands();
                    reply.change = self.changed(regions::LAYOUT | regions::COMMANDS, false);
                }
                self.touch.clear();
            }
        }
        if let Some(gesture) = gesture {
            self.perform_touch_gesture(gesture, &mut reply)?;
        }
        reply.change.canvas_wake |= self.touch_repeat_pending();
        self.settle_holds_into(&mut reply)?;
        if self.notices.publishing() {
            reply.change = merge_change(reply.change, self.changed(0, false));
        }
        self.refresh_chrome();
        if let Some((was_hidden, popup_open)) = contact {
            reply.dismiss_popups = popup_open;
            reply.handled |= popup_open
                || (was_hidden && !self.interaction.hidden)
                || (released_chrome_pin && self.interaction.hidden);
        }
        reply.navigation_cursor = self.navigation_mode();
        reply.pan_cursor = reply.navigation_cursor == Some(NavigationMode::Pan);
        Ok(reply)
    }

    pub fn hold_canvas_backdrop(&self) -> bool {
        self.input_pending || self.engine.has_active_stroke() || self.operation.dragging()
    }

    fn refresh_chrome(&mut self) {
        if self.phone_layout().is_some() {
            self.zen_peek = Default::default();
            self.interaction.hidden = self.state.phone.hidden;
            return;
        }
        if !self.state.workspace.zen_mode {
            self.interaction.keep_chrome_until_contact = false;
            self.zen_peek = Default::default();
        }
        let pinned = self.interaction.facts.held
            || self.interaction.facts.dragging
            || self.interaction.facts.popup_open
            || self.interaction.keep_chrome_until_contact
            || self.state.settings_open
            || self.state.customization.is_open()
            || self.divider_drag.is_some()
            || self.floating_resize.is_some()
            || self.workspace_drag.is_some_and(|drag| drag.chrome_visible);
        self.interaction.hidden = self.state.workspace.zen_mode && !pinned;
    }
    pub(crate) fn panel_measurement_cache(&self)->crate::panel_measurements::PanelMeasurementCache {
        let mut cache=self.panel_measurements.clone();
        cache.identities=crate::measurement_shape::identities(&self.state);cache
    }
    fn surface_scale(&self) -> f32 {
        self.logical_viewport.map_or(1., |v| (self.state.camera.viewport[0] as f32 / v[0]).max(f32::EPSILON))
    }
    pub(crate) fn document_scale(&self) -> f32 {
        self.state.camera.zoom / self.surface_scale()
    }
    fn workspace_viewport(&self)->[f32;2] {
        self.logical_viewport.or(self.interaction.viewport).unwrap_or(self.state.camera.viewport.map(|value|value as f32))
    }
    /// Measure once in logical workspace units; all hosts use the same chrome
    /// insets, docking topology, and tile allocation rules.
    pub fn layout(&self, viewport: [f32; 2]) -> ResolvedLayout {
        #[cfg(test)]
        test_support::LAYOUT_RESOLVES.with(|count| count.set(count.get() + 1));
        self.layout_resolve_input().resolve(viewport)
    }
    /// Layout-aware hosts retain controls at content_revision and apply these
    /// live dimensions on their display clock. Gesture completion remains full.
    pub fn workspace_layout_update(&self, viewport: [f32; 2]) -> crate::WorkspaceLayoutUpdate<'_> {
        let layout = &self.state.workspace.layout;
        crate::WorkspaceLayoutUpdate {
            workspace_update: self.workspace_update(),
            layout: self.layout(viewport),
            workspace_layout: crate::WorkspaceLayoutState {
                bands: &layout.bands,
                floating: &layout.floating,
                collapsed: &layout.collapsed,
                fit_tab_groups: &layout.fit_tab_groups,
                fit_height_groups: &layout.fit_height_groups,
                column_stacks: &layout.column_stacks,
            },
            camera: &self.state.camera,
            header_presentation: &layout.header_presentation,
            panel_measurements: &layout.measurements,
        }
    }
    /// Hosts can slide the pressed tab while the shared gesture still owns its
    /// source group. Once detached, the floating panel supplies the feedback.
    pub fn dragging_attached_tab(&self) -> bool {
        self.workspace_drag.is_some_and(|drag| {
            matches!(drag.original, DockItem::Panel { .. }) && drag.floating.is_none()
        })
    }

    /// Hosts supply complete tab geometry after press selection, when their
    /// drag recognizer starts the workspace gesture.
    pub fn begin_tab_drag(&mut self, tabs: &[TabHit], clip: Bounds) {
        self.workspace_tab_drag = (|| {
            let drag = self
                .workspace_drag
                .filter(|_| self.dragging_attached_tab())?;
            let group = self.state.workspace.layout.panel_group(drag.panel)?;
            let panels = self.state.workspace.layout.group_panels(group).ok()?;
            if tabs.iter().filter(|tab| tab.group == group).count() != panels.len() {
                return None;
            }
            let source = panels.iter().position(|p| *p == drag.panel)?;
            crate::tab_drag::TabDrag::new(group, source, drag.press, tabs, clip)
        })();
    }

    pub fn tab_drag_preview(&self, position: [f32; 2]) -> Option<crate::TabDragPreview> {
        if !self.dragging_attached_tab() {
            return None;
        }
        self.workspace_tab_drag.as_ref()?.preview(position)
    }

    pub fn workspace_model_revision(&self) -> u64 {
        self.workspace_model_revision
    }

    /// Revision of retained controls/resources, excluding eligible resize layouts.
    pub fn workspace_content_revision(&self) -> u64 {
        self.workspace_content_revision
    }

    /// One coherent presentation, usable directly by GTK, through Wasm, or via
    /// a native bridge. Geometry is in logical workspace units, never pixels.
    pub fn workspace_update(&self) -> WorkspaceUpdate {
        WorkspaceUpdate {
            revision: self.state.revision,
            model_revision: self.workspace_model_revision,
            content_revision: self.workspace_content_revision,
            canvas_bar: self.canvas_bar_presentation().copied(),
            drag: self.workspace_drag.map(|drag| WorkspaceDragPresentation {
                item: drag.original,
                position: drag.position,
                group: drag.floating.and_then(|id| {
                    self.layout(drag.viewport)
                        .groups
                        .into_iter()
                        .find(|g| g.id == id)
                        .map(|g| WorkspaceGroupPosition {
                            id,
                            bounds: drag.preview.unwrap_or(g.bounds),
                        })
                }),
                tab: self.workspace_tab_drag.as_ref().and_then(|tab| {
                    self.tab_drag_preview(drag.position)
                        .map(|preview| WorkspaceTabPresentation {
                            group: tab.group,
                            panel: drag.panel,
                            clip: tab.clip,
                            source: tab.source_bounds(),
                            preview,
                        })
                }),
                drop_hint: (self.workspace_tab_drag.is_none() || !self.dragging_attached_tab()).then(|| self.drop_hint(
                    drag.viewport,
                    drag.position,
                    &self.workspace_drag_tabs,
                    drag.original,
                    None,
                )).flatten(),
            }),
        }
    }

    fn drag_workspace(
        &mut self,
        item: DockItem,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        tabs: std::sync::Arc<[TabHit]>,
    ) -> Result<(), String> {
        valid_viewport(viewport)?;
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid drag position".into());
        }
        if phase == ContactPhase::Cancel {
            if let Some(drag) = self.workspace_drag.filter(|d| d.original == item) {
                self.workspace_drag = None;
                self.workspace_tab_drag = None;
                self.workspace_history.cancel(&mut self.state.workspace);
                if let Some(DrawerAnchor::Column {
                    column,
                    group,
                    origin,
                }) = drag.drawer
                {
                    self.state.customization.column_drawers.retain(|d| {
                        !matches!(d.anchor, DrawerAnchor::Column { column: c, .. } if c == column)
                    });
                    self.state
                        .customization
                        .column_drawers
                        .push(ContentDrawer::for_column(
                            &self.state.workspace.layout,
                            group,
                            origin,
                        )?);
                }
                self.interaction.keep_chrome_until_contact = false;
            }
            return Ok(());
        }
        self.workspace_drag_tabs = tabs;
        self.interaction.viewport = Some(viewport);
        if phase == ContactPhase::Down {
            self.workspace_tab_drag = None;
            let mut layout = self.layout(viewport);
            layout.groups.extend(
                self.state
                    .customization
                    .column_drawer_groups(&self.state.workspace.layout, &self.state.phone, viewport),
            );
            if let DockItem::Column { column } = item {
                let source = layout
                    .collapsed
                    .iter()
                    .find(|c| c.id == column)
                    .ok_or("Unknown collapsed column")?;
                self.workspace_history.begin_named(
                    &self.state.workspace,
                    LayoutChange::panels(LayoutPanelAction::Moved, workspace::description::item_name(&self.state.workspace.layout, item)),
                );
                self.workspace_drag = Some(WorkspaceDrag {
                    original: item,
                    item,
                    panel: source.groups[0].active,
                    source: source.bounds,
                    detach_bounds: source.bounds,
                    source_is_icon: false,
                    torn_off: false,
                    floating: None,
                    preview: None,
                    offset: [0.; 2],
                    press: position,
                    chrome_visible: true,
                    moved: false,
                    drawer: None,
                    position,
                    viewport,
                });
                self.state.customization = CustomizationState::default();
                return Ok(());
            }
            if let DockItem::Tile { panel, tile } = item {
                let index = self.state.workspace.layout.panel(panel)?.tiles().iter().position(|t| t.id == tile);
                let source = layout.groups.iter().filter(|g| g.active == panel).find_map(|g| {
                    let b = *g.tiles.as_ref()?.tiles.get(index?)?;
                    Some(Bounds { x: g.body().x + b.x, y: g.body().y + b.y, ..b })
                }).ok_or("Unknown drag source")?;
                self.workspace_history.begin_named(
                    &self.state.workspace,
                    LayoutChange::panels(LayoutPanelAction::Moved, workspace::description::item_name(&self.state.workspace.layout, item)),
                );
                self.workspace_drag = Some(WorkspaceDrag {
                    original: item, item, panel, source, detach_bounds: source, source_is_icon: false, torn_off: false,
                    floating: None, preview: None, offset: [position[0] - source.x, position[1] - source.y], press: position,
                    chrome_visible: true, moved: false, drawer: None, position, viewport,
                });
                return Ok(());
            }
            // Collapsed icon tiles are panel sources too. Keep their small
            // pickup bounds so tear-off starts from the icon, without opening
            // a drawer or expanding the column as a separate history action.
            let icon_source = if let DockItem::Panel { panel } = item {
                layout
                    .collapsed
                    .iter()
                    .flat_map(|c| &c.groups)
                    .find_map(|g| {
                        g.icons
                            .iter()
                            .find(|i| {
                                i.panel == panel && i.bounds.contains(position[0], position[1])
                            })
                            .map(|i| (g.group, g.icons.len(), g.active, i.bounds, false, i.bounds))
                    })
            } else {
                None
            };
            let (source_id, source_count, source_active, source_bounds, source_floating, detach_bounds) =
                icon_source
                    .or_else(|| {
                        let source = match item {
                            DockItem::Group { group } => {
                                layout.groups.iter().find(|g| g.id == group)
                            }
                            DockItem::Panel { panel } => {
                                layout.groups.iter().find(|g| g.panels.contains(&panel))
                            }
                            _ => None,
                        }?;
                        Some((
                            source.id,
                            source.panels.len(),
                            source.active,
                            source.bounds,
                            source.floating,
                            Bounds {
                                height: if source.tabs_visible { TAB_BAR_HEIGHT.min(source.bounds.height) } else { source.bounds.height },
                                ..source.bounds
                            },
                        ))
                    })
                    .ok_or("Unknown drag source")?;
            let normalized = if source_count == 1 {
                DockItem::Group { group: source_id }
            } else {
                item
            };
            let whole = matches!(normalized, DockItem::Group { .. });
            self.workspace_history.begin_named(
                &self.state.workspace,
                LayoutChange::panels(LayoutPanelAction::Moved, workspace::description::item_name(&self.state.workspace.layout, item)),
            );
            self.workspace_drag = Some(WorkspaceDrag {
                position,
                viewport,
                original: item,
                item: normalized,
                panel: match item {
                    DockItem::Panel { panel } => panel,
                    _ => source_active,
                },
                source: source_bounds,
                detach_bounds,
                source_is_icon: icon_source.is_some(),
                torn_off: false,
                floating: (whole && source_floating).then_some(source_id),
                preview: (whole && source_floating).then_some(source_bounds),
                offset: [position[0] - source_bounds.x, position[1] - source_bounds.y],
                press: position,
                chrome_visible: !source_floating || !self.interaction.hidden,
                moved: false,
                drawer: self
                    .state
                    .customization
                    .column_drawers
                    .iter()
                    .find_map(|d| {
                        matches!(d.anchor, DrawerAnchor::Column { group, .. } if group == source_id)
                            .then_some(d.anchor)
                    }),
            });
            if whole && source_floating {
                let floats = &mut self.state.workspace.layout.floating;
                let index = floats
                    .iter()
                    .position(|f| f.root.id() == source_id)
                    .unwrap();
                let floating = floats.remove(index);
                floats.push(floating);
            }
            // Measured column drawers are dock projections: keep them available
            // for drops until a move removes their source from the column. Hosts
            // without drawer drag support retain their existing dismissal behavior.
            let mut column_drawers = std::mem::take(&mut self.state.customization.column_drawers);
            column_drawers.retain(|d| {
                matches!(d.anchor, DrawerAnchor::Column { group, .. } if self.state.customization.column_drawer_bounds.iter().any(|m| m.group == group))
            });
            self.state.customization = CustomizationState {
                column_drawers,
                column_drawer_bounds: std::mem::take(
                    &mut self.state.customization.column_drawer_bounds,
                ),
                drawer_tiles: std::mem::take(&mut self.state.customization.drawer_tiles),
                ..CustomizationState::default()
            };
            return Ok(());
        }
        let Some(mut drag) = self.workspace_drag.filter(|d| d.original == item) else { return Ok(()) };
        if self.state.phone_presentation(viewport).is_some() {
            self.workspace_drag = None;
            self.workspace_tab_drag = None;
            self.workspace_history.cancel(&mut self.state.workspace);
            self.interaction.keep_chrome_until_contact = false;
            return Ok(());
        }
        drag.position = position;
        drag.viewport = viewport;
        drag.moved |= position != drag.press;
        if drag.floating.is_none()
            && !matches!(drag.item, DockItem::Column { .. } | DockItem::Tile { .. })
            && drag.detach_bounds.distance_to(position) > crate::layout::WORKSPACE_PROXIMITY
        {
            self.state.workspace.layout.move_item(
                viewport,
                drag.item,
                DockTarget::Float { position },
            )?;
            let group = self.state.workspace.layout.panel_group(drag.panel).unwrap();
            // Preserve the visible size for pickup; release selects a separate
            // content-aware height. A list's natural height can be much larger
            // than its viewport, and a drawer is wider than its collapsed source.
            // Standalone toolbars still convert to their compact grid; an icon
            // has no visible panel size, so it keeps the measured/default size.
            let preserve_size = !(drag.source_is_icon
                || drag.panel.kind() == PanelKind::Tiles
                    && self.state.workspace.layout.group_panels(group)?.len() == 1);
            if preserve_size {
                let floating = self
                    .state
                    .workspace
                    .layout
                    .floating
                    .iter_mut()
                    .find(|f| f.root.id() == group)
                    .unwrap();
                floating.width = drag.source.width;
                floating.default_width = Some(drag.source.width);
                floating.height = Some(drag.source.height);
            }
            let floated = self
                .layout(viewport)
                .groups
                .into_iter()
                .find(|g| g.id == group)
                .unwrap();
            drag.floating = Some(group);
            drag.torn_off = true;
            drag.preview = Some(floated.bounds);
            drag.item = DockItem::Group { group };
            // A ribbon becomes a compact vertical grid, with its grip at the
            // bottom. Tabbed groups keep the original header grab offset.
            drag.offset = if floated.tabs_visible {
                [
                    self.workspace_tab_drag
                        .as_ref()
                        .map_or(drag.offset[0], |tab| tab.grab_offset_x())
                        .min(floated.bounds.width - 10.0)
                        .max(0.0),
                    drag.offset[1].min(TAB_BAR_HEIGHT),
                ]
            } else if preserve_size {
                [
                    drag.offset[0].min(floated.bounds.width),
                    floated.bounds.height - (drag.source.height - drag.offset[1]),
                ]
            } else {
                [floated.bounds.width * 0.5, floated.bounds.height - 10.0]
            };
        }
        if let Some(group) = drag.floating {
            if let Some(preview) = &mut drag.preview {
                preview.x = position[0] - drag.offset[0];
                preview.y = position[1] - drag.offset[1];
            }
            // Fit the eventual floating placement, independently of the live
            // preview. Release over a dock uses the contact's validated target;
            // release elsewhere exposes this fitted layout in the same undo.
            self.state.workspace.layout.move_floating(
                group,
                [position[0] - drag.offset[0], position[1] - drag.offset[1]],
                viewport,
            )?;
        }
        self.workspace_drag = Some(drag);
        if phase == ContactPhase::Up {
            if drag.moved
                && let Some(hint) = self.drop_hint(viewport, position, &self.workspace_drag_tabs, item, None)
            {
                self.state
                    .workspace
                    .layout
                    .move_item(viewport, drag.item, hint.target)?;
            } else if drag.moved
                && let (Some(group), Some(preview)) = (drag.floating, drag.preview)
            {
                self.state.workspace.layout.settle_floating_drop(
                    group,
                    viewport,
                    preview,
                    (!drag.source_is_icon).then_some(drag.source.height),
                    drag.torn_off,
                )?;
                if drag.torn_off {
                    let layout = &mut self.state.workspace.layout;
                    let pending: Vec<_> = layout.group_panels(group)?.iter().copied().filter(|panel|
                        !layout.measurements.iter().any(|measurement| measurement.panel == *panel && measurement.content_height > 0.)
                    ).collect();
                    self.floating_auto_fit.retain(|(id, _)| *id != group);
                    if !pending.is_empty() {
                        self.floating_auto_fit.push((group, pending));
                    }
                }
            }
            self.workspace_drag = None;
            self.workspace_tab_drag = None;
            if matches!(drag.item, DockItem::Tile { .. }) {
                self.workspace_history.finish(&self.state.workspace);
            } else {
                self.workspace_history.finish_move(&mut self.state.workspace);
            }
            self.interaction.keep_chrome_until_contact = false;
        }
        Ok(())
    }

    /// A preview is offered only when the same transactional move will succeed.
    /// Measured native tab rectangles are input, not host-side docking policy.
    pub fn drop_hint(
        &self,
        viewport: [f32; 2],
        position: [f32; 2],
        tabs: &[TabHit],
        item: DockItem,
        expansion: Option<PanelExpansion>,
    ) -> Option<DropHint> {
        let item = self
            .workspace_drag
            .filter(|d| d.original == item)
            .map_or(item, |d| d.item);
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.0)
            || !position.into_iter().all(f32::is_finite)
            || !(Bounds {
                x: 0.0,
                y: 0.0,
                width: viewport[0],
                height: viewport[1],
            })
            .contains(position[0], position[1])
        {
            return None;
        }
        let mut resolved = self.layout(viewport);
        resolved.groups.extend(
            self.state
                .customization
                .column_drawer_groups(&self.state.workspace.layout, &self.state.phone, viewport),
        );
        let docks_hidden = self.state.workspace.zen_mode
            && self
                .workspace_drag
                .map_or(self.interaction.hidden, |drag| !drag.chrome_visible);
        if docks_hidden {
            let layout = &self.state.workspace.layout;
            resolved.groups.retain(|g| g.floating || layout.shows_in_zen(g.id));
            resolved.dividers.clear();
        }
        if let Some(expansion) = expansion
            && expansion.bounds.contains(position[0], position[1])
        {
            let mut preview = expansion.preview;
            preview.x += expansion.bounds.x;
            preview.y += expansion.bounds.y;
            // The configuration column is not a docking destination.
            if !preview.contains(position[0], position[1]) {
                return None;
            }
            let index = resolved
                .groups
                .iter()
                .position(|g| g.id == expansion.group)?;
            let mut group = resolved.groups.remove(index);
            group.bounds = preview;
            if let Some(tiles) = &group.tiles {
                group.tiles = Some(toolbar_tile_layout(
                    preview.width,
                    group.body().height,
                    group.axis,
                    self.state
                        .workspace
                        .layout
                        .panel(group.active)
                        .ok()?
                        .tiles(),
                    !group.tabs_visible,
                    tiles.presentation.tile_style,
                ));
            }
            resolved.groups.push(group);
        }
        // Moving a complete floating group must not target its own tab area.
        let source_group = match item {
            DockItem::Group { group } => Some(group),
            DockItem::Panel { panel } => {
                self.state.workspace.layout.panel_group(panel).filter(|g| {
                    self.state
                        .workspace
                        .layout
                        .group_panels(*g)
                        .is_ok_and(|p| p.len() == 1)
                })
            }
            _ => None,
        };
        if source_group.is_some() {
            resolved.groups.retain(|g| Some(g.id) != source_group);
        }
        let hint = if let Some(preview) = self.tab_drag_preview(position)
            && self.workspace_drag.is_some_and(|drag| drag.item == item)
        {
            let group = self.workspace_tab_drag.as_ref()?.group;
            DropHint {
                target: DockTarget::Tab { group, index: Some(preview.insertion) },
                bounds: crate::layout::tab_insertion_line(
                    resolved.groups.iter().find(|g| g.id == group)?, tabs, preview.insertion,
                ),
            }
        } else {
            let menubar = (!docks_hidden && !matches!(item, DockItem::Tile { .. }))
                .then(|| self.state.workspace.layout.menubar_drop_hint(&resolved, position)).flatten();
            let prepend = (!docks_hidden && matches!(item, DockItem::Panel { .. } | DockItem::Group { .. }))
                .then(|| resolved.prepend_group_drop_hint(position)).flatten();
            let compact_edge = (!docks_hidden)
                .then(|| self.state.workspace.layout.compact_edge_drop_hint(
                    &resolved, item, position, self.workspace_drag.and_then(|drag| drag.preview),
                )).flatten();
            if let Some(hint) = prepend.or(compact_edge).or(menubar) {
                hint
            } else if let DockItem::Column { column } = item {
                if docks_hidden {
                    return None;
                }
                self.state
                    .workspace
                    .layout
                    .column_drop_hint(&resolved, column, position)?
            } else if let DockItem::Tile { panel, tile } = item {
                let layout = &self.state.workspace.layout;
                let source = layout
                    .panel(panel)
                    .ok()?
                    .tiles()
                    .iter()
                    .find(|t| t.id == tile)?;
                // Separators themselves still reorder as ordinary toolbar tiles.
                let group_hint = (source.control != crate::ToolbarControl::Divider)
                    .then(|| resolved.tile_group_drop_hint(position, layout))
                    .flatten();
                group_hint.or_else(|| resolved.tile_drop_hint(position, layout))?
            } else {
                (!docks_hidden)
                    .then(|| resolved.stack_item_drop_hint(position))
                    .flatten()
                    .or_else(|| resolved.drop_hint(position[0], position[1], tabs, !docks_hidden))?
            }
        };
        let mut probe = self.state.workspace.layout.clone();
        probe.move_item(viewport, item, hint.target.clone()).ok()?;
        (probe != self.state.workspace.layout).then_some(hint)
    }
    pub fn engine(&self) -> &CanvasEngine<R> {
        &self.engine
    }
    pub fn poll_completed_stroke(&mut self) {
        self.engine.poll_completed_stroke();
    }
    pub fn set_display_period(&mut self, period_ns: Option<u64>) {
        self.engine.set_display_period(period_ns);
    }
    /// Surface lifecycle/presentation only; UI document edits use dispatch.
    pub fn renderer_mut(&mut self) -> &mut R {
        self.engine.backend_mut()
    }
    pub fn stroke_recording(
        &mut self,
    ) -> std::sync::MutexGuard<'_, layer_engine::recording::Recorder> {
        self.engine.recording.lock().unwrap()
    }

    pub fn renderer_stats(&self) -> crate::StatsView {
        self.renderer_stats_with_frame_rate(None)
    }
    pub fn renderer_stats_with_frame_rate(&self, frame_rate: Option<layer_render::FrameRate>) -> crate::StatsView {
        let mut telemetry = self.engine.backend().telemetry();
        telemetry.frame_rate = frame_rate.or(telemetry.frame_rate);
        self.stats_from_telemetry(telemetry)
    }
    pub(crate) fn stats_from_telemetry(&self, telemetry: layer_render::RendererTelemetry) -> crate::StatsView {
        crate::StatsView {
            selection_values: self.selection_masks.refine_values,
            selection_previews: self.selection_masks.refine_previews,
            ..crate::stats::view(telemetry, self.localization())
        }
    }
    /// Live execution availability, including temporary canvas locks. Retained
    /// controls use `state.commands`; dispatch always rechecks this live state.
    pub fn command(&self, id: CommandId) -> CommandState {
        let (enabled, selected) = self.command_flags(id);
        let label = self.command_label(id);
        let icon = self.command_icon(id);
        let retained = self.state.commands.iter().find(|command| command.id == id);
        let tooltip = retained.filter(|command| command.label == label && command.icon == icon).map_or_else(
            || self.command_tooltip(id, &label),
            |command| command.tooltip.clone(),
        );
        CommandState {
            checkable: id.is_toggle(),
            icon,
            id,
            label,
            tooltip,
            enabled,
            disabled_reason: (!enabled).then(|| self.disabled_reason_unchecked(id)),
            selected,
            bindings: retained.map_or_else(|| self.state.settings.command_keys(id).iter().map(|key| key.native_binding(self.state.platform)).collect(), |command| command.bindings.clone()),
            shortcut: retained.map_or_else(|| self.state.settings.action_shortcut_localized(&UiAction::Invoke { command: id }, self.state.platform, &self.state.localization), |command| command.shortcut.clone()),
        }
    }
    pub(crate) fn published_command(&self, id: CommandId) -> std::borrow::Cow<'_, CommandState> {
        self.state.commands.get(id as usize).filter(|command| command.id == id)
            .map_or_else(|| std::borrow::Cow::Owned(self.command(id)), std::borrow::Cow::Borrowed)
    }
    fn idle_gates(&self) -> IdleGates {
        IdleGates {
            document: self.document_idle_reason().is_none(),
            navigation: self.navigation_idle(),
            workspace: self.require_workspace_idle().is_ok(),
        }
    }
    fn published_idle_gates(&self) -> IdleGates {
        if self.canvas_idle() { self.idle_gates() } else { self.published_idle }
    }
    fn command_tooltip(&self, id: CommandId, label: &str) -> String {
        let label = self.tools.tooltip_label(id, label, &self.state.brush, self.layer_interaction.tool, &self.state.localization);
        self.state.settings.action_tooltip_localized(&label, &UiAction::Invoke { command: id }, self.state.platform, &self.state.localization)
    }
    fn command_label(&self, id: CommandId) -> std::sync::Arc<str> {
        if id == CommandId::ResetLayout && self.managed_workspace.is_some() {
            self.state.localization.text(MessageId::COMMAND_RESTORE_STARTING_LAYOUT)
        } else if self.cropping() && matches!(id, CommandId::ApplyTransform | CommandId::CancelTransform | CommandId::ResetTransform) {
            match id {
                CommandId::ApplyTransform => self.state.localization.text(MessageId::COMMAND_APPLY_CROP),
                CommandId::CancelTransform => self.state.localization.text(MessageId::COMMAND_CANCEL_CROP),
                _ => self.state.localization.text(MessageId::COMMAND_RESET_CROP),
            }
        } else if id == CommandId::SoftProof {
            self.state.localization.text(MessageId::COMMAND_SOFT_PROOF_TOGGLE)
        } else if let Some(label) = self.object_command_label(id).or_else(|| self.vector_command_label(id)) {
            label
        } else if id == CommandId::MergeDown {
            self.merge_down_label()
        } else if id == CommandId::ApplyLayerMask && self.engine.document().working.occurrence
            .and_then(|h| self.engine.document().scene().occurrence(h)).is_some_and(|o| o.kind() == LayerKind::Object) {
            self.state.localization.text(MessageId::COMMAND_RASTERIZE_AND_APPLY_MASK)
        } else {
            id.localized_label(&self.state.localization)
        }
    }
    fn command_icon(&self, id: CommandId) -> Option<&'static str> {
        match id {
            CommandId::Select => self.selection_tools.options.tool.command().icon(),
            CommandId::ZenMode => Some(self.state.settings.zen_icon.icon()),
            CommandId::Fullscreen if self.state.fullscreen => Some("fullscreen-exit"),
            _ => self.tools.command_preset_in(id, &self.state.brush, self.layer_interaction.tool).map(|preset| tools::icon(self.tools.base_id(preset))).or_else(||id.icon()),
        }
    }
    /// Zen keeps a column open unless it shows a panel Zen keeps visible.
    fn escape_closes_column(&self, column: u32) -> bool {
        let layout = &self.state.workspace.layout;
        self.divider_drag.is_none() && (!self.interaction.hidden || {
            let open = layout.column_stack(column).open_column.unwrap_or(column);
            layout.panels.iter()
                .filter_map(|panel| layout.panel_group(panel.id))
                .any(|group| layout.collapsed_column_for_group(group) == Some(open) && self.zen_keeps(group))
        })
    }
    /// One Escape closes one thing: the Layers drawer's properties, then
    /// drawers, then what the canvas bar edits or an enabled Escape binding,
    /// then open columns.
    fn escape_one(&mut self, modifiers: Modifiers) -> Result<Option<UiChange>, String> {
        if self.phone_layout().is_some() && (self.state.phone.menu || self.state.phone.hidden) {
            if self.state.phone.menu {
                return self.dispatch(UiAction::Phone { action: PhoneAction::MenuBack { route: self.state.phone.menu_navigation.current() } }).map(Some);
            }
            self.state.phone.hidden = false;
            self.refresh_chrome();
            return Ok(Some(self.changed(regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS, false)));
        }
        if self.state.customization.drawer.as_ref().is_some_and(|d| d.layer_properties == Some(true)) {
            return self.dispatch(UiAction::Customize { action: CustomizationAction::ToggleLayerDrawerProperties }).map(Some);
        }
        if self.state.customization.has_drawer() {
            let columns: Vec<_> = self.state.customization.column_drawers.iter()
                .filter_map(|d| match d.anchor { DrawerAnchor::Column { column, .. } => Some(column), _ => None })
                .filter(|column| self.escape_closes_column(*column))
                .collect();
            for column in columns {
                self.dispatch(UiAction::Customize { action: CustomizationAction::CloseColumn { column } })?;
            }
            return self.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded }).map(Some);
        }
        if let Some(change) = self.escape_canvas_bar(modifiers)? {
            return Ok(Some(change));
        }
        if self.held_shortcut_matches("escape", modifiers, true).iter().any(|b| self.binding_enabled(&b.action)) {
            return Ok(None);
        }
        let columns: Vec<_> = self.state.workspace.layout.column_stacks.iter()
            .filter(|s| s.open_column.is_some() && self.escape_closes_column(s.column))
            .map(|s| s.column)
            .collect();
        let mut change = None;
        for column in columns {
            change = Some(self.dispatch(UiAction::Customize { action: CustomizationAction::CloseColumn { column } })?);
        }
        Ok(change)
    }
    fn cancel_phone_slider(&mut self) -> Result<(), String> {
        if let Some((control, value, context)) = self.state.phone.slider.take()
            && context == self.state.toolbar_context() {
            self.dispatch(control.slider().ok_or("Not a slider")?.action(value))?;
        }
        Ok(())
    }
    pub(crate) fn toggle_phone_drawer(&mut self, control: ToolbarControl, anchor: DrawerAnchor) -> Result<UiChange, String> {
        self.state.customization.drawer = if self.state.customization.drawer.as_ref().is_some_and(|d| d.anchor == anchor) {
            None
        } else { Some(ContentDrawer::for_control(control, anchor)?) };
        Ok(self.changed(regions::CUSTOMIZATION, false))
    }
    pub fn capy_action(&self) -> UiAction {
        if self.phone_layout().is_some() { UiAction::Phone { action: PhoneAction::Capy } }
        else { UiAction::Invoke { command: CommandId::ZenMode } }
    }
    pub fn capy_caption(&self, viewport: [f32; 2]) -> std::sync::Arc<str> {
        self.localization().text(if self.state.phone_presentation(viewport).is_some() && !self.state.phone.hidden {
            MessageId::MENU_MAIN_MENU
        } else { MessageId::WORKSPACE_HEADER_CAPY })
    }
    pub fn phone_layout(&self) -> Option<crate::PhoneLayout> {
        self.state.phone_presentation(self.workspace_viewport())
    }
    pub fn main_menu_extras(&self) -> [bool; 2] {
        let phone = self.phone_layout().is_some();
        [phone || !self.state.workspace.layout.header.entries().any(|e| matches!(e.item, HeaderItem::DocumentTitle)),
            phone || !self.state.workspace.layout.header.entries().any(|e| matches!(e.item, HeaderItem::Workspaces))]
    }
    fn command_flags(&self, id: CommandId) -> (bool, bool) {
        if id == CommandId::CustomizeWorkspaceUi && self.phone_layout().is_some() { return (false, false); }
        if self.workspace_read_only
            && !matches!(id, CommandId::ApplyTransform | CommandId::CancelTransform)
        {
            return (false, false);
        }
        if self.rendering_suspended && !Self::command_without_renderer(id) {
            return (false, false);
        }
        if !id.available_on(self.state.platform) || self.state.document_file.close_ready {
            return (false, false);
        }
        let document = self.engine.document();
        let active = document.working.occurrence;
        let scene = document.scene();
        let editable = active.and_then(|handle| scene.occurrence(handle)).is_some_and(|occurrence| occurrence.kind() == LayerKind::Paint);
        let idle = self.canvas_idle();
        let object_enabled = self.object_command_enabled(id);
        if object_enabled.is_none() && let Some(enabled) = self.vector_command_enabled(id) {
            return (enabled, self.vector_command_selected(id));
        }

        let enabled = object_enabled.unwrap_or_else(|| match id {
            CommandId::SearchCommands => idle && !self.state.settings_open && !self.state.customization.blocks_shortcuts() && !self.state.customization.header_editing,
            CommandId::LiquifyReset | CommandId::LiquifyAdjust => idle && (self.operation.liquify.is_some() || self.engine.liquify_context().is_some()),
            CommandId::QuickMask | CommandId::NewSelectionLayer => idle,
            CommandId::EditBrush => self.brush_editable() || self.brush_settings.is_some(),
            CommandId::ResetBrush => self.brush_editable() && self.tools.has_changes(self.state.brush.preset),
            CommandId::SaveSelectionLayer => idle && self.has_selection(),
            CommandId::ReturnToArtwork | CommandId::ResetMaskColors | CommandId::SwapMaskColors => idle && self.selection_masks.target().is_some(),
            CommandId::MaskOverlayProtected | CommandId::FillSelectionMask | CommandId::ClearSelectionMask => idle && self.selection_masks.target().is_some_and(|t| match t {
                layer_core::SelectionTarget::Current => true,
                layer_core::SelectionTarget::Saved(id) => !document.is_locked(id),
            }),
            CommandId::Reselect => idle && !self.has_selection() && self.selection_masks.reselect.is_some(),
            CommandId::LoadSelectionLayer | CommandId::InvertSelectionLayer => {
                self.require_action_idle().is_ok()
                    && self.selection_masks.target().is_some_and(|t| match t {
                        layer_core::SelectionTarget::Current => false,
                        layer_core::SelectionTarget::Saved(layer) => id == CommandId::LoadSelectionLayer || !document.is_locked(layer),
                    })
            }
            CommandId::ClearLayer | CommandId::FillSelection | CommandId::RepairSourceProfile | CommandId::RasterizeSource
            | CommandId::InvertLayerMask | CommandId::LayerMaskEnabled | CommandId::ApplyLayerMask
                if self.selection_masks.target().is_some() => false,
            CommandId::ScaleRotate | CommandId::Figure | CommandId::Move | CommandId::EditPoints | CommandId::LassoFill | CommandId::EncloseFill | CommandId::PaintUnfilled | CommandId::Crop
                if self.selection_masks.target().is_some() => idle,
            CommandId::InvertLayerMask | CommandId::LayerMaskEnabled | CommandId::ApplyLayerMask => {
                self.require_action_idle().is_ok()
                    && !document.is_locked(active.unwrap_or_default())
                    && scene.occurrence(active.unwrap_or_default()).is_some_and(|l| {
                        l.mask.as_ref().is_some_and(|m| {
                            id != CommandId::ApplyLayerMask || (m.enabled && art_layers::apply_mask_refusal(l.kind(), self.localization()).is_none())
                        })
                    })
            }
            CommandId::EditLayerMask => {
                idle && !matches!(document.working.target, Some(SourceTarget::Coverage(_)))
                    && scene.occurrence(active.unwrap_or_default()).is_some_and(|l| l.mask.is_some())
            }
            CommandId::EditLayerContent => idle && matches!(document.working.target, Some(SourceTarget::Coverage(_))),
            CommandId::DeleteLayer if self.selection_masks.quick() => false,
            CommandId::SdrRendition => document.composition().color.depth.is_float() && self.require_action_idle().is_ok() && !self.state.document_file.busy,
            CommandId::PreviewSdr => document.composition().color.depth.is_float() && self.state.hdr_display_available && !self.state.soft_proof && !self.state.gamut_warning && self.require_action_idle().is_ok() && !self.state.document_file.busy,
            CommandId::SoftProofSetup => self.require_action_idle().is_ok() && !self.state.document_file.busy,
            CommandId::SoftProof => self.require_action_idle().is_ok() && !self.state.document_file.busy,
            CommandId::GamutWarning => document.output().proof.is_some(),
            CommandId::PutBackBubbles => !self.state.workspace.layout.bubbles.bubbles.is_empty(),
            CommandId::ResetLayout if self.managed_workspace.is_some() => {
                self.require_workspace_idle().is_ok()
                    && self
                        .managed_workspace
                        .as_ref()
                        .is_some_and(|w| self.state.workspace.layout.starting_layout_available(&w.baseline, self.phone_layout().is_some()))
            }
            CommandId::RepairSourceProfile | CommandId::RasterizeSource => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy
                    && !matches!(document.working.target, Some(SourceTarget::Coverage(_)))
                    && if id == CommandId::RepairSourceProfile { self.active_source_use().is_some_and(|target| self.can_repair_source(target)) }
                        else { self.can_edit_original(active.unwrap_or_default()) }
            }
            CommandId::RasterizeLayer | CommandId::ConvertToObject => self.conversion_refusal(id).is_none(),
            CommandId::ExportAgain => self.files.last_export.is_some() && self.require_action_idle().is_ok() && !self.state.document_file.busy,
            CommandId::AssignProfile | CommandId::ConvertColorSpace | CommandId::ChangeBitDepth | CommandId::ImportImage | CommandId::PasteAsNewImage | CommandId::DocumentProperties | CommandId::NewDocument | CommandId::OpenDocument | CommandId::ExportDocument => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy
            }
            CommandId::PasteImage | CommandId::PasteInPlace | CommandId::PasteAtView | CommandId::PasteAtCursor => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy && self.paste_refusal().is_none()
            }
            CommandId::PasteInto => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy && self.paste_into_refusal().is_none()
            }
            CommandId::Copy | CommandId::Cut | CommandId::CopyMerged | CommandId::CopyPixels => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy && self.copy_refusal(id).is_none()
            }
            CommandId::SaveDocument | CommandId::SaveDocumentAs => {
                (self.require_raster_snapshot().is_ok() || self.can_snapshot_after_mode()) && !self.state.document_file.busy
            }
            CommandId::CloseDocument => (self.require_document_snapshot_idle().is_ok() || self.can_snapshot_after_mode()) && !self.opening_drawing(),
            CommandId::ScaleRotate => idle && (self.can_transform() || self.object_target_for(LayerCanvasTool::Transform).is_some_and(|layer| document.objects_editable(layer))),
            CommandId::TransformAgain => self.require_document_idle().is_ok() && self.transform_again_refusal().is_none(),
            CommandId::TransformSnapping => idle && (self.operation.transforming() || self.layer_interaction.tool == LayerCanvasTool::Move),
            CommandId::Crop => {
                idle && (self.cropping()
                    || (self.require_action_idle().is_ok() && self.canvas_geometry_refusal().is_none()))
            }
            CommandId::CropRatioFree
            | CommandId::CropRatioOriginal
            | CommandId::CropRatioSquare
            | CommandId::CropRatioFourFive
            | CommandId::CropRatioTwoThree
            | CommandId::CropRatioFiveSeven
            | CommandId::CropRatioSixteenNine
            | CommandId::CropSwapOrientation
            | CommandId::CropOverlayThirds
            | CommandId::CropOverlayGrid
            | CommandId::CropOverlayDiagonal
            | CommandId::CropOverlayGolden
            | CommandId::CropCycleOverlay
            | CommandId::CropStraighten
            | CommandId::CropDeleteCroppedPixels
            | CommandId::CropFitContent => idle && self.cropping(),
            CommandId::StraightenToGuide => {
                idle && self.straighten_to_guide_refusal().is_none()
                    && (self.cropping() || self.require_action_idle().is_ok())
            }
            CommandId::PlacementOriginalSize => false,
            CommandId::ApplyTransform => {
                idle && self.operation.active() && !self.region_tools.applying_transform() && !self.content_bounds.baking()
            }
            CommandId::CancelTransform => idle && (self.operation.active() || self.content_bounds.busy()),
            CommandId::ResetTransform => idle && self.operation.active(),
            CommandId::TransformFlipHorizontal
            | CommandId::TransformFlipVertical
            | CommandId::TransformRotateLeft
            | CommandId::TransformRotateRight
            | CommandId::TransformFree => idle && self.operation.transforming(),
            CommandId::TransformWarp => idle && self.operation.warp_available(),
            CommandId::TransformDistort
            | CommandId::TransformNearest
            | CommandId::TransformBilinear
            | CommandId::TransformBicubic
            | CommandId::TransformLanczos => {
                idle && self.operation.transforming() && !self.operation.outline()
            }
            CommandId::TransformPerspective => {
                idle && self.transform_mode().is_some_and(|(mode, _)| mode == operation::TransformMode::Distort)
            }
            CommandId::TransformUniform => {
                idle && self.transform_mode().is_some_and(|(mode, _)| mode == operation::TransformMode::Free)
            }
            CommandId::WarpSplitVertical | CommandId::WarpSplitHorizontal | CommandId::WarpSplitCross | CommandId::WarpSelectPoints | CommandId::WarpResetGrid => idle && self.warp_command_available(id),
            CommandId::WarpGridThree | CommandId::WarpGridFour | CommandId::WarpGridFive => {
                idle && matches!(transform_choice(id), Some(TransformChoice::Cells(cells)) if self.warp_grid_available(cells))
            }
            CommandId::ShowRulers => idle,
            CommandId::SnapRulers => idle && self.rulers.visible,
            CommandId::DeleteRuler => {
                idle && self.selected_ruler().is_some()
            }
            CommandId::CompleteSelection => self.layer_interaction.tool == (LayerCanvasTool::Selection { kind: SelectionTool::Polygon }) && self.layer_interaction.path.len() >= 3,
            CommandId::CancelSelection => {
                !self.layer_interaction.path.is_empty() && self.layer_interaction.tool.selection_tool().is_some()
            }
            CommandId::RemoveSelectionPoint => {
                self.vector_paths.drafting() || self.layer_interaction.tool == (LayerCanvasTool::Selection { kind: SelectionTool::Polygon })
                    && !self.layer_interaction.path.is_empty()
            }
            CommandId::FinishPath | CommandId::CancelPath => self.vector_paths.drafting(),
            CommandId::JoinPaths | CommandId::ClosePath | CommandId::SplitPath | CommandId::ReversePath
            | CommandId::MakeCompoundPath | CommandId::ReleaseCompoundPath => false,
            CommandId::MaskSelection => {
                idle && document.working.selection.is_some()
                    && self.selection_masks.target().is_none()
                    && !document.is_locked(active.unwrap_or_default())
                    && !layer_core::paper::is_paper_layer(scene, active.unwrap_or_default())
                    && scene.occurrence(active.unwrap_or_default()).is_some_and(|l| {
                        l.kind() != LayerKind::Selection
                    })
            }
            CommandId::FlatAllAreas => self.can_flat_all_areas(),
            CommandId::FillConnected | CommandId::FillEverywhere => idle && matches!(self.layer_interaction.tool, LayerCanvasTool::Region { fill: true, .. }),
            CommandId::CloseGapsAuto | CommandId::CloseGapsOff => idle && self.layer_interaction.tool.region().is_some_and(|(fill, _, contiguous)| contiguous && (!fill || self.region_tools.scope != FillScope::Everywhere)),
            CommandId::EdgesLineMiddle | CommandId::EdgesExact | CommandId::EdgesGrowShrink => idle && self.layer_interaction.tool.region().is_some(),
            CommandId::FillAreasTransparent | CommandId::FillAreasTransparentOrWhite | CommandId::FillAreasAnyColour => idle && self.layer_interaction.tool.encloses(),
            CommandId::StopAtColors => idle && !self.layer_interaction.tool.encloses() && self.layer_interaction.tool.region().is_some_and(|(_, source, _)| self.lines_from(source) == RegionSource::Reference),
            CommandId::SmoothRegionEdges => idle && self.layer_interaction.tool.region().is_some_and(|(fill, _, _)| fill),
            CommandId::SelectionVisible => idle && (self.layer_interaction.tool.selection_tool().is_some() || self.layer_interaction.tool.region().is_some()),
            CommandId::SelectionEditing | CommandId::SelectionReference => {
                idle && (self.layer_interaction.tool.selection_tool().is_some() || self.layer_interaction.tool.region().is_some() || self.retouching())
            }
            CommandId::CloneSourceArm
            | CommandId::CloneAligned
            | CommandId::CloneFlipHorizontal
            | CommandId::CloneFlipVertical
            | CommandId::CloneResetOffset => self.clone_command_enabled(id),
            CommandId::Undo => {
                let (can_undo, _, _) = self.provisional_history_state();
                self.canvas_contact_idle()
                    && (self.operation.placing()
                        || self.objects.placing()
                        || self.cropping()
                        || self.applying_mode()
                        || self.vector_paths.drafting()
                        || can_undo)
            }
            CommandId::Redo => {
                let (_, can_redo, _) = self.provisional_history_state();
                self.canvas_contact_idle()
                    && !self.operation.active()
                    && !self.objects.placing()
                    && !self.vector_paths.drafting()
                    && can_redo
            }
            CommandId::SelectAll => self.require_action_idle().is_ok(),
            CommandId::Deselect | CommandId::InvertSelection => {
                self.require_action_idle().is_ok() && self.has_selection()
            }
            CommandId::ClearSelected | CommandId::ClearOutside => {
                self.require_action_idle().is_ok() && self.clear_refusal().is_none()
            }
            CommandId::CopySelectionToLayer | CommandId::CutSelectionToLayer => {
                self.require_action_idle().is_ok()
                    && self.selection_to_layer_refusal(id == CommandId::CutSelectionToLayer).is_none()
            }
            CommandId::DiscardPaintEdits => {
                self.require_action_idle().is_ok() && self.discard_paint_edits_refusal().is_none()
            }
            CommandId::MergeDown
            | CommandId::MergeGroup
            | CommandId::MergeVisible
            | CommandId::FlattenImage
            | CommandId::StampVisible => {
                self.require_action_idle().is_ok()
                    && merges::merge_kind(id).is_some_and(|kind| self.merge_refusal(kind).is_none())
            }
            CommandId::BlendPerceptual | CommandId::BlendLinear => {
                self.require_action_idle().is_ok() && !self.state.document_file.busy && self.blending_refusal().is_none()
            }
            CommandId::NewDodgeBurnLayer => self.require_action_idle().is_ok() && self.dodge_burn_refusal().is_none(),
            CommandId::FrequencySeparation => {
                self.require_action_idle().is_ok() && self.separation_refusal().is_none()
            }
            CommandId::CanvasSize
            | CommandId::ImageSize
            | CommandId::RotateImageLeft
            | CommandId::RotateImageRight
            | CommandId::RotateImage180
            | CommandId::FlipImageHorizontal
            | CommandId::FlipImageVertical
            | CommandId::Trim
            | CommandId::RevealAll => self.require_action_idle().is_ok() && self.canvas_geometry_refusal().is_none(),
            CommandId::CropCanvasToSelection => {
                self.require_action_idle().is_ok() && self.crop_to_selection_refusal().is_none()
            }
            CommandId::GrowSelection
            | CommandId::ShrinkSelection
            | CommandId::FeatherSelection
            | CommandId::BorderSelection
            | CommandId::SmoothSelection => self.require_action_idle().is_ok() && self.refine_refusal().is_none(),
            CommandId::TransformSelectionOutline => {
                self.require_action_idle().is_ok() && self.outline_refusal().is_none()
            }
            CommandId::ClearLayer | CommandId::FillSelection => {
                let vector = active.is_some_and(|handle| scene.vector_layer(handle).is_some());
                self.require_action_idle().is_ok()
                    && (editable || self.object_content())
                    && !matches!(document.working.target, Some(SourceTarget::Coverage(_)))
                    && !document.is_locked(active.unwrap_or_default())
                    && (id == CommandId::ClearLayer || (document.working.selection.is_some() && !vector))
            }
            CommandId::UndoWorkspace => {
                !self.state.customization.header_editing && self.workspace_history.can_undo()
            }
            CommandId::RedoWorkspace => {
                !self.state.customization.header_editing && self.workspace_history.can_redo()
            }
            CommandId::AddLayer | CommandId::NewVectorLayer => idle,
            CommandId::UseReferenceBelow => {
                self.require_action_idle().is_ok() && self.use_reference_below_reason().is_none()
            }
            CommandId::DeleteLayer => idle && self.can_delete_layer_rows(self.selected_layers()),
            CommandId::RaiseLayer | CommandId::LowerLayer => idle && self.can_step_layer(id == CommandId::RaiseLayer),
            CommandId::BringToFront | CommandId::BringForward | CommandId::SendBackward | CommandId::SendToBack => idle && self.vector_paths_editable(),
            CommandId::EncloseFill | CommandId::PaintUnfilled => idle && !matches!(document.working.target, Some(SourceTarget::Coverage(_))),
            CommandId::LassoFill
            | CommandId::Hand | CommandId::Zoom | CommandId::RotateView
            | CommandId::Eyedropper
            | CommandId::Gradient
            | CommandId::Figure
            | CommandId::Ruler
            | CommandId::AutoSelect
            | CommandId::Fill => idle,
            CommandId::FitCanvas | CommandId::FitWidth | CommandId::FillView | CommandId::ActualPixels
            | CommandId::RotateLeft | CommandId::RotateRight | CommandId::ResetRotation | CommandId::ResetView
            | CommandId::FlipHorizontal | CommandId::FlipVertical | CommandId::SaveView => self.navigation_idle(),
            CommandId::ZoomSelection => self.navigation_idle() && document.working.selection.as_ref()
                .is_some_and(|selection| selection.inverted || !selection.bounds().is_empty()),
            CommandId::PreviousView => self.navigation_idle() && self.navigation.previous.is_some(),
            CommandId::RestoreView => self.navigation_idle() && self.navigation.saved.is_some(),
            CommandId::ZoomIn => self.navigation_idle() && self.state.camera.zoom < MAX_ZOOM,
            CommandId::ZoomOut => self.navigation_idle() && self.state.camera.zoom > MIN_ZOOM,
            CommandId::ColorMixOklab | CommandId::ColorMixLinear | CommandId::ColorMixClassic => {
                tool_settings::color_mixing_available(self.engine.configured_brush())
            }
            CommandId::TaperAuto | CommandId::TaperOff | CommandId::TaperFixed | CommandId::TaperProportional => {
                layer_engine::can_taper(self.engine.configured_brush())
            }
            CommandId::EraseTouchedPart | CommandId::EraseWholePaths | CommandId::EraseToIntersection => self.vector_erasing_layer(false).is_some(),
            CommandId::ScaleOutlineWidths => self.selected_vector_items().is_some(),
            _ => true,
        });
        let selection = self.layer_interaction.tool.selection_tool();
        let selection_mode = self.effective_selection_mode();
        let selected = (id == CommandId::LiquifyAdjust && self.operation.liquify.is_some())
            || (id == CommandId::CenterZoomClicks && self.state.settings.zoom_tool.center_clicked_point)
            || vector_eraser(id) == Some(self.state.settings.vector_eraser)
            || (id == CommandId::ScaleOutlineWidths && !self.state.settings.keep_outline_widths)
            || (id == CommandId::QuickMask && self.selection_masks.quick())
            || (id == CommandId::SelectionOutline && self.selection_tools.options.display.outline)
            || (id == CommandId::MaskOverlay && self.selection_tools.options.display.overlay)
            || (id == CommandId::MaskOverlayProtected && self.grayscale_masks())
            || (id == CommandId::SelectionBrushPressure && self.selection_tools.options.brush.pressure_size)
            || (id == CommandId::Select && selection.is_some())
            || selection.is_some_and(|tool| tool.command() == id)
            || matches!((id, selection_mode),
                (CommandId::SelectionNew, SelectionMode::New) | (CommandId::SelectionAdd, SelectionMode::Add)
                | (CommandId::SelectionSubtract, SelectionMode::Subtract) | (CommandId::SelectionIntersect, SelectionMode::Intersect))
            || (id == CommandId::FillConnected && self.region_tools.scope == FillScope::Connected)
            || (id == CommandId::FillEverywhere && self.region_tools.scope == FillScope::Everywhere)
            || matches!((id,self.region_tools.fill_areas),(CommandId::FillAreasTransparent,FillAreas::Transparent)|(CommandId::FillAreasTransparentOrWhite,FillAreas::TransparentOrWhite)|(CommandId::FillAreasAnyColour,FillAreas::AnyColour))
            || (id == CommandId::StopAtColors && self.region_tools.stop_at_colors)
            || (id == CommandId::CloseGapsAuto && self.region_tools.refinement.close_gaps)
            || (id == CommandId::CloseGapsOff && !self.region_tools.refinement.close_gaps)
            || matches!((id,self.region_tools.refinement.edges),
                (CommandId::EdgesLineMiddle, layer_render::RegionEdges::LineMiddle)
                | (CommandId::EdgesExact, layer_render::RegionEdges::Exact)
                | (CommandId::EdgesGrowShrink, layer_render::RegionEdges::GrowShrink(_)))
            || (id == CommandId::SmoothRegionEdges && self.region_tools.refinement.smooth_edges)
            || (id == CommandId::SelectionAntialias && self.selection_tools.options.antialias)
            || (id == CommandId::SelectionConstrainAngles && self.selection_tools.options.constrain_angles)
            || (id == CommandId::SelectionFixedRatio && self.selection_tools.options.constraint == SelectionConstraint::Ratio)
            || (id == CommandId::SelectionFixedSize && self.selection_tools.options.constraint == SelectionConstraint::Size)
            || (id == CommandId::SelectionFromCenter && self.selection_tools.options.from_center)
            || (id == CommandId::MoveLeaveCopy && self.operation.leave_copy)
            || tool_settings::color_mixing(id).is_some_and(|space| {
                let brush = self.engine.configured_brush();
                tool_settings::color_mixing_available(brush) && brush.wet_mix.mix_space == space
            })
            || tool_settings::taper(id).is_some_and(|mode| {
                let brush = self.engine.configured_brush();
                layer_engine::can_taper(brush) && brush.taper.mode == mode
            })
            || blending::blend_space(id).is_some_and(|space| document.composition().blend == space)
            || matches!((id, self.layer_interaction.tool.region().map(|(fill, source, connected)| (fill, self.lines_from(source), connected))),
                (CommandId::SelectionVisible, Some((_, RegionSource::Visible, _)))
                | (CommandId::SelectionEditing, Some((_, RegionSource::Editing, _)))
                | (CommandId::SelectionReference, Some((_, RegionSource::Reference, _))))
            || (self.layer_interaction.tool == LayerCanvasTool::Paint
            && ((id == CommandId::DrawingBrush && tools::is_drawing(self.state.brush.tool))
                || (id == CommandId::Sculpt && tools::is_sculpt(self.state.brush.tool))
                || id.paint_tool() == Some(self.state.brush.tool)))
            || matches!(
                (id, self.layer_interaction.tool),
                (CommandId::Lasso, LayerCanvasTool::Select)
                    | (CommandId::LassoFill, LayerCanvasTool::LassoFill)
                    | (CommandId::EncloseFill, LayerCanvasTool::EncloseFill { .. })
                    | (CommandId::PaintUnfilled,LayerCanvasTool::PaintUnfilled {..})
                    | (
                        CommandId::Move,
                        LayerCanvasTool::Move | LayerCanvasTool::Transform
                    )
                    | (CommandId::EditPoints, LayerCanvasTool::EditPoints)
                    | (CommandId::ScaleRotate, LayerCanvasTool::Transform)
                    | (CommandId::Hand, LayerCanvasTool::Hand)
                    | (CommandId::Zoom, LayerCanvasTool::Zoom)
                    | (CommandId::RotateView, LayerCanvasTool::RotateView)
                    | (CommandId::Gradient, LayerCanvasTool::Gradient { .. })
                    | (CommandId::Figure, LayerCanvasTool::Figure { .. })
                    | (CommandId::Ruler, LayerCanvasTool::Ruler { .. })
                    | (
                        CommandId::AutoSelect,
                        LayerCanvasTool::Region { fill: false, .. }
                    )
                    | (CommandId::Fill, LayerCanvasTool::Region { fill: true, .. })
                    | (
                        CommandId::Eyedropper,
                        LayerCanvasTool::PickVisible | LayerCanvasTool::PickLayer
                    )
            )
            || self.crop_selected(id)
            || (id == CommandId::ZenMode && self.phone_layout().map_or(self.state.workspace.zen_mode, |_| self.state.phone.hidden))
            || (id == CommandId::ShowCanvasActionBar && self.state.workspace.layout.canvas_bar)
            || (id == CommandId::Fullscreen && self.state.fullscreen)
            || (id == CommandId::PreviewSdr && self.state.preview_sdr)
            || (id == CommandId::SoftProof && (self.state.soft_proof || self.state.preview_sdr))
            || (id == CommandId::GamutWarning && self.state.gamut_warning)
            || (id == CommandId::ShowRulers && self.rulers.visible)
            || (id == CommandId::SnapRulers && self.rulers.snapping)
            || self.clone_command_selected(id)
            || self.warp_command_selected(id)
            || (id == CommandId::LayerMaskEnabled
                && scene.occurrence(active.unwrap_or_default()).and_then(|l| l.mask.as_ref()).is_some_and(|m| m.enabled))
            || (id == CommandId::TransformSnapping && self.operation.snapping)
            || (id == CommandId::TransformPerspective && self.transform_mode().is_some_and(|(_, perspective)| perspective))
            || (id == CommandId::TransformUniform && self.transform_mode().is_some() && self.operation.aspect)
            || transform_choice(id).is_some_and(|choice| match choice {
                TransformChoice::Mode(mode) => self.transform_mode().is_some_and(|(current, _)| current == mode),
                TransformChoice::Interpolation(interpolation) => self.transform_interpolation() == Some(interpolation),
                TransformChoice::Cells(cells) => self.warp_grid_selected(cells),
            })
            || (id == CommandId::FlipHorizontal && self.state.camera.flipped[0])
            || (id == CommandId::FlipVertical && self.state.camera.flipped[1])
            || (id == CommandId::ToggleTheme
                && self.state.settings.theme.unwrap_or(self.system_theme) == Theme::Dark);
        (enabled, object_enabled.and_then(|_| self.object_command_selected(id)).unwrap_or(selected))
    }

    pub fn dispatch(&mut self, action: UiAction) -> Result<UiChange, String> {
        if !action.is_host_report() {self.storage_activity.touch();}
        self.sync_workspace_view();
        let mut result=self.dispatch_inner(action);
        self.sync_workspace_view();
        let retired = self.retire_stale_scoped_color_contact();
        if let Ok(change) = &mut result { change.regions |= retired; }
        result
    }

    pub fn dispatch_user_action(&mut self,action:UiAction)->Result<UiChange,String> {
        let host_report=action.is_host_report();
        let timeout=matches!(action,UiAction::Notice {accept:false,..});
        match self.dispatch(action) {
            Err(_) if timeout=>Ok(UiChange::default()),
            Err(error) if !host_report=>{self.notify(error);Ok(self.changed(0,false))},
            result=>result,
        }
    }

    fn dispatch_inner(&mut self, action: UiAction) -> Result<UiChange, String> {
        if let UiAction::LayerDropPreview { probe } = action {
            let hint = probe.matches_context(self.state.document_file.epoch, self.engine.document().revision,
                self.managed_workspace.as_ref().map(|w| w.id.as_str()))
                .then(|| self.layer_drop_preview(probe.source, probe.target, probe.band.fraction(), probe.surface)).flatten();
            self.layer_drop_receipt = Some(std::sync::Arc::new(crate::LayerDropReceipt { probe, hint }));
            return Ok(UiChange { revision: self.state.revision, ..Default::default() });
        }
        if let UiAction::Phone { action: PhoneAction::MenuActivate { route, action } } = action {
            if !self.state.phone.menu || self.state.phone.menu_navigation.current() != route { return Ok(UiChange::default()); }
            if route.page == Some(MenuPageId::OneFingerDrag)
                && matches!(*action, UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, .. } }) {
                let change = self.dispatch(*action)?;
                return Ok(merge_change(change, self.dispatch(UiAction::Phone { action: PhoneAction::MenuBack { route } })?));
            }
            let keep_open = crate::customization::menu_keeps_open(&action)
                || matches!(*action, UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { .. } });
            let change = self.dispatch(*action)?;
            if keep_open || !self.state.phone.menu { return Ok(change); }
            self.state.phone.menu = false;
            self.refresh_chrome();
            let mut closed = self.changed(change.regions | regions::LAYOUT | regions::CUSTOMIZATION, change.canvas_wake);
            closed.presentation_wake |= change.presentation_wake;
            return Ok(closed);
        }
        if self.phone_layout().is_some() {
            if matches!(action, UiAction::Invoke { command: CommandId::Drawings }) {
                return self.dispatch(UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::Drawings } });
            }
            if matches!(action, UiAction::Invoke { command: CommandId::CustomizeWorkspaceUi }
                | UiAction::Customize { action: CustomizationAction::Header { action: HeaderAction::Edit { editing: true } } }) {
                return Err(self.localization().text(MessageId::WORKSPACE_PHONE_TITLE_BAR_UNAVAILABLE).to_string());
            }
            if matches!(action, UiAction::Invoke { command: CommandId::ZenMode }) {
                self.state.phone.hidden = !self.state.phone.hidden;
                self.state.phone.menu = false;
                self.state.customization.drawer = None;
                self.refresh_chrome();
                self.refresh_commands();
                return Ok(self.changed(regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS, false));
            }
        }
        let Some(swap) = color_history_session::paint_edit(&action).filter(|_| !self.defers(&action)) else {
            return self.dispatch_action(action);
        };
        self.end_scoped_color_contact();
        let context = self.color_edit_context();
        let wheel_motion = matches!(&action, UiAction::Color { action: ColorAction::PickWheel { .. } });
        let before = self.paint_before();
        let result = self.dispatch_action(action);
        if result.is_ok() && !wheel_motion && context != self.color_edit_context() && self.end_color_contact() {
            return result;
        }
        self.record_paint(before, swap && result.is_ok());
        result
    }
    fn dispatch_action(&mut self, action: UiAction) -> Result<UiChange, String> {
        if let UiAction::PenInput{device,sample}=action {
            if device.key.is_empty() || sample.is_some_and(|v|v.iter().any(|n|!n.is_finite()) || v[..7].iter().any(|n|!(*n as f32).is_finite()) || v[7]<0. || v[7]>=u64::MAX as f64 || v[8]<0. || v[8]>4. || v[8].fract()!=0.) {return Err("Invalid pen input".into());}
            self.register_pen_device(&device);
            if let Some(v)=sample {
                self.calibration_input(PenEvent{device_id:device.id,sequence:0,timestamp_ns:v[7] as u64,view_revision:self.state.camera.revision,
                    surface_position:layer_core::Point{x:v[0] as f32,y:v[1] as f32},pressure:v[2] as f32,tilt_radians:[v[3] as f32,v[4] as f32],twist_radians:v[5] as f32,distance:v[6] as f32,
                    phase:match v[8] as u8 {0=>PenPhase::Hover,1=>PenPhase::Down,2=>PenPhase::Move,3=>PenPhase::Up,_=>PenPhase::Cancel},tool:layer_engine::ToolKind::Pen,flags:layer_engine::SampleFlags::PRIMARY});
            }
            let regions=if std::mem::take(&mut self.pressure_meter_changed){regions::PRESSURE_CALIBRATION}else{0}
                | if std::mem::take(&mut self.tilt_meter_changed){regions::TILT_CALIBRATION}else{0};
            return Ok(self.changed(regions,false));
        }
        if let UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key }, action } = action {
            return self.dispatch(UiAction::Effect { action: action.effect(layer, &key) });
        }
        if !action.is_host_report() {
            self.engine.complete_liquify_momentum();
            self.engine.backend_mut().shader_input();
        }
        let transforming = self.operation.active() || self.objects.placing();
        let cropping = self.cropping();
        let revision = self.engine.document().revision;
        if !self.rendering_suspended && !self.workspace_read_only && !self.workspace_transition && self.applies_open_mode(&action) { self.prepare_document_action()?; }
        if self.defer_document_action(&action) { return Ok(self.changed(regions::BRUSH | regions::COMMANDS, true)); }
        self.dispatch_admitted_action(action, transforming, cropping, revision)
    }
    fn dispatch_admitted_action(&mut self, action: UiAction, transforming: bool, cropping: bool, revision: u64) -> Result<UiChange, String> {
        if let UiAction::ScopedColorContact { scope, phase, action } = action {
            return self.scoped_color_contact(scope, phase, action, |session, action| {
                session.dispatch_admitted_action(UiAction::Color { action }, transforming, cropping, revision)
            });
        }
        self.end_holds_for_tool_choice(&action);
        if let UiAction::CommandSearch { action } = action {
            return self.command_search_action(action);
        }
        if let UiAction::ToolbarEdit { context, action } = action {
            if context != self.state.toolbar_context() || !(self.state.toolbar_edit_allowed(&action) || self.toolbar_binding_allowed(&action)) {
                if matches!(&*action, UiAction::ToolSettingContact { phase: ContactPhase::Cancel, .. }) {
                    return Ok(UiChange::default());
                }
                return Err("This toolbar control belongs to a previous tool or edit target".into());
            }
            return self.dispatch(*action);
        }
        if let UiAction::MeasureCanvasBar { measure } = action {
            return self.measure_canvas_bar(measure);
        }
        if let UiAction::RevealCanvasBar { context, hold } = action {
            return self.reveal_canvas_bar(context, hold);
        }
        if let UiAction::CanvasBarEdit { context, action } = action {
            return self.canvas_bar_edit(context, *action);
        }
        if let UiAction::ColorEdit { context, action } = action {
            let current = if matches!(&action, ColorAction::PickWheel { .. }) { self.color_wheel_context() } else { self.color_edit_context() };
            if context != current { return Ok(UiChange::default()); }
            return self.dispatch(UiAction::Color { action });
        }
        if let UiAction::Notice { id, accept, action } = action {
            return self.notice_action(id, accept, action);
        }
        self.finish_liquify_contact(&action)?;
        // An interrupted property contact still needs to restore its preview.
        // The gesture handler cancels it when editing is no longer available.
        let continuing_effect_gesture = matches!(&action,UiAction::Effect{action:
            EffectAction::Gesture{phase:ContactPhase::Move|ContactPhase::Up|ContactPhase::Cancel,..}
            | EffectAction::CurveContact{phase:ContactPhase::Move|ContactPhase::Up|ContactPhase::Cancel,..}
            | EffectAction::CurveKey{pressed:false,..}})
            || matches!(&action,UiAction::Effect{action:EffectAction::CurveKey{key_event,..}}
                if key_event=="Escape" || self.property_editor.key().is_some());
        if let UiAction::Bubble { action: contact @ (
            BubbleAction::Wheel { phase: ContactPhase::Move | ContactPhase::Up | ContactPhase::Cancel, .. }
            | BubbleAction::Intensity { phase: ContactPhase::Move | ContactPhase::Up | ContactPhase::Cancel, .. }
        ) } = action {
            return self.bubble_action(contact);
        }
        if let UiAction::ColorContact { phase: phase @ (ContactPhase::Move | ContactPhase::Up | ContactPhase::Cancel) } = action {
            let (regions, wake) = self.color_contact(phase)?;
            return Ok(self.changed(regions, wake));
        }
        if self.rendering_suspended && !continuing_effect_gesture && !Self::action_without_renderer(&action) {
            return Err(renderer_lifecycle::PAINTING_UNAVAILABLE.into());
        }
        if self.workspace_read_only
            && !continuing_effect_gesture
            && !action.is_host_report()
            && !matches!(
                &action,
                UiAction::WorkspaceManager { .. }
                    | UiAction::Invoke {
                        command: CommandId::ApplyTransform | CommandId::CancelTransform
                    }
                    | UiAction::DragWorkspace {
                        phase: ContactPhase::Up | ContactPhase::Cancel,
                        ..
                    }
                    | UiAction::DragDivider {
                        phase: ContactPhase::Up | ContactPhase::Cancel,
                        ..
                    }
                    | UiAction::ResizeFloating {
                        phase: ContactPhase::Up | ContactPhase::Cancel,
                        ..
                    }
            )
        {
            return Err(if self.managed_workspace.is_none() {
                "The workspace is still loading. Try again when it is ready."
            } else {
                "Workspace ownership needs recovery. Use Save as New Workspace or export a backup."
            }.into());
        }
        let canceling_workspace_gesture = matches!(&action,
            UiAction::DragWorkspace { phase: ContactPhase::Cancel, .. }
            | UiAction::DragDivider { phase: ContactPhase::Cancel, .. }
            | UiAction::ResizeFloating { phase: ContactPhase::Cancel, .. });
        let manager_input = matches!(&action, UiAction::WorkspaceManager { command: WorkspaceCommand::Input { .. } });
        if self.workspace_transition && !continuing_effect_gesture && !action.is_host_report() && !canceling_workspace_gesture && !manager_input {
            return Err("A workspace change is in progress".into());
        }
        use regions::*;
        let model_revision = self.workspace_model_revision;
        let content_revision = self.workspace_content_revision;
        // Only a dimension/measurement change with no open customization UI can
        // retain content. Collapse/expand transitions still require full models.
        let layout_only = (!self.state.customization.is_open())
            && (matches!(&action, UiAction::DragDivider { phase: ContactPhase::Move, .. }
                | UiAction::ResizeFloating { phase: ContactPhase::Move, .. } | UiAction::MeasurePanels { .. })
                || matches!(&action, UiAction::MeasureHeader { height, .. }
                    if *height == self.state.workspace.layout.header_presentation.height));
        let collapsed_before = layout_only.then(|| self.state.workspace.layout.collapsed.iter().map(|c| c.root).collect::<Vec<_>>());
        let drag_before = self.workspace_drag;
        let changing_slot_layout = !action.is_host_report() && !matches!(&action,
            UiAction::DragWorkspace { phase: ContactPhase::Move, .. }
            | UiAction::DragDivider { phase: ContactPhase::Move, .. }
            | UiAction::ResizeFloating { phase: ContactPhase::Move, .. });
        let moving_workspace = matches!(
            &action,
            UiAction::DragWorkspace {
                phase: ContactPhase::Move,
                ..
            }
        );
        let was_expanded = self.state.customization.has_drawer();
        let was_filter_drawer = self.filter_drawer_open();
        let was_zen = self.state.workspace.zen_mode;
        if let UiAction::Effect {action}=&action && action.property_owner().is_some_and(|(layer,epoch)|!self.property_editor.accepts(layer,epoch)) {
            return Ok(UiChange::default());
        }
        if self.picker_cancel_action(&action) {
            self.cancel_picker();
        }
        if self.eyedropper.calibration.is_some() && matches!(&action, UiAction::Effect { .. } | UiAction::Layer { .. }
            | UiAction::Invoke { command: CommandId::Undo | CommandId::Redo }) { self.cancel_picker(); }
        if self.auto_levels.is_some() && matches!(&action,UiAction::Effect {action} if !matches!(action,EffectAction::AutoLevels {..})) {self.cancel_auto_levels();}
        if self.targeted_curve.is_some() && matches!(&action,UiAction::Effect {action} if !matches!(action,EffectAction::TargetCurve {..}|EffectAction::SelectPage {..})) {self.cancel_picker();}
        if self.targeted_curve.is_some() && matches!(&action,UiAction::Layer {..}|UiAction::Invoke {command:CommandId::Undo|CommandId::Redo}) {self.cancel_picker();}
        let choosing_tool = held_actions::selects_tool(&action);
        let tool_before = (self.state.brush.tool, self.layer_interaction.tool);
        let configuring_picker = self.eyedropper.picking.previous.is_some()
            && matches!(&action, UiAction::ColorPicker { .. });
        let choosing_drawing_set = matches!(&action, UiAction::SelectBrushSet { .. })
            && self.state.customization.drawer.as_ref().is_some_and(|drawer|
                drawer.columns.iter().flatten().any(|p| matches!(p, Panel::BrushSets | Panel::SculptSets)));
        let choosing_selection = self.layer_interaction.tool.selection_tool().is_some()
            && self.state.customization.drawer.as_ref().is_some_and(|drawer| drawer.columns == ContentDrawer::presented_columns(drawer.anchor, vec![vec![Panel::Tools], vec![Panel::ToolSettings]]))
            && matches!(&action, UiAction::Invoke { command } if SelectionTool::ALL.iter().any(|tool| tool.command() == *command)
                || matches!(command, CommandId::SelectionVisible | CommandId::SelectionEditing | CommandId::SelectionReference));
        let explicit_color = matches!(action, UiAction::Color { .. } | UiAction::SetColor { .. });
        let workspace_before = matches!(
            &action,
            UiAction::Customize { .. }
                | UiAction::Phone { action: PhoneAction::RemoveTool { .. } | PhoneAction::MoveTool { .. } }
                | UiAction::MovePanel { .. }
                | UiAction::MoveGroup { .. }
                | UiAction::MoveColumn { .. }
                | UiAction::MoveTile { .. }
                | UiAction::SelectPanelTab { .. }
                | UiAction::DoubleClickPanelHandle { .. }
                | UiAction::ResetColumnWidth { .. }
                | UiAction::NudgeDivider { .. }
                | UiAction::Invoke {
                    command: CommandId::ResetLayout | CommandId::ZenMode | CommandId::NewToolbar | CommandId::ShowCanvasActionBar
                }
        )
        .then(|| {
            let mut before = self.state.workspace.clone();
            self.state
                .customization
                .committed_header(&mut before.layout);
            before
        });
        let move_item = match &action {
            UiAction::MovePanel { panel, .. } => Some(DockItem::Panel { panel: *panel }),
            UiAction::MoveGroup { group, .. } => Some(DockItem::Group { group: *group }),
            UiAction::MoveColumn { column, .. } => Some(DockItem::Column { column: *column }),
            _ => None,
        };
        let workspace_description = move_item.map(|item| {
            LayoutChange::panels(LayoutPanelAction::Moved, workspace::description::item_name(&self.state.workspace.layout, item))
        });
        let previous_mask_mode = self.state.settings.selection_painting;
        let restores_settings = matches!(
            &action,
            UiAction::RestoreSettings { .. } | UiAction::RestoreSavedSettings { .. }
        );
        let mut save_settings = matches!(&action, UiAction::SetTheme { .. } | UiAction::ZoomTool { .. });
        let mut changed_layer_rows: Option<Vec<layer_core::authored::OccurrenceHandle>> = None;
        let host_report=action.is_host_report();
        let (mut changed, mut wake) = match action {
            UiAction::Phone { action } => {
                let mut cancelled = 0;
                match action {
                    PhoneAction::MenuActivate { .. } => unreachable!(),
                    PhoneAction::MenuSelect { route } => {
                        let menu = self.phone_menu().filter(|_| self.state.phone.menu).ok_or("The phone menu is closed")?;
                        if !self.state.phone.menu_navigation.select_menu(&menu, &route) { return Err("The menu page no longer exists".into()); }
                    }
                    PhoneAction::MenuBack { route } => {
                        if self.state.phone.menu_navigation.current() != route { return Ok(UiChange::default()); }
                        if !self.state.phone.menu { return Ok(UiChange::default()); }
                        if !self.state.phone.menu_navigation.back() { self.state.phone.menu = false; }
                    }
                    PhoneAction::MenuOpen { page } => {
                        let menu = self.phone_menu().ok_or("The phone menu is unavailable")?;
                        if !self.state.phone.menu_navigation.select_menu(&menu, &PhoneMenuRoute { page: Some(page), path: Vec::new() }) {
                            return Err("The menu page no longer exists".into());
                        }
                        self.state.phone.menu = true;
                        self.state.phone.hidden = false;
                        self.state.customization.drawer = None;
                    }
                    PhoneAction::Drawing { id, close } => {
                        if id == 0 { return Err("Invalid drawing identity".into()); }
                        self.request(HostRequestKind::SelectDrawing { id, close })?;
                        self.state.phone.menu = false;
                        self.refresh_chrome();
                        return Ok(self.changed(HOST | LAYOUT | CUSTOMIZATION, false));
                    }
                    PhoneAction::Slider { control, phase } => {
                        let binding = control.slider().ok_or("Not a slider")?;
                        match phase {
                            ContactPhase::Down => {
                                self.state.phone.slider = binding.field(&self.state)
                                    .map(|field| (control, field.value, self.state.toolbar_context()));
                            }
                            ContactPhase::Cancel => self.cancel_phone_slider()?,
                            ContactPhase::Up => self.state.phone.slider = None,
                            ContactPhase::Move => (),
                        }
                        return Ok(self.changed(BRUSH, false));
                    }
                    PhoneAction::Panel { panel } => {
                        self.state.workspace.layout.panel(panel)?;
                        self.state.phone.menu = false;
                        self.state.customization.drawer = Some(ContentDrawer::for_control(ToolbarControl::Panel { panel }, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Capy })?);
                    }
                    PhoneAction::Tool { tile } => {
                        let control = self.state.workspace.layout.anchor_control(DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile) }).ok_or("The tool no longer exists")?;
                        return self.activate_tool(control, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile) });
                    }
                    PhoneAction::RemoveTool { tile } => self.state.workspace.layout.remove_phone_tool(tile)?,
                    PhoneAction::MoveTool { tile, before } => self.state.workspace.layout.move_phone_tool(tile, before)?,
                    PhoneAction::InsertTools { before } => {
                        if self.state.workspace.layout.phone.is_none() { return Err("The phone toolbar isn't resolved".into()); }
                        self.state.phone.menu = false;
                        self.state.customization.picker = Some(customization::ToolPicker {
                            destination: customization::ToolDestination::Phone { before }, query: String::new(), selected: Vec::new(), error: None,
                        });
                        self.state.customization.drawer = None;
                    }
                    PhoneAction::ToolSettings => return self.activate_tool(PhoneLayout::SETTINGS, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::ToolSettings }),
                    PhoneAction::CapyHold => {
                        self.state.phone.capy_drag = self.phone_layout().is_some();
                        return Ok(UiChange::default());
                    }
                    PhoneAction::CapyDrop { position } => {
                        if std::mem::take(&mut self.state.phone.capy_drag)
                            && let Some(phone) = self.phone_layout() {
                            let viewport = self.workspace_viewport();
                            let inside = position.iter().zip(viewport).all(|(v, max)| v.is_finite() && *v >= 0. && *v <= max);
                            let target = match phone.edge {
                                Edge::Left => position[0] <= phone.bars[0].x + phone.tile,
                                Edge::Right => position[0] >= phone.bars[0].x,
                                _ => position[1] <= phone.bars[0].y + phone.tile,
                            };
                            if inside && target { return self.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }); }
                        }
                        return Ok(UiChange::default());
                    }
                    PhoneAction::Capy => {
                        let state = &mut self.state.phone;
                        if state.hidden { state.hidden = false; } else { state.menu = !state.menu; }
                        self.state.customization.drawer = None;
                    }
                    PhoneAction::SwapSides => {
                        self.state.settings.phone_swap_sides = !self.state.settings.phone_swap_sides;
                        self.state.phone.swapped = self.state.settings.phone_swap_sides;
                        self.state.customization.drawer = None;
                        save_settings = true;
                    }
                    PhoneAction::Metrics { native, native_counts, insets, corners, safe_area, movable, keyboard } => {
                        if native.iter().chain(&insets).chain(&corners).chain([&keyboard]).any(|v| !v.is_finite() || *v < 0.) || native_counts.iter().any(|n| *n > 4) {
                            return Err("Invalid native control metrics".into());
                        }
                        let before = self.phone_layout().map(|p| p.edge);
                        let viewport = self.workspace_viewport();
                        let state = &mut self.state.phone;
                        if (state.native, state.native_counts, state.insets, state.corners, state.safe_area, state.movable, state.keyboard) == (native, native_counts, insets, corners, safe_area, movable, keyboard) { return Ok(UiChange::default()); }
                        state.keyboard_phone = (keyboard > 0.).then(|| state.keyboard_phone.unwrap_or_else(|| crate::phone_window(viewport)));
                        state.native = native;
                        state.native_counts = native_counts;
                        state.insets = insets;
                        state.corners = corners;
                        state.safe_area = safe_area;
                        state.movable = movable;
                        state.keyboard = keyboard;
                        if self.phone_layout().map(|p| p.edge) != before { cancelled = self.cancel_phone_presentation()?; }
                    }
                }
                self.refresh_chrome();
                (LAYOUT | CUSTOMIZATION | COMMANDS | cancelled, false)
            }
            UiAction::PropertyColorMenu { target } => {
                self.require_idle()?;
                if let Some((color, opaque)) = self.property_color_target(&target) {
                    self.request(HostRequestKind::PropertyColor { target, color, opaque })?;
                }
                (HOST, false)
            }
            UiAction::PropertyColorValue { target, color } => {
                if self.property_color_target(&target).is_some() {
                    return self.dispatch(UiAction::Effect { action: EffectAction::Set {
                        layer: target.layer, key: target.key, value: layer_core::EffectValue::Color(color),
                    } });
                }
                (0, false)
            }
            UiAction::GradientColorMenu { target } => {
                self.require_idle()?;
                if let Some(color) = self.gradient_color_target(&target) {
                    self.request(HostRequestKind::GradientColor { target, color })?;
                }
                (HOST, false)
            }
            UiAction::GradientColorValue { target, color } => {
                if self.gradient_color_target(&target).is_some() {
                    let position = target.original.stops[target.index].position;
                    return self.dispatch(UiAction::Effect { action: EffectAction::Gradient {
                        target: target.destination, edit: GradientEdit::Stop { index: Some(target.index), position, color: Some(color), remove: false },
                    } });
                }
                (0, false)
            }
            UiAction::PaletteCommand { command, .. } => {
                match command {
                    PaletteCommand::Library { action } => return self.dispatch(UiAction::Color { action: ColorAction::Library { action } }),
                    PaletteCommand::RenameColor { id } => {
                        if self.state.color_library.active_palette().swatches.iter().any(|s| s.id == id) {
                            return self.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id } } });
                        }
                        (0, false)
                    }
                    command => {
                        if self.state.color_library.command_enabled(&command, self.localization()) {
                            self.request(HostRequestKind::PaletteCommand { command })?;
                            (HOST, false)
                        } else { (0, false) }
                    }
                }
            }
            UiAction::ColorSlotMenu { slot, library } => {
                slot.validate_menu(self.localization())?;
                if library {
                    let color = self.dispatch(UiAction::Color { action: ColorAction::Select { slot } })?;
                    let mut change = self.reveal_panel(Panel::Palettes)?;
                    change.regions |= color.regions;
                    change.canvas_wake |= color.canvas_wake;
                    change.presentation_wake |= color.presentation_wake;
                    return Ok(change);
                }
                self.request(HostRequestKind::ColorSlot { slot, library })?;
                (0, false)
            }
            UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key }, action } => {
                self.effect_action(action.effect(layer, &key))?; (DOCUMENT, true)
            }
            UiAction::CurveEditor { target: CurveEditorTarget::Tilt, action } => {
                self.tilt_curve_action(action); (TILT_CALIBRATION,false)
            }
            UiAction::CurveEditor { target: CurveEditorTarget::Pressure, action } => {
                self.pressure_curve_action(action); (PRESSURE_CALIBRATION, false)
            }
            UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { input }, action } => {
                self.brush_input_curve_action(input, action)?; (BRUSH, false)
            }
            UiAction::PressureCalibration { action } => {
                save_settings = self.pressure_action(action); (PRESSURE_CALIBRATION | if save_settings { SETTINGS } else { 0 }, false)
            }
            UiAction::TiltCalibration { action } => {
                save_settings=self.tilt_action(action); (TILT_CALIBRATION | if save_settings { SETTINGS } else { 0 }, false)
            }
            UiAction::Histogram { action } => { self.histogram_action(action)?; (HISTOGRAM, true) }
            UiAction::CommandSearch { .. } | UiAction::PenInput{..} => unreachable!("handled above"),
            UiAction::MeasureCanvasBar { .. } | UiAction::RevealCanvasBar { .. } | UiAction::ToolbarEdit { .. } | UiAction::CanvasBarEdit { .. } | UiAction::ColorEdit { .. } | UiAction::ScopedColorContact { .. } | UiAction::Notice { .. } => {
                unreachable!("validated before dispatch")
            }
            UiAction::ToggleSliderBookmark { control } => {
                let binding = control.slider().ok_or("Not a brush slider")?;
                let field = binding.field(&self.state).ok_or("This slider is unavailable")?;
                self.state.settings.slider_bookmarks.entry(self.state.brush.preset.to_string())
                    .or_default().toggle(&binding, field.value, &self.state.localization)?;
                save_settings = true;
                (BRUSH, false)
            }
            UiAction::WorkspaceManager { command } => {
                let Some(workspace) = &self.managed_workspace else {
                    return Err("Workspace management is not connected".into());
                };
                let waits = workspace.waits_for_idle(&command);
                let switch = matches!(command, WorkspaceCommand::Switch { .. });
                let current = matches!(&command, WorkspaceCommand::Switch { id } if &workspace.id == id);
                if waits { self.require_workspace_idle()?; }
                if !current { self.request(HostRequestKind::Workspace { command })?; }
                let closed = !switch && std::mem::take(&mut self.state.phone.menu);
                if current && !closed {
                    return Ok(UiChange::default());
                }
                (if closed { LAYOUT | CUSTOMIZATION } else { 0 } | if current { 0 } else { HOST }, false)
            }
            UiAction::BeginTabDrag { tabs, clip } => {
                self.begin_tab_drag(&tabs, clip);
                return Ok(self.changed(0, false));
            }
            UiAction::MeasureColumnDrawers { measurements } => {
                self.state
                    .customization
                    .measure_column_drawers(measurements)?;
                return Ok(UiChange::default());
            }
            UiAction::MeasureDrawerTiles { measurements } => {
                self.state
                    .customization
                    .measure_drawer_tiles(&self.state.workspace.layout, measurements)?;
                // Allocation facts do not change workspace history or rebuild
                // widgets. The host can position the child in this same frame.
                return Ok(UiChange::default());
            }
            UiAction::MeasureColumnScroll { column, offset } => {
                if !offset.is_finite() {return Err("Invalid column scroll".into());}
                let resolved = self.layout(self.workspace_viewport());
                let column_geometry = resolved.collapsed.iter().find(|candidate| candidate.id == column)
                    .ok_or("Invalid column scroll")?;
                let offset = offset.clamp(0., column_geometry.scroll_max);
                let scroll = &mut self.state.workspace.layout.column_scroll;
                if scroll
                    .iter()
                    .find(|(id, _)| *id == column)
                    .map_or(0., |(_, v)| *v)
                    == offset
                {
                    return Ok(self.changed(0, false));
                }
                if let Some((_, v)) = scroll.iter_mut().find(|(id, _)| *id == column) {
                    *v = offset;
                } else {
                    scroll.push((column, offset));
                }
                (LAYOUT, false)
            }
            UiAction::Navigator {
                phase,
                position,
                viewport,
            } => {
                if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                    self.navigator_drag = None;
                    (0, false)
                } else {
                    self.require_navigation_idle()?;
                    if !position.into_iter().all(f32::is_finite) {
                        return Err("Invalid Navigator position".into());
                    }
                    if phase == ContactPhase::Down { self.remember_view(); }
                    let doc = self.engine.document();
                    let camera = &mut self.state.camera;
                    let geometry =
                        NavigatorGeometry::new(camera, [doc.composition().size[0], doc.composition().size[1]], viewport)
                            .ok_or("Invalid Navigator size")?;
                    let point = geometry.document_point(position);
                    if phase == ContactPhase::Down {
                        self.navigator_drag = None;
                        if geometry.image.contains(position[0], position[1]) {
                            let [x, y] = camera.work_area_center();
                            let center = camera.input_transform().map(layer_core::Point { x, y });
                            self.navigator_drag =
                                Some(if geometry.in_work_area(camera, position) {
                                    [center.x - point[0], center.y - point[1]]
                                } else {
                                    [0.0; 2]
                                });
                        }
                    }
                    if let Some(offset) = self.navigator_drag {
                        camera.center_on([point[0] + offset[0], point[1] + offset[1]]);
                        self.initial_fit = false;
                        self.sync_camera();
                        (CAMERA, true)
                    } else {
                        (0, false)
                    }
                }
            }
            UiAction::ZoomTool { action } => {
                self.state.settings.zoom_tool.apply(action);
                self.refresh_tools();
                (SETTINGS | BRUSH | COMMANDS, false)
            }
            UiAction::SetZoom { zoom } => {
                self.require_navigation_idle()?;
                self.remember_view();
                self.initial_fit = false;
                self.state.camera.zoom_to(zoom)?;
                self.sync_camera();
                (CAMERA, true)
            }
            UiAction::SetRotation { rotation } | UiAction::SetRotationFromSlider { rotation } => {
                self.require_navigation_idle()?;
                let rotation = if matches!(action, UiAction::SetRotationFromSlider { .. }) && self.state.settings.snap_rotation {
                    layer_core::RotationSnap::snap(f64::from(rotation)) as f32
                } else { rotation };
                self.remember_view();
                self.state.camera.rotate_to(rotation)?;
                self.initial_fit = false;
                self.sync_camera();
                (CAMERA, true)
            }
            UiAction::SetZoomLocked { locked } => {
                self.require_navigation_idle()?;
                self.state.camera.zoom_locked = locked;
                self.state.camera.revision += 1;
                self.sync_camera();
                (CAMERA, false)
            }
            UiAction::SetRotationLocked { locked } => {
                self.require_navigation_idle()?;
                self.state.camera.rotation_locked = locked;
                self.state.camera.revision += 1;
                self.sync_camera();
                (CAMERA, false)
            }
            UiAction::SetRotationSnapping { enabled } => {
                self.require_navigation_idle()?;
                save_settings = self.state.settings.snap_rotation != enabled;
                self.state.settings.snap_rotation = enabled;
                self.navigation.rotation_snap.reset();
                self.touch.reset_rotation();
                (SETTINGS, false)
            }
            UiAction::FilterPicker { action } => {
                self.state.filter_picker.apply(action);
                self.state.adjustments =
                    effects::catalog(&self.effect_catalog, &self.state.filter_picker, self.localization());
                (DOCUMENT, false)
            }
            UiAction::Effect { action } if self.hold_scrub_value(&action) => (0, true),
            UiAction::Effect { action } => {
                if !continuing_effect_gesture {
                    self.require_idle()?;
                }
                let paper = self.state.settings.new_document.paper.clone();
                let updated_rows = match action {
                    EffectAction::LayerOpacity { layer, opacity }
                        if self.selection_masks.target().is_none() =>
                    {
                        Some(vec![self.set_layer_opacity(Some(layer), opacity)?])
                    }
                    EffectAction::Gesture { phase: ContactPhase::Move, action }
                        if matches!(action.as_ref(), EffectAction::LayerOpacity { .. })
                            && self.selection_masks.target().is_none() =>
                    {
                        let EffectAction::LayerOpacity { layer, .. } = *action else { unreachable!() };
                        let handle = occurrence_handle(layer)?;
                        self.effect_action(EffectAction::Gesture { phase: ContactPhase::Move, action })?;
                        self.effect_gesture.is_some().then(|| vec![handle])
                    }
                    other => {
                        self.effect_action(other)?;
                        None
                    }
                };
                if self.effect_preview_waiting() {
                    (0, true)
                } else if let Some(rows) = updated_rows {
                    changed_layer_rows = Some(rows);
                    (DOCUMENT, true)
                } else {
                    self.refresh_document();
                    save_settings = self.state.settings.new_document.paper != paper;
                    (DOCUMENT | LAYOUT | if save_settings { SETTINGS } else { 0 }, true)
                }
            }
            UiAction::Selection { action } => {
                if matches!(
                    action,
                    SelectionAction::ResizeRadius { .. } | SelectionAction::ApplyResize | SelectionAction::CancelResize
                ) {
                    self.require_idle()?;
                } else {
                    self.require_document_idle()?;
                }
                let value = matches!(action, SelectionAction::ResizeRadius { .. });
                self.selection_action(action)?;
                if value { (0, true) } else { (DOCUMENT | BRUSH | COMMANDS, true) }
            }
            UiAction::CanvasSize { action } => {
                if action != CanvasSizeAction::Cancel {
                    self.require_document_idle()?;
                }
                let apply = action == CanvasSizeAction::Apply;
                self.canvas_size_action(action)?;
                (DOCUMENT | BRUSH | COMMANDS | if apply { CAMERA } else { 0 }, apply)
            }
            UiAction::ColorEditor { action } => {
                let follow = self.color_editor_action(action)?;
                if follow.is_empty() { (HOST, false) } else {
                    let mut change = UiChange { regions: HOST, ..UiChange::default() };
                    for action in follow { change = merge_change(change, self.dispatch(action)?); }
                    return Ok(change);
                }
            }
            UiAction::NewDrawing { action } => {
                let (changed, saved) = self.new_drawing_action(action)?;
                save_settings = saved;
                (changed, false)
            }
            UiAction::ImageSize { action } => {
                if action != ImageSizeAction::Cancel {
                    self.require_document_idle()?;
                }
                let apply = action == ImageSizeAction::Apply;
                self.image_size_action(action)?;
                (DOCUMENT | BRUSH | COMMANDS | if apply { CAMERA } else { 0 }, apply)
            }
            UiAction::FrequencySeparation { action } => {
                let radius = matches!(action, FrequencySeparationAction::Radius { .. });
                if radius {
                    self.require_idle()?;
                }
                self.frequency_separation_action(action)?;
                (if radius { 0 } else { DOCUMENT | BRUSH | COMMANDS }, true)
            }
            UiAction::LayerDropPreview { .. } => unreachable!(),
            UiAction::LayerContextMenu { request, target } => {
                self.layer_context_receipt = None;
                if self.state.document_file.epoch != target.document_epoch { (0, false) }
                else {
                    self.require_idle()?;
                    self.layer_action(LayerAction::Context { id: target.layer, mask: target.mask })?;
                    self.refresh_document();
                    let menu = self.layer_menu(target.layer, target.mask)?;
                    self.layer_context_receipt = Some(std::sync::Arc::new(crate::LayerContextReceipt { request, document_revision: self.engine.document().revision, target, menu }));
                    (DOCUMENT | BRUSH, true)
                }
            }
            UiAction::LayerGesture { document_epoch, surface, gesture } => {
                return self.perform_layer_gesture(document_epoch, surface, gesture);
            }
            UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(generation) } }
                if self.state.layer_tools.opacity_generation != generation => return Ok(UiChange::default()),
            UiAction::Layer { action } => {
                self.require_idle()?;
                let host = matches!(action, LayerAction::RepairSourceProfile { .. } | LayerAction::RasterizeSource { .. });
                self.layer_action(action)?;
                self.refresh_document();
                (DOCUMENT | BRUSH | if host { HOST } else { 0 }, !host)
            }
            UiAction::MeasureWorkspaceBottom { inset } => {
                if !measured(inset) {
                    return Err("Invalid workspace bottom clearance".into());
                }
                replace_if_changed(&mut self.state.workspace.layout.bottom_inset, inset)
            }
            UiAction::MeasureTitlebar { insets } => {
                if !insets.into_iter().all(measured) {
                    return Err("Invalid titlebar measurement".into());
                }
                replace_if_changed(&mut self.state.workspace.layout.titlebar_insets, insets)
            }
            UiAction::MeasureHeader { height, items } => {
                if !measured(height)
                    || items.len() > 128
                    || items.iter().enumerate().any(|(i, m)| {
                        items[..i].iter().any(|n| n.id == m.id)
                            || ![m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height]
                                .into_iter()
                                .all(measured)
                    })
                {
                    return Err("Invalid window-bar measurement".into());
                }
                if items.iter().any(|m| self.state.workspace.layout.header.entry(m.id).is_err()) {
                    (0, false)
                } else { replace_if_changed(
                    &mut self.state.workspace.layout.header_presentation,
                    HeaderPresentation { height, items },
                ) }
            }
            UiAction::MeasurePanels { measurements } => {
                self.panel_measurements=self.panel_measurement_cache().accept(measurements)?;
                let viewport=self.workspace_viewport();
                let measured=crate::LayoutResolveInput::new(&self.state.workspace.layout,None)
                    .with_cache(self.panel_measurements.clone()).measured_layout(viewport);
                let grid_changed=self.state.workspace.layout.layout_grid!=measured.layout_grid;
                self.state.workspace.layout.layout_grid=measured.layout_grid;
                let accepted=measured.measurements;
                if !grid_changed && self.state.workspace.layout.measurements == accepted { (0, false) } else if self.floating_auto_fit.is_empty() {
                    self.state.workspace.layout.measurements = accepted;
                    (LAYOUT, false)
                } else {
                    let before = self.state.workspace.layout.resolved(viewport);
                    let first: Vec<_> = self.floating_auto_fit.iter().filter_map(|(group, panels)| {
                        let measured: Vec<_> = panels.iter().copied().filter(|panel|
                            accepted.iter().any(|measurement| measurement.panel == *panel && measurement.content_height > 0.)
                        ).collect();
                        if measured.is_empty() { None } else {
                            Some((*group, measured, before.groups.iter().find(|placed| placed.id == *group)?.bounds))
                        }
                    }).collect();
                    self.state.workspace.layout.measurements = accepted;
                    for (group, measured, preview) in first {
                        self.state.workspace.layout.settle_floating_drop(group, viewport, preview, Some(preview.height), true)?;
                        if let Some((_, panels)) = self.floating_auto_fit.iter_mut().find(|(id, _)| *id == group) {
                            panels.retain(|pending| !measured.contains(pending));
                        }
                    }
                    self.floating_auto_fit.retain(|(_, panels)| !panels.is_empty());
                    (LAYOUT, false)
                }
            }
            UiAction::DragWorkspace {
                item,
                phase,
                position,
                viewport,
                tabs,
            } => {
                self.drag_workspace(item, phase, position, viewport, tabs)?;
                (LAYOUT | CUSTOMIZATION, false)
            }
            UiAction::ResizeFloating {
                group,
                edge,
                phase,
                position,
                viewport,
            } => {
                valid_viewport(viewport)?;
                if !position.into_iter().all(f32::is_finite) {
                    return Err("Invalid resize position".into());
                }
                if phase == ContactPhase::Down {
                    let b = self
                        .layout(viewport)
                        .groups
                        .into_iter()
                        .find(|g| g.id == group && g.floating)
                        .ok_or("Unknown floating group")?
                        .bounds;
                    self.workspace_history.begin_named(
                        &self.state.workspace,
                        LayoutChange::panels(LayoutPanelAction::Resized, workspace::description::item_name(&self.state.workspace.layout, DockItem::Group { group })),
                    );
                    self.floating_resize = Some(FloatingResize {
                        group,
                        edge,
                        start: b,
                        press: position,
                    });
                } else if phase == ContactPhase::Cancel {
                    if self
                        .floating_resize
                        .is_some_and(|resize| resize.group == group)
                    {
                        self.floating_resize = None;
                        self.workspace_history.cancel(&mut self.state.workspace);
                    }
                } else {
                    let Some(resize) = self
                        .floating_resize
                        .filter(|resize| resize.group == group && resize.edge == edge)
                        else {return Ok(UiChange::default());};
                    if let Err(error)=self.state.workspace.layout.resize_floating(
                        group,
                        edge,
                        resize.start,
                        [position[0] - resize.press[0], position[1] - resize.press[1]],
                        viewport,
                    ) {
                        self.floating_resize=None;
                        self.workspace_history.finish(&self.state.workspace);
                        return Err(error);
                    }
                    if phase == ContactPhase::Up {
                        self.floating_auto_fit.retain(|(id, _)| *id != group);
                        self.floating_resize = None;
                        self.workspace_history.finish(&self.state.workspace);
                    }
                }
                (LAYOUT, false)
            }
            UiAction::ResetColumnWidth { id, viewport } => {
                self.state
                    .workspace
                    .layout
                    .reset_column_width(id, viewport)?;
                (LAYOUT, false)
            }
            UiAction::DoubleClickPanelHandle { group, viewport } => {
                valid_viewport(viewport)?;
                let layout = &mut self.state.workspace.layout;
                if layout.collapsible_column_for_group(group).is_some() {
                    layout.set_column_collapsed(group, true, viewport)?;
                } else {
                    layout.double_click_panel_handle(group, viewport)?;
                }
                (LAYOUT, false)
            }
            UiAction::Customize { action } => {
                if matches!(action, CustomizationAction::ToggleLayerDrawerProperties)
                    && !self.state.layer_properties.drawer_toggle_enabled(self.state.customization.drawer.as_ref()
                        .is_some_and(|drawer| drawer.layer_properties == Some(true))) {
                    return Ok(UiChange::default());
                }
                let editing_header = matches!(
                    &action,
                    CustomizationAction::Header {
                        action: HeaderAction::Edit { editing: true }
                    }
                );
                let viewport = self
                    .logical_viewport
                    .or(self.interaction.viewport)
                    .unwrap_or(self.state.camera.viewport.map(|v| v as f32));
                if self.state.phone_presentation(viewport).is_some()
                    && matches!(action, CustomizationAction::ToggleColumnDrawer { .. } | CustomizationAction::ToggleToolDrawer { .. } | CustomizationAction::ToggleHeaderDrawer { .. })
                {
                    return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_CUSTOMIZATION_THE_ORIGINATING_TILE_IS_NOT_VISIBLE).to_string());
                }
                let mut changed = self.state.customization.edit_localized(
                    &mut self.state.workspace.layout,
                    action,
                    self.state.platform,
                    viewport,
                &self.state.localization,
                )?;
                if editing_header && self.state.workspace.zen_mode {
                    self.state.workspace.zen_mode = false;
                    changed |= LAYOUT;
                }
                if changed & LAYOUT != 0
                    && let Some(before) = workspace_before.as_ref()
                {
                    let geometry = before.layout.resolved(viewport);
                    self.state
                        .workspace
                        .layout
                        .reclaim_removed_columns(&before.layout, &geometry);
                }
                (changed, false)
            }
            UiAction::ChooseToolVariant { anchor, variant } => return self.choose_tool_variant(anchor,variant),
            UiAction::Bubble { action } => return self.bubble_action(action),
            UiAction::DoubleClickTool { control } => {
                let control = self.state.resolve_group(control).map_or(control, |(_, _, _, resolved)| resolved);
                let Some(command) = control.double_click_command() else { return Ok(UiChange::default()); };
                let mut change = self.dispatch(control.action().unwrap())?;
                self.state.customization.drawer = None;
                change = merge_change(change, self.dispatch(UiAction::Invoke { command })?);
                change.regions |= CUSTOMIZATION;
                return Ok(change);
            }
            UiAction::ActivateTile { panel, tile } => {
                let control = self
                    .state
                    .workspace
                    .layout
                    .panel(panel)?
                    .tiles()
                    .iter()
                    .find(|t| t.id == tile)
                    .ok_or("The tool no longer exists")?
                    .control;
                return self.activate_tool(control, DrawerAnchor::Tile { panel, tile });
            }
            UiAction::ActivateHeaderItem { id } => {
                if self.state.workspace.layout.header.entry(id)?.item == HeaderItem::DocumentTitle {
                    return self.dispatch(UiAction::Invoke { command: CommandId::Drawings });
                }
                let HeaderItem::Tool { control } =
                    self.state.workspace.layout.header.entry(id)?.item
                else {
                    return Err("Not a window-bar tool".into());
                };
                return self.activate_tool(control, DrawerAnchor::Header { id });
            }
            UiAction::RestoreWorkspace { mut workspace } => {
                workspace.validate()?;
                workspace.layout.open_default_columns(self.state.platform);
                workspace.layout.adopt_runtime(&self.state.workspace.layout);
                let bubbles = self.reset_bubbles()?;
                self.workspace_history.cancel(&mut self.state.workspace);
                let before = std::mem::replace(&mut self.state.workspace, *workspace);
                if self.workspace_history.generation().is_some() {
                    self.workspace_history.record(before, &self.state.workspace);
                }
                self.tool_origin = None;
                self.divider_drag = None;
                self.floating_resize = None;
                self.floating_auto_fit.clear();
                self.workspace_drag = None;
                self.workspace_tab_drag = None;
                self.state.customization = CustomizationState::default();
                (LAYOUT | CUSTOMIZATION | BUBBLES | bubbles.regions, bubbles.canvas_wake)
            }
            UiAction::FileDrop { id, intent } => {
                if let Some(reason) = self.command_disabled_reason(intent.command()) { return Err(reason); }
                self.request_document_with_id(id, match intent { ImportIntent::Open => DocumentRequest::Open, ImportIntent::Place => DocumentRequest::Place })?;
                (DOCUMENT | HOST, false)
            }
            UiAction::Invoke { command } => {
                if let Some(reason) = self.command_disabled_reason(command) { return Err(reason); }
                let settings = self.state.settings.clone();
                let menu = self.state.phone.menu;
                let (changed, wake) = self.invoke(command)?;
                self.state.phone.menu = false;
                save_settings |= self.state.settings != settings;
                (changed | if menu { LAYOUT | CUSTOMIZATION } else { 0 }, wake)
            }
            UiAction::SelectBrush { id } => {
                self.select_brush(id)?;
                (BRUSH, false)
            }
            UiAction::BrushSettings { action } => return self.brush_settings_action(action),
            UiAction::CycleTool { family } => {
                // Honor customized toolbar order, appending absent family tools
                // in their catalog order. Duplicate tiles never repeat a tool.
                let mut commands = Vec::new();
                for control in self
                    .state
                    .workspace
                    .layout
                    .panels
                    .iter()
                    .flat_map(|p| p.tiles())
                    .map(|t| t.control)
                    .chain(
                        family
                            .commands()
                            .iter()
                            .map(|&command| ToolbarControl::Command { command }),
                    )
                {
                    let members: Vec<_> = match control {
                        ToolbarControl::Command {command} => vec![command],
                        ToolbarControl::ToolSlot {slot} => slot.variants().iter().map(|v|v.command()).collect(),
                        _=>Vec::new(),
                    };
                    for command in members {
                        if family.commands().contains(&command) && !commands.contains(&command) {commands.push(command);}
                    }
                }
                let next = commands
                    .iter()
                    .position(|&c| self.command_flags(c).1)
                    .map_or(0, |i| (i + 1) % commands.len());
                self.invoke(commands[next])?
            }
            UiAction::SelectToolGroup { group } => {
                if self.layer_interaction.tool != LayerCanvasTool::Paint
                    || !group.holds(self.state.brush.tool)
                {
                    return Err("This group belongs to another tool".into());
                }
                self.select_brush(self.tools.group(group))?;
                (BRUSH, false)
            }
            UiAction::SelectBrushSet { group } => {
                self.select_brush(self.tools.group(group))?;
                (BRUSH, false)
            }
            UiAction::SetBrushSize {value} if matches!(self.layer_interaction.tool,LayerCanvasTool::PaintUnfilled {..}) => {
                self.edit_region_setting("unfilled_size", value)?;self.refresh_tools();(BRUSH,true)
            }
            UiAction::SetBrushSize { value } if self.selection_brush_active() => {
                self.selection_tools.options.brush.edit("selection_brush_size",value, &self.state.localization)?;
                self.refresh_tools();
                (BRUSH,true)
            }
            UiAction::SetBrushOpacity { value } if self.selection_brush_active() => {
                self.selection_tools.options.brush.edit("selection_brush_opacity",value, &self.state.localization)?;
                self.refresh_tools();
                (BRUSH,true)
            }
            UiAction::SetBrushSize { value } => {
                NumericControl::brush_size().validate(value, MessageId::TOOL_SETTING_SIZE).map_err(|reason| reason.message(&self.state.localization))?;
                self.state.brush.diameter = value;
                self.apply_brush()?;
                self.tools
                    .set_override(self.state.brush.preset, "size", value, &self.state.localization)?;
                (BRUSH, false)
            }
            UiAction::SetBrushOpacity { value } => {
                if !self.tool_setting_offered("opacity") && self.bound_brush_setting("opacity").is_none() {
                    return Err("This setting is not used by the selected tool".into());
                }
                NumericControl::percent().validate(value, MessageId::TOOL_SETTING_OPACITY).map_err(|reason| reason.message(&self.state.localization))?;
                self.state.brush.opacity = value;
                self.apply_brush()?;
                self.tools
                    .set_override(self.state.brush.preset, "opacity", value, &self.state.localization)?;
                (BRUSH, false)
            }
            UiAction::SetBrushStrength { value } => {
                let id = crate::ToolbarNumericBinding::BrushStrength.field(&self.state)
                    .ok_or("Strength is not used by the selected tool")?.id;
                return self.dispatch(UiAction::SetToolSetting { id: id.into(), value });
            }
            UiAction::SetColor { rgba } => {
                if self.selection_masks.target().is_some() {
                    self.mask_color_action(ColorAction::Definition { color:layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb,rgba)? })?;
                    return Ok(self.changed(BRUSH | DOCUMENT, true));
                }
                self.state.colors.set_rgba(rgba)?;
                self.state.brush.color = self.state.colors.preview(self.state.colors.definition());
                self.apply_brush()?;
                (BRUSH, false)
            }
            UiAction::Color {
                action: ColorAction::Library { action },
            } => {
                let mut affected = BRUSH;
                let swatch_count = self.state.color_library.active_palette().swatches.len();
                let action = self.state.color_library.prepare_creation(action, self.localization())?;
                if let Some(color) = self.state.color_library.apply(action)? {
                    if self.selection_masks.target().is_some() {
                        self.mask_color_action(ColorAction::Definition { color })?;
                        affected |= DOCUMENT;
                    } else {
                        self.state.colors.set_color(color)?;
                        self.state.brush.color =
                            self.state.colors.preview(self.state.colors.definition());
                        self.apply_brush()?;
                    }
                }
                if self.state.color_library.active_palette().swatches.len() != swatch_count {
                    affected |= LAYOUT;
                }
                (affected, false)
            }
            UiAction::Color { action: ColorAction::Undo } => self.step_paint(false)?,
            UiAction::Color { action: ColorAction::Redo } => self.step_paint(true)?,
            UiAction::ColorContact { phase } => self.color_contact(phase)?,
            UiAction::PrintProof { .. } => return Err(crate::ColorFeatureError::ProofInactive.proof_message(self.localization())),
            UiAction::Color { action: ColorAction::EditorMemory { memory } } => {
                self.state.colors.apply(ColorAction::EditorMemory { memory: memory.clone() })
                    .and_then(|()| self.selection_masks.colors.apply(ColorAction::EditorMemory { memory }))
                    .map_err(|reason| reason.message(self.localization()))?;
                self.refresh_tools();
                (BRUSH, false)
            }
            UiAction::Color { action } => {
                if self.selection_masks.target().is_some() {
                    self.mask_color_action(action)?;
                    return Ok(self.changed(BRUSH | DOCUMENT, true));
                }
                let hdr = self.engine.document().composition().color.depth.is_float();
                if matches!(action, ColorAction::HdrIntensity { .. } | ColorAction::StepHdrIntensity { .. } | ColorAction::SetSlotIntensity { .. }) && !hdr {
                    return Err("HDR intensity requires an HDR drawing".into());
                }
                self.state.colors.set_document_depth(self.engine.document().composition().color.depth)?;
                self.state.colors.apply(action).map_err(|reason|reason.message(self.localization()))?;
                self.state.brush.color = self.state.colors.preview(self.state.colors.definition());
                self.apply_brush()?;
                (BRUSH, false)
            }
            UiAction::ColorPicker { action } => {
                self.configure_picker(action)?;
                (BRUSH | COMMANDS | CUSTOMIZATION | COLOR_PREVIEW, true)
            }
            UiAction::SetColorSampleSize { width } => {
                if self.targeted_curve.is_some() {return Ok(UiChange::default());}
                if let Some(calibration) = self.eyedropper.calibration.as_mut() {
                    if !layer_core::ARTWORK_SAMPLE_WIDTHS.contains(&width) { return Err("Choose a supported sample size".into()); }
                    if calibration.width == width || self.eyedropper.picking.finishing { return Ok(UiChange::default()); }
                    calibration.width = width;
                    if calibration.submitted { self.engine.backend_mut().cancel_snapshot(); }
                    calibration.submitted = false;
                    calibration.request = None;
                    self.state.color_picker.preview = None;
                    if let Some(position) = self.eyedropper.picking.position { self.picker_position(position); }
                    self.refresh_tools();
                    return Ok(self.changed(BRUSH | COLOR_PREVIEW, true));
                }
                use layer_render::ColorSampleArea;
                let area = match width {
                    1 => ColorSampleArea::Point,
                    3 => ColorSampleArea::Circle3,
                    5 => ColorSampleArea::Circle5,
                    15 => ColorSampleArea::Circle15,
                    51 => ColorSampleArea::Circle51,
                    101 => ColorSampleArea::Circle101,
                    _ => return Err("Choose a supported sample size".into()),
                };
                self.eyedropper.area = area;
                self.resample_picker();
                self.refresh_tools();
                (BRUSH | COLOR_PREVIEW, true)
            }
            UiAction::ResetToolSetting { id } => {
                if id == "liquify_amount" { return self.dispatch(UiAction::SetToolSetting { id, value: 1. }); }
                if id == "tip_order" {
                    return self.brush_settings_action(crate::BrushSettingsAction::ResetSetting { id });
                }
                if !self.tool_setting_offered(&id) && self.bound_brush_setting(&id).is_none() {
                    return Err("This setting is not used by the selected tool".into());
                }
                if let Some(axis) = id.strip_prefix("crop_") {
                    let canvas = self.engine.document();
                    let value = match axis {
                        "width" => canvas.composition().size[0] as f32,
                        "height" => canvas.composition().size[1] as f32,
                        _ => 0.,
                    };
                    return self.dispatch(UiAction::SetToolSetting { id, value });
                }
                let defaults = if id.starts_with("transform_") {
                    let value = match id.as_str() {
                        "transform_width" | "transform_height" => 1.,
                        _ => 0.,
                    };
                    return self.dispatch(UiAction::SetToolSetting { id, value });
                } else if id.starts_with("tonal_") {
                    let value=self.selection_tools.options.tonal.reset_value(&id)?;
                    return self.dispatch(UiAction::SetToolSetting {id,value});
                } else if let Some(value) = figures::FigureOptions::default_value(&id) {
                    return self.dispatch(UiAction::SetToolSetting { id, value });
                } else if id.starts_with("selection_") {
                    let options = SelectionOptions {
                        constraint: self.selection_tools.options.constraint,
                        ..Default::default()
                    };
                    let mut fields = options.controls(&self.state.localization);
                    fields.extend(options.edge_controls(&self.state.localization));
                    fields
                } else if self.layer_interaction.tool.region().is_some() && id != "opacity"
                    || id == "grain_depth" && matches!(self.layer_interaction.tool, LayerCanvasTool::LassoFill | LayerCanvasTool::Gradient { .. }) {
                    region_tools::RegionTools::default().controls(&self.state.localization)
                } else {
                    let brush = self.tools.defaults(self.state.brush.preset)?;
                    let id = tool_settings::stored(&id, self.engine.configured_brush()).to_owned();
                    let value = tool_settings::value(&brush, &id).ok_or("This setting has no default")?;
                    return self.dispatch(UiAction::SetToolSetting { id, value });
                };
                let value = defaults.iter().find(|f| f.id == id)
                    .ok_or("This setting has no default")?.value;
                return self.dispatch(UiAction::SetToolSetting { id, value });
            }
            UiAction::TransformReference { reference } => { self.set_transform_reference(reference)?; (BRUSH, false) }
            UiAction::Tonal { action } => {self.tonal_action(action)?;(BRUSH | COMMANDS,true)}
            UiAction::StepToolSetting { id, steps } => {
                let setting = tool_settings::shown(&self.state.tool_settings, &id).cloned().or_else(|| self.bound_brush_setting(&id))
                    .ok_or("This setting is not used by the selected tool")?;
                let value = if setting.numeric == NumericControl::brush_size() {
                    step_brush_size(setting.value, steps).ok_or(NumericError::InvalidStep)
                } else {
                    setting.numeric.resolve(setting.value as f64, NumericOperation::Step { steps: steps as f64 }).map(|resolved| resolved.value as f32)
                }.map_err(|reason| reason.message(&self.state.localization))?;
                return self.dispatch(UiAction::SetToolSetting { id, value });
            }
            UiAction::ToolSettingContact { id, phase, value } => {
                if id != "liquify_amount" {
                    return if let Some(value) = value { self.dispatch(UiAction::SetToolSetting { id, value }) }
                        else { Ok(UiChange::default()) };
                }
                if phase != ContactPhase::Down && !self.liquify_preview_active() { return Ok(UiChange::default()); }
                if phase == ContactPhase::Down { self.liquify_contact(phase)?; }
                if let Some(value) = value.filter(|_| matches!(phase, ContactPhase::Move | ContactPhase::Up)) {
                    self.adjust_liquify(value)?;
                }
                if phase != ContactPhase::Down { self.liquify_contact(phase)?; }
                return Ok(self.changed(BRUSH | if phase == ContactPhase::Move { 0 } else { COMMANDS }
                    | if phase == ContactPhase::Up { DOCUMENT } else { 0 }, true));
            }
            UiAction::SetToolSetting { id, value } => {
                if id == "liquify_amount" {
                    self.adjust_liquify(value)?;
                    return Ok(self.changed(if self.liquify_preview_active() { BRUSH } else { BRUSH | DOCUMENT | COMMANDS }, true));
                }
                if id.starts_with("tonal_") {
                    if !self.tonal_active() {return Err("Choose Tonal range first".into());}
                    self.selection_tools.options.tonal.edit(&id,value, &self.state.localization)?;self.queue_tonal(None)?;self.refresh_tools();
                    return Ok(self.changed(BRUSH | COMMANDS,true));
                } else if !self.tool_setting_offered(&id) && self.bound_brush_setting(&id).is_none() {
                    return Err("This setting is not used by the selected tool".into());
                }
                if (self.layer_interaction.tool.region().is_some() || id == "grain_depth" && matches!(self.layer_interaction.tool, LayerCanvasTool::LassoFill | LayerCanvasTool::Gradient { .. }))
                    && id != "opacity" && !id.starts_with("selection_")
                {
                    self.edit_region_setting(&id, value)?;
                    self.refresh_tools();
                    return Ok(self.changed(BRUSH, false));
                }
                if id.starts_with("selection_brush_") {
                    self.selection_tools.options.brush.edit(&id, value, &self.state.localization)?;
                    self.refresh_tools();
                    return Ok(self.changed(BRUSH, true));
                }
                if id.starts_with("selection_") {
                    self.selection_tools.options.edit(&id, value, &self.state.localization)?;
                    self.abandon_region();
                    if self.tonal_active() {self.queue_tonal(None)?;}
                    self.refresh_tools();
                    return Ok(self.changed(BRUSH, true));
                }
                if id.starts_with("transform_") {
                    self.set_transform_control(&id, value)?;
                    return Ok(self.changed(BRUSH, true));
                }
                if id.starts_with("figure_") {
                    self.figure_options.edit(&id, value, &self.state.localization)?;
                    self.refresh_tools();
                    return Ok(self.changed(BRUSH, false));
                }
                if id.starts_with("crop_") {
                    self.set_crop_control(&id, value)?;
                    return Ok(self.changed(BRUSH | DOCUMENT, true));
                }
                self.edit_brush([(id.as_str(), value)])?;
                (BRUSH, false)
            }
            UiAction::SelectLayer { id } => {
                self.require_idle()?;
                self.layer_action(LayerAction::Select { id, mask: false })?;
                (0, true)
            }
            UiAction::SetLayerVisibility { id, visible } => {
                self.require_idle()?;
                self.layer_action(LayerAction::Visibility { id, value: visible })?;
                (0, true)
            }
            UiAction::SetLayerOpacity { id, opacity } => {
                self.require_idle()?;
                changed_layer_rows = Some(vec![self.set_layer_opacity(id, opacity)?]);
                (0, true)
            }
            UiAction::MovePanel {
                panel,
                target,
                viewport,
            } => {
                self.state
                    .workspace
                    .layout
                    .move_panel(viewport, panel, target)?;
                (LAYOUT, false)
            }
            UiAction::MoveGroup {
                group,
                target,
                viewport,
            } => {
                self.state.workspace.layout.move_item(
                    viewport,
                    DockItem::Group { group },
                    target,
                )?;
                (LAYOUT, false)
            }
            UiAction::MoveColumn {
                column,
                target,
                viewport,
            } => {
                self.state.workspace.layout.move_item(
                    viewport,
                    DockItem::Column { column },
                    target,
                )?;
                (LAYOUT, false)
            }
            UiAction::SelectPanelTab { group, panel } => {
                let changed = self.state.workspace.layout.select_tab(group, panel)?;
                if !changed {
                    return Ok(UiChange::default());
                }
                if let Some(previous) = self.state.customization.expanded {
                    self.state.customization.expanded =
                        (self.state.workspace.layout.panel_group(previous) == Some(group))
                            .then_some(panel);
                }
                (LAYOUT | CUSTOMIZATION, false)
            }
            UiAction::MoveTile {
                panel,
                tile,
                target,
                viewport,
            } => {
                self.state.workspace.layout.move_item(
                    viewport,
                    DockItem::Tile { panel, tile },
                    target,
                )?;
                (LAYOUT, false)
            }
            UiAction::DragDivider {
                id,
                phase,
                position,
                viewport,
            } => {
                if phase == ContactPhase::Cancel {
                    if self.divider_drag.is_some_and(|(active, _)| active == id) {
                        self.divider_drag = None;
                        self.workspace_history.cancel(&mut self.state.workspace);
                    }
                    (LAYOUT, false)
                } else {
                    valid_viewport(viewport)?;
                    if !position.into_iter().all(f32::is_finite) {
                        return Err("Invalid divider position".into());
                    }
                    if phase == ContactPhase::Down {
                        let drag = self.layout_resolve_input().begin_divider_drag(id, position, viewport)?;
                        self.workspace_history.begin(&self.state.workspace);
                        self.divider_drag = Some((id, drag));
                        (0, false)
                    } else {
                        let Some((_, mut drag)) = self
                            .divider_drag
                            .filter(|(active, _)| *active == id)
                            else {return Ok(UiChange::default());};
                        let original = &self.workspace_history.gesture_start().ok_or("Divider drag is not active")?.layout;
                        let resolver = self.layout_resolve_input().with_layout(original);
                        if let Err(error) = self.state.workspace.layout.drag_divider(id, position, viewport, &mut drag, original, &resolver) {
                            self.divider_drag=None;
                            self.workspace_history.finish(&self.state.workspace);
                            return Err(error);
                        }
                        self.divider_drag = Some((id, drag));
                        if phase == ContactPhase::Up {
                            self.divider_drag = None;
                            self.workspace_history.finish(&self.state.workspace);
                        }
                        (LAYOUT, false)
                    }
                }
            }
            UiAction::NudgeDivider {
                id,
                forward,
                viewport,
            } => {
                valid_viewport(viewport)?;
                let divider = self.divider(id, viewport)?;
                let mut position = [
                    divider.bounds.x + divider.bounds.width * 0.5,
                    divider.bounds.y + divider.bounds.height * 0.5,
                ];
                position[usize::from(divider.axis == Axis::Vertical)] +=
                    if forward { 12.0 } else { -12.0 };
                self.state
                    .workspace
                    .layout
                    .resize_workspace(id, position, viewport)?;
                (LAYOUT, false)
            }
            UiAction::SetTheme { theme } => {
                self.state.settings.theme = theme;
                (SETTINGS, false)
            }
            UiAction::ShowClippedColors { visible } => (self.show_clipped_colors(visible), true),
            UiAction::WindowFullscreen { fullscreen } => {
                let changed = self.state.fullscreen != fullscreen;
                self.state.fullscreen = fullscreen;
                (if changed { DOCUMENT } else { 0 }, false)
            }
            UiAction::SystemMotionChanged { reduced } => (self.set_reduced_motion(reduced)?, false),
            UiAction::SystemContrastChanged { high_contrast } => {
                let changed = std::mem::replace(&mut self.state.high_contrast, high_contrast) != high_contrast;
                (if changed { SETTINGS } else { 0 }, false)
            }
            UiAction::SystemThemeChanged { theme, accent } => {
                self.system_theme = theme;
                let accent_changed = std::mem::replace(&mut self.system_accent, accent) != accent;
                if self.state.settings.theme.is_none() && self.state.theme != theme || accent_changed {
                    (SETTINGS, false)
                } else {
                    (0, false)
                }
            }
            UiAction::NewDocumentPreferences { action } => {
                let mut settings = self.state.settings.new_document.clone();
                settings.apply(action).map_err(|error| error.message(self.localization()))?;
                save_settings = settings != self.state.settings.new_document;
                self.state.settings.new_document = settings;
                (SETTINGS | COMMANDS, save_settings)
            }
            UiAction::OpenSettings { page } => {
                self.open_settings(Some(page));
                (SETTINGS, false)
            }
            UiAction::Preferences { action: PreferenceAction::ExportKeymap } if self.state.settings_open => {
                self.request(HostRequestKind::ExportKeymap {
                    name: "capycanvas.capykeys".into(),
                    text: crate::keymaps::export(&self.state.settings),
                })?;
                (HOST, false)
            }
            UiAction::Preferences { action: PreferenceAction::ChooseKeymapFile } if self.state.settings_open => {
                self.request(HostRequestKind::ImportKeymap)?;
                (HOST, false)
            }
            UiAction::Preferences { action } => {
                if !self.state.settings_open
                    && !matches!(
                        action,
                        PreferenceAction::Edit { .. }
                            | PreferenceAction::Reset { .. }
                            | PreferenceAction::Reveal { .. }
                    )
                {
                    return Err(self.localization().text(MessageId::SETTINGS_NOT_OPEN).to_string());
                }
                // Validate edits atomically. Search, navigation and recording
                // change only view state and never trigger storage or rendering.
                let reveal = matches!(action, PreferenceAction::Reveal { .. });
                let palette_only = matches!(&action,
                    PreferenceAction::Edit { id, .. } | PreferenceAction::Reset { id } if id.palette_only());
                let mut settings = self.state.settings.clone();
                let mut accepted = false;
                if !self.platform_prediction_available()
                    && matches!(
                        action,
                        PreferenceAction::Edit {
                            id: PreferenceId::PlatformPrediction,
                            ..
                        } | PreferenceAction::Reset {
                            id: PreferenceId::PlatformPrediction
                        }
                    )
                {
                    self.state.preferences.set_error(MessageId::SETTINGS_NATIVE_PREDICTION_UNAVAILABLE, &self.state.localization);
                } else if self.platform_prediction_available()
                    && self.state.settings.platform_prediction
                    && matches!(
                        action,
                        PreferenceAction::Edit {
                            id: PreferenceId::PredictionHorizon,
                            ..
                        } | PreferenceAction::Reset {
                            id: PreferenceId::PredictionHorizon
                        }
                    )
                {
                    self.state.preferences.set_error(MessageId::SETTINGS_NATIVE_PREDICTION_DISABLE, &self.state.localization);
                } else {
                    accepted = self.state
                        .preferences
                        .edit(&mut settings, action, self.state.platform, &self.state.localization);
                }
                if reveal && accepted {
                    self.state.settings_open = true;
                }
                save_settings =
                    accepted && settings != self.state.settings;
                if save_settings {
                    settings.validate_localized(self.localization())?;
                    self.apply_settings(settings)?;
                }
                (SETTINGS, save_settings && !palette_only)
            }
            UiAction::RestoreSettings { settings } => {
                settings.validate_localized(self.localization())?;
                self.apply_settings(*settings)?;
                (SETTINGS | COMMANDS, true)
            }
            UiAction::RestoreSavedSettings { saved } => {
                self.apply_settings(Settings::restore_localized(&saved, self.localization()))?;
                (SETTINGS | COMMANDS, true)
            }
            UiAction::PrepareExport { id, owner, recipe, location } => {
                self.prepare_export(id, owner, recipe, location)?;
                (0, false)
            }
            UiAction::ExportDialog { id, action } => {
                self.export_dialog_action(id, action)?;
                (HOST, false)
            }
            UiAction::RespondExportDialog { id, export } => (self.respond_export_dialog(id, export)?, false),
            UiAction::ImportPrompt { id, action } => (self.import_prompt_action(id, action)?, false),
            UiAction::SavedProfile { action } => (self.saved_profile_action(action)?, false),
            UiAction::SourceDialog { id, action } => (self.source_dialog_action(id, action)?, false),
            UiAction::ColorChangeDialog { id, action } => (self.color_change_dialog_action(id, action)?, false),
            UiAction::RespondDocumentProperties { id, appearance } => {
                let mut regions = self.complete_document_request(id, Ok(true))?.regions;
                if appearance { regions |= self.dispatch(UiAction::Invoke { command: CommandId::SoftProofSetup })?.regions; }
                (regions, false)
            }
            UiAction::CompleteRequest { id, error } => {
                self.retire_host_request(id)?;
                self.papers.retire_import(id);
                self.set_host_error(error);
                (HOST, false)
            }
            UiAction::CompleteRequestFailure { id, reason } => {
                self.retire_host_request(id)?;
                self.papers.retire_import(id);
                self.set_host_error_copy(Some(DocumentHostErrorCopy::HostRequest(reason)));
                (HOST, false)
            }
            UiAction::CloseSettings => {
                self.state.settings_open = false;
                self.state.preferences = PreferencesState::default();
                (SETTINGS, false)
            }
        };
        let layout = &self.state.workspace.layout;
        self.floating_auto_fit.retain_mut(|(group, pending)| {
            let Some(panels) = layout.floating.iter().find_map(|floating| match &floating.root {
                DockNode::Tabs { id, panels, .. } if id == group => Some(panels), _ => None,
            }) else { return false };
            pending.retain(|panel| panels.contains(panel));
            !pending.is_empty()
        });
        if let Some(before) = workspace_before {
            let divider=self.divider_drag.take().is_some();
            let floating=self.floating_resize.take().is_some();
            if divider || floating {self.workspace_history.finish(&before);}
            let mut after = self.state.workspace.clone();
            self.state.customization.committed_header(&mut after.layout);
            if let Some(description) = workspace_description {
                self.workspace_history
                    .record_named(before, &after, description);
            } else {
                self.workspace_history.record(before, &after);
            }
        }
        if explicit_color
            || revision != self.engine.document().revision
            || tool_before != (self.state.brush.tool, self.layer_interaction.tool)
        {
            self.eyedropper.cancel();
            if self.eyedropper.picking.previous.is_some() {
                if !self.layer_interaction.tool.picks_color() {
                    self.eyedropper.picking.previous = None;
                    self.eyedropper.picking.finishing = false;
                    self.clear_picker_position();
                }
                self.state.color_picker.preview = None;
                if explicit_color || revision != self.engine.document().revision { self.cancel_picker(); }
                else if self.eyedropper.picking.previous.is_some() { self.resample_picker(); }
                changed |= BRUSH | COMMANDS | CUSTOMIZATION | COLOR_PREVIEW;
            }
            if !self.tonal_active() {
                if revision==self.engine.document().revision && tool_before==(self.state.brush.tool,self.layer_interaction.tool) {self.reconfigure_region();}
                else{self.abandon_region();}
            } else if tool_before.1 != self.layer_interaction.tool
                || self.tonal_tools.draft.as_ref().is_some_and(|d| d.revision != self.engine.document().revision
                || d.target != self.selection_masks.target().unwrap_or(layer_core::SelectionTarget::Current)) {
                self.cancel_tonal();
            }
        }
        if was_filter_drawer != self.filter_drawer_open() {
            self.filter_previews.visible.clear();
        }
        if !was_filter_drawer && self.filter_drawer_open() {
            self.open_filter_picker();
            changed |= DOCUMENT;
        }
        if changed & LAYOUT != 0 {
            let layout = &self.state.workspace.layout;
            self.state.customization.expanded = self
                .state
                .customization
                .expanded
                .and_then(|panel| layout.active_panel(panel));
        }
        if self.state.customization.drawer.is_some()
            && ((tool_before != (self.state.brush.tool, self.layer_interaction.tool) && !choosing_drawing_set && !choosing_selection && !configuring_picker && !self.slot_drawer_matches())
                || self.state.customization.expanded.is_some()
                || (changed & LAYOUT != 0
                    && self.state.customization.drawer.as_ref().is_some_and(|d| {
                        let layout = &self.state.workspace.layout;
                        if let DrawerAnchor::Header { id } = d.anchor {
                            layout.header.entry(id).is_err()
                                || !layout.header_presentation.items.iter().any(|m| m.id == id)
                        } else if let DrawerAnchor::Phone { anchor } = d.anchor {
                            self.phone_layout().is_none()
                                || anchor != PhoneDrawerAnchor::Capy && layout.anchor_control(d.anchor).is_none()
                        } else {
                            d.anchor.tile().is_none_or(|a| {
                                layout.active_panel(a.panel) != Some(a.panel)
                                    || layout
                                        .panel(a.panel)
                                        .map_or(true, |p| !p.tiles().iter().any(|t| t.id == a.tile))
                            })
                        }
                    })))
        {
            self.state.customization.drawer = None;
            changed |= CUSTOMIZATION;
        }
        if changed & LAYOUT != 0 {
            self.state.customization.column_drawers = self
                .state
                .customization
                .column_drawers
                .iter()
                .filter_map(|d| match d.anchor {
                    DrawerAnchor::Column { group, origin, .. } => {
                        let layout = &self.state.workspace.layout;
                        let column = layout.collapsed_column_for_group(group)?;
                        if !layout.column_stack(column).drawers {
                            return None;
                        }
                        // These hosts draw the sidebar selection and connector at the visible tab.
                        let origin = if self.state.platform != Platform::Windows {
                            self.state.workspace.layout.active_panel(origin)?
                        } else {
                            origin
                        };
                        ContentDrawer::for_column(&self.state.workspace.layout, group, origin).ok()
                    }
                    _ => None,
                })
                .collect();
            changed |= CUSTOMIZATION;
        }
        if let Some(anchor) = self
            .state
            .customization
            .drawer
            .as_ref()
            .and_then(|d| d.anchor.tile())
            && let Some(group) = self.state.workspace.layout.panel_group(anchor.panel)
            && self
                .state
                .workspace
                .layout
                .collapsed_column_for_group(group)
                .is_some()
            && !self.state.workspace.layout.column_stacks.iter().any(|s| s.open_column.is_some_and(|c| self.state.workspace.layout.collapsed_column_for_group(group) == Some(c)))
            && !self.state.customization.column_drawers.iter().any(|d| {
                matches!(d.anchor, DrawerAnchor::Column { group: g, .. } if g == group)
                    && d.columns.iter().flatten().any(|p| *p == anchor.panel)
            })
        {
            self.state.customization.drawer = None;
            changed |= CUSTOMIZATION;
        }
        if was_expanded && !self.state.customization.has_drawer() && was_zen {
            self.interaction.keep_chrome_until_contact = self.state.workspace.zen_mode;
        }
        if previous_mask_mode != self.state.settings.selection_painting {
            changed |= SETTINGS | DOCUMENT | BRUSH;
            save_settings |= !restores_settings;
        }
        if save_settings {
            self.request(HostRequestKind::SaveSettings {
                settings: Box::new(self.state.settings.clone()),
            })?;
            changed |= HOST;
        }
        if changed & LAYOUT != 0 {
            if !host_report {self.restored_view=None;}
            if self.sync_work_area().1 {changed|=CAMERA;wake=true;}
        }
        if self.engine.document().revision != revision || self.layer_interaction.changed {
            let interaction_changed = std::mem::take(&mut self.layer_interaction.changed);
            if let Some(handles) = changed_layer_rows.as_deref().filter(|_| !interaction_changed) {
                self.refresh_layer_rows(handles);
            } else {
                self.refresh_document();
            }
            changed |= DOCUMENT;
        }
        if choosing_tool { self.remember_tool_slots(); }
        if choosing_tool && !self.temporary_tool() { self.explain_chosen_tool(); }
        if choosing_tool && self.close_halo() { changed |= BUBBLES; }
        if changing_slot_layout && changed & (LAYOUT | CUSTOMIZATION) != 0 {
            self.refresh_tools();
            changed |= BRUSH;
        }
        if (choosing_tool || tool_before != (self.state.brush.tool,self.layer_interaction.tool)
            || changed & LAYOUT != 0 && changing_slot_layout)
            && self.update_slot_drawer() { changed |= CUSTOMIZATION; }
        if self.refresh_commands() {
            changed |= COMMANDS;
        }
        if cropping && !self.cropping() { changed |= regions::CAMERA; }
        let change = self.changed(changed, wake || transforming != (self.operation.active() || self.objects.placing()));
        // Preserve legacy region notifications, but let incremental consumers
        // distinguish ordinary motion from tear-off and every other UI change.
        // An unrelated action/measurement advances model_revision independently.
        if moving_workspace
            && changed == (LAYOUT | CUSTOMIZATION)
            && drag_before
                .zip(self.workspace_drag)
                .is_some_and(|(before, after)| {
                    before.original == after.original
                        && before.floating == after.floating
                        && before.viewport == after.viewport
                        && before.chrome_visible == after.chrome_visible
                })
        {
            self.workspace_model_revision = model_revision;
            self.workspace_content_revision = content_revision;
        }
        if layout_only
            && changed & !(LAYOUT | CUSTOMIZATION) == 0
            && collapsed_before.as_ref() == Some(&self.state.workspace.layout.collapsed.iter().map(|c| c.root).collect::<Vec<_>>())
            && !self.state.customization.is_open()
        {
            self.workspace_content_revision = content_revision;
        }
        Ok(change)
    }

    /// Raw records retain platform timestamp/history/prediction metadata. A
    /// full queue returns the untouched record; hosts must retry after a frame.
    pub fn pen(&mut self, event: PenEvent) {
        self.storage_activity.touch();
        self.release_switch_contacts();
        if self.hold_switch_pen(event) { return; }
        if event.tool == layer_engine::ToolKind::Finger && self.finger.withdrawn { return; }
        let Some(event)=self.filter_pen(event) else {return;};
        if event.flags.contains(layer_engine::SampleFlags::CORRECTION) { return self.admit_pen(event); }
        if event.phase==PenPhase::Down && !event.flags.contains(layer_engine::SampleFlags::PREDICTED){self.finish_fill_reveal();self.finish_launch_reveal();}
        if event.tool == layer_engine::ToolKind::Finger {
            self.finger.raw = (!matches!(event.phase, PenPhase::Up | PenPhase::Cancel)).then_some(event.device_id);
            if matches!(event.phase, PenPhase::Down | PenPhase::Move) && !event.flags.contains(layer_engine::SampleFlags::PREDICTED)
                && self.interaction.pointer.is_some_and(|pointer| pointer.paint && self.finger.owns(pointer.id)) {
                self.cursor.place(Some(event));
            }
        }
        self.prepare_tilt_input(event);
        if !event.flags.contains(layer_engine::SampleFlags::PREDICTED) {
            self.bubble_stroke(event.phase, [event.surface_position.x, event.surface_position.y]);
        }
        if event.phase == PenPhase::Down
            && !event.flags.contains(layer_engine::SampleFlags::PREDICTED)
            && self.liquify_preview_active()
            && let Err(error) = self.liquify_contact(ContactPhase::Up) { self.notify(error); }
        self.admit_pen(event)
    }

    pub fn filter_pen_contact(&mut self, mut event: PenEvent) -> Option<PenEvent> {
        if event.tool == layer_engine::ToolKind::Finger && event.pressure.is_finite() { event.pressure = 1.; }
        self.pen_input.filter(event)
    }

    pub fn stroke_sample(&self, mut contact: PenEvent) -> PenEvent {
        if contact.phase == PenPhase::Cancel && self.stroke_contact_active() {
            contact.phase = PenPhase::Up;
        }
        contact
    }

    pub fn filter_pen(&mut self, event: PenEvent) -> Option<PenEvent> {
        self.filter_pen_contact(event).map(|contact| self.stroke_sample(contact))
    }
    pub fn take_pen_cancel(&mut self, id:u64,tool:layer_engine::ToolKind) -> Option<PenEvent> {self.pen_input.cancel(id,tool)}

    fn pen_ready(&mut self, mut event: PenEvent) -> Result<(), PenEvent> {
        if event.flags.contains(layer_engine::SampleFlags::CORRECTION) {
            self.correction_ready(event)?;
            if self.engine.recording.is_active() {
                self.engine.record_raw_input(event, self.state.camera.input_transform());
            }
            return Ok(());
        }
        self.eraser_end(&mut event);
        self.capture_finger_draft(&event);
        if event.phase == PenPhase::Down && !event.flags.contains(layer_engine::SampleFlags::PREDICTED) {
            self.engine.set_instant_feedback(self.state.settings.feedback_config_for_input(
                self.state.platform, self.platform_prediction_available(), event,
            )).expect("stored feedback settings are valid");
        }
        self.prepare_pressure_input(event);
        if event.phase == PenPhase::Down
            && let Some(spring) = &mut self.interaction.spring
        {
            spring.used = true;
        }
        self.engine.backend_mut().shader_input();
        let gesture = (self.selection_tools.gesture_mode, self.selection_tools.start_modifiers);
        if event.phase == PenPhase::Down && self.layer_interaction.tool.selection_tool().is_some()
            && self.layer_interaction.path.is_empty() && self.selection_tools.gesture_mode.is_none() {
            self.selection_tools.gesture_mode = Some(self.effective_selection_mode());
            self.selection_tools.start_modifiers = self.interaction.modifiers;
        }
        let notice = self.notice_id();
        let result = self.pen_inner(event);
        if result.is_err() { (self.selection_tools.gesture_mode, self.selection_tools.start_modifiers) = gesture; }
        if result.is_ok() && event.phase == PenPhase::Down {
            self.dismiss_notice_unless_raised(notice);
            self.finger.admitted_pen |= event.tool.is_pen() && !event.flags.contains(layer_engine::SampleFlags::UNCLASSIFIED) && !self.pen_contact
                && (!self.canvas_contact_idle() || self.operation.dragging());
        }
        if result.is_ok() && (event.phase == PenPhase::Cancel || (event.phase == PenPhase::Up && self.layer_interaction.path.is_empty())) {
            self.selection_tools.gesture_mode = None;
            self.selection_tools.start_modifiers = Modifiers::default();
        }
        if result.is_ok() && self.engine.recording.is_active() {
            self.engine
                .record_raw_input(event, self.state.camera.input_transform());
        }
        result
    }

    fn correction_ready(&mut self, event: PenEvent) -> Result<(), PenEvent> {
        if self.rendering_suspended || self.content_bounds.baking() || self.workspace_transition {
            return Ok(());
        }
        if !self.correct_vector_line(event) {
            self.pen.push(event)?;
        }
        self.input_pending = true;
        Ok(())
    }

    fn paints_selection(&self) -> bool {
        self.selection_stroke_active() || (self.selection_masks.target().is_some() && self.layer_interaction.tool == LayerCanvasTool::Paint)
    }
    fn pen_inner(&mut self, event: PenEvent) -> Result<(), PenEvent> {
        // Future points belong only to the engine's replaceable brush tail.
        // They must not pick colors or enter selection/shape gesture paths.
        if event.flags.contains(layer_engine::SampleFlags::PREDICTED)
            && self.layer_interaction.tool != LayerCanvasTool::Paint
        {
            return Ok(());
        }
        if self.rendering_suspended
            || self.content_bounds.baking()
            || self.workspace_transition
            || (self.workspace_read_only && event.phase == PenPhase::Down)
        {
            return Ok(());
        }
        if self.paints_selection() {
            if let Err(error) = self.selection_brush_pen(event) { self.notify(error); }
            return Ok(());
        }
        if self.selection_masks.target().is_some() && !self.tonal_active()
            && !matches!(self.layer_interaction.tool, LayerCanvasTool::Hand | LayerCanvasTool::Zoom | LayerCanvasTool::RotateView | LayerCanvasTool::Region { fill: true, .. } | LayerCanvasTool::Gradient { .. }) {
            if event.phase == PenPhase::Down { self.notify("Choose a dry brush, eraser, fill, gradient, or Hand for selection mask editing"); }
            return Ok(());
        }
        if self.layer_interaction.tool.region().is_some()
            && !matches!(self.layer_interaction.tool, LayerCanvasTool::EncloseFill { .. }) {
            if self.contact_waits_for_raster_backing(&event) { return Err(event); }
            self.region_pen(event);
            return Ok(());
        }
        if self.layer_interaction.tool.navigation().is_some() {
            // Hand input is routed through UiInput::Pointer's pan gesture.
            return Ok(());
        }
        let kind = match event.tool {
            layer_engine::ToolKind::Mouse => PointerKind::Mouse,
            layer_engine::ToolKind::Finger => PointerKind::Touch,
            _ => PointerKind::Pen,
        };
        if self.eyedropper.picking.previous.is_some()
            || self.eyedropper.picking.consumed.contains(&(kind, event.device_id)) {
            if event.phase == PenPhase::Hover {
                self.cursor_input(Some(event));
            } else {
                let _ = self.color_picker_input(&UiInput::Pointer {
                    id: event.device_id, phase: match event.phase {
                        PenPhase::Down => ContactPhase::Down, PenPhase::Up => ContactPhase::Up,
                        PenPhase::Cancel => ContactPhase::Cancel, _ => ContactPhase::Move,
                    }, kind,
                    button: PointerButton::Primary,
                    position: [event.surface_position.x, event.surface_position.y],
                    time_ns: event.timestamp_ns,
                });
            }
            return Ok(());
        }
        let layer_tool = self.layer_interaction.tool != LayerCanvasTool::Paint;
        let erasing = !layer_tool && (self.vector_lines.erasing()
            || (event.phase == PenPhase::Down && self.vector_erasing_layer(self.erasing_event(&event)).is_some()));
        let drawing = !layer_tool && !erasing && (self.vector_lines.active()
            || (event.phase == PenPhase::Down && self.vector_drawing_layer().is_some()));
        if layer_tool || erasing || drawing {
            if self.contact_waits_for_raster_backing(&event) { return Err(event); }
            let result = if layer_tool { self.layer_pen(event) } else if erasing { self.vector_erase_pen(event) } else { self.vector_line_pen(event) };
            if let Err(error) = result {
                if layer_tool { let _ = self.cancel_layer_gesture(); }
                self.notify(error);
            }
            self.input_pending = true;
            return Ok(());
        }
        if event.phase == PenPhase::Down {
            if let Some(session) = self.brush_settings.as_mut() {
                session.focused = false;
                session.undo_focus = false;
            }
            self.notify_stroke_refusal(&event);
        }
        self.pen.push(event)?;
        self.engine.capture_queued_contact(event);
        if !event.flags.contains(layer_engine::SampleFlags::PREDICTED) {
            match event.phase { PenPhase::Down => self.pen_contact = true, PenPhase::Up | PenPhase::Cancel => self.pen_contact = false, _ => {} }
        }
        self.initial_fit = false;
        self.input_pending = true;
        Ok(())
    }

    pub fn touch(&mut self, id: u64, phase: PenPhase, position: [f32; 2]) -> UiChange {
        let phase = match phase {
            PenPhase::Down => ContactPhase::Down, PenPhase::Move => ContactPhase::Move,
            PenPhase::Up => ContactPhase::Up, PenPhase::Cancel => ContactPhase::Cancel,
            PenPhase::Hover => return self.changed(0, false),
        };
        self.touch_navigation(phase, Some((id, position)))
    }
    fn touch_navigation(&mut self, phase: ContactPhase, raw: Option<(u64, [f32; 2])>) -> UiChange {
        self.storage_activity.touch();
        if !self.navigation_idle() { self.touch.clear(); return self.changed(0, false); }
        if !self.touch.is_active() && phase == ContactPhase::Down { self.remember_view(); }
        if let Some((id, point)) = raw {
            self.touch.sample(id, phase, point, 0, self.interaction.touch_policy, true);
        }
        let single_pan = self.layer_interaction.tool == LayerCanvasTool::Hand || self.finger_mode() == FingerDrawing::MoveCanvas;
        if self.touch.apply(&mut self.state.camera, single_pan, &self.state.settings) {
            self.finish_fill_reveal();
            self.initial_fit = false;
            self.sync_camera();
            self.changed(regions::CAMERA, true)
        } else {
            self.changed(0, false)
        }
    }

    /// Host-normalized logical wheel deltas; camera positions remain physical.
    pub fn scroll(
        &mut self,
        anchor: [f32; 2],
        delta: [f32; 2],
        dpi: f32,
        zoom: bool,
        horizontal: bool,
    ) -> Result<UiChange, String> {
        if !anchor.into_iter().chain(delta).chain([dpi]).all(f32::is_finite) || dpi <= 0. {
            return Err("Invalid scroll".into());
        }
        self.finish_fill_reveal();
        if self.interaction.pointer.is_some_and(|p| p.paint || p.kind != PointerKind::Mouse)
            || self.retouch.drag.is_some() || self.touch.is_active() || self.holding_input()
            || !self.navigation_idle() || delta == [0.; 2]
        {
            return Ok(self.changed(0, false));
        }
        if zoom || (self.state.settings.wheel_zoom && !horizontal) {
            if delta[1] == 0. || self.state.camera.zoom_locked { return Ok(self.changed(0, false)); }
            self.remember_view();
            let current = self.state.camera.zoom;
            let scale = (-delta[1] * 0.0015 * self.state.settings.zoom_speed)
                .clamp((camera::MIN_ZOOM / current).ln(), (camera::MAX_ZOOM / current).ln()).exp();
            return self.gesture(
                anchor,
                anchor,
                scale,
                0.0,
            );
        }
        let delta = if horizontal {
            [delta[0] + delta[1], 0.0]
        } else {
            delta
        };
        let delta = delta.map(|v| v * self.state.settings.pan_speed);
        self.remember_view();
        self.gesture(
            anchor,
            [anchor[0] - delta[0] * dpi, anchor[1] - delta[1] * dpi],
            1.0,
            0.0,
        )
    }

    pub fn multi_touch_gesture(&mut self, from: [f32; 2], to: [f32; 2], scale: f32, rotation: f32) -> Result<UiChange, String> {
        self.storage_activity.touch();
        if !rotation.is_finite() { return Err("Invalid camera gesture".into()); }
        self.navigation_gesture(from, to, scale, if self.state.settings.rotate_with_two_fingers {rotation} else {0.},
            self.state.settings.rotate_with_two_fingers)
    }

    pub fn gesture(
        &mut self,
        from: [f32; 2],
        to: [f32; 2],
        scale: f32,
        rotation: f32,
    ) -> Result<UiChange, String> {
        self.navigation_gesture(from, to, scale, rotation, false)
    }

    fn navigation_gesture(
        &mut self, from: [f32; 2], to: [f32; 2], scale: f32, rotation: f32, snapping: bool,
    ) -> Result<UiChange, String> {
        self.finish_fill_reveal();
        if !self.navigation_idle() || self.touch.contacts.suspends_navigation() {
            return Ok(self.changed(0, false));
        }
        self.state.camera.rotation_gesture(from, to, scale, rotation,
            snapping && self.state.settings.snap_rotation, &mut self.navigation.rotation_snap)?;
        self.initial_fit = false;
        self.sync_camera();
        Ok(self.changed(regions::CAMERA, true))
    }

    /// Hosts report measured logical and physical window sizes. Dock fitting
    /// bounds and the first viewport fit are core policy, not host arithmetic.
    pub fn set_viewport(
        &mut self,
        logical: [f32; 2],
        physical: [u32; 2],
    ) -> Result<UiChange, String> {
        let navigation=self.camera_navigation_revision();
        valid_viewport(logical)?;
        if physical.contains(&0) {
            return Err("Canvas viewport must be nonzero".into());
        }
        if self.logical_viewport == Some(logical)
            && self.state.camera.viewport == physical
            && !self.initial_fit
        {
            return Ok(self.changed(0, false));
        }
        let before = self.phone_layout().map(|p| p.edge);
        let after = self.state.phone_presentation(logical).map(|p| p.edge);
        let transition = if before != after { self.cancel_phone_presentation()? } else { 0 };
        let old_scale = self.surface_scale();
        let new_scale = physical[0] as f32 / logical[0];
        let resized = self.state.camera.viewport != physical;
        if resized {
            self.engine
                .resize_surface(physical[0], physical[1])
                .map_err(error)?;
            self.state.camera.resize(physical);
            self.touch.clear();
            self.restored_view = None;
        }
        self.logical_viewport = Some(logical);
        if let Some(event) = self.cursor.event.as_mut() {
            event.surface_position.x *= new_scale / old_scale;
            event.surface_position.y *= new_scale / old_scale;
        }
        let (bounds_changed, followed) = self.sync_work_area();
        let brush_resized = self.brush_settings.is_some();
        if brush_resized {
            self.refresh_brush_settings();
        }
        let fit = self.fit_initial_view();
        if resized || fit {
            self.sync_camera();
        }
        self.automatic_camera_revision=self.state.camera.revision.checked_sub(navigation).ok_or("Camera revision moved backwards")?;
        Ok(self.changed(
            (if resized || fit || bounds_changed { regions::CAMERA } else { 0 })
                | if brush_resized { regions::BRUSH } else { 0 }
                | transition,
            resized || fit || followed,
        ))
    }

    fn cancel_phone_presentation(&mut self) -> Result<u32, String> {
        self.cancel_phone_slider()?;
        self.state.phone.capy_drag = false;
        self.state.toolbar_context_generation += 1;
        self.workspace_history.cancel(&mut self.state.workspace);
        self.workspace_drag = None;
        self.workspace_tab_drag = None;
        self.divider_drag = None;
        self.floating_resize = None;
        self.state.customization.cancel_header(&mut self.state.workspace.layout);
        self.state.customization.drawer = None;
        self.state.customization.column_drawers.clear();
        self.state.phone.menu = false;
        Ok(regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | regions::BUBBLES | regions::BRUSH)
    }

    fn fit_initial_view(&mut self) -> bool {
        if !self.initial_fit || self.logical_viewport.is_none()
            || self.workspace_read_only && !self.state.workspace_ready { return false; }
        self.initial_fit = false;
        self.state.camera.fit(self.engine.document().composition().size);
        true
    }

    fn sync_work_area(&mut self) -> (bool, bool) {
        let Some(logical) = self.logical_viewport else {
            return (false, false);
        };
        let b = self.layout(logical).work_area;
        let scale = [
            self.state.camera.viewport[0] as f32 / logical[0],
            self.state.camera.viewport[1] as f32 / logical[1],
        ];
        let bounds = [
            b.x * scale[0],
            b.y * scale[1],
            b.width * scale[0],
            b.height * scale[1],
        ];
        let changed = self.state.camera.work_area != bounds;
        self.state.camera.work_area = bounds;
        (changed, changed && self.follow_restored_view())
    }

    fn follow_restored_view(&mut self) -> bool {
        let navigation = self.camera_navigation_revision();
        let Some(camera) = self.restored_view.as_ref().filter(|(_, at)| *at == navigation)
            .and_then(|(view, _)| view.restore(&self.state.camera).ok()) else {
            self.restored_view = None;
            return false;
        };
        self.automatic_camera_revision += camera.revision - self.state.camera.revision;
        self.state.camera = camera;
        self.sync_camera();
        true
    }

    fn divider(&self, id: u32, viewport: [f32; 2]) -> Result<Divider, String> {
        self.layout(viewport)
            .dividers
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| "Unknown divider".into())
    }

    pub fn input_ui_pending(&self)->bool {self.pressure_meter_changed || self.tilt_meter_changed}

    fn ui_animating(&self) -> bool {
        self.canvas_transition.running() || self.edge_catching_up() || self.interaction.axes.active() || self.paper_preview.active()
    }
    pub fn frame_demand(&self) -> FrameDemand {
        if self.window_hidden { return FrameDemand::Wait; }
        let demand = self.frame_demand_raw();
        self.sync_shader_idle(demand);
        demand
    }
    pub(crate) fn frame_demand_raw(&self) -> FrameDemand {
        if self.window_hidden { return FrameDemand::Wait; }
        if self.ui_animating() { return FrameDemand::Animate; }
        let engine = self.engine.frame_demand();
        engine.sooner(self.ui_work_demand())
    }
    pub(crate) fn ui_demand(&self) -> FrameDemand {
        if self.ui_animating() { FrameDemand::Animate } else { self.ui_work_demand() }
    }
    fn ui_work_demand(&self) -> FrameDemand {
        if self.ui_work_pending() { return FrameDemand::Work; }
        let timers = [self.touch_repeat_pending().then(|| self.touch.contacts.repeat_deadline()),
            self.layer_interaction.touches.pending().then(|| self.layer_interaction.touches.hold_deadline())];
        timers.into_iter().flatten().fold(FrameDemand::Wait, |demand, deadline| demand.sooner(self.deadline(deadline)))
    }
    fn deadline(&self, deadline_ns: Option<u64>) -> FrameDemand {
        match (deadline_ns, self.frame_clock) {
            (Some(deadline), Some((now, instant))) => FrameDemand::WaitUntil(instant + std::time::Duration::from_nanos(deadline.saturating_sub(now))),
            _ => FrameDemand::Work,
        }
    }
    pub fn set_window_hidden(&mut self, hidden: bool) { self.window_hidden = hidden; }
    fn ui_work_pending(&self) -> bool {
        self.input_ui_pending() || self.effect_analyses.busy() || (self.histogram.demand && !self.histogram.settled) || (self.tonal_histogram.demand && !self.tonal_histogram.settled)
            || (!self.rendering_suspended && self.papers.pending.as_ref().is_some_and(|pending| pending.image.is_some()))
            || self.vector_lines.active()
            || self.pending_filters.is_some()
            || self.targeted_curve_busy()
            || self.auto_levels.is_some()
            || self.eyedropper.busy()
            || self.region_tools.runnable()
            || self.selection_masks.refine.as_ref().is_some_and(|d| d.unsettled())
            || self.frequency_separation.as_ref().is_some_and(|d| d.unpublished())
            || self.painted_selections.busy()
            || self.deferred_edits_runnable()
            || self.content_bounds.busy()
            || self.conversion_busy()
            || self.notices.publishing()
    }
    pub fn frame(&mut self, now_ns: u64, presentation_ns: u64) -> Result<UiChange, String> {
        self.frame_clock = Some((now_ns, web_time::Instant::now()));
        self.release_switch_contacts();
        let commands_pending = std::mem::replace(&mut self.frame_commands_pending, true);
        let pending_edits = self.engine.has_pending_document_edits();
        let (undo_before, redo_before, _) = self.provisional_history_state();
        let command_activity = (self.canvas_idle(), undo_before, redo_before);
        let stamp_revision = self.engine.document().revision;
        if let Err(cause) = self.engine.poll_stamp_publication() {
            return Err(error(cause));
        }
        let stamp_changed = if self.engine.document().revision != stamp_revision {
            self.refresh_document();
            regions::DOCUMENT
        } else {
            0
        };
        for failure in self.engine.take_stamp_failures() {
            self.notify(failure);
        }
        let fill_changed=self.advance_fill_gesture(now_ns)?;
        self.update_shader_idle();
        let mut changed = stamp_changed | fill_changed | self.poll_filter_installation() | self.poll_deferred_edits() | self.apply_loaded_paper() | self.take_bubble_changes()
            | self.advance_edge_contact(now_ns)?.regions;
        if std::mem::take(&mut self.pressure_meter_changed) { changed |= regions::PRESSURE_CALIBRATION; }
        if std::mem::take(&mut self.tilt_meter_changed) { changed |= regions::TILT_CALIBRATION; }
        let revision = self.engine.document().revision;
        let working_generation = self.engine.document().working.generation;
        changed |= self.poll_selection_paint()?;
        let tool_before=self.layer_interaction.tool;
        changed |= self.poll_content_bounds();
        changed |= self.poll_conversion();
        if self.finish_tool_slot_request(tool_before) {changed|=regions::CUSTOMIZATION;}
        self.sync_selection_overlay();
        self.sync_crop_overlay();
        self.sync_paper_preview(now_ns);
        self.sync_moving_pixels();
        self.sync_vector_line_preview(now_ns, presentation_ns);
        let preview = self.sync_previews(now_ns, presentation_ns);
        let clone_source = self.engine.clone_source();
        let budget_completions=self.engine.metrics().input_budget_completions;
        let tile_refusals=self.engine.metrics().saved_tile_refusals;
        let memory_refusals=self.engine.metrics().stroke_memory_refusals;
        self.engine.settle_wet().map_err(error)?;
        changed |= self.poll_wet_refusals() | self.poll_file_boundary() | self.poll_parking();
        self.refresh_flowing_wet()?;
        let mut transition_changed = self.advance_canvas_transition(now_ns);
        if let Err(cause)=self.engine.render_frame_for(now_ns,presentation_ns) {
            let cause=error(cause);
            if self.recover_failed_edits(false,Some(&cause))? {
                return Err(self.localization().text(MessageId::DOCUMENTS_PACKAGE_DAMAGED_BODY).to_string());
            }
            return Err(cause);
        }
        for failure in self.engine.take_stamp_failures() {
            self.notify(failure);
        }
        self.receive_brush_stamps();
        if self.drawing_switch_pending && !self.rendering_suspended && self.paint_ready() {
            self.drawing_switch_pending = false;
        }
        changed |= self.save_admitted_pen()?;
        if self.canvas_transition_edges_changed() {
            transition_changed |= self.advance_canvas_transition(now_ns);
        }
        self.engine.flush_canvas_transition();
        if self.engine.metrics().input_budget_completions!=budget_completions {
            self.raise_message_notice(MessageId::COMMON_STROKE_INPUT_LIMIT);
        }
        for _ in memory_refusals..self.engine.metrics().stroke_memory_refusals {
            self.raise_message_notice(MessageId::COMMON_STROKE_MEMORY);
        }
        if self.engine.metrics().saved_tile_refusals!=tile_refusals {
            self.raise_message_notice(MessageId::DOCUMENTS_REFUSAL_SAVE_CAPACITY);
        }
        let [skipped, refused] = self.notices.filter_limits_reached(self.filter_limit_counts());
        if skipped { self.raise_message_notice(MessageId::DOCUMENTS_FILTER_PREVIEW_SKIPPED); }
        if refused { self.raise_message_notice(MessageId::DOCUMENTS_FILTER_APPLY_REFUSED); }
        if self.engine.clone_source() != clone_source {
            self.sync_retouch_points();
        }
        for color in self.engine.take_used_colors() {
            if self.state.color_library.record_use(color) {
                changed |= regions::BRUSH;
            }
        }
        self.input_pending = self.engine.has_pending_input();
        if !command_activity.0 && self.canvas_idle() {
            let _ = self.prepare_transform_snapping();
        }
        let modified = self.state.document_file.modified;
        self.refresh_file_state();
        self.files.pending_modified_change |= modified != self.state.document_file.modified;
        if self.files.pending_modified_change && self.canvas_idle() {
            self.files.pending_modified_change = false;
            changed |= regions::DOCUMENT;
        }
        changed |= self.poll_document_close();
        if self.tonal_tools.draft.as_ref().is_some_and(|d| d.revision!=self.engine.document().revision) {self.cancel_tonal();}
        self.advance_refine(now_ns)?;
        changed |= self.advance_frequency_separation(now_ns);
        changed |= self.poll_region_tool()?;
        changed |= self.poll_deferred_edits();
        if std::mem::take(&mut self.operation.changed) {
            changed |= regions::BRUSH;
        }
        let sample_space = self.engine.document().composition().color.space;
        changed |= self.poll_calibration();
        changed |= self.poll_auto_levels();
        changed |= self.poll_targeted_curve();
        if !self.engine.has_pending_document_edits()
            && let Some(color) = self.eyedropper.poll(self.engine.backend_mut(), sample_space)? {
            if self.eyedropper.picking.previous.is_some() {
                self.state.color_picker.preview = Some(color);
                changed |= regions::COLOR_PREVIEW;
            } else if !self.eyedropper.preview_only {
                let before = self.paint_before();
                self.state.colors.set_color(color)?;
                self.record_paint(before, false);
                self.state.brush.color = self.state.colors.preview(self.state.colors.definition());
                self.apply_brush()?;
                changed |= regions::BRUSH;
            }
        }
        if self.eyedropper.calibration.is_none() && self.eyedropper.picking.previous.is_some() && !self.eyedropper.busy()
            && self.eyedropper.sample.is_none() && self.state.color_picker.preview.take().is_some() {
            changed |= regions::COLOR_PREVIEW;
        }
        let points = [self.state.color_picker.sample_point, self.state.color_picker.loupe_point];
        if self.eyedropper.editor && self.eyedropper.picking.published_point != points {
            self.eyedropper.picking.published_point = points;
            changed |= regions::COLOR_PREVIEW;
        }
        if self.eyedropper.calibration.is_none() && self.eyedropper.picking.finishing && !self.eyedropper.busy() {
            if let Some(color) = self.eyedropper.sample {
                let before = self.paint_before();
                if self.eyedropper.editor {
                    self.state.color_picker.picked = Some(color);
                } else if self.selection_masks.target().is_some() {
                    self.mask_color_action(ColorAction::Definition { color })?;
                } else {
                    self.state.colors.set_color(color)?;
                    self.state.brush.color = self.state.colors.preview(self.state.colors.definition());
                    self.apply_brush()?;
                }
                self.record_paint(before, false);
            }
            self.cancel_picker();
            changed |= regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION | regions::COLOR_PREVIEW;
        }
        let unpublished_preview = preview == Some([revision, self.engine.document().revision]) && !self.layer_interaction.changed
            && self.engine.document().working.generation == working_generation && self.path_styles() == self.vector_moves.shown_styles;
        if (self.engine.document().revision != revision || self.layer_interaction.changed) && !unpublished_preview {
            self.layer_interaction.changed = false;
            self.refresh_document();
            changed |= regions::DOCUMENT;
        }
        let settled = self.settle_holds()?.unwrap_or_default();
        changed |= settled.regions;
        changed |= std::mem::take(&mut self.interaction.hold_regions);
        changed |= self.advance_axes(now_ns)?;
        let gestured = self.advance_touch_gestures(now_ns)?;
        changed |= gestured.regions;
        changed |= self.advance_layer_touches(now_ns)?;
        let tonal_changed = std::mem::take(&mut self.tonal_tools.changed)
            | std::mem::take(&mut self.selection_masks.refine_changed);
        if tonal_changed {self.refresh_tools();changed |= regions::DOCUMENT | regions::BRUSH | regions::COMMANDS;}
        changed |= self.poll_histogram(now_ns);
        let analyses_changed = self.poll_effect_analyses(now_ns)?;
        changed |= analyses_changed;
        let (undo_after, redo_after, _) = self.provisional_history_state();
        let commands_changed = commands_pending || changed != 0 || pending_edits != self.engine.has_pending_document_edits()
            || command_activity != (self.canvas_idle(), undo_after, redo_after);
        if commands_changed && self.refresh_commands() {
            changed |= regions::COMMANDS;
        }
        self.frame_commands_pending = false;
        let mut change = merge_change(settled, self.changed(
            changed,
            analyses_changed != 0 || tonal_changed || self.engine.document().working.generation != working_generation
                || matches!(self.frame_demand(), FrameDemand::Animate | FrameDemand::Work),
        ));
        change.presentation_wake |= transition_changed;
        change.cancel_finger = gestured.cancel_finger;
        Ok(change)
    }

    fn sync_previews(&mut self, now_ns: u64, presentation_ns: u64) -> Option<[u64; 2]> {
        let waiting = self.vector_moves.transform_waiting() || self.vector_points.waiting() || self.vector_lines.erase_waiting() || self.effect_preview_waiting();
        if !waiting || (presentation_ns > now_ns && presentation_ns <= self.preview_target) { return None; }
        self.preview_target = presentation_ns;
        let before = self.engine.document().revision;
        self.sync_vector_transform();
        if let Err(error) = self.sync_vector_points().and_then(|()| self.sync_vector_erase()) {
            let _ = self.cancel_layer_gesture();
            self.cancel_vector_erase();
            self.notify(error);
        }
        if let Err(error) = self.apply_latest_effect() { self.notify(error); }
        let after = self.engine.document().revision;
        (before != after).then_some([before, after])
    }
    fn invoke(&mut self, command: CommandId) -> Result<(u32, bool), String> {
        use regions::*;
        if let Some(result) = self.object_command(command) {
            result?;
            return Ok((DOCUMENT | BRUSH | COMMANDS, true));
        }
        if let Some(result) = self.vector_command(command) {
            result?;
            self.refresh_tools();
            return Ok((DOCUMENT | BRUSH | COMMANDS, true));
        }
        if self.objects.placing() && matches!(command, CommandId::ApplyTransform | CommandId::CancelTransform | CommandId::ResetTransform | CommandId::Undo) {
            if command == CommandId::ResetTransform { self.reset_object_session()?; }
            else { self.finish_object_placement(command == CommandId::ApplyTransform)?; }
            return Ok((BRUSH | DOCUMENT | COMMANDS, true));
        }
        match command {
            CommandId::SearchCommands => {
                self.open_command_search()?;
                Ok((COMMAND_SEARCH, false))
            }
            CommandId::QuickMask | CommandId::ReturnToArtwork | CommandId::NewSelectionLayer | CommandId::SaveSelectionLayer | CommandId::Reselect | CommandId::SelectionOutline | CommandId::MaskOverlay | CommandId::MaskOverlayProtected | CommandId::ResetMaskColors | CommandId::SwapMaskColors | CommandId::FillSelectionMask | CommandId::ClearSelectionMask
            | CommandId::LoadSelectionLayer | CommandId::InvertSelectionLayer => {
                self.selection_mask_command(command)?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::SdrRendition if self.state.platform == Platform::Windows => {
                let change = crate::proof_panel::reveal(self)?;
                Ok((change.regions, change.canvas_wake))
            }
            CommandId::SdrRendition => {
                self.request(HostRequestKind::SdrRendition)?;
                Ok((HOST, false))
            }
            CommandId::PreviewSdr => {
                self.state.preview_sdr = !self.state.preview_sdr;
                if self.state.preview_sdr {
                    self.last_proof_mode = Some(ProofMode::Sdr);
                    self.proof_setup_pending = false;
                }
                Ok((COMMANDS, true))
            }
            CommandId::SoftProofSetup => {
                self.request(HostRequestKind::SoftProofSetup)?;
                Ok((HOST, false))
            }
            CommandId::SoftProof => {
                let change = self.toggle_proof().map_err(|reason| reason.proof_message(self.localization()))?;
                let mut regions = change.regions;
                if self.proof_panel_mode() != ProofMode::Off {
                    if self.state.platform == Platform::Windows {
                        regions |= crate::proof_panel::reveal(self)?.regions;
                    } else {
                        self.request(HostRequestKind::SoftProofSetup)?;
                        regions |= HOST;
                    }
                }
                Ok((regions, change.canvas_wake))
            }
            CommandId::GamutWarning => {
                if self.engine.document().output().proof.is_none() { return Err("Choose a proof target first".into()); }
                self.state.gamut_warning = !self.state.gamut_warning;
                Ok((COMMANDS, true))
            }
            CommandId::Waveform => {
                let change = self.reveal_panel(Panel::Waveform)?;
                Ok((change.regions, true))
            }
            CommandId::Histogram => {
                let change = self.reveal_panel(Panel::Histogram)?;
                Ok((change.regions, true))
            }
            CommandId::AssignProfile | CommandId::ConvertColorSpace | CommandId::ChangeBitDepth => {
                let operation = match command {
                    CommandId::AssignProfile => DocumentColorOperation::Assign,
                    CommandId::ConvertColorSpace => DocumentColorOperation::Convert,
                    _ => DocumentColorOperation::Depth,
                };
                self.request_document(DocumentRequest::ChangeColor { operation })?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::RasterizeLayer => {
                let layer = self.engine.document().working.occurrence.ok_or("Select a layer")?;
                self.rasterize_layer(layer, false)?;
                Ok((DOCUMENT | COMMANDS, true))
            }
            CommandId::ConvertToObject => {
                self.convert_to_object()?;
                Ok((DOCUMENT | COMMANDS, true))
            }
            CommandId::RasterizeSource | CommandId::RepairSourceProfile => {
                let id = self.engine.document().working.occurrence.ok_or("Select a layer")?;
                if command == CommandId::RasterizeSource {
                    self.request_source_edit(source_edit::SourceUse::Paint(id), DocumentRequest::RasterizeSource { layer: occurrence_token(id) })?;
                } else {
                    let target = self.active_source_use().ok_or("Select a layer")?;
                    self.request_source_edit(target, DocumentRequest::RepairSourceProfile { layer: target.token() })?;
                }
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::ImportImage => {
                self.request_document(DocumentRequest::Place)?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::PasteImage | CommandId::PasteAsNewImage | CommandId::PasteInPlace | CommandId::PasteAtView | CommandId::PasteAtCursor | CommandId::PasteInto => {
                self.request_paste(match command {
                    CommandId::PasteAsNewImage => PasteMode::NewImage,
                    CommandId::PasteInPlace => PasteMode::InPlace,
                    CommandId::PasteAtView => PasteMode::AtView,
                    CommandId::PasteAtCursor => PasteMode::AtCursor,
                    CommandId::PasteInto => PasteMode::Into,
                    _ => PasteMode::Paste,
                })?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::Copy | CommandId::Cut | CommandId::CopyMerged | CommandId::CopyPixels => {
                self.request_copy(command)?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::DocumentProperties => {
                self.request_document(DocumentRequest::Properties)?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::Fullscreen => {
                self.request(HostRequestKind::SetFullscreen {
                    fullscreen: !self.state.fullscreen,
                })?;
                Ok((HOST, false))
            }
            CommandId::NewDocument | CommandId::OpenDocument => {
                self.request_document_open(command == CommandId::OpenDocument)?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::SaveDocument | CommandId::SaveDocumentAs => {
                self.request_save(command == CommandId::SaveDocumentAs)?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::ExportDocument | CommandId::ExportAgain => {
                let repeat = (command == CommandId::ExportAgain).then(|| self.files.last_export.clone()).flatten();
                self.request_document(DocumentRequest::Export {
                    name: repeat.as_ref().map_or_else(|| self.document_filename("png"), |last| last.location.name.clone()),
                    owner: self.engine.document().owner,
                    epoch: self.state.document_file.epoch,
                    repeat,
                })?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::CloseDocument => {
                self.request_document_close()?;
                Ok((DOCUMENT | HOST, false))
            }
            CommandId::TransformAgain => { self.transform_again()?; Ok((BRUSH | DOCUMENT | COMMANDS, true)) }
            CommandId::TransformSnapping => {
                self.operation.snapping = !self.operation.snapping;
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::ScaleRotate => {
                self.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Transform })?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::TransformSelectionOutline => {
                self.begin_outline_transform()?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::GrowSelection
            | CommandId::ShrinkSelection
            | CommandId::FeatherSelection
            | CommandId::BorderSelection
            | CommandId::SmoothSelection => {
                let kind = RefineKind::of_command(command).expect("refine command");
                self.begin_refine(kind, self.refine_layer())?;
                self.refresh_document();
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::ApplyTransform | CommandId::CancelTransform => {
                let cropping = self.cropping();
                self.finish_transform(command == CommandId::ApplyTransform)?;
                Ok((BRUSH | DOCUMENT | if cropping { CAMERA | COMMANDS } else { 0 }, true))
            }
            CommandId::Crop
            | CommandId::CropRatioFree
            | CommandId::CropRatioOriginal
            | CommandId::CropRatioSquare
            | CommandId::CropRatioFourFive
            | CommandId::CropRatioTwoThree
            | CommandId::CropRatioFiveSeven
            | CommandId::CropRatioSixteenNine
            | CommandId::CropSwapOrientation
            | CommandId::CropOverlayThirds
            | CommandId::CropOverlayGrid
            | CommandId::CropOverlayDiagonal
            | CommandId::CropOverlayGolden
            | CommandId::CropCycleOverlay
            | CommandId::CropStraighten
            | CommandId::CropDeleteCroppedPixels => {
                self.crop_command(command)?;
                Ok((BRUSH | DOCUMENT | COMMANDS, true))
            }
            CommandId::StraightenToGuide => {
                self.straighten_to_guide()?;
                Ok((BRUSH | DOCUMENT | COMMANDS, true))
            }
            CommandId::TransformFlipHorizontal
            | CommandId::TransformFlipVertical
            | CommandId::TransformRotateLeft
            | CommandId::TransformRotateRight
            | CommandId::ResetTransform => {
                self.reorient_transform(command)?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::TransformFree
            | CommandId::TransformDistort
            | CommandId::TransformWarp
            | CommandId::TransformNearest
            | CommandId::TransformBilinear
            | CommandId::TransformBicubic
            | CommandId::TransformLanczos
            | CommandId::WarpGridThree
            | CommandId::WarpGridFour
            | CommandId::WarpGridFive => {
                match transform_choice(command).expect("a transform choice") {
                    TransformChoice::Mode(mode) => self.set_transform_mode(mode)?,
                    TransformChoice::Interpolation(interpolation) => self.set_transform_interpolation(interpolation)?,
                    TransformChoice::Cells(cells) => self.set_warp_cells(cells)?,
                }
                Ok((BRUSH | DOCUMENT | COMMANDS, true))
            }
            CommandId::TransformPerspective => {
                self.toggle_transform_perspective()?;
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::TransformUniform => {
                self.toggle_transform_aspect()?;
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::ColorMixOklab | CommandId::ColorMixLinear | CommandId::ColorMixClassic => {
                let space = tool_settings::color_mixing(command).expect("a color mixing choice");
                self.edit_brush([(tool_settings::COLOR_MIXING, f32::from(space as u8))])?;
                Ok((BRUSH, false))
            }
            CommandId::TaperAuto | CommandId::TaperOff | CommandId::TaperFixed | CommandId::TaperProportional => {
                let mode = tool_settings::taper(command).expect("a taper choice");
                self.edit_brush([(tool_settings::TAPER, f32::from(mode as u8))])?;
                Ok((BRUSH, false))
            }
            CommandId::ScaleOutlineWidths => {
                self.state.settings.keep_outline_widths ^= true;
                Ok((SETTINGS | BRUSH | COMMANDS, false))
            }
            CommandId::EraseTouchedPart | CommandId::EraseWholePaths | CommandId::EraseToIntersection => {
                self.state.settings.vector_eraser = vector_eraser(command).unwrap_or_default();
                Ok((SETTINGS | BRUSH | COMMANDS, false))
            }
            CommandId::WarpSplitVertical | CommandId::WarpSplitHorizontal | CommandId::WarpSplitCross | CommandId::WarpSelectPoints | CommandId::WarpResetGrid => {
                self.warp_command(command)?;
                Ok((DOCUMENT | COMMANDS | BRUSH, true))
            }
            CommandId::PlacementOriginalSize => Err(self.localization().text(MessageId::COMMANDS_ORIGINAL_SIZE_SELECT_IMAGES).to_string()),
            CommandId::Ruler => {
                self.layer_action(LayerAction::Tool {
                    tool: LayerCanvasTool::Ruler {
                        kind: self.rulers.kind,
                    },
                })?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::ShowRulers | CommandId::SnapRulers | CommandId::DeleteRuler => {
                self.ruler_command(command)?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::CloneSourceArm
            | CommandId::CloneAligned
            | CommandId::CloneFlipHorizontal
            | CommandId::CloneFlipVertical
            | CommandId::CloneResetOffset => {
                self.clone_command(command)?;
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::SelectionEditing | CommandId::SelectionReference if self.retouching() => {
                self.clone_command(command)?;
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::Figure => {
                let (shape, paint) = self.layer_interaction.figure;
                self.layer_action(LayerAction::Tool {
                    tool: LayerCanvasTool::Figure { shape, paint },
                })?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::TonalSelect | CommandId::SelectionBrush | CommandId::Select | CommandId::RectangleSelect | CommandId::EllipseSelect | CommandId::PolygonSelect | CommandId::ColorSelect => {
                let kind = match command {
                    CommandId::RectangleSelect => SelectionTool::Rectangle,
                    CommandId::EllipseSelect => SelectionTool::Ellipse,
                    CommandId::PolygonSelect => SelectionTool::Polygon,
                    CommandId::ColorSelect => SelectionTool::Color,
                    CommandId::SelectionBrush => SelectionTool::Brush,
                    CommandId::TonalSelect => SelectionTool::Tonal,
                    _ => self.selection_tools.options.tool,
                };
                self.layer_action(LayerAction::Tool { tool: kind.canvas_tool(self.region_tools.source[0]) })?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::SelectionBrushPressure => {
                self.selection_tools.options.brush.pressure_size = !self.selection_tools.options.brush.pressure_size;
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::CompleteSelection => {
                self.finish_polygon_selection()?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::CancelSelection => {
                self.cancel_layer_gesture()?;
                self.refresh_tools();
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::RemoveSelectionPoint => {
                if !self.remove_vector_path_point()? { self.remove_polygon_point(); }
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::FinishPath => {
                self.finish_vector_path(false)?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::CancelPath => {
                self.cancel_vector_path();
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::MaskSelection => {
                let id = occurrence_token(self.engine.document().working.occurrence.ok_or("Select a layer")?);
                self.layer_action(LayerAction::MaskSelection { id, hide: false })?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::InvertLayerMask
            | CommandId::LayerMaskEnabled
            | CommandId::ApplyLayerMask
            | CommandId::EditLayerMask
            | CommandId::EditLayerContent => {
                let document = self.engine.document();
                let id = occurrence_token(document.working.occurrence.ok_or("Select a layer")?);
                let enabled = document.working.occurrence.and_then(|handle| document.scene().occurrence(handle)).and_then(|l| l.mask.as_ref()).is_some_and(|m| m.enabled);
                self.layer_action(match command {
                    CommandId::InvertLayerMask => LayerAction::InvertMask { id },
                    CommandId::LayerMaskEnabled => LayerAction::EnableMask { id, value: !enabled },
                    CommandId::ApplyLayerMask => LayerAction::ApplyMask { id },
                    _ => LayerAction::Select { id, mask: command == CommandId::EditLayerMask },
                })?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::EncloseFill | CommandId::PaintUnfilled => {
                let source=self.region_tools.source[2];
                self.layer_action(LayerAction::Tool { tool: if command==CommandId::EncloseFill {LayerCanvasTool::EncloseFill {source}}else{LayerCanvasTool::PaintUnfilled {source}} })?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::LassoFill => {
                self.layer_action(LayerAction::Tool { tool: LayerCanvasTool::LassoFill })?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::UseReferenceBelow => {
                self.use_reference_below()?;
                Ok((DOCUMENT | COMMANDS, true))
            }
            CommandId::ClearSelected if self.delete_selected_vector_points()? || self.delete_selected_vector_items()? => Ok((DOCUMENT, true)),
            CommandId::ClearSelected | CommandId::ClearOutside => {
                self.clear_selection(command == CommandId::ClearOutside)?;
                Ok((DOCUMENT, true))
            }
            CommandId::CopySelectionToLayer | CommandId::CutSelectionToLayer => {
                self.selection_to_layer(command == CommandId::CutSelectionToLayer)?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::DiscardPaintEdits => {
                self.discard_paint_edits()?;
                Ok((DOCUMENT | COMMANDS, true))
            }
            CommandId::MergeDown
            | CommandId::MergeGroup
            | CommandId::MergeVisible
            | CommandId::FlattenImage
            | CommandId::StampVisible => {
                self.merge(merges::merge_kind(command).ok_or("Unknown merge")?)?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::BlendPerceptual | CommandId::BlendLinear => {
                self.set_blend_space(blending::blend_space(command).ok_or("Unknown blending")?)?;
                Ok((DOCUMENT | COMMANDS, true))
            }
            CommandId::CanvasSize => {
                self.open_canvas_size()?;
                Ok((DOCUMENT | BRUSH | COMMANDS, false))
            }
            CommandId::ImageSize => {
                self.open_image_size()?;
                Ok((DOCUMENT | BRUSH | COMMANDS, false))
            }
            CommandId::NewDodgeBurnLayer => {
                self.new_dodge_burn_layer()?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::FrequencySeparation => {
                self.open_frequency_separation()?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::RotateImageLeft
            | CommandId::RotateImageRight
            | CommandId::RotateImage180
            | CommandId::FlipImageHorizontal
            | CommandId::FlipImageVertical => {
                self.orient_image(image_geometry::orientation(command).expect("an image orientation"))?;
                Ok((DOCUMENT | BRUSH | COMMANDS | CAMERA, true))
            }
            CommandId::Trim | CommandId::RevealAll | CommandId::CropFitContent => {
                let purpose = match command {
                    CommandId::Trim => image_geometry::ContentUse::Trim,
                    CommandId::RevealAll => image_geometry::ContentUse::RevealAll,
                    _ => image_geometry::ContentUse::FitContent,
                };
                self.request_content_bounds(purpose)?;
                Ok((DOCUMENT | BRUSH | COMMANDS | CAMERA | HOST, true))
            }
            CommandId::CropCanvasToSelection => {
                self.crop_canvas_to_selection()?;
                Ok((DOCUMENT | BRUSH | COMMANDS | CAMERA, true))
            }
            CommandId::SelectionNew | CommandId::SelectionAdd | CommandId::SelectionSubtract | CommandId::SelectionIntersect
            | CommandId::SelectionAntialias | CommandId::SelectionConstrainAngles => {
                self.abandon_region();
                if self.selection_brush_active() {
                    match command {
                        CommandId::SelectionAdd => self.selection_tools.options.brush.subtract = false,
                        CommandId::SelectionSubtract => self.selection_tools.options.brush.subtract = true,
                        _ => return Err("Paint selection supports Add and Subtract".into()),
                    }
                    self.refresh_tools();
                    return Ok((BRUSH | COMMANDS, true));
                }
                let options = &mut self.selection_tools.options;
                match command {
                    CommandId::SelectionNew => options.mode = SelectionMode::New,
                    CommandId::SelectionAdd => options.mode = SelectionMode::Add,
                    CommandId::SelectionSubtract => options.mode = SelectionMode::Subtract,
                    CommandId::SelectionIntersect => options.mode = SelectionMode::Intersect,
                    CommandId::SelectionAntialias => options.antialias = !options.antialias,
                    _ => options.constrain_angles = !options.constrain_angles,
                }
                if self.tonal_active() {self.cancel_tonal();}
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::MoveLeaveCopy => {
                self.operation.leave_copy = !self.operation.leave_copy;
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::SelectionFixedRatio | CommandId::SelectionFixedSize | CommandId::SelectionFromCenter => {
                let options = &mut self.selection_tools.options;
                if command == CommandId::SelectionFromCenter { options.from_center = !options.from_center; }
                else {
                    let value = if command == CommandId::SelectionFixedRatio { SelectionConstraint::Ratio } else { SelectionConstraint::Size };
                    options.constraint = if options.constraint == value { SelectionConstraint::Free } else { value };
                }
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, true))
            }
            CommandId::SelectionVisible | CommandId::SelectionEditing | CommandId::SelectionReference => {
                let source = match command {
                    CommandId::SelectionVisible => RegionSource::Visible,
                    CommandId::SelectionEditing => RegionSource::Editing,
                    _ => RegionSource::Reference,
                };
                let tool = match self.layer_interaction.tool {
                    LayerCanvasTool::EncloseFill { .. } => LayerCanvasTool::EncloseFill { source },
                    LayerCanvasTool::PaintUnfilled {..} => LayerCanvasTool::PaintUnfilled {source},
                    LayerCanvasTool::Region { fill, .. } => LayerCanvasTool::Region { fill, source },
                    tool => tool.selection_tool().ok_or("Choose a region tool first")?.canvas_tool(source),
                };
                self.layer_action(LayerAction::Tool { tool })?;
                if source == RegionSource::Reference && self.engine.document().scene().references().is_empty() { self.notify_missing_reference(); }
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::CloseGapsAuto | CommandId::CloseGapsOff | CommandId::EdgesLineMiddle | CommandId::EdgesExact | CommandId::EdgesGrowShrink => {
                self.abandon_region();
                match command {
                    CommandId::CloseGapsAuto | CommandId::CloseGapsOff => {self.region_tools.refinement.close_gaps=command==CommandId::CloseGapsAuto;self.region_tools.gap_reach=None;},
                    CommandId::EdgesLineMiddle => self.region_tools.refinement.edges = layer_render::RegionEdges::LineMiddle,
                    CommandId::EdgesExact => self.region_tools.refinement.edges = layer_render::RegionEdges::Exact,
                    _ => self.region_tools.refinement.edges = layer_render::RegionEdges::GrowShrink(0),
                }
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::FillAreasTransparent | CommandId::FillAreasTransparentOrWhite | CommandId::FillAreasAnyColour => {
                self.cancel_layer_gesture()?;
                self.region_tools.fill_areas=match command {CommandId::FillAreasTransparent=>FillAreas::Transparent,CommandId::FillAreasTransparentOrWhite=>FillAreas::TransparentOrWhite,_=>FillAreas::AnyColour};
                self.abandon_region();self.refresh_tools();
                Ok((BRUSH | COMMANDS,false))
            }
            CommandId::StopAtColors => {
                self.region_tools.stop_at_colors = !self.region_tools.stop_at_colors;
                self.abandon_region(); self.refresh_tools();
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::FillConnected | CommandId::FillEverywhere | CommandId::SmoothRegionEdges => {
                if command == CommandId::SmoothRegionEdges {
                    self.region_tools.refinement.smooth_edges = !self.region_tools.refinement.smooth_edges;
                } else {
                    self.region_tools.scope = if command == CommandId::FillConnected { FillScope::Connected } else { FillScope::Everywhere };
                }
                self.abandon_region();
                self.refresh_tools();
                Ok((BRUSH | COMMANDS, false))
            }
            CommandId::AutoSelect | CommandId::Fill => {
                let fill = command == CommandId::Fill;
                self.layer_action(LayerAction::Tool {
                    tool: LayerCanvasTool::Region {
                        fill,
                        source: self.region_tools.source[usize::from(fill)],
                    },
                })?;
                Ok((DOCUMENT | BRUSH | COMMANDS, true))
            }
            CommandId::Gradient => {
                self.layer_action(LayerAction::Tool {tool:LayerCanvasTool::Gradient {shape:self.layer_interaction.gradient.shape}})?;
                Ok((BRUSH | DOCUMENT, false))
            }
            CommandId::Eyedropper => {
                if self.eyedropper.picking.previous.is_some() { self.cancel_picker(); }
                else { self.start_picker()?; }
                Ok((BRUSH | COMMANDS | CUSTOMIZATION | COLOR_PREVIEW, true))
            }
            CommandId::CenterZoomClicks => {
                self.state.settings.zoom_tool.center_clicked_point ^= true;
                Ok((SETTINGS | BRUSH | COMMANDS, false))
            }
            CommandId::Hand | CommandId::Zoom | CommandId::RotateView => {
                let tool = match command { CommandId::Zoom => LayerCanvasTool::Zoom, CommandId::RotateView => LayerCanvasTool::RotateView, _ => LayerCanvasTool::Hand };
                self.layer_action(LayerAction::Tool { tool })?;
                Ok((BRUSH | DOCUMENT, false))
            }
            CommandId::Lasso | CommandId::Move | CommandId::EditPoints => {
                self.layer_action(LayerAction::Tool {
                    tool: match command {
                        CommandId::Lasso => LayerCanvasTool::Select,
                        CommandId::EditPoints => LayerCanvasTool::EditPoints,
                        _ => LayerCanvasTool::Move,
                    },
                })?;
                Ok((BRUSH | DOCUMENT, true))
            }
            CommandId::Sculpt => {
                self.select_brush(self.tools.sculpt())?;
                Ok((BRUSH, false))
            }
            CommandId::DrawingBrush => {
                self.select_brush(self.tools.drawing())?;
                Ok((BRUSH, false))
            }
            CommandId::Pen
            | CommandId::Pencil
            | CommandId::Brush
            | CommandId::Eraser
            | CommandId::Airbrush
            | CommandId::Blend
            | CommandId::Liquify
            | CommandId::Clone
            | CommandId::Heal
            | CommandId::SpotHeal => {
                self.select_brush(self.tools.tool(command.paint_tool().unwrap()))?;
                Ok((BRUSH, false))
            }
            CommandId::LiquifyReset | CommandId::LiquifyAdjust => {
                self.liquify_action(command == CommandId::LiquifyReset)?;
                Ok((BRUSH | DOCUMENT | COMMANDS, true))
            }
            CommandId::Undo | CommandId::Redo => {
                let redo = command == CommandId::Redo;
                if !redo && self.remove_vector_path_point()? { return Ok((BRUSH | DOCUMENT | COMMANDS, true)); }
                if self.operation.active() || self.applying_mode() {
                    if redo {
                        return Err(self.operation_refusal().to_string());
                    }
                    self.finish_transform(false)?;
                    return Ok((BRUSH | DOCUMENT | COMMANDS, true));
                }
                if self.engine.history_color(redo) != self.engine.document().composition().color {
                    self.request_document(DocumentRequest::ColorHistory { redo })?;
                    return Ok((DOCUMENT | HOST, false));
                }
                self.canvas_bar.history_step();
                let origin = self.engine.history_view_origin_shift(redo);
                if redo { self.engine.redo() } else { self.engine.undo() }.map_err(|cause| match cause {
                    layer_core::DocumentError::RendererStopped => self.wet_capture_failure(layer_engine::WetCaptureError::RendererStopped),
                    cause => error(cause),
                })?;
                if let Some(origin) = origin {
                    self.follow_canvas_origin(origin);
                    return Ok((CAMERA, true));
                }
                Ok((0, true))
            }
            CommandId::SelectAll => {
                if !self.selection_masks.quick() { self.return_to_artwork()?; }
                let doc = self.engine.document();
                let [w, h] = [doc.composition().size[0] as f32, doc.composition().size[1] as f32];
                let selection = layer_core::Selection::polygon(
                    [[0., 0.], [w, 0.], [w, h], [0., h]]
                        .map(|[x, y]| layer_core::Point { x, y })
                        .to_vec(),
                )
                .map_err(error)?;
                let mut working = self.engine.document().working.clone();
                working.selection = Some(selection);
                self.layer_edit(layer_core::Edit::Working(working))?;
                Ok((DOCUMENT, true))
            }
            CommandId::FlatAllAreas => {
                self.flat_all_areas()?;Ok((COMMANDS,false))
            }
            CommandId::ClearLayer
            | CommandId::FillSelection
            | CommandId::Deselect
            | CommandId::InvertSelection => {
                self.layer_action(match command {
                    CommandId::ClearLayer => LayerAction::Clear {
                        id: occurrence_token(self.engine.document().working.occurrence.ok_or("Select a layer")?),
                    },
                    CommandId::FillSelection => LayerAction::FillSelection,
                    CommandId::Deselect => LayerAction::Deselect,
                    _ => LayerAction::InvertSelection,
                })?;
                Ok((DOCUMENT, true))
            }
            CommandId::AddLayer => {
                self.layer_action(LayerAction::New {
                    group: false,
                    clipped: false,
                })?;
                Ok((0, true))
            }
            CommandId::NewVectorLayer => {
                self.layer_action(LayerAction::NewVector)?;
                Ok((0, true))
            }
            CommandId::DeleteLayer => {
                self.layer_action(LayerAction::DeleteSelected)?;
                Ok((0, true))
            }
            CommandId::RaiseLayer | CommandId::LowerLayer => {
                self.layer_edit(self.layer_step_edit(command == CommandId::RaiseLayer).map_err(error)?)?;
                Ok((0, true))
            }
            CommandId::JoinPaths | CommandId::ClosePath | CommandId::SplitPath | CommandId::ReversePath | CommandId::MakeCompoundPath | CommandId::ReleaseCompoundPath => {
                Err(self.localization().text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER).to_string())
            }
            CommandId::BringToFront | CommandId::BringForward | CommandId::SendBackward | CommandId::SendToBack => {
                use layer_core::authored::vector::Arrange;
                self.arrange_vector_items(match command { CommandId::BringToFront => Arrange::Front, CommandId::BringForward => Arrange::Forward, CommandId::SendBackward => Arrange::Backward, _ => Arrange::Back })?;
                Ok((0, true))
            }
            CommandId::FitCanvas | CommandId::FitWidth | CommandId::FillView | CommandId::ZoomSelection
            | CommandId::ActualPixels | CommandId::ZoomIn | CommandId::ZoomOut
            | CommandId::RotateLeft | CommandId::RotateRight | CommandId::ResetRotation | CommandId::ResetView
            | CommandId::FlipHorizontal | CommandId::FlipVertical | CommandId::PreviousView
            | CommandId::SaveView | CommandId::RestoreView => {
                self.navigate_command(command)?;
                Ok((CAMERA, true))
            }
            CommandId::PenTilt => {
                if let Some(session) = self.brush_settings.as_mut() { session.focused = false; }
                self.open_tilt_calibration();
                Ok((SETTINGS|PRESSURE_CALIBRATION|TILT_CALIBRATION,false))
            }
            CommandId::PenPressure => {
                if let Some(session) = self.brush_settings.as_mut() { session.focused = false; }
                if self.tilt_calibration.editor.source().is_some() {self.tilt_action(TiltCalibrationAction::Panel{action:PressureCalibrationAction::Cancel});}
                self.state.settings_open = false;
                self.state.preferences = PreferencesState::default();
                self.pressure_calibration.open(&self.state.settings.pressure_curve);
                self.refresh_pressure_calibration();
                Ok((SETTINGS | PRESSURE_CALIBRATION | TILT_CALIBRATION, false))
            }
            CommandId::OneFingerDrag => {
                let change = self.dispatch(UiAction::Preferences { action: PreferenceAction::Reveal { id: PreferenceId::FingerDrawing } })?;
                Ok((change.regions, change.canvas_wake))
            }
            CommandId::EditBrush => {
                let action = if self.brush_settings.is_some() {
                    crate::BrushSettingsAction::Close
                } else {
                    crate::BrushSettingsAction::Open
                };
                let change = self.brush_settings_action(action)?;
                Ok((change.regions, false))
            }
            CommandId::ResetBrush => {
                let change = self.brush_settings_action(crate::BrushSettingsAction::ResetAll)?;
                Ok((change.regions, false))
            }
            CommandId::Settings | CommandId::KeyboardShortcuts | CommandId::About => {
                let canceled = self
                    .state
                    .customization
                    .cancel_header(&mut self.state.workspace.layout);
                self.state.customization = CustomizationState::default();
                self.open_settings(match command {
                    CommandId::KeyboardShortcuts => Some(SettingsPage::Shortcuts),
                    CommandId::About => Some(SettingsPage::About),
                    _ => None,
                });
                Ok((
                    SETTINGS | CUSTOMIZATION | if canceled { LAYOUT } else { 0 },
                    false,
                ))
            }
            CommandId::NextDrawing | CommandId::PreviousDrawing => {
                self.request(HostRequestKind::AdjacentDrawing { forward: command == CommandId::NextDrawing })?;
                Ok((0, false))
            }
            CommandId::NewWindow => {
                self.request(HostRequestKind::NewWindow)?;
                Ok((HOST, false))
            }
            CommandId::Drawings => {
                self.request(HostRequestKind::Drawings)?;
                Ok((HOST, false))
            }
            CommandId::ShowCanvasActionBar => {
                self.state.workspace.layout.canvas_bar ^= true;
                Ok((LAYOUT | COMMANDS, false))
            }
            CommandId::Website | CommandId::SourceCode => {
                self.request(HostRequestKind::OpenLink {
                    link: if command == CommandId::Website {
                        ApplicationLink::Website
                    } else {
                        ApplicationLink::SourceCode
                    },
                })?;
                Ok((HOST, false))
            }
            CommandId::ToggleTheme => {
                self.state.settings.theme = Some(if self.state.theme == Theme::Dark {
                    Theme::Light
                } else {
                    Theme::Dark
                });
                Ok((SETTINGS, false))
            }
            CommandId::PutBackBubbles => {
                let change = self.bubble_action(BubbleAction::PutBackAll)?;
                Ok((change.regions, false))
            }
            CommandId::ResetLayout => {
                if self.managed_workspace.is_some() {
                    self.require_workspace_idle()?;
                    self.request(HostRequestKind::Workspace {
                        command: WorkspaceCommand::ResetLayout,
                    })?;
                    return Ok((HOST, false));
                }
                self.state
                    .workspace
                    .layout
                    .reset_docking(self.state.platform)?;
                let mut changed = LAYOUT;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.frame.bounds = None;
                    self.refresh_brush_settings();
                    changed |= BRUSH;
                }
                Ok((changed, false))
            }
            CommandId::UndoWorkspace | CommandId::RedoWorkspace => {
                let header_editing = self.state.customization.header_editing;
                let waiting = self.workspace_history.read().cloned();
                if command == CommandId::UndoWorkspace {
                    self.workspace_history.undo(&mut self.state.workspace);
                } else {
                    self.workspace_history.redo(&mut self.state.workspace);
                }
                if self.managed_workspace.is_some()
                    && self.workspace_history.read().is_some_and(|read| Some(read) != waiting.as_ref())
                {
                    self.request(HostRequestKind::Workspace { command: WorkspaceCommand::ReadLayout })?;
                }
                self.divider_drag = None;
                self.state.customization = CustomizationState {
                    header_editing,
                    ..Default::default()
                };
                self.floating_resize = None;
                self.floating_auto_fit.clear();
                self.workspace_drag = None;
                self.workspace_tab_drag = None;
                self.interaction.keep_chrome_until_contact = self.state.workspace.zen_mode;
                let mut changed = LAYOUT | CUSTOMIZATION;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.frame.bounds = None;
                    self.refresh_brush_settings();
                    changed |= BRUSH;
                }
                Ok((changed, false))
            }
            CommandId::CustomizeWorkspaceUi => {
                self.state
                    .customization
                    .begin_header(&self.state.workspace.layout);
                self.state.workspace.zen_mode = false;
                Ok((LAYOUT | CUSTOMIZATION, false))
            }
            CommandId::NewToolbar | CommandId::ManageToolbars => {
                if self.managed_workspace.is_some() {
                    self.request(HostRequestKind::Workspace {
                        command: if command == CommandId::NewToolbar {
                            WorkspaceCommand::NewToolbar { group: None }
                        } else {
                            WorkspaceCommand::ManageToolbars
                        },
                    })?;
                    return Ok((HOST, false));
                }
                let changed = self.state.customization.edit_localized(
                    &mut self.state.workspace.layout,
                    if command == CommandId::ManageToolbars {
                        CustomizationAction::ManageToolbars
                    } else {
                        CustomizationAction::NewToolbar { group: None }
                    },
                    self.state.platform,
                    self.logical_viewport
                        .or(self.interaction.viewport)
                        .unwrap_or(self.state.camera.viewport.map(|v| v as f32)),
                &self.state.localization,
                )?;
                Ok((changed, false))
            }
            CommandId::ZenMode => {
                self.state.workspace.zen_mode = !self.state.workspace.zen_mode;
                if self.state.workspace.zen_mode {
                    self.state.customization.drawer = None;
                    self.state.customization.column_drawers.clear();
                }
                self.interaction.hidden = self.state.workspace.zen_mode;
                self.interaction.keep_chrome_until_contact = false;
                Ok((LAYOUT | CUSTOMIZATION, false))
            }
        }
    }

    /// Retry the current preferences through the ordinary host request path.
    /// Native close recovery can call this without changing a preference value.
    pub fn retry_settings_save(&mut self) -> Result<(), String> {
        self.request(HostRequestKind::SaveSettings {
            settings: Box::new(self.state.settings.clone()),
        })?;
        self.changed(crate::regions::HOST, false);
        Ok(())
    }

    fn reserve_request_id(&mut self) -> Result<u32, String> {
        let id = self.next_request;
        self.next_request = id.checked_add(1).ok_or("Host request IDs exhausted")?;
        Ok(id)
    }
    fn queue_host_request(&mut self, id: u32, kind: HostRequestKind) {
        self.state.requests.push(HostRequest { id, kind });
        self.host_requests_changed = true;
    }
    fn gradient_color_target(&self, target: &crate::GradientColorTarget) -> Option<layer_core::color::RgbColor> {
        if self.state.document_file.epoch != target.document_epoch { return None; }
        let control = match &target.destination {
            GradientDestination::Tool { .. } => self.state.tool_extra.iter().find_map(|option| match option {
                ToolOption::Gradient(control) if control.gradient.as_ref().is_some_and(|c| c.destination == target.destination) => Some(control.as_ref()),
                _ => None,
            }),
            GradientDestination::Effect { layer, key, .. } => {
                let view = &self.state.layer_properties;
                if view.layer != Some(*layer) || !view.enabled { return None; }
                view.controls.iter().find(|c| c.key == *key)
            }
        }?;
        let controls = control.gradient.as_ref()?;
        if control.disabled || controls.destination != target.destination || controls.selected != target.index { return None; }
        let layer_core::EffectValue::Gradient(gradient) = &control.value else { return None };
        if *gradient != target.original { return None; }
        gradient.stops.get(target.index).map(|stop| stop.color)
    }

    fn property_color_target(&self, target: &crate::PropertyColorTarget) -> Option<(layer_core::color::RgbColor, bool)> {
        let view = &self.state.layer_properties;
        if self.state.document_file.epoch != target.document_epoch || view.epoch != target.property_epoch
            || view.layer != Some(target.layer) || !view.enabled { return None; }
        let control = view.controls.iter().find(|c| c.key == target.key && !c.disabled)?;
        match (&control.kind, &control.value) {
            (crate::PropertyKind::Color { opaque }, layer_core::EffectValue::Color(color)) => Some((*color, *opaque)),
            _ => None,
        }
    }
    fn request(&mut self, kind: HostRequestKind) -> Result<(), String> {
        let id = self.reserve_request_id()?;
        self.queue_host_request(id, kind);
        Ok(())
    }
    fn open_settings(&mut self, page: Option<SettingsPage>) {
        self.state.settings_open = true;
        self.state.preferences.edit(
            &mut self.state.settings,
            PreferenceAction::Page { page: page.unwrap_or(SettingsPage::Appearance) },
            self.state.platform,
            &self.state.localization,
        );
        self.state.preferences.page_requested = page.is_some();
    }
    fn apply_settings(&mut self, settings: Settings) -> Result<(), String> {
        self.engine
            .set_instant_feedback(
                settings.feedback_config_for(self.state.platform, self.platform_prediction_available()),
            )
            .map_err(error)?;
        if self.pressure_calibration.source().is_none() && self.state.settings.pressure_curve != settings.pressure_curve {
            self.engine.set_pressure_curve(settings.pressure_curve.clone().into());
        }
        let mask_mode_changed = self.state.settings.selection_painting != settings.selection_painting;
        let bindings_changed = self.state.settings.shortcuts != settings.shortcuts || self.state.settings.keymap != settings.keymap;
        if self.state.settings.snap_rotation != settings.snap_rotation
            || self.state.settings.rotate_with_two_fingers != settings.rotate_with_two_fingers
        {
            self.navigation.rotation_snap.reset();
            self.touch.reset_rotation();
        }
        self.state.settings = settings;
        self.sync_tilt_curves();
        self.refresh_tilt_calibration();
        if mask_mode_changed { self.refresh_document(); }
        self.refresh_shortcuts(bindings_changed);
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn reconfigure_active_brush(&mut self) -> Result<(), String> {
        let id = self.state.brush.preset;
        let mut brush = self.tools.brush_in(id, self.engine.document().composition().color.space)?;
        self.prepare_brush_tips(&mut brush)?;
        brush.diameter = self.state.brush.diameter;
        brush.opacity = self.state.brush.opacity;
        let tool = stroke_paint(
            self.state.brush.tool,
            &self.state.colors,
            self.engine.document().composition().color.space,
            &mut brush,
        )?;
        self.engine.set_brush(brush).map_err(error)?;
        self.engine.set_paint_color(self.state.colors.definition());
        self.engine.set_tool(tool);
        self.refresh_tools();
        Ok(())
    }

    fn select_brush(&mut self, id: u32) -> Result<(), String> {
        let mut brush = self.tools.brush_in(id, self.engine.document().composition().color.space)?;
        self.prepare_brush_tips(&mut brush)?;
        self.cancel_layer_gesture()?;
        self.engine.set_brush(brush.clone()).map_err(error)?;
        self.layer_interaction.tool = LayerCanvasTool::Paint;
        self.state.layer_tools.tool = LayerCanvasTool::Paint;
        self.state.brush.preset = id;
        self.state.brush.base = self.tools.base_id(id);
        self.state.brush.tool = tools::tool(self.state.brush.base);
        self.state.brush.diameter = brush.diameter;
        self.state.brush.opacity = brush.opacity;
        self.dismiss_other_brush_refusal(id);
        self.apply_brush()?;
        self.remember_vector_pen(id);
        Ok(())
    }

    fn bound_brush_settings(&self) -> Vec<ToolSetting> {
        if self.layer_interaction.tool != LayerCanvasTool::Paint || self.cropping() || self.operation.active() { return Vec::new(); }
        tool_settings::applicable(self.state.brush.base, self.engine.configured_brush(), &self.state.localization)
            .into_iter().filter(|setting| self.paint_setting_applies(setting.id)).collect()
    }

    fn bound_brush_setting(&self, id: &str) -> Option<ToolSetting> {
        tool_settings::shown(&self.bound_brush_settings(), id).cloned()
    }

    fn toolbar_binding_allowed(&self, action: &UiAction) -> bool {
        match action {
            UiAction::SetToolSetting { id, .. } | UiAction::ResetToolSetting { id } | UiAction::ToolSettingContact { id, .. }
                | UiAction::StepToolSetting { id, .. } => self.bound_brush_setting(id).is_some(),
            UiAction::Invoke { command } => tool_settings::color_mixing(*command).is_some() && self.layer_interaction.tool == LayerCanvasTool::Paint
                && tool_settings::color_mixing_available(self.engine.configured_brush()),
            _ => false,
        }
    }

    fn edit_brush<'a>(&mut self, edits: impl IntoIterator<Item = (&'a str, f32)>) -> Result<(), String> {
        let preset = self.state.brush.preset;
        let space = self.engine.document().composition().color.space;
        for (id, value) in edits {
            let id = tool_settings::stored(id, self.engine.configured_brush()).to_owned();
            tool_settings::edit(self.engine.configured_brush(), &id, value, &self.state.localization)?;
            self.tools.set_override(preset, &id, value, &self.state.localization)?;
            let mut brush = self.tools.brush_in(preset, space)?;
            self.prepare_brush_tips(&mut brush)?;
            self.state.brush.diameter = brush.diameter;
            self.state.brush.opacity = brush.opacity;
            self.engine.set_brush(brush).map_err(error)?;
        }
        if let Some(session) = self.brush_settings.as_mut() {
            session.undo_focus = true;
        }
        self.apply_brush()
    }

    fn apply_brush(&mut self) -> Result<(), String> {
        self.cursor.hover.reset();
        let state = &self.state.brush;
        let mut brush = self.engine.configured_brush().clone();
        brush.diameter = state.diameter;
        brush.opacity = state.opacity;
        let tool = stroke_paint(state.tool, &self.state.colors, self.engine.document().composition().color.space, &mut brush)?;
        self.engine.set_brush(brush).map_err(error)?;
        self.engine.set_paint_color(self.state.colors.definition());
        self.engine.set_tool(tool);
        if !self.temporary_tool() { self.tools.remember(self.state.brush.preset); }
        self.refresh_tools();
        Ok(())
    }

    fn refresh_tool_set(&mut self) -> bool {
        let mut view = self.current_tool_set();
        if self.layer_interaction.tool.picks_color() {
            view.groups.clear();
            view.subtools = [
                (MessageId::TOOL_COLOR_PICKER, "color-picker", ColorPickerStyle::Glass),
                (MessageId::COMMAND_EYEDROPPER, "eyedropper", ColorPickerStyle::Eyedropper),
            ].into_iter().map(|(label, icon, style)| ToolSetItem { enabled: true, disabled_reason: None,
                label: self.state.localization.text(label), icon, selected: self.state.color_picker.style == style,
                action: UiAction::ColorPicker { action: ColorPickerAction::Style { style } }, tap_action: None, preview: None, changed: false,
            }).collect();
        }
        view.edit = (self.brush_editable()
            && view.subtools.iter().any(|item| matches!(item.action, UiAction::SelectBrush { .. })))
            .then_some(UiAction::Invoke { command: CommandId::EditBrush });
        if let Some(edit) = view.edit.clone() {
            for item in &mut view.subtools {
                if item.selected && matches!(item.action, UiAction::SelectBrush { .. }) {
                    item.tap_action = Some(edit.clone());
                }
            }
        }
        let sets = |group| ToolSetView { edit: None,
            groups: self.group_choices(group, None).into_iter().map(|(_, item)| item).collect(),
            subtools: Vec::new(),
        };
        let panels = ToolPanels {
            brush_sets: sets(ToolControlGroup::Drawing),
            sculpt_sets: sets(ToolControlGroup::Sculpt),
            tools: ToolSetView { edit: None, groups: Vec::new(), subtools: view.subtools.clone() },
        };
        let changed = self.state.tool_set != view || self.state.tool_panels != panels;
        self.state.tool_set = view;
        self.state.tool_panels = panels;
        changed
    }

    fn smoothing_available(&self) -> bool {
        self.brush_editable() && self.selection_masks.target().is_none()
            && !matches!(self.engine.document().working.target, Some(SourceTarget::Coverage(_)))
    }

    fn paint_setting_applies(&self, id: &str) -> bool {
        (id != "smoothing_strength" || self.smoothing_available())
            && (self.state.brush.tool != Tool::Eraser || !tool_settings::is_color_setting(id))
            && self.applies_to_paths(id)
    }

    fn refresh_tools(&mut self) {
        self.selection_tools.options.tonal.adapt_to_document(self.engine.document().composition().color.depth.is_float());
        self.state.tool_actions = if self.content_bounds.baking() {
            vec![ToolSettingAction { command: CommandId::CancelTransform, checkable: false }]
        } else if self.cropping() {
            self.crop_actions()
        } else if self.operation.active() {
            [
                CommandId::TransformFree,
                CommandId::TransformDistort,
                CommandId::TransformWarp,
                CommandId::TransformUniform,
                CommandId::PlacementOriginalSize,
                CommandId::TransformSnapping,
                CommandId::TransformPerspective,
                CommandId::WarpSplitVertical,
                CommandId::WarpSplitHorizontal,
                CommandId::WarpSplitCross,
                CommandId::WarpSelectPoints,
                CommandId::WarpResetGrid,
                CommandId::WarpGridThree,
                CommandId::WarpGridFour,
                CommandId::WarpGridFive,
                CommandId::TransformFlipHorizontal,
                CommandId::TransformFlipVertical,
                CommandId::TransformRotateLeft,
                CommandId::TransformRotateRight,
                CommandId::TransformNearest,
                CommandId::TransformBilinear,
                CommandId::TransformBicubic,
                CommandId::TransformLanczos,
                CommandId::ApplyTransform,
                CommandId::CancelTransform,
            ]
            .into_iter()
            .filter(|c| match (c, transform_choice(*c)) {
                (_, Some(TransformChoice::Interpolation(_))) => !self.operation.outline(),
                (_, Some(TransformChoice::Cells(_))) => self.warp_cells().is_some(),
                (CommandId::WarpSplitVertical | CommandId::WarpSplitHorizontal | CommandId::WarpSplitCross | CommandId::WarpSelectPoints | CommandId::WarpResetGrid, _) => self.warp_cells().is_some(),
                (CommandId::PlacementOriginalSize, _) => false,
                (CommandId::TransformFree | CommandId::TransformDistort | CommandId::TransformWarp, _) => !self.operation.outline(),
                (CommandId::TransformUniform, _) => {
                    self.transform_mode().is_some_and(|(mode, _)| mode == operation::TransformMode::Free)
                }
                (CommandId::TransformPerspective, _) => {
                    self.transform_mode().is_some_and(|(mode, _)| mode == operation::TransformMode::Distort)
                }
                _ => true,
            })
            .map(|command| ToolSettingAction {
                command,
                checkable: command.is_toggle(),
            })
            .collect()
        } else if self.retouching() {
            self.clone_actions()
        } else {
            let tool = self.layer_interaction.tool;
            let moving = tool == LayerCanvasTool::Move;
            let guides = matches!(tool, LayerCanvasTool::Ruler { .. }) || (moving && self.selected_ruler().is_some());
            let mixing = tool == LayerCanvasTool::Paint && tool_settings::color_mixing_visible(self.engine.configured_brush());
            let editing_points = tool == LayerCanvasTool::EditPoints && self.selected_vector_items().is_some();
            let arranging = moving && self.selected_vector_items().is_some();
            let turning = arranging.then_some([CommandId::TransformFlipHorizontal, CommandId::TransformFlipVertical, CommandId::TransformRotateLeft, CommandId::TransformRotateRight]);
            moving
                .then_some(CommandId::MoveLeaveCopy)
                .into_iter()
                .chain(moving.then_some(CommandId::TransformSnapping))
                .chain(guides.then_some([CommandId::ShowRulers, CommandId::SnapRulers, CommandId::DeleteRuler]).into_iter().flatten())
                .chain(mixing.then_some(tool_settings::COLOR_MIXING_COMMANDS).into_iter().flatten())
                .chain(arranging.then_some([CommandId::BringToFront, CommandId::BringForward, CommandId::SendBackward, CommandId::SendToBack]).into_iter().flatten())
                .chain(turning.into_iter().flatten())
                .chain(arranging.then_some(CommandId::ScaleOutlineWidths))
                .chain(editing_points.then_some([CommandId::SplitPath, CommandId::JoinPaths, CommandId::ClosePath, CommandId::ReversePath]).into_iter().flatten())
                .map(|command| ToolSettingAction {
                    command,
                    checkable: command.is_toggle(),
                })
                .collect()
        };
        self.sync_retouch();
        self.prepare_region_tools();
        if self.layer_interaction.tool.region().is_some_and(|(fill, _, _)| fill) {
            self.state.tool_actions.push(ToolSettingAction { command: CommandId::SmoothRegionEdges, checkable: true });
            if matches!(self.layer_interaction.tool, LayerCanvasTool::Region { fill: true, .. }) {
                self.state.tool_actions.extend([CommandId::FillConnected, CommandId::FillEverywhere].map(|command| ToolSettingAction { command, checkable: true }));
            }
        }
        if let Some(tool) = self.layer_interaction.tool.selection_tool() {
            let commands: &[CommandId] = if tool==SelectionTool::Tonal { &[]
            } else if tool.geometric() {
                &[CommandId::SelectionFixedRatio, CommandId::SelectionFixedSize, CommandId::SelectionFromCenter]
            } else if tool == SelectionTool::Polygon {
                &[CommandId::SelectionConstrainAngles, CommandId::RemoveSelectionPoint, CommandId::CompleteSelection, CommandId::CancelSelection]
            } else { &[] };
            self.state.tool_actions = if tool == SelectionTool::Brush {
                [CommandId::SelectionAdd, CommandId::SelectionSubtract, CommandId::SelectionBrushPressure].into_iter()
                    .map(|command| ToolSettingAction { command, checkable: true }).collect()
            } else { [CommandId::SelectionNew, CommandId::SelectionAdd, CommandId::SelectionSubtract,
                CommandId::SelectionIntersect, CommandId::SelectionAntialias].into_iter().chain(commands.iter().copied())
                .filter(|c|tool!=SelectionTool::Tonal || *c!=CommandId::SelectionAntialias)
                .map(|command| ToolSettingAction { command, checkable: command.is_toggle() }).collect() };
        }

        if self.layer_interaction.tool == LayerCanvasTool::Zoom {
            self.state.tool_actions = vec![ToolSettingAction {command:CommandId::CenterZoomClicks, checkable:true}];
        }
        self.state.color_picker.layer = self.eyedropper.layer;
        self.eyedropper.editor &= self.eyedropper.picking.previous.is_some();
        self.state.color_picker.editor = self.eyedropper.editor;
        self.state.color_picker.calibrating = self.eyedropper.calibration.is_some() || self.targeted_curve.is_some();
        self.state.color_picker.sample_width = if self.targeted_curve.is_some() {5} else {self.eyedropper.calibration.as_ref().map_or(self.eyedropper.area.width(), |calibration| calibration.width)};
        self.state.color_picker.sample_sizes = if self.targeted_curve.is_some() {&[5]} else {&COLOR_SAMPLE_WIDTHS};
        self.state.color_picker.can_sample_layer = self.picker_layer_available();
        self.refresh_tool_set();
        self.state.tool_settings = if self.cropping() {
            self.crop_controls()
        } else if self.operation.active() {
            self.transform_controls()
        } else if self.layer_interaction.tool == LayerCanvasTool::Paint {
            let defaults = self.tools.type_defaults_in(self.state.brush.preset, self.engine.document().composition().color.space).ok();
            let brush = self.engine.configured_brush();
            tool_settings::controls(self.state.brush.base, brush, &self.state.localization)
                .into_iter()
                .filter(|control| (defaults.is_some() || !tool_settings::editor_only(control.id)) && self.paint_setting_applies(control.id))
                .map(|control| match &defaults { Some(defaults) => control.with_details(brush, defaults, &self.state.localization), None => control })
                .collect()
        } else if let LayerCanvasTool::Figure { shape, paint } = self.layer_interaction.tool {
            tool_settings::controls(self.state.brush.base, self.engine.configured_brush(), &self.state.localization)
                .into_iter()
                .filter(|c| c.id == "opacity" || (c.id == "size" && paint != FigurePaint::Fill))
                .map(|mut c| {
                    if c.id == "size" {
                        c.label_id = MessageId::TOOL_CONTROL_LINE_WIDTH;
                        c.label = self.state.localization.text(c.label_id);
                    }
                    c.ungrouped()
                })
                .chain(self.figure_options.controls(shape, &self.state.localization))
                .collect()
        } else if let LayerCanvasTool::Selection { kind } = self.layer_interaction.tool {
            if kind == SelectionTool::Tonal {self.selection_tools.options.tonal.controls(&self.state.localization)}
            else if kind == SelectionTool::Brush { self.selection_tools.options.brush.controls(&self.state.localization) }
            else if kind.geometric() { self.selection_tools.options.controls(&self.state.localization) } else { Vec::new() }
        } else if let Some((fill, _, _)) = self.layer_interaction.tool.region() {
            let mut controls = self.region_tools.controls(&self.state.localization);
            controls.retain(|c|c.id!="unfilled_size" || matches!(self.layer_interaction.tool,LayerCanvasTool::PaintUnfilled {..}));
            if !fill { controls.retain(|c| c.id != "grain_depth"); }
            if fill {
                controls.extend(
                    tool_settings::controls(self.state.brush.base, self.engine.configured_brush(), &self.state.localization)
                        .into_iter()
                        .filter(|c| c.id == "opacity")
                        .map(ToolSetting::ungrouped),
                );
            }
            controls
        } else if matches!(
            self.layer_interaction.tool,
            LayerCanvasTool::Gradient { .. } | LayerCanvasTool::LassoFill
        ) {
            tool_settings::controls(self.state.brush.base, self.engine.configured_brush(), &self.state.localization)
                .into_iter()
                .filter(|c| c.id == "opacity")
                .map(ToolSetting::ungrouped)
                .chain(self.region_tools.controls(&self.state.localization).into_iter().filter(|c| c.id == "grain_depth"))
                .collect()
        } else {
            Vec::new()
        };
        self.liquify_controls();
        self.state.key_settings = self.brush_editable().then(|| {
            tool_settings::panel_ids(self.tools.panel.get(&self.state.brush.preset).map(Vec::as_slice), self.state.brush.base, self.engine.configured_brush(), &self.state.tool_settings)
        });
        if self.state.key_settings.is_some() {
            self.state.tool_actions.extend([CommandId::EditBrush, CommandId::ResetBrush].map(|command| ToolSettingAction { command, checkable: false }));
        }
        self.state.brush_changed = self.state.key_settings.is_some() && self.tools.has_changes(self.state.brush.preset);
        if self.layer_interaction.tool.selection_tool().is_some() && !self.selection_brush_active() {
            let mut edges=self.selection_tools.options.edge_controls(&self.state.localization)
                .into_iter().map(ToolSetting::ungrouped).collect::<Vec<_>>();
            for field in &mut edges {
                if self.tonal_active() {field.label=self.state.localization.text(MessageId::TOOL_CONTROL_FEATHER);}
            }
            self.state.tool_settings.extend(edges);
        }
        if !self.layer_interaction.tool.encloses() && self.layer_interaction.tool.region().is_some_and(|(_, source, _)| self.lines_from(source) == RegionSource::Reference) {
            self.state.tool_actions.push(ToolSettingAction { command: CommandId::StopAtColors, checkable: true });
        }
        self.state.tool_extra = if self.layer_interaction.tool == LayerCanvasTool::Zoom { self.state.settings.zoom_tool.controls(self.localization()) } else if self.operation.transforming() { self.transform_extra() } else { self.tonal_extra() };
        self.state.layer_tools.mask_editing = self.mask_editing_view();
        self.state.layer_tools.selection_resize = self.selection_masks.refine_view();
        self.state.layer_tools.canvas_size = self.canvas_size_view();
        self.state.layer_tools.image_size = self.image_size_view();
        self.state.layer_tools.frequency_separation = self.frequency_separation_view();
        let _ = self.prepare_transform_snapping();
        if !self.operation.transforming() {self.state.tool_extra.extend(self.gradient_tool_options());}
        self.state.tool_extra.extend(self.region_controls());
        if self.brush_editable() && layer_engine::can_taper(self.engine.configured_brush()) {
            let items = tool_settings::TAPER_COMMANDS.into_iter().map(|command| { let state = self.command(command); state.choice_item(state.label.clone()) }).collect();
            self.state.tool_extra.extend(tool_settings::section_choice(tool_settings::TAPER, MessageId::TOOL_SETTING_TAPER_TYPE, MessageId::TOOL_SETTING_GROUP_TAPER,
                true, &self.state.tool_settings, items, &self.state.localization));
        }
        if self.brush_editable()
            && let Some(choice) = tool_settings::choice("watercolor_tip")
            && choice.applies(self.engine.configured_brush())
        {
            let current = choice.value(self.engine.configured_brush());
            let items = (choice.options)()
                .into_iter()
                .map(|(value, label)| ToolSetItem {
                    enabled: true,
                    disabled_reason: None,
                    label: self.state.localization.text(label),
                    icon: ToolGroup::Watercolor.icon(),
                    action: UiAction::SetToolSetting { id: choice.id.into(), value: f32::from(value) },
                    tap_action: None,
                    selected: value == current,
                    preview: None,
                    changed: false,
                })
                .collect();
            let before = self.state.tool_panel_settings()
                .find(|setting| setting.group_id.is_empty() && matches!(setting.id, "angle" | "smoothing_strength"))
                .map(|setting| setting.id);
            self.state.tool_extra.push(crate::ToolOption::Choice {
                id: choice.id, label: self.state.localization.text(choice.label), segmented: false,
                labeled: false, columns: None, beside: None, before, heading: None, items,
            });
        }
        self.refresh_brush_settings();
    }

    /// Whether a contact of `kind` pressed with `button` at surface
    /// `position` paints, rather than navigating or moving a canvas object.
    pub fn pointer_contact_paints(&self, kind: PointerKind, button: PointerButton, position: [f32; 2]) -> bool {
        button == PointerButton::Primary
            && self.interaction.navigation.is_none()
            && self.layer_interaction.tool.navigation().is_none()
            && !self.clone_source_contact(kind, position)
    }

    /// Whether a finger at `position` lands on a canvas object it drags
    /// rather than navigating: a transform or crop handle, the source disc,
    /// an image, or a path, anchor or segment that Move or Edit Points takes.
    pub(super) fn object_touch_hit(&self, position: [f32; 2]) -> bool {
        let point = self.pointer64(position);
        self.transform_touch_hit(position) || self.clone_disc_hit(position) || self.object_touch_target(position)
            || self.vector_move_touch_target(point) || self.vector_points_touch_target(point)
    }
    fn stroke_contact_active(&self) -> bool {
        self.painted_selections.has_contact() || (self.layer_interaction.tool==LayerCanvasTool::Paint
            && !self.objects.placing() && !self.operation.active()
            && (self.pen_contact || self.engine.has_active_stroke() || self.deferred_contact()==Some(true)
                || self.vector_lines.active() || self.vector_lines.erasing()))
    }
    fn paint_contact_busy(&self) -> bool {
        if self.finger.withdrawn { return false; }
        self.pen_contact || (!self.engine.backend().has_pending_submission()
            && (self.engine.has_pending_input() || self.engine.has_active_stroke()))
    }
    fn canvas_idle(&self) -> bool {
        !self.paint_contact_busy() && self.canvas_contact_idle()
    }
    fn canvas_contact_idle(&self) -> bool { self.contact_idle(false) }
    fn navigation_idle(&self) -> bool { !self.paint_contact_busy() && self.contact_idle(true) }
    fn contact_idle(&self, navigation: bool) -> bool {
        !self.painted_selections.has_contact()
            && !self.deferred_contact().unwrap_or(self.pen_contact)
            && !self.vector_contact()
            && self.effect_gesture.is_none()
            && self.object_motion.is_none()
            && self.layer_interaction.gradient_before.is_none()
            && self.selection_masks.quick_property_gesture.is_none()
            && self.sdr_gesture.is_none()
            && (self.layer_interaction.path.is_empty() || (navigation
                && self.layer_interaction.tool.selection_tool() == Some(SelectionTool::Polygon)
                && !self.selection_tools.contact))
            && !self.objects.dragging()
    }
    fn require_navigation_idle(&self) -> Result<(), String> {
        self.navigation_idle().then_some(()).ok_or_else(|| "Finish the canvas interaction first".into())
    }
    fn require_idle(&self) -> Result<(), String> {
        self.canvas_idle().then_some(()).ok_or_else(|| "Finish the canvas interaction first".into())
    }
    fn sync_camera(&mut self) {
        self.sync_ruler_snapping();
        self.engine.set_view(
            self.state.camera.view(),
            self.state.camera.input_transform(),
        );
    }
    /// Reapply visibility-dependent sampling after a host attaches its GPU.
    pub fn sync_renderer_telemetry(&mut self) {
        self.prepare_region_tools();
        self.engine.backend_mut().set_clipping_preview(self.state.histogram.shadows, self.state.histogram.highlights);
        let visible = self.renderer_stats_visible();
        self.engine.backend_mut().set_telemetry_enabled(visible);
    }

    pub fn renderer_stats_visible(&self) -> bool {
        let layout = &self.state.workspace.layout;
        let zen = self.state.workspace.zen_mode;
        let docked = layout.active_panel(Panel::Stats) == Some(Panel::Stats) && layout.panel_group(Panel::Stats).is_some_and(|group|
            (!zen || self.zen_keeps(group)) && layout.collapsed_column_for_group(group)
                .is_none_or(|column| layout.column_stack(column).open_column == Some(column)));
        let popups = &self.state.customization;
        docked || !zen && popups.drawer.iter().chain(&popups.column_drawers)
            .any(|d| d.columns.iter().any(|c| c.contains(&Panel::Stats)))
    }
    fn changed(&mut self, regions: u32, canvas_wake: bool) -> UiChange {
        self.changed_with_canvas_bar_layout(regions, canvas_wake, None)
    }
    fn changed_with_canvas_bar_layout(&mut self, regions: u32, canvas_wake: bool, resolved_bar: Option<ResolvedLayout>) -> UiChange {
        let geometry_requested = regions & regions::CANVAS_BAR_GEOMETRY != 0;
        self.state.phone.swapped = self.state.settings.phone_swap_sides;
        let mut regions = regions & !regions::CANVAS_BAR_GEOMETRY;
        if regions & (regions::LAYOUT | regions::BUBBLES) != 0 { regions |= self.commit_removed_color_bubble(); }
        let menu = if self.state.phone.menu { self.phone_menu() } else { None };
        if self.state.phone.menu_navigation.retain(menu.as_ref()) { regions |= regions::LAYOUT | regions::CUSTOMIZATION; }
        regions |= if std::mem::take(&mut self.host_requests_changed) { regions::HOST } else { 0 };
        if regions & (regions::COMMANDS | regions::LAYOUT) != 0 && self.refresh_tool_set() {
            regions |= regions::BRUSH;
        }
        if regions & (regions::DOCUMENT | regions::BRUSH) != 0 && self.follow_layer_brush() {
            regions |= regions::BRUSH;
        }
        if regions & (regions::DOCUMENT | regions::BRUSH) != 0 && self.vector_tool_context_changed() {
            self.refresh_tools();
            regions |= regions::BRUSH | regions::COMMANDS;
        }
        let canvas_wake=canvas_wake || (regions & (regions::LAYOUT|regions::CUSTOMIZATION)!=0 && self.histogram_visibility_changed());
        if regions & regions::COMMAND_SEARCH != 0 {
            self.command_search.revision += 1;
        }
        if regions & (regions::DOCUMENT|regions::BRUSH)!=0 {self.prepare_region_tools();}
        self.update_shader_idle();
        self.update_toolbar_context();
        self.note_tool();
        if regions & regions::CAMERA != 0 {
            self.storage_activity.touch();self.canvas_bar_camera_moved();
        }
        let narrow = resolved_bar.as_ref().and_then(|layout| self.state.canvas_bar.as_ref().map(|bar|
            (bar.context.kind, matches!(bar.context.kind, CanvasBarKind::Transform | CanvasBarKind::Placement) && layout.work_area.width < canvas_bar::CANVAS_BAR_NARROW_WIDTH)))
            .or_else(|| if regions == 0 { self.canvas_bar_retained_narrow() } else { None });
        let bar_changed = (regions == 0 || resolved_bar.is_some() || regions & !(regions::CAMERA | regions::COLOR_PREVIEW | regions::COMMAND_SEARCH) != 0)
            && self.update_canvas_bar(narrow);
        let mut regions = regions
            | if bar_changed { regions::CANVAS_BAR } else { 0 }
            | self.notice_regions()
            | self.refresh_screen_view();
        if regions & (regions::LAYOUT | regions::CUSTOMIZATION) != 0 {
            self.refresh_panel_copy(false);
            self.sync_renderer_telemetry();
        }
        self.state.theme = self.state.settings.theme.unwrap_or(self.system_theme);
        let mut presentation_wake = false;
        if regions & regions::SETTINGS != 0 {
            self.preferences_revision += 1;
            let palette = self
                .state
                .settings
                .palette(self.state.theme, self.state.platform, self.system_accent);
            presentation_wake = self.state.palette != palette;
            self.state.palette = palette;
        }
        if regions & (regions::LAYOUT|regions::CUSTOMIZATION|regions::SETTINGS) != 0 {
            let viewport=self.workspace_viewport();
            let cache=self.panel_measurement_cache();
            if let Some(context)=&cache.context {self.state.workspace.layout.layout_grid=context.layout_grid;}
            self.state.workspace.layout.measurements=crate::LayoutResolveInput::new(&self.state.workspace.layout,None)
                .with_cache(cache).measured_layout(viewport).measurements;
        }
        if (geometry_requested || bar_changed || self.canvas_bar_viewport_changed() || regions & (regions::LAYOUT | regions::CUSTOMIZATION | regions::SETTINGS | regions::DOCUMENT | regions::BRUSH | regions::COMMANDS) != 0
                || self.canvas_bar_presentation().map(|value| value.hold) != self.state.canvas_bar.as_ref().map(|_| self.canvas_bar_hold()))
            && self.refresh_canvas_bar_presentation(resolved_bar.as_ref()) {
            regions |= regions::CANVAS_BAR_GEOMETRY;
        }
        if regions != 0 {
            self.state.revision += 1;
            if regions & !(regions::CAMERA | regions::COLOR_PREVIEW | regions::COMMAND_SEARCH | regions::CANVAS_BAR_GEOMETRY) != 0 {
                self.workspace_model_revision = self.state.revision;
                self.workspace_content_revision = self.state.revision;
            }
        }
        if regions & (regions::LAYOUT | regions::CUSTOMIZATION | regions::BRUSH | regions::DOCUMENT | regions::SETTINGS) != 0 {
            self.toolbar_brushes = self.visible_toolbar_brushes();
        }
        self.prepare_shader_context();
        UiChange {
            revision: self.state.revision,
            regions,
            canvas_wake: canvas_wake || self.engine.backend().shaders_need_update(
                self.engine.document(), self.engine.brush(), self.engine.transform_preview().is_some()),
            presentation_wake,
            cancel_finger: None,
        }
    }
    pub(crate) fn prepare_shader_context(&mut self) {
        let filters = self.filter_previews.visible.as_slice();
        let tool = self.layer_interaction.tool;
        let selected = self.engine.document().working.selection.is_some();
        let next = layer_render::PreparationUses {
            selection_strokes: tool.selection_tool().is_some() && !selected,
            selection_paint: self.paints_selection(),
            fill: selected || tool == LayerCanvasTool::LassoFill || tool.region().is_some_and(|(fill, _, _)| fill),
            transform: selected,
            operation: match tool {
                LayerCanvasTool::Gradient { .. } => Some(layer_render::OperationUse::Gradient),
                LayerCanvasTool::Figure { .. } => Some(layer_render::OperationUse::Figure),
                _ => None,
            },
        };
        if self.preparation_context.as_ref().is_none_or(|c| c.next != next || c.brushes != self.toolbar_brushes || c.regions != self.region_tools.refinement || c.filters.len() != filters.len() || c.filters.iter().zip(filters).any(|(filter, program)| filter.program != *program || !filter.matches(self.engine.document()))) {
            let filters = if filters.is_empty() { Vec::new() } else {
                let key = self.preparation_context.as_ref().and_then(|context| context.filters.first())
                    .filter(|filter| filter.matches(self.engine.document())).map(|filter| filter.key.clone())
                    .unwrap_or_else(|| self.engine.backend().preparation_key(self.engine.document()));
                filters.iter().map(|program| self.preparation_context.as_ref()
                    .and_then(|context| context.filters.iter().find(|filter|
                        filter.program == *program && filter.key == key)).cloned()
                    .unwrap_or_else(|| self.prepare_visible_filter(program.clone(), key.clone()))).collect()
            };
            let context = layer_render::PreparationContext { next, brushes: self.toolbar_brushes.clone(), regions: self.region_tools.refinement, filters };
            self.engine.prepare_context(context.clone());
            self.preparation_context = Some(context);
        }
    }
    fn visible_toolbar_brushes(&self) -> Vec<layer_core::BrushSnapshot> {
        let mut controls = Vec::new();
        if self.phone_layout().is_some() {
            if !self.state.phone.hidden {
                controls.extend(self.state.workspace.layout.phone.iter().flatten().map(|tile| tile.control));
            }
        } else {
            let layout = self.layout(self.workspace_viewport());
            for group in layout.groups.iter().filter(|g| !self.state.workspace.zen_mode || g.zen_kept) {
                if let Ok(panel) = self.state.workspace.layout.panel(group.active) {
                    controls.extend(panel.tiles().iter().map(|tile| tile.control));
                }
            }
            if !self.interaction.hidden {
                controls.extend(self.state.workspace.layout.header.projected_for(self.state.platform).entries().filter_map(|entry| match entry.item {
                    HeaderItem::Tool {control} => Some(control), _ => None,
                }));
            }
        }
        let mut presets = Vec::new();
        controls.into_iter().filter_map(|control| {
            let resolved = self.state.resolve_group(control).map_or(control, |(_, _, _, resolved)| resolved);
            let id = match resolved {
                ToolbarControl::Brush {id} => id,
                ToolbarControl::Command {command} => self.tools.command_preset_in(command, &self.state.brush, self.layer_interaction.tool)?,
                _ => return None,
            };
            if id == self.state.brush.preset || presets.contains(&id) { return None; }
            presets.push(id);
            self.tools.brush_in(id, self.engine.document().composition().color.space).ok()
        }).collect()
    }
    fn update_toolbar_context(&mut self) {
        let mut target = self.state.toolbar_context();
        target.generation = 0;
        if self.last_toolbar_context != Some(target) {
            self.last_toolbar_context = Some(target);
            self.state.toolbar_context_generation += 1;
            self.state.phone.slider = None;
        }
    }
    fn refresh_commands(&mut self) -> bool {
        #[cfg(test)]
        test_support::COMMAND_REFRESHES.with(|count| count.set(count.get() + 1));
        let canvas_idle = self.canvas_idle();
        if canvas_idle { self.published_idle = self.idle_gates(); }
        let mut changed = false;
        for (index, id) in CommandId::ALL.into_iter().enumerate() {
            let (enabled, selected) = self.command_flags(id);
            let icon = self.command_icon(id);
            let label = self.command_label(id);
            if let Some(previous) = self.state.commands.get(index) {
                // A canvas contact must not flash disabled styling across the
                // editor. Keep the published availability and its reason until
                // it finishes; selection, icons and labels still follow live
                // state. This is presentation only: command()/dispatch retain
                // the stroke lock.
                let steady = !canvas_idle && !id.follows_construction();
                let enabled = if steady {
                    previous.enabled
                        && id.available_on(self.state.platform)
                        && !self.state.document_file.close_ready
                } else {
                    enabled
                };
                let steady_reason = steady && !previous.enabled;
                let reason = (!enabled && !steady_reason).then(|| self.disabled_reason_unchecked(id));
                let tooltip = (previous.label != label || previous.icon != icon).then(|| self.command_tooltip(id, &label));
                let previous = &mut self.state.commands[index];
                if !steady_reason && previous.disabled_reason != reason {
                    previous.disabled_reason = reason;
                    changed = true;
                }
                if previous.enabled != enabled
                    || previous.selected != selected
                    || previous.icon != icon
                    || previous.label != label
                {
                    if let Some(tooltip) = tooltip { previous.tooltip = tooltip; }
                    previous.enabled = enabled;
                    previous.selected = selected;
                    previous.icon = icon;
                    previous.label = label;
                    changed = true;
                }
            } else {
                self.state.commands.push(self.command(id));
                changed = true;
            }
        }
        if changed {
            self.state.layer_tools.footer = self.layer_footer();
            self.update_slot_drawer();
        }
        changed
    }
    fn refresh_shortcuts(&mut self, bindings_changed: bool) {
        // Static presentation data changes with the applied keymap/platform,
        // not every pen event or frame's command-availability update.
        if bindings_changed {
            self.customization_copy.borrow_mut().color_picker_buttons.clear();
            for command in &mut self.state.commands {
                let label = self.tools.tooltip_label(command.id, &command.label, &self.state.brush, self.layer_interaction.tool, &self.state.localization);
                command.tooltip = self.state.settings.action_tooltip_localized(
                    &label,
                    &UiAction::Invoke {
                        command: command.id,
                    },
                    self.state.platform,
                    &self.state.localization,
                );
                command.bindings = self.state.settings.command_keys(command.id).iter().map(|key| key.native_binding(self.state.platform)).collect();
                command.shortcut = self.state.settings.action_shortcut_localized(
                    &UiAction::Invoke {
                        command: command.id,
                    },
                    self.state.platform,
                    &self.state.localization,
                );
            }
        }
        self.refresh_panel_copy(bindings_changed);
    }
    fn refresh_panel_copy(&mut self, bindings_changed: bool) {
        let panels = &self.state.workspace.layout.panels;
        self.panel_copy.retain(|(id, _)| panels.iter().any(|panel| panel.id == *id));
        for panel in panels {
            if !bindings_changed && self.panel_copy.iter().find(|(id, _)| *id == panel.id).is_some_and(|(_, copy)|
                copy.content == panel.content && copy.tile_style == panel.tile_style)
            { continue; }
            let next = std::sync::Arc::new(customization::PanelCopy::new(&self.state, panel));
            if let Some((_, copy)) = self.panel_copy.iter_mut().find(|(id, _)| *id == panel.id) { *copy = next; }
            else { self.panel_copy.push((panel.id, next)); }
        }
    }
    fn layer_description(
        doc: &Document,
        id: layer_core::authored::OccurrenceHandle,
        l: &layer_core::authored::Occurrence,
        localization: &Localizer,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(paint) = doc
            .scene()
            .paint_source(id)
            .filter(|p| p.color_mode != layer_core::color::LayerColorMode::FullColor)
        {
            parts.push(art_layers::color_mode_label(paint.color_mode, localization).to_string());
        }
        if l.blend != layer_core::LayerBlend::Normal {
            parts.push(effects::blend_label(l.blend, localization).to_string());
        }
        if l.opacity < 1. {
            parts.push(format!("{}%", (l.opacity * 100.).round() as u32));
        }
        parts.join(" · ")
    }

    fn layer_row_index(&self, handle: layer_core::authored::OccurrenceHandle) -> Option<usize> {
        let scene = self.engine.document().scene();
        let target_pos = scene.position(handle)?;
        let token = occurrence_token(handle);
        if self.state.layers.get(target_pos).is_some_and(|row| row.id == token) {
            return Some(target_pos);
        }
        self.state
            .layers
            .binary_search_by_key(&target_pos, |row| {
                occurrence_handle(row.id)
                    .ok()
                    .and_then(|id| scene.position(id))
                    .unwrap_or(usize::MAX)
            })
            .ok()
    }

    fn build_layer_state(
        &self,
        id: layer_core::authored::OccurrenceHandle,
        ui_rendition: layer_core::color::hdr::SdrRendition,
        drawing_target: Option<SourceTarget>,
        drawing_owner: Option<layer_core::authored::OccurrenceHandle>,
    ) -> LayerState {
        let doc = self.engine.document();
        let scene = doc.scene();
        let selected = &doc.working.layer_selection;
        let collapsed = &self.layer_interaction.collapsed;
        let l = scene.occurrence(id).expect("placed occurrence");
        let source = scene.source_target(id);
        let locked = doc.is_locked(id);
        let can_reorder = !layer_core::paper::is_paper_layer(scene, id);
        let drawing = drawing_owner == Some(id)
            || self.selection_masks.target() == Some(layer_core::SelectionTarget::Saved(id));
        let can_delete = doc.can_delete_layers(&if collapsed.contains(&id) {
            std::iter::once(id).chain(scene.descendants(id)).collect::<Vec<_>>()
        } else {
            vec![id]
        });
        LayerState {
            id: occurrence_token(id),
            selection_layer: l.kind() == LayerKind::Selection,
            quick_mask: false,
            can_rename: !locked,
            has_thumbnail: matches!(l.kind(), LayerKind::Paint | LayerKind::Object | LayerKind::Selection)
                || scene.effect(id).is_some_and(|fx| fx.program.kind == layer_core::EffectKind::Generator),
            content_icon: scene.effect(id).map(|fx| {
                format!(
                    "layer-{}-symbolic",
                    self.effect_catalog
                        .get(&fx.program.id)
                        .map_or("adjustments", |e| e.icon.as_ref())
                )
            }).or_else(|| match l.content {
                OccurrenceContent::Selection(_) => Some("layer-selection-brush-symbolic".into()),
                OccurrenceContent::Vector(_) => Some("layer-path-symbolic".into()),
                _ => None,
            }),
            label: l.name.to_string(),
            description: Self::layer_description(doc, id, l, &self.state.localization),
            can_delete,
            swipe_actions: art_layers::swipe_actions(doc, id, l, can_delete, &self.state.localization),
            visible: doc.effective_visibility(id),
            visibility_blocked: l.is_artwork() && l.visible && !scene.visible(id),
            adjustment_effect: scene.effect(id).is_some_and(|fx| fx.program.kind == layer_core::EffectKind::Adjustment),
            fill_color: scene.effect(id).filter(|_| !doc.is_locked(id)).and_then(|fx| {
                let key = fx.program.constant_color.as_deref()?;
                let parameter = fx.program.parameters.iter().find(|p| p.key.as_ref() == key)?;
                Some(LayerFillColor { key: key.to_string(), color: fx.constant_color()?, opaque: parameter.opaque })
            }),
            paper: scene.effect(id).and_then(|fx| effects::layer_paper(fx, &self.papers, !locked, &self.state.localization)),
            opacity: l.opacity,
            selected: !self.selection_masks.quick() && selected.contains(&id),
            load_selection_tooltip: "Use this layer as the current selection; keep the saved layer unchanged",
            selection_icon: if selected.contains(&id)
                && (selected.len() > 1 || Some(id) != doc.working.occurrence || (!drawing && !l.reference))
            {
                "layer-selection-checked-symbolic"
            } else if l.reference {
                "layer-reference-symbolic"
            } else if drawing {
                "layer-brush-symbolic"
            } else {
                "layer-selection-empty-symbolic"
            },
            editing: Some(id) == doc.working.occurrence && !self.selection_masks.quick(),
            drawing,
            content_selected: !self.selection_masks.quick() && (self.selection_masks.target() == Some(layer_core::SelectionTarget::Saved(id))
                || matches!(source, Some(SourceTarget::Paint(_) | SourceTarget::Selection(_))) && source == drawing_target && self.selection_masks.target().is_none()),
            mask_selected: Some(id) == doc.working.occurrence && l.mask.as_ref().is_some_and(|m| doc.working.target == Some(layer_core::authored::SourceTarget::Coverage(m.source)) || drawing_target == Some(layer_core::authored::SourceTarget::Coverage(m.source))),
            has_mask: l.mask.is_some(),
            mask_enabled: l.mask.as_ref().is_some_and(|m| m.enabled),
            mask_linked: l.mask.as_ref().is_some_and(|m| m.linked),
            alpha_locked: l.alpha_locked,
            locked,
            relationship: crate::layer_relationships::relation(doc, id),
            right_swipe: crate::layer_relationships::right_swipe(doc, id),
            pass_through: l.passes_through(),
            reference: l.reference,
            group: l.kind() == LayerKind::Group,
            object: l.kind() == LayerKind::Object,
            can_drop_below: can_reorder,
            drag_from_handle: can_reorder && !locked,
            drag_from_body: if can_reorder && !locked { &[PointerKind::Mouse] } else { &[] },
            depth: self.layer_interaction.depth(doc, id),
            collapsed: self.layer_interaction.collapsed.contains(&id),
            blend: l.blend.code(),
            blend_label: effects::blend_label(l.blend, &self.state.localization).to_string(),
            paint_revision: source.and_then(|target| scene.raster(target)).map_or(0, |raster| raster.identity())
                .wrapping_mul(4099)
                .wrapping_add(if doc.composition().color.depth.is_float() {
                    ui_rendition.parameters().into_iter().fold(0u64, |h, v| h.wrapping_mul(1099511628211).wrapping_add(u64::from(v.to_bits())))
                } else { 0 })
                .wrapping_add(source.and_then(|target| scene.operations(target)).map_or(0, |operations| operations.len()) as u64 * 2)
                .wrapping_add(self.layer_preview_revisions.id(id).wrapping_mul(65537))
                .wrapping_add(self.selection_masks.preview_revision(Some(id)).wrapping_mul(65539))
                & ((1u64 << 53) - 1),
            mask_revision: scene.mask(id).map_or(0, |(m, source)| {
                layer_core::authored::SourceTarget::Coverage(m.source).wire_id()
                    .wrapping_mul(65537)
                    .wrapping_add(source.raster.identity().wrapping_mul(2))
                    .wrapping_add(self.layer_preview_revisions.id(id).wrapping_mul(65539))
                    .wrapping_add(u64::from(m.inverted))
            }),
            mask_id: l.mask.as_ref().map(|m| layer_core::authored::SourceTarget::Coverage(m.source).wire_id()),
        }
    }

    fn refresh_layer_properties(&mut self) {
        let paths = self.path_styles();
        self.vector_moves.shown_styles.clone_from(&paths);
        let doc = self.engine.document();
        self.state.layer_properties = if self.selection_masks.quick() {
            selection_properties::properties(
                0,
                &self.localization().text(MessageId::COMMAND_QUICK_MASK),
                &self.selection_masks.quick_properties,
                self.state.settings.selection_painting,
                true,
                self.localization(),
            )
        } else {
            let mut properties = effects::properties(
                doc,
                self.state.settings.selection_painting,
                &self.papers,
                paths.as_ref(),
                self.localization(),
            );
            properties.add_filter = doc
                .working
                .occurrence
                .filter(|_| {
                    doc.working.inspect_mask.is_none()
                        && !matches!(doc.working.target, Some(SourceTarget::Coverage(_)))
                })
                .and_then(|id| doc.scene().occurrence(id))
                .filter(|layer| matches!(layer.kind(), LayerKind::Paint | LayerKind::Object))
                .and(self.state.layer_tools.add_filter.clone());
            properties
        };
        let doc = self.engine.document();
        effects::publish_properties(
            &mut self.state.layer_properties,
            doc,
            &mut self.property_editor,
            self.effect_gesture.as_ref(),
            &self.state.localization,
        );
        self.state.layer_properties.disclosure = effects::property_disclosure(
            doc,
            &self.state.layer_properties,
            &self.state.localization,
        );
        if let Some(id) = self
            .state
            .layer_properties
            .layer
            .and_then(|id| occurrence_handle(id).ok())
            .and_then(|id| self.effect_analyses.status(id))
        {
            let status = self.state.localization.text(id);
            self.state.layer_properties.title =
                format!("{} · {status}", self.state.layer_properties.title);
            self.state.layer_properties.name =
                format!("{} · {status}", self.state.layer_properties.name);
            self.state.layer_properties.description = status.to_string();
        }
        if self.auto_levels.is_some() {
            for action in &mut self.state.layer_properties.actions {
                if matches!(action.action, EffectAction::AutoLevels { .. }) {
                    action.label = self.state.localization.text(MessageId::TOOLBAR_CANCEL).to_string();
                }
            }
        }
    }

    pub(crate) fn refresh_layer_rows(&mut self, handles: &[layer_core::authored::OccurrenceHandle]) {
        if self.selection_masks.quick() || self.state.layers.is_empty() {
            self.refresh_document();
            return;
        }
        if handles.iter().any(|&h| self.engine.document().scene().occurrence(h).is_none()) {
            self.refresh_document();
            return;
        }
        self.refresh_file_state();
        for &handle in handles {
            self.layer_preview_revisions.update_handle(self.engine.document(), handle);
        }
        let ui_rendition = self.effective_sdr_rendition();
        let doc = self.engine.document();
        let drawing_target = doc.drawing_target();
        let drawing_owner = if self.selection_masks.target().is_some() {
            None
        } else {
            drawing_target.and_then(|id| doc.target_owner(id))
        };
        let active = doc.working.occurrence;
        let mut editing_row = None;
        for &handle in handles {
            let row = self.build_layer_state(handle, ui_rendition, drawing_target, drawing_owner);
            if let Some(index) = self.layer_row_index(handle) {
                self.state.layers[index] = row.clone();
            }
            if active == Some(handle) {
                editing_row = Some(row);
            }
        }
        if let Some(row) = editing_row {
            self.state.layer_tools.editing_layer = Some(row);
            let doc = self.engine.document();
            let active = active.unwrap();
            self.state.layer_tools.controls = doc
                .scene()
                .occurrence(active)
                .map(|l| art_layers::LayerControls::for_layer(doc, active, l))
                .unwrap_or_default();
            self.state.layer_tools.attachment = crate::layer_relationships::attachment_control(
                doc,
                doc.working.occurrence,
                self.localization(),
            );
            self.refresh_layer_properties();
        }
        self.state.layer_tools.can_delete = self.can_delete_layer_rows(self.selected_layers());
        self.state.layer_tools.footer = self.layer_footer();
    }

    #[cfg(test)]
    pub(crate) fn force_refresh_document_for_test(&mut self) {
        self.refresh_document();
    }

    fn refresh_document(&mut self) {
        self.sync_object_session();
        self.reconcile_selection_mask();
        let doc = self.engine.document();
        self.layer_interaction.collapsed.retain(|id| doc.scene().occurrence(*id).is_some_and(|o| o.kind() == LayerKind::Group));
        for id in doc.working.layer_selection.iter().copied().chain(doc.working.occurrence) {
            let mut parent = doc.scene().parent(id);
            while let Some(id) = parent {
                self.layer_interaction.collapsed.remove(&id);
                parent = doc.scene().parent(id);
            }
        }
        self.refresh_file_state();
        if self.engine.document().output().proof.is_none() {
            self.state.soft_proof = false;
            self.state.gamut_warning = false;
        }
        self.reconcile_transform();
        self.layer_preview_revisions.update(self.engine.document());
        if self
            .rulers
            .selected
            .is_some_and(|id| !self.engine.document().rulers().any(|r| r.id == id))
            && self.layer_interaction.path.is_empty()
        {
            self.rulers.selected = None;
            self.refresh_tools();
        }
        let doc = self.engine.document();
        self.state.filter_picker.selected = doc.working.occurrence.and_then(|handle| doc.scene().effect(handle)).map(|effect| effect.program.id.clone());
        let drawing_target = doc.drawing_target();
        self.end_dry_mask_session(drawing_target);
        let _ = self.follow_layer_brush();
        self.refresh_layer_presentation();
        if self.brush_settings.is_some() {
            self.refresh_brush_settings();
        }
    }

    fn refresh_layer_presentation(&mut self) {
        let ui_rendition = self.effective_sdr_rendition();
        let doc = self.engine.document();
        let drawing_target = doc.drawing_target();
        let drawing_owner = if self.selection_masks.target().is_some() { None } else { drawing_target.and_then(|id| doc.target_owner(id)) };
        self.state.layer_tools.editing_layer = doc
            .working
            .occurrence
            .filter(|id| doc.scene().occurrence(*id).is_some())
            .map(|id| self.build_layer_state(id, ui_rendition, drawing_target, drawing_owner));
        if self.state.layer_tools.opacity_popup.is_some_and(|id| self.state.layer_tools.editing_layer.as_ref().is_none_or(|layer| layer.id != id)) {
            self.state.layer_tools.opacity_popup = None;
        }
        let doc = self.engine.document();
        self.state.layer_tools.controls = doc.working.occurrence.and_then(|id| doc.scene().occurrence(id).map(|l| art_layers::LayerControls::for_layer(doc, id, l))).unwrap_or_default();
        let visible_ids: Vec<_> = doc
            .ordered_layers()
            .iter()
            .copied()
            .filter(|id| !self.layer_interaction.hidden_by_group(doc, *id))
            .collect();
        self.state.layers = visible_ids
            .into_iter()
            .map(|id| self.build_layer_state(id, ui_rendition, drawing_target, drawing_owner))
            .collect();
        let doc = self.engine.document();
        self.state.layer_tools.attachment = crate::layer_relationships::attachment_control(doc, doc.working.occurrence, self.localization());
        self.state.layer_tools.add_filter = doc.working.occurrence.and_then(|id| self.layer_filter_menu(id));
        self.state.layer_tools.blend_menu = self.state.layer_tools.editing_layer.as_ref().and_then(|layer| self.layer_blend_menu(layer.id).ok());
        if self.selection_masks.quick() {
            let row = LayerState {
                id: 0, selection_layer: true, quick_mask: true, can_rename: false, has_thumbnail: true,
                content_icon: Some("layer-selection-brush-symbolic".into()),
                label: self.localization().text(MessageId::COMMAND_QUICK_MASK).to_string(), description: String::new(),
                can_delete: true, swipe_actions:vec![LayerSwipeAction {id:"delete", label:self.localization().text(MessageId::COMMON_DELETE), enabled:true, action:LayerAction::Delete {id:0}}], visible: self.selection_masks.quick_visible,
                visibility_blocked: false, adjustment_effect: false,
                opacity: 1., selected: true, mask_selected: false, content_selected: true, selection_icon: "layer-brush-symbolic",
                load_selection_tooltip: "Finish Quick Mask and use it as the current selection",
                editing: true, drawing: true, has_mask: false, mask_enabled: false, mask_linked: false,
                alpha_locked: false, locked: false, relationship: None, right_swipe: None, pass_through: false, reference: false, group: false, object: false,
                can_drop_below: false, drag_from_handle: false, drag_from_body: &[], depth: 0, collapsed: false, blend: layer_core::LayerBlend::Normal.code(),
                blend_label: effects::blend_label(layer_core::LayerBlend::Normal, &self.state.localization).to_string(),
                paint_revision: self.selection_masks.preview_revision(None), mask_revision: 0, mask_id: None, fill_color: None, paper: None,
            };
            self.state.layer_tools.editing_layer = Some(row.clone());
            self.state.layers.insert(0, row);
            self.state.layer_tools.controls = LayerControls::default();
            self.state.layer_tools.blend_menu = None;
            self.state.layer_tools.attachment = crate::layer_relationships::attachment_control(doc, None, self.localization());
        }
        let doc = self.engine.document();
        self.state.layer_tools.connections = crate::layer_relationships::connections(doc, &self.state.layers);
        self.state.layer_tools.add_paper = (self.selection_masks.target().is_none() && layer_core::paper::paper_occurrence(doc.scene(), None).is_none()).then(|| PropertyActionView {
            label: self.state.localization.text(MessageId::RESOURCES_LAYER_ADD_PAPER).to_string(),
            icon: Some("layer-plus-symbolic".into()), group: None,
            action: EffectAction::Insert { effect: layer_core::paper::PAPER_PROGRAM.into() },
        });
        self.refresh_layer_properties();
        self.state.layer_tools.has_selection = self.current_selection().is_some();
        self.state.layer_tools.quick_mask = self.selection_masks.quick();
        self.state.layer_tools.tool = self.layer_interaction.tool;
        let references = self.reference_selection();
        self.state.layer_tools.can_reference = !references.is_empty();
        self.state.layer_tools.can_delete = self.selection_masks.quick() ||
            self.can_delete_layer_rows(self.selected_layers());
        let doc = self.engine.document();
        self.state.layer_tools.references_selected = !references.is_empty()
            && references
                .iter()
                .any(|id| doc.scene().occurrence(*id).is_some_and(|layer| layer.reference));
        self.state.layer_tools.reference_action_label = self.localization().text(if self.reference_action_removes() {
            MessageId::RESOURCES_LAYER_MENU_STOP_USING_AS_REFERENCE
        } else {
            MessageId::RESOURCES_LAYER_MENU_USE_SELECTED_LAYERS_AS_REFERENCES
        });
        self.state.layer_tools.footer = self.layer_footer();
        let doc = self.engine.document();
        self.state.tabs = vec![DocumentTab {
            id: doc.artwork.id.to_string(),
            title: self.state.document_file.title().into(),
            location: crate::DocumentTabLabel::location_for(&self.state.document_file, self.localization()),
            active: true,
            modified: self.state.document_file.modified,
            width: doc.composition().size[0],
            height: doc.composition().size[1],
        }];
        self.refresh_tools();
    }
}

#[inline(always)]
fn refused(reason: Option<impl AsRef<str>>) -> Result<(), String> {
    reason.map_or(Ok(()), |reason| Err(reason.as_ref().to_owned()))
}
pub(crate) fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}
fn measured(value: f32) -> bool {
    value.is_finite() && (0.0..1_000_000.0).contains(&value)
}
fn replace_if_changed<T: PartialEq>(slot: &mut T, value: T) -> (u32, bool) {
    if *slot == value {
        return (0, false);
    }
    *slot = value;
    (regions::LAYOUT, false)
}
fn valid_viewport(viewport: [f32; 2]) -> Result<(), String> {
    if viewport.into_iter().all(|v| v.is_finite() && v > 0.0) {
        Ok(())
    } else {
        Err("Invalid logical viewport".into())
    }
}
/// The brush color and stroke kind `tool` paints with. A retouching tool
/// copies pixels, so it has no color of its own and never erases.
fn stroke_paint(tool: Tool, colors: &ColorState, space: layer_core::color::RgbSpace, brush: &mut layer_core::BrushSnapshot) -> Result<StrokeTool, String> {
    if tools::is_retouching(tool) {
        brush.color_rgba_linear = [0., 0., 0., 1.];
        return Ok(StrokeTool::Brush);
    }
    let erases = tool == Tool::Eraser || colors.transparent();
    colors.load_paint(brush, space)?;
    Ok(if erases { StrokeTool::Eraser } else { StrokeTool::Brush })
}

fn pen_phase(phase: ContactPhase) -> PenPhase {
    match phase {
        ContactPhase::Down => PenPhase::Down,
        ContactPhase::Move => PenPhase::Move,
        ContactPhase::Up => PenPhase::Up,
        ContactPhase::Cancel => PenPhase::Cancel,
    }
}

#[cfg(test)]
#[path = "session_test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "preparation_tests.rs"]
mod preparation_tests;

#[cfg(test)]
#[path = "pressure_calibration_tests.rs"]
mod pressure_calibration_tests;

#[cfg(test)]
#[path = "session_bubble_tests.rs"]
mod session_bubble_tests;

#[cfg(test)]
#[path = "image_object_edit_tests.rs"]
mod image_object_edit_tests;

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use layer_core::{AssetId, Point};
    use layer_engine::{SampleFlags, ToolKind};

    fn measured_batch(app:&UiSession<Recorder>,viewport:[f32;2],measurements:Vec<PanelMeasurement>)->PanelMeasurementBatch {
        let requests=app.layout_resolve_input().resolve(viewport).measurement_requests;
        let context=PanelMetricContext {layout_grid:0.,generation:1,scale:1.,text_scale:1.,style:"session-test".into()};
        let reports=measurements.into_iter().map(|measurement| {
            let request=requests.iter().find(|request|request.identity.panel==measurement.panel).unwrap().clone();
            PanelMeasurementReport {request:request.clone(),context:context.clone(),tab_widths:(measurement.tab_widths[0]>0.).then_some(measurement.tab_widths),
                body:Some(PanelBodyMeasurement {actual_width:request.width,
                    content_height:measurement.content_height,scroll:measurement.scroll})}
        }).collect();
        PanelMeasurementBatch {context,reports}
    }

    #[test]
    fn chrome_motion_tracks_active_workspace_contacts_and_settles() {
        let viewport = [1200., 900.];
        for ending in [ContactPhase::Up, ContactPhase::Cancel] {
            let mut s = session(Platform::Gtk);
            assert!(!s.chrome_in_motion(false));
            let divider = s.layout(viewport).dividers[0].clone();
            let position = [divider.bounds.x + 1., divider.bounds.y + 1.];
            for phase in [ContactPhase::Down, ContactPhase::Move, ending] {
                s.dispatch(UiAction::DragDivider { id: divider.id, phase, position, viewport }).unwrap();
                assert_eq!(s.chrome_in_motion(false), phase != ending);
            }
            let group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
            for item in [DockItem::Group { group }, DockItem::Panel { panel: Panel::Adjustments }] {
                let panel = if matches!(item, DockItem::Group { .. }) { Panel::Layers } else { Panel::Adjustments };
                let source = s.state.workspace.layout.panel_group(panel).unwrap();
                let bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == source).unwrap().bounds;
                let tabs: Vec<_> = s.state.workspace.layout.group_panels(source).unwrap().iter().enumerate()
                    .map(|(index, _)| TabHit { group: source, index,
                        bounds: Bounds { x: bounds.x + index as f32 * 60., width: 60., height: TAB_BAR_HEIGHT, ..bounds } }).collect();
                let position = [bounds.x + 20., bounds.y + 12.];
                s.drag_workspace(item, ContactPhase::Down, position, viewport, tabs.as_slice().into()).unwrap();
                if matches!(item, DockItem::Panel { .. }) {
                    s.begin_tab_drag(&tabs, bounds);
                    assert!(s.workspace_tab_drag.is_some());
                }
                assert!(s.chrome_in_motion(false));
                s.drag_workspace(item, ending, position, viewport, tabs.as_slice().into()).unwrap();
                assert!(!s.chrome_in_motion(false));
            }
            s.dispatch(UiAction::MoveGroup { group, target: DockTarget::Float { position: [400., 200.] }, viewport }).unwrap();
            let bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == group).unwrap().bounds;
            let position = [bounds.x + bounds.width, bounds.y + bounds.height];
            for phase in [ContactPhase::Down, ContactPhase::Move, ending] {
                s.dispatch(UiAction::ResizeFloating { group, edge: ResizeEdge::BottomRight, phase, position, viewport }).unwrap();
                assert_eq!(s.chrome_in_motion(false), phase != ending);
            }
        }
    }

    #[test]
    fn chrome_motion_distinguishes_animation_and_transition_from_stationary_drawers() {
        let mut s = session(Platform::Gtk);
        s.state.workspace.layout.header = HeaderLayout::painter_for_platform(Platform::Gtk);
        let id = s.state.workspace.layout.header.entries().find(|entry|
            matches!(entry.item, HeaderItem::Tool { control: ToolbarControl::Color })).unwrap().id;
        s.state.customization.drawer = Some(ContentDrawer::for_header(&s.state.workspace.layout, id).unwrap());
        s.state.customization.expanded = Some(Panel::Layers);
        assert!(s.state.customization.has_drawer());
        assert!(!s.chrome_in_motion(false));
        assert!(s.chrome_in_motion(true));
        assert!(!s.chrome_in_motion(false));
        s.state.customization.drawer = None;
        s.state.customization.expanded = None;
        s.begin_workspace_transition().unwrap();
        assert!(s.chrome_in_motion(false));
        s.end_workspace_transition();
        assert!(!s.chrome_in_motion(false));
    }

    #[test]
    fn fresh_users_start_with_pencil_and_saved_editing_restores_the_last_brush_and_color() {
        let mut first = UiSession::blank(Recorder::default(), [1000, 1000], Platform::Gtk).unwrap();
        assert_eq!((first.state().brush.preset, first.state().brush.tool, first.state().brush.diameter),
            (DefaultBrushPreset::Pencil as u32, Tool::Pencil, 14.));
        assert_eq!(first.state().colors.definition(), layer_core::color::RgbColor::new(
            layer_core::color::RgbSpace::Srgb, [46. / 255., 46. / 255., 46. / 255., 1.]).unwrap());
        let fresh = EditingState::default();
        assert_eq!(fresh.preset, first.state().brush.preset);
        assert_eq!(fresh.colors.definition(), first.state().colors.definition());
        invoke(&mut first, CommandId::Sculpt);
        invoke(&mut first, CommandId::DrawingBrush);
        assert_eq!(first.state().brush.preset, DefaultBrushPreset::Pencil as u32);
        first.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::PointyPencil as u32 }).unwrap();
        assert_eq!(first.state().brush.diameter, 9.);
        first.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 17. }).unwrap();
        first.dispatch(UiAction::SetColor { rgba: [0.6, 0.2, 0.1, 1.] }).unwrap();
        let saved = serde_json::to_string(&first.editing_state()).unwrap();
        let mut reopened = UiSession::blank(Recorder::default(), [1000, 1000], Platform::Gtk).unwrap();
        reopened.restore_editing(serde_json::from_str(&saved).unwrap()).unwrap();
        assert_eq!(reopened.state().brush.preset, DefaultBrushPreset::PointyPencil as u32);
        assert_eq!(reopened.state().brush.diameter, 17.);
        assert_eq!(reopened.state().colors, first.state().colors);
        for (preset, size) in [(DefaultBrushPreset::Pencil, 14.), (DefaultBrushPreset::PointyPencil, 9.)] {
            reopened.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
            reopened.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 17. }).unwrap();
            reopened.dispatch(UiAction::ResetToolSetting { id: "size".into() }).unwrap();
            assert_eq!(reopened.state().brush.diameter, size);
        }
    }

    #[test]
    fn retained_panel_copy_rejects_stale_tile_identity() {
        let mut s = session(Platform::Gtk);
        let old = s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1.clone();
        customize(&mut s, CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None });
        customize(&mut s, CustomizationAction::PickerSelect { control: ToolbarControl::Size { tenths: 600 }, selected: true });
        customize(&mut s, CustomizationAction::ConfirmTools);
        assert_eq!(customization::panel_view(s.state(), Panel::Toolbar, &old).unwrap_err(), "The tool no longer exists");
        assert_eq!(s.panel_view(Panel::Toolbar).unwrap().tiles.last().unwrap().choice.control, ToolbarControl::Size { tenths: 600 });
        let mut workspace = s.state.workspace.clone();
        workspace.layout.panel_mut(Panel::Toolbar).unwrap().tiles_mut().unwrap()[0].control = ToolbarControl::Size { tenths: 300 };
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
        assert_eq!(customization::panel_view(s.state(), Panel::Toolbar, &old).unwrap_err(), "The tool no longer exists");
        assert_eq!(s.panel_view(Panel::Toolbar).unwrap().tiles[0].choice.control, ToolbarControl::Size { tenths: 300 });
    }

    #[test]
    fn retained_panel_copy_covers_initial_restore_preview_history_and_settings() {
        let assert_panels = |s: &UiSession<Recorder>| {
            for panel in &s.state.workspace.layout.panels {
                let view = s.panel_view(panel.id).unwrap();
                assert_eq!(view.tiles.iter().map(|tile| (tile.id.unwrap(), tile.choice.control)).collect::<Vec<_>>(), panel.tiles().iter().map(|tile| (tile.id, tile.control)).collect::<Vec<_>>());
                assert_eq!(view.title, panel.title_localized(s.localization()));
            }
        };
        for platform in Platform::ALL {
            let mut s = session(platform);
            assert_panels(&s);
            for preset in WorkspacePreset::ALL {
                s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: preset.layout(platform), ..WorkspaceState::default() }) }).unwrap();
                assert_panels(&s);
                s.begin_workspace_transition().unwrap();
                s.begin_workspace_layout_preview().unwrap();
                s.preview_workspace_layout(&WorkspacePreset::Painter.layout(platform)).unwrap();
                assert_panels(&s);
                s.cancel_workspace_layout_preview();
                s.end_workspace_transition();
                assert_panels(&s);
            }
            customize(&mut s, CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None });
            customize(&mut s, CustomizationAction::PickerSelect { control: ToolbarControl::Size { tenths: 600 }, selected: true });
            customize(&mut s, CustomizationAction::ConfirmTools);
            assert_panels(&s);
            invoke(&mut s, CommandId::UndoWorkspace);
            assert_panels(&s);
            invoke(&mut s, CommandId::RedoWorkspace);
            assert_panels(&s);
            let mut settings = s.state.settings.clone();
            settings.shortcuts.insert("size.60".into(), vec![KeyChord::new("k", Modifiers::default())]);
            s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
            assert_panels(&s);
            assert!(s.panel_view(Panel::Toolbar).unwrap().tiles.last().unwrap().tooltip.contains("K"));
        }
    }

    #[test]
    fn active_header_projection_retains_tool_copy_and_literal_toolbar_names() {
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let mut s = UiSession::new_localized(Recorder::default(),
            Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Literal paint".into(), paper: "Literal paper".into() }),
            [1000, 1000], Platform::Gtk, japanese.clone()).unwrap();
        s.state.document_file.unsaved_name = Some("Literal {document}".into());
        let document_identity = s.engine.document().artwork.id;
        if !s.state.workspace.layout.header.entries().any(|entry| entry.item == HeaderItem::Settings) {
            s.dispatch(HeaderAction::Add { zone: HeaderZone::Right, before: None, item: HeaderItem::Settings }.action()).unwrap();
        }
        for control in [ToolbarControl::Brush { id: s.state.brush.preset }, ToolbarControl::Size { tenths: 80 }, ToolbarControl::Panel { panel: Panel::Brushes }] {
            s.dispatch(HeaderAction::Add { zone: HeaderZone::Right, before: None, item: HeaderItem::Tool { control } }.action()).unwrap();
        }
        let view = s.header_view_with(None);
        let settings = view.model.entries().find(|entry| entry.item == HeaderItem::Settings).unwrap().id;
        assert_eq!(view.items.iter().find(|item| item.id == settings).unwrap().label, "設定");
        assert_eq!(view.sizes[0].label.as_ref(), "小");
        let picker_control = ToolbarControl::ColorPicker;
        let picker_caption = s.color_picker_button_label(picker_control);
        let retained: Vec<_> = s.customization_copy.borrow().header_tools.iter().map(|(control, label)| (*control, label.as_ptr())).collect();
        for size in [8., 17.] {
            s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
            s.dispatch(UiAction::SetZoom { zoom: size / 8. }).unwrap();
            s.set_viewport([640. + size, 480.], [640 + size as u32, 480]).unwrap();
            let next = s.header_view_with(None);
            assert!(std::sync::Arc::ptr_eq(&view.sizes[0].label, &next.sizes[0].label));
            assert!(std::sync::Arc::ptr_eq(&picker_caption, &s.color_picker_button_label(picker_control)));
            assert_eq!(s.customization_copy.borrow().header_tools.iter().map(|(control, label)| (*control, label.as_ptr())).collect::<Vec<_>>(), retained);
        }
        customize(&mut s, CustomizationAction::RenameToolbar { panel: Panel::Toolbar });
        customize(&mut s, CustomizationAction::ToolbarName { name: "Literal {toolbar}".into() });
        customize(&mut s, CustomizationAction::ConfirmToolbar);
        assert_eq!(s.panel_view(Panel::Toolbar).unwrap().title, "Literal {toolbar}");
        assert_eq!(s.state.document_file.title(), "Literal {document}");
        assert_eq!(s.engine.document().artwork.id, document_identity);
        let mut settings = s.state.settings.clone();
        settings.shortcuts.insert(CommandId::Eyedropper.shortcut_id(), vec![KeyChord::new("k", Modifiers::default())]);
        s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        let changed = s.color_picker_button_label(picker_control);
        assert!(!std::sync::Arc::ptr_eq(&picker_caption, &changed));
        assert!(changed.contains("（K）"));
        assert!(!changed.contains("（I）"));
    }

    #[test]
    fn retained_customization_copy_survives_brush_camera_and_geometry_updates() {
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        let brush = s.state.brush.preset;
        s.state.workspace.layout.panel_mut(Panel::Toolbar).unwrap().content = customization::PanelContent::Toolbar {
            name: None,
            tiles: vec![
                customization::ToolbarTile { slider_style: Default::default(), id: 901, control: ToolbarControl::Brush { id: brush } },
                customization::ToolbarTile { slider_style: Default::default(), id: 902, control: ToolbarControl::Size { tenths: 80 } },
                customization::ToolbarTile { slider_style: Default::default(), id: 903, control: ToolbarControl::Panel { panel: Panel::Brushes } },
            ],
        };
        s.refresh_panel_copy(false);
        s.workspace_menu();
        let copies: Vec<_> = s.panel_copy.iter().map(|(panel, copy)| (*panel, copy.clone())).collect();
        let labels = s.customization_copy.borrow().workspace_labels.as_ref().unwrap().clone();
        for size in [8., 17., 8.] {
            s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
            s.dispatch(UiAction::SetZoom { zoom: size / 8. }).unwrap();
            s.set_viewport([640. + size, 480.], [640 + size as u32, 480]).unwrap();
            s.header_view();
            s.workspace_menu();
            for (panel, before) in &copies {
                let after = &s.panel_copy.iter().find(|(id, _)| id == panel).unwrap().1;
                assert!(Arc::ptr_eq(before, after));
                s.panel_view(*panel).unwrap();
            }
            let toolbar = s.panel_view(Panel::Toolbar).unwrap();
            assert_eq!(toolbar.tiles[1].choice.selected, size == 8.);
            assert!(Arc::ptr_eq(&labels, s.customization_copy.borrow().workspace_labels.as_ref().unwrap()));
        }
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        s.pen(event(&s, 2, PenPhase::Move, 0.7));
        s.pen(event(&s, 3, PenPhase::Up, 0.7));
        s.frame(4, 4).unwrap();
        s.header_view();
        for (panel, before) in &copies { assert!(Arc::ptr_eq(before, &s.panel_copy.iter().find(|(id, _)| id == panel).unwrap().1)); }
        customize(&mut s, CustomizationAction::SetTabHidden { panel: Panel::Sizes, hidden: true });
        assert!(Arc::ptr_eq(&copies.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1, &s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1));
        let before = s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1.clone();
        customize(&mut s, CustomizationAction::SetTileStyle { panel: Panel::Toolbar, style: TileStyle::Labeled });
        assert!(!Arc::ptr_eq(&before, &s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1));
        customize(&mut s, CustomizationAction::RenameToolbar { panel: Panel::Toolbar });
        customize(&mut s, CustomizationAction::ToolbarName { name: "Literal {toolbar}".into() });
        customize(&mut s, CustomizationAction::ConfirmToolbar);
        assert_eq!(s.panel_view(Panel::Toolbar).unwrap().title, "Literal {toolbar}");
        let before = s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1.clone();
        let mut settings = s.state.settings.clone();
        settings.shortcuts.insert("size.8".into(), vec![KeyChord::new("k", Modifiers::default())]);
        s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        assert!(!Arc::ptr_eq(&before, &s.panel_copy.iter().find(|(id, _)| *id == Panel::Toolbar).unwrap().1));
        assert!(s.panel_view(Panel::Toolbar).unwrap().tiles[1].tooltip.contains("K"));
    }

    #[test]
    fn retained_optional_customization_views_follow_semantic_changes() {
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        customize(&mut s, CustomizationAction::ManageToolbars);
        customize(&mut s, CustomizationAction::DeleteToolbar { panel: Panel::Toolbar });
        s.state.customization.picker = Some(customization::ToolPicker {
            destination: customization::ToolDestination::Insert { panel: Panel::Toolbar, before: None },
            query: String::new(), selected: vec![ToolbarControl::Size { tenths: 80 }], error: None,
        });
        s.tool_picker(); s.toolbar_prompt(); s.toolbar_manager();
        let retained = {
            let copy = s.customization_copy.borrow();
            (copy.picker.as_ref().unwrap().2.clone(), copy.prompt.as_ref().unwrap().4.clone(), copy.manager.as_ref().unwrap().2.clone())
        };
        s.set_viewport([900., 600.], [900, 600]).unwrap();
        s.dispatch(UiAction::SetZoom { zoom: 1.25 }).unwrap();
        s.tool_picker(); s.toolbar_prompt(); s.toolbar_manager();
        {
            let copy = s.customization_copy.borrow();
            assert!(Arc::ptr_eq(&retained.0, &copy.picker.as_ref().unwrap().2));
            assert!(Arc::ptr_eq(&retained.1, &copy.prompt.as_ref().unwrap().4));
            assert!(Arc::ptr_eq(&retained.2, &copy.manager.as_ref().unwrap().2));
        }
        s.state.customization.picker.as_mut().unwrap().query = "size".into();
        assert_eq!(s.tool_picker().unwrap().query, "size");
        assert!(!Arc::ptr_eq(&retained.0, &s.customization_copy.borrow().picker.as_ref().unwrap().2));
        let mut settings = s.state.settings.clone();
        settings.shortcuts.insert(CommandId::UndoWorkspace.shortcut_id(), vec![KeyChord::new("k", Modifiers::default())]);
        s.apply_settings(settings).unwrap();
        assert!(s.toolbar_prompt().unwrap().message.contains("K"));
        assert!(!Arc::ptr_eq(&retained.1, &s.customization_copy.borrow().prompt.as_ref().unwrap().4));
        customize(&mut s, CustomizationAction::SetPanelVisible { panel: Panel::Toolbar, visible: false });
        assert!(s.toolbar_manager().unwrap().toolbars.iter().find(|entry| entry.panel == Panel::Toolbar).unwrap().subtitle.contains("Hidden"));
        assert!(!Arc::ptr_eq(&retained.2, &s.customization_copy.borrow().manager.as_ref().unwrap().2));
    }

    #[test]
    fn workspace_drawings_entry_uses_command_identity_and_live_availability() {
        let s = session(Platform::Gtk);
        let item = s.workspace_menu().sections.into_iter().flatten().find(|item| item.action == Some(UiAction::Invoke { command: CommandId::Drawings })).unwrap();
        assert_eq!(item.enabled, s.command(CommandId::Drawings).enabled);
        assert_eq!(item.label, s.command(CommandId::Drawings).label.as_ref());
    }

    #[test]
    fn sessions_publish_prepared_languages_independently() {
        use std::sync::Arc;
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let korean = Localizer::shared(UiLanguage::Korean);
        let mut first = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, japanese.clone()).unwrap();
        let second = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, korean.clone()).unwrap();
        first.frame(0, 0).unwrap();
        assert!(Arc::ptr_eq(first.localization(), &japanese));
        assert!(Arc::ptr_eq(second.localization(), &korean));
        assert_eq!(first.localization().language(), UiLanguage::Japanese);
        assert_eq!(second.localization().language(), UiLanguage::Korean);
        let cloned = first.state().clone();
        assert!(Arc::ptr_eq(&cloned.localization, first.localization()));
        assert!(serde_json::to_value(&cloned).unwrap().get("localization").is_none());
        first.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(1) } }).unwrap();
        assert_eq!(first.state().settings.language, crate::LanguagePreference::Explicit(UiLanguage::English));
        assert!(Arc::ptr_eq(first.localization(), &japanese));
        let saved = serde_json::to_string(&first.state().settings).unwrap();
        first.dispatch(UiAction::Preferences { action: PreferenceAction::Reset { id: PreferenceId::Language } }).unwrap();
        first.dispatch(UiAction::RestoreSavedSettings { saved }).unwrap();
        assert!(Arc::ptr_eq(first.localization(), &japanese));
        let english = Localizer::shared(UiLanguage::English);
        assert!(first.set_localization(english.clone()));
        assert!(Arc::ptr_eq(first.localization(), &english));
        assert!(Arc::ptr_eq(second.localization(), &korean));
        let reopened = UiSession::from_project_localized(Recorder::default(), NewDocumentOptions::default().project(first.localization()).unwrap(), None, [256, 256], Platform::Gtk, first.localization().clone()).unwrap();
        assert!(Arc::ptr_eq(reopened.localization(), first.localization()));
        assert_eq!(reopened.localization().language(), UiLanguage::English);
    }

    #[test]
    fn language_refresh_preserves_drawing_and_invalidates_only_presentation() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        customize(&mut s, CustomizationAction::ManageToolbars);
        let document = s.engine.document().clone();
        let camera = serde_json::to_value(&s.state.camera).unwrap();
        let checkpoint = s.engine.checkpoint();
        let files = (s.state.document_file.epoch, s.state.document_file.revision, s.state.document_file.modified);
        let rendering = (s.engine.backend().composites, s.engine.backend().dabs, s.engine.backend().snapshot_requests.len());
        let literal_names: Vec<_> = s.engine.document().scene().order().iter().map(|handle| s.engine.document().scene().occurrence(*handle).unwrap().name.clone()).collect();
        for language in UiLanguage::ALL.into_iter().skip(1).chain([UiLanguage::English]) {
            let l = Localizer::shared(language);
            assert!(s.set_localization(l.clone()));
            for (panel, _) in &s.panel_copy { assert_eq!(s.panel_view(*panel).unwrap().title, s.state.workspace.layout.panel(*panel).unwrap().title_localized(&l)); }
            assert_eq!(s.state.commands.iter().find(|command| command.id == CommandId::Settings).unwrap().label, CommandId::Settings.localized_label(&l));
            assert_eq!(s.state.filter_picker.search_label, l.text(MessageId::RESOURCES_SEARCH_FILTERS));
            assert_eq!(s.engine.document(), &document);
            assert_eq!(serde_json::to_value(&s.state.camera).unwrap(), camera);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!((s.state.document_file.epoch, s.state.document_file.revision, s.state.document_file.modified), files);
            assert_eq!((s.engine.backend().composites, s.engine.backend().dabs, s.engine.backend().snapshot_requests.len()), rendering);
            assert_eq!(s.engine.document().scene().order().iter().map(|handle| s.engine.document().scene().occurrence(*handle).unwrap().name.clone()).collect::<Vec<_>>(), literal_names);
            let panel = s.panel_copy[0].1.clone();
            let revision = s.state.revision;
            assert!(!s.set_localization(l));
            assert_eq!(s.state.revision, revision);
            assert!(std::sync::Arc::ptr_eq(&panel, &s.panel_copy[0].1));
        }
    }

    #[test]
    fn preferences_revision_tracks_settings_and_language_without_layout_work() {
        let mut s = session(Platform::Web);
        s.dispatch(UiAction::OpenSettings { page: SettingsPage::Appearance }).unwrap();
        let initial = s.preferences_revision();
        let view = serde_json::to_value(s.preferences()).unwrap();
        s.set_viewport([1024., 768.], [1024, 768]).unwrap();
        s.dispatch(UiAction::MeasureHeader { height: 60., items: Vec::new() }).unwrap();
        s.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
        assert_eq!(s.preferences_revision(), initial);
        assert_eq!(serde_json::to_value(s.preferences()).unwrap(), view);
        s.dispatch(UiAction::Preferences { action: PreferenceAction::Search { query: "pressure".into() } }).unwrap();
        assert!(s.preferences_revision() > initial);
        let before = s.preferences_revision();
        s.set_localization(Localizer::shared(UiLanguage::Japanese));
        assert!(s.preferences_revision() > before);
        let before = s.preferences_revision();
        s.set_platform_prediction_available(true);
        assert!(s.preferences_revision() > before);
        let mut parked = session(Platform::Web);
        parked.inherit_window_state(&s).unwrap();
        assert!(parked.preferences_revision() > s.preferences_revision());
    }

    #[test]
    fn resource_references_are_rejected_at_session_and_package_admission() {
        use layer_core::{EffectInstallMode, EffectOption, EffectParameterKind, ResourceLabel};
        use std::sync::Arc;
        let localization = Localizer::shared(UiLanguage::Japanese);
        for key in ["resources-missing", MessageId::RESOURCES_ANIMATED_TOOLTIP.key()] {
            for field in 0..5 {
                let mut definition = layer_core::bundled_effect_catalog().get("curves").unwrap().clone();
                let mut categories = layer_core::bundled_effect_catalog().categories().to_vec();
                let invalid = ResourceLabel::Message { message: key.into() };
                if field == 0 { categories[0].label = invalid; }
                else {
                    let program = Arc::make_mut(&mut definition.program);
                    match field {
                        1 => program.label = invalid,
                        2 => Arc::make_mut(&mut program.parameters)[0].label = invalid,
                        3 => Arc::make_mut(&mut program.parameters)[0].section = Some(invalid),
                        _ => {
                            let EffectParameterKind::Choice { options } = &mut Arc::make_mut(&mut program.parameters)[4].kind else { panic!() };
                            let option = &mut Arc::make_mut(options)[0];
                            *option = EffectOption::Labeled { value: option.value().into(), label: invalid };
                        }
                    }
                }
                {
                    let mut session = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, localization.clone()).unwrap();
                    let document = session.engine().document().clone();
                    let catalog_revision = session.state().filter_catalog_revision;
                    let package = package_json(categories.clone(), vec![definition.clone()]);
                    let result = session.load_effect_package(&package, |_| panic!("inline program"), EffectInstallMode::Replace);
                    assert!(matches!(result, Err(error) if error == localization.text(MessageId::RESOURCES_INVALID_MESSAGE).as_ref()), "package field {field}: {key}");
                    assert_eq!(session.engine().document(), &document);
                    assert_eq!(session.state().filter_catalog_revision, catalog_revision);
                    assert!(!session.state().filter_load.pending);
                    assert!(session.renderer_mut().validation.is_none());
                }
            }
        }
    }

    #[test]
    fn incremental_layer_row_refresh_matches_full_document_refresh() {
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        session
            .dispatch(UiAction::Layer {
                action: LayerAction::New {
                    group: false,
                    clipped: false,
                },
            })
            .unwrap();
        let top = session.state().layers[0].id;
        let bottom = session.state().layers[1].id;
        session
            .dispatch(UiAction::Layer {
                action: LayerAction::Blend {
                    id: top,
                    value: layer_core::LayerBlend::Multiply.code(),
                },
            })
            .unwrap();
        let assert_matches_full = |session: &mut UiSession<Recorder>, label: &str| {
            let fast_layers = session.state().layers.clone();
            let fast_tools = session.state().layer_tools.clone();
            let fast_properties = session.state().layer_properties.clone();
            let fast_file = serde_json::to_value(&session.state().document_file).unwrap();
            let fast_commands = session.state().commands.clone();
            session.force_refresh_document_for_test();
            assert_eq!(fast_layers, session.state().layers, "{label}: layers");
            assert_eq!(fast_tools, session.state().layer_tools, "{label}: layer_tools");
            let mut full_properties = session.state().layer_properties.clone();
            assert!(
                full_properties.epoch == fast_properties.epoch
                    || full_properties.epoch == fast_properties.epoch + 1,
                "{label}: epoch"
            );
            full_properties.epoch = fast_properties.epoch;
            assert_eq!(fast_properties, full_properties, "{label}: layer_properties");
            assert_eq!(
                fast_file,
                serde_json::to_value(&session.state().document_file).unwrap(),
                "{label}: document_file"
            );
            assert_eq!(fast_commands, session.state().commands, "{label}: commands");
        };
        for (label, action) in [
            ("set_top", UiAction::SetLayerOpacity { id: Some(top), opacity: 0.42 }),
            ("set_bottom", UiAction::SetLayerOpacity { id: Some(bottom), opacity: 0.73 }),
            ("set_active", UiAction::SetLayerOpacity { id: None, opacity: 1.0 }),
            ("effect_opacity", UiAction::Effect { action: EffectAction::LayerOpacity { layer: top, opacity: 0.25 } }),
        ] {
            session.dispatch(action).unwrap();
            assert_matches_full(&mut session, label);
        }
        session
            .dispatch(UiAction::Effect {
                action: EffectAction::Gesture {
                    phase: ContactPhase::Down,
                    action: Box::new(EffectAction::LayerOpacity {
                        layer: top,
                        opacity: 0.35,
                    }),
                },
            })
            .unwrap();
        session
            .dispatch(UiAction::Effect {
                action: EffectAction::Gesture {
                    phase: ContactPhase::Move,
                    action: Box::new(EffectAction::LayerOpacity {
                        layer: top,
                        opacity: 0.6,
                    }),
                },
            })
            .unwrap();
        assert_matches_full(&mut session, "gesture_move_opacity");
        session
            .dispatch(UiAction::Effect {
                action: EffectAction::Gesture {
                    phase: ContactPhase::Up,
                    action: Box::new(EffectAction::LayerOpacity {
                        layer: top,
                        opacity: 0.6,
                    }),
                },
            })
            .unwrap();
        session
            .dispatch(UiAction::Layer {
                action: LayerAction::GroupSelected,
            })
            .unwrap();
        let group = session.state().layers[0].id;
        session
            .dispatch(UiAction::SetLayerOpacity {
                id: Some(group),
                opacity: 0.5,
            })
            .unwrap();
        assert_matches_full(&mut session, "group_opacity_below_one");
        session
            .dispatch(UiAction::Layer {
                action: LayerAction::Collapse { id: group },
            })
            .unwrap();
        session
            .dispatch(UiAction::SetLayerOpacity {
                id: Some(bottom),
                opacity: 0.85,
            })
            .unwrap();
        assert_matches_full(&mut session, "opacity_with_collapsed_group");
        let handles: Vec<_> = session.engine().document().ordered_layers().to_vec();
        session.refresh_layer_rows(&handles);
        assert_matches_full(&mut session, "multi_row_refresh");
    }

    #[test]
    fn can_step_layer_matches_layer_step_edit_across_layer_relationships() {
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let assert_step_parity = |s: &UiSession<Recorder>| {
            for raise in [true, false] {
                assert_eq!(
                    s.can_step_layer(raise),
                    s.layer_step_edit(raise).is_ok(),
                    "can_step_layer({raise}) diverged from layer_step_edit({raise})"
                );
            }
        };
        assert_step_parity(&session);
        for action in [
            LayerAction::New {
                group: false,
                clipped: false,
            },
            LayerAction::New {
                group: false,
                clipped: true,
            },
            LayerAction::New {
                group: true,
                clipped: false,
            },
            LayerAction::New {
                group: false,
                clipped: false,
            },
        ] {
            let top = session.state().layers[0].id;
            session.dispatch(UiAction::SelectLayer { id: top }).unwrap();
            session.dispatch(UiAction::Layer { action }).unwrap();
            let ids: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
            for &id in &ids {
                session.dispatch(UiAction::SelectLayer { id }).unwrap();
                assert_step_parity(&session);
            }
            for i in 0..ids.len() {
                for j in (i + 1)..ids.len() {
                    session.dispatch(UiAction::SelectLayer { id: ids[i] }).unwrap();
                    session
                        .dispatch(UiAction::Layer {
                            action: LayerAction::ToggleSelection { id: ids[j] },
                        })
                        .unwrap();
                    assert_step_parity(&session);
                }
            }
        }
        let top = session.state().layers[0].id;
        session
            .dispatch(UiAction::Layer {
                action: LayerAction::Lock {
                    id: top,
                    value: true,
                },
            })
            .unwrap();
        session
            .dispatch(UiAction::SelectLayer { id: top })
            .unwrap();
        assert_step_parity(&session);
    }

    include!("session_color_tests.rs");
    include!("screen_status_tests.rs");
    include!("command_catalog_tests.rs");
    include!("palette_tests.rs");
    include!("color_picker_tests.rs");
    include!("calibration_tests.rs");
    include!("levels_ui_tests.rs");
    include!("color_adjustment_tests.rs");
    include!("lut3d_tests.rs");
    include!("effect_analysis_tests.rs");
    include!("targeted_curve_tests.rs");
    include!("histogram_tests.rs");
    include!("session_source_tests.rs");
    include!("layer_relationship_tests.rs");
    include!("layer_drawer_tests.rs");
    include!("phone_tests.rs");
    include!("selection_tests.rs");
    include!("navigation_tests.rs");
    include!("enclose_fill_tests.rs");
    include!("selection_pixel_tests.rs");
    include!("merge_tests.rs");
    include!("selection_refine_tests.rs");
    include!("tonal_tests.rs");
    include!("painted_selection_tests.rs");
    include!("vector_line_tests.rs");
    include!("vector_edge_tests.rs");
    include!("toolbar_component_tests.rs");
    include!("tool_slot_tests.rs");
    include!("canvas_bar_tests.rs");
    include!("move_pixels_tests.rs");
    include!("held_action_tests.rs");
    include!("gesture_tests.rs");
    include!("finger_tests.rs");
    include!("keymap_tests.rs");
    include!("binding_tests.rs");
    include!("view_tests.rs");
    include!("canvas_size_tests.rs");
    include!("crop_tests.rs");
    include!("image_size_tests.rs");
    include!("image_geometry_tests.rs");
    include!("curve_session_tests.rs");
    include!("paper_session_tests.rs");
    include!("clipboard_tests.rs");
    include!("blend_menu_tests.rs");
    include!("clone_source_tests.rs");
    include!("color_mixing_tests.rs");
    include!("smoothing_tests.rs");
    include!("brush_settings_tests.rs");
    include!("own_brushes_tests.rs");
    include!("blending_tests.rs");
    include!("retouch_layer_tests.rs");

    #[test]
    fn settling_queues_paint_but_allows_navigation_and_tool_changes_after_lift() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().settling = true;
        let mut event = PenEvent {
            device_id: 1, sequence: 1, timestamp_ns: 1, view_revision: s.state.camera.input_transform().revision,
            surface_position: Point { x: 300., y: 200. }, pressure: 1., tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
            phase: PenPhase::Down, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };
        s.pen(event);
        assert!(!s.canvas_idle());
        event.sequence = 2;
        event.phase = PenPhase::Up;
        s.pen(event);
        s.frame(3, 3).unwrap();
        assert!(s.engine.has_pending_input());
        assert!(s.canvas_idle());
        let before = s.state.camera.view();
        s.scroll([300., 200.], [0., 2.], 1., true, false).unwrap();
        assert_ne!(s.state.camera.view(), before);
        s.dispatch(UiAction::Invoke { command: CommandId::Hand }).unwrap();
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Hand);
        assert!(s.engine.has_pending_input());
        s.engine.backend_mut().settling = false;
        s.frame(4, 4).unwrap();
        assert!(!s.engine.has_pending_input());
        assert_eq!(s.engine.metrics().committed_strokes, 1);
    }

    #[test]
    fn failed_renderer_discards_the_physical_contact_before_replacement() {
        let mut s = session(Platform::Gtk);
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        assert!(s.pen_contact);
        s.suspend_renderer().unwrap();
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(!s.pen_contact);
        assert!(s.canvas_idle());
    }

    #[test]
    fn source_document_adoption_requires_renderer_support() {
        use layer_core::color::{SampleDepth, source::*};
        let mut document = Document::new(layer_core::PortableId::random(), 1, 1, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let mut source = SourceBuilder::new([1, 1], SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile: Default::default(),
            profile_assumed: false,
        }, 1024 * 1024).unwrap();
        source.push_row(&[0; 8]).unwrap();
        let target = document.working.target.unwrap();
        let SourceTarget::Paint(paint) = target else { unreachable!() };
        document.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(std::sync::Arc::new(source.finish().unwrap()).into()));
        let image=document.artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image.clone();
        let mut objects=Document::from_artwork(layer_core::Artwork::new([1,1]).unwrap()).unwrap();
        let (_,edit)=objects.create_object_layer_edit("Photo",layer_core::ImageObject::new(image),None,0).unwrap();objects.apply(edit).unwrap();
        assert!(objects.artwork.paint.is_empty());
        for document in [document,objects] {
            let result = UiSession::from_project(Recorder::default(), document.clone(), None, [256, 256], Platform::Gtk);
            assert!(matches!(result, Err(message) if message.contains("does not support tiled photo")));
            let mut session=UiSession::from_project(Recorder {tiled_sources:true,..Default::default()},document,None,[256,256],Platform::Gtk).unwrap();
            session.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).unwrap();let accepted=session.engine.document().clone();
            session.engine.undo().unwrap();let before=session.engine.document().clone();let checkpoint=session.engine.checkpoint();
            let history=(session.engine.can_undo(),session.engine.can_redo());assert!(history.1);
            assert!(session.replace_renderer(Recorder::default()).is_err());
            assert_eq!(session.engine.document(),&before);assert_eq!(session.engine.checkpoint(),checkpoint);
            assert_eq!((session.engine.can_undo(),session.engine.can_redo()),history);assert!(session.engine.backend().tiled_sources);
            session.engine.redo().unwrap();assert_live_artwork_eq(session.engine.document(),&accepted);
        }
    }

    #[test]
    fn diagnostics_sample_in_open_columns_and_stop_when_hidden() {
        for drawers in [false, true] {
            let mut s = session(Platform::Gtk);
            customize(&mut s, CustomizationAction::SetPanelVisible {
                panel: Panel::Stats,
                visible: true,
            });
            let group = s.state.workspace.layout.panel_group(Panel::Stats).unwrap();
            customize(&mut s, CustomizationAction::SetColumnCollapsed {
                group,
                collapsed: true,
            });
            let column = s
                .state
                .workspace
                .layout
                .collapsed_column_for_group(group)
                .unwrap();
            customize(&mut s, CustomizationAction::SetColumnDrawers { column, drawers });
            assert!(!s.engine.backend().telemetry_enabled);
            customize(&mut s, CustomizationAction::ToggleColumnDrawer {
                group,
                panel: Panel::Stats,
            });
            assert!(s.engine.backend().telemetry_enabled, "drawers={drawers}");
            s.replace_renderer(Recorder::default()).unwrap();
            assert!(
                s.engine.backend().telemetry_enabled,
                "replacement retains sampling"
            );
            customize(&mut s, CustomizationAction::CloseColumn { column });
            assert!(!s.engine.backend().telemetry_enabled);
        }
    }

    #[test]
    fn header_tool_picker_is_a_nested_preview_not_a_toolbar_transaction() {
        let mut s = session(Platform::Gtk);
        let original = s.capture_workspace().unwrap();
        let header = s.state.workspace.layout.header.clone();
        let before = header.zones[2][0].id;
        for commit in [false, true] {
            s.dispatch(HeaderAction::Edit { editing: true }.action())
                .unwrap();
            s.dispatch(
                HeaderAction::SetSize {
                    size: HeaderSize::Large,
                }
                .action(),
            )
            .unwrap();
            let preview = s.state.workspace.layout.header.clone();
            s.dispatch(
                HeaderAction::InsertTools {
                    zone: HeaderZone::Right,
                    before: Some(before),
                }
                .action(),
            )
            .unwrap();
            for control in [ToolbarControl::Panel { panel: Panel::Sizes }, ToolbarControl::Color] {
                customize(&mut s, CustomizationAction::PickerSelect { control, selected: true });
                customize(&mut s, CustomizationAction::PickerSearch {
                    query: "not a matching tool".into(),
                });
            }
            assert_eq!(
                s.state
                    .customization
                    .picker
                    .as_ref()
                    .unwrap()
                    .selected
                    .len(),
                2
            );
            assert!(s.state.customization.header_editing);
            customize(&mut s, CustomizationAction::CancelTools);
            assert_eq!(s.state.workspace.layout.header, preview);
            assert!(s.state.customization.header_editing);
            s.dispatch(
                HeaderAction::InsertTools {
                    zone: HeaderZone::Right,
                    before: Some(before),
                }
                .action(),
            )
            .unwrap();
            for control in [ToolbarControl::Panel { panel: Panel::Sizes }, ToolbarControl::Color] {
                customize(&mut s, CustomizationAction::PickerSelect { control, selected: true });
            }
            customize(&mut s, CustomizationAction::ConfirmTools);
            assert!(s.state.customization.picker.is_none());
            assert!(s.state.customization.header_editing);
            assert_eq!(s.capture_workspace().unwrap().history, original.history);
            assert_eq!(
                s.state.workspace.layout.header.zones[2][0].item,
                HeaderItem::Tool {
                    control: ToolbarControl::Panel { panel: Panel::Sizes }
                }
            );
            assert_eq!(
                s.state.workspace.layout.header.zones[2][1].item,
                HeaderItem::Tool {
                    control: ToolbarControl::Color
                }
            );
            assert_eq!(s.state.workspace.layout.header.zones[2][2].id, before);
            s.dispatch(
                if commit {
                    HeaderAction::Edit { editing: false }
                } else {
                    HeaderAction::Cancel
                }
                .action(),
            )
            .unwrap();
            if !commit {
                assert_eq!(s.state.workspace.layout.header, header);
                assert_eq!(s.capture_workspace().unwrap().history, original.history);
            }
        }
        assert_eq!(
            s.capture_workspace().unwrap().history.head.generation,
            original.history.head.generation + 1
        );
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace.layout.header, header);
        s.dispatch(HeaderAction::Edit { editing: true }.action())
            .unwrap();
        s.dispatch(
            HeaderAction::InsertTools {
                zone: HeaderZone::Left,
                before: None,
            }
            .action(),
        )
        .unwrap();
        s.dispatch(HeaderAction::Cancel.action()).unwrap();
        assert!(
            s.state.customization.picker.is_none(),
            "Closing the editor also retires its picker"
        );
    }

    #[test]
    fn header_picker_revalidates_destination_and_capacity() {
        let mut s = session(Platform::Gtk);
        s.dispatch(HeaderAction::Edit { editing: true }.action())
            .unwrap();
        let before = s.state.workspace.layout.header.zones[0][0].id;
        s.dispatch(
            HeaderAction::InsertTools {
                zone: HeaderZone::Left,
                before: Some(before),
            }
            .action(),
        )
        .unwrap();
        customize(&mut s, CustomizationAction::PickerSelect {
            control: ToolbarControl::Color,
            selected: true,
        });
        s.dispatch(HeaderAction::Remove { id: before }.action())
            .unwrap();
        let view = s
            .state
            .customization
            .picker
            .as_ref()
            .unwrap()
            .view(&s.state.workspace.layout, Platform::Gtk);
        assert!(!view.can_confirm && view.error.is_some());
        let changed = s.state.workspace.layout.header.clone();
        customize(&mut s, CustomizationAction::ConfirmTools);
        assert!(
            s.state
                .customization
                .picker
                .as_ref()
                .unwrap()
                .error
                .is_some()
        );
        assert_eq!(s.state.workspace.layout.header, changed);
        customize(&mut s, CustomizationAction::CancelTools);
        while s.state.workspace.layout.header.entries().count() < 127 {
            s.dispatch(
                HeaderAction::Add {
                    zone: HeaderZone::Left,
                    before: None,
                    item: HeaderItem::Space,
                }
                .action(),
            )
            .unwrap();
        }
        s.dispatch(
            HeaderAction::InsertTools {
                zone: HeaderZone::Right,
                before: None,
            }
            .action(),
        )
        .unwrap();
        for control in [ToolbarControl::Color, ToolbarControl::Panel { panel: Panel::Sizes }] {
            customize(&mut s, CustomizationAction::PickerSelect { control, selected: true });
        }
        let view = s
            .state
            .customization
            .picker
            .as_ref()
            .unwrap()
            .view(&s.state.workspace.layout, Platform::Gtk);
        assert!(!view.can_confirm && view.error.is_some());
        customize(&mut s, CustomizationAction::ConfirmTools);
        assert_eq!(
            s.state.workspace.layout.header.entries().count(),
            127,
            "Multi-add is atomic at the capacity limit"
        );
        customize(&mut s, CustomizationAction::PickerSelect {
            control: ToolbarControl::Panel { panel: Panel::Sizes },
            selected: false,
        });
        customize(&mut s, CustomizationAction::ConfirmTools);
        assert_eq!(s.state.workspace.layout.header.entries().count(), 128);
        assert!(s.state.customization.picker.is_none());
        s.dispatch(HeaderAction::Cancel.action()).unwrap();
    }

    #[test]
    fn header_preview_cancel_and_done_are_transactional() {
        let mut s = session(Platform::Gtk);
        let original = s.capture_workspace().unwrap();
        let model = original.history.layout().header.clone();
        s.dispatch(HeaderAction::Edit { editing: true }.action())
            .unwrap();
        assert_eq!(s.capture_workspace().unwrap().history, original.history);
        s.dispatch(UiAction::MeasureHeader {
            height: 60.,
            items: vec![],
        })
        .unwrap();
        assert_eq!(s.capture_workspace().unwrap().history, original.history);
        let id = model.zones[0][0].id;
        s.dispatch(
            HeaderAction::Move {
                id,
                zone: HeaderZone::Right,
                before: None,
            }
            .action(),
        )
        .unwrap();
        assert_eq!(
            s.capture_workspace().unwrap().history.head.generation,
            original.history.head.generation
        );
        assert!(!s.command(CommandId::UndoWorkspace).enabled);
        assert!(s.state.customization.header_editing);
        assert_eq!(s.state.workspace.layout.header_presentation.height, 60.);
        assert_eq!(
            s.state.workspace.layout.header.location(id).unwrap().0,
            HeaderZone::Right
        );
        assert!(s.state.customization.header_editing);
        let before = s.capture_workspace().unwrap();
        assert!(
            s.dispatch(
                HeaderAction::Move {
                    id,
                    zone: HeaderZone::Center,
                    before: Some(9999)
                }
                .action()
            )
            .is_err()
        );
        assert_eq!(s.capture_workspace().unwrap(), before);
        s.dispatch(HeaderAction::CanvasInfo { visible: false }.action())
            .unwrap();
        assert_eq!(s.capture_workspace().unwrap().history, original.history);
        invoke(&mut s, CommandId::CustomizeWorkspaceUi);
        s.dispatch(HeaderAction::Cancel.action()).unwrap();
        assert_eq!(s.state.workspace.layout.header, model);
        assert!(s.state.workspace.layout.canvas_info.visible);
        assert!(!s.state.customization.header_editing);
        assert_eq!(s.capture_workspace().unwrap().history, original.history);
        s.dispatch(HeaderAction::Edit { editing: true }.action())
            .unwrap();
        s.dispatch(
            HeaderAction::Move {
                id,
                zone: HeaderZone::Right,
                before: None,
            }
            .action(),
        )
        .unwrap();
        s.dispatch(HeaderAction::CanvasInfo { visible: false }.action())
            .unwrap();
        s.dispatch(HeaderAction::Edit { editing: false }.action())
            .unwrap();
        let saved = s.capture_workspace().unwrap();
        saved.validate_structure().unwrap();
        assert!(!saved.history.layout().canvas_info.visible);
        assert_eq!(saved.history.head.generation, original.history.head.generation + 1);
        assert_eq!(
            saved.history.layout().header_presentation,
            HeaderPresentation::default()
        );
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace.layout.header, model);
        assert!(s.state.workspace.layout.canvas_info.visible);
        invoke(&mut s, CommandId::RedoWorkspace);
        assert_eq!(
            s.state.workspace.layout.header,
            saved.history.layout().header
        );
    }

    #[test]
    fn workspace_picker_cannot_adopt_an_uncommitted_header_baseline() {
        for platform in [Platform::Gtk, Platform::Web] {
            let mut s = session(platform);
            let original = s.capture_workspace().unwrap();
            s.dispatch(HeaderAction::Edit { editing: true }.action())
                .unwrap();
            s.dispatch(
                HeaderAction::SetSize {
                    size: HeaderSize::Large,
                }
                .action(),
            )
            .unwrap();
            s.dispatch(HeaderAction::CanvasInfo { visible: false }.action())
                .unwrap();
            s.begin_workspace_transition().unwrap();
            s.begin_workspace_layout_preview().unwrap();
            s.preview_workspace_layout(&WorkspacePreset::Painter.layout(platform))
                .unwrap();
            assert!(!s.state.customization.header_editing);
            assert_eq!(s.capture_workspace().unwrap().history, original.history);
            s.cancel_workspace_layout_preview();
            s.end_workspace_transition();
            assert_eq!(s.capture_workspace().unwrap().history, original.history);
            assert_eq!(
                s.state.workspace.layout.header,
                original.history.layout().header
            );
            assert_eq!(
                s.state.workspace.layout.canvas_info,
                original.history.layout().canvas_info
            );
        }
    }

    #[test]
    fn native_layout_grid_does_not_change_workspace_captures() {
        let mut app = session(Platform::Gtk);
        let workspace = app.durable_workspace();
        let capture = app.capture_workspace().unwrap();
        for grid in [1., 0.8, 2.] {
            app.state.workspace.layout.layout_grid = grid;
            assert_eq!(app.durable_workspace(), workspace);
            assert_eq!(app.capture_workspace().unwrap(), capture);
            assert_eq!(app.state.workspace.layout.layout_grid, grid);
        }
    }

    #[test]
    fn workspace_bottom_clearance_is_runtime_state_across_history_and_switching() {
        let mut app = session(Platform::Gtk);
        let initial = app.capture_workspace().unwrap();
        let viewport = [1000., 1000.];
        let original = app.layout(viewport);
        let change = app
            .dispatch(UiAction::MeasureWorkspaceBottom { inset: 36. })
            .unwrap();
        assert_ne!(change.regions & regions::LAYOUT, 0);
        assert_eq!(app.capture_workspace().unwrap(), initial);
        assert_eq!(app.state.camera.viewport, [1000, 1000]);
        assert_eq!(app.layout(viewport).viewport, viewport);
        assert_eq!(app.layout(viewport).status.y, original.status.y - 36.);
        assert_eq!(
            app.dispatch(UiAction::MeasureWorkspaceBottom { inset: 36. })
                .unwrap()
                .regions,
            0
        );
        for inset in [-1., f32::NAN, f32::INFINITY, 1_000_000.] {
            assert!(
                app.dispatch(UiAction::MeasureWorkspaceBottom { inset })
                    .is_err()
            );
            assert_eq!(app.state.workspace.layout.bottom_inset, 36.);
        }
        let insets = [72., 140., 38.];
        let change = app.dispatch(UiAction::MeasureTitlebar { insets }).unwrap();
        assert_ne!(change.regions & regions::LAYOUT, 0);
        assert_eq!(app.dispatch(UiAction::MeasureTitlebar { insets }).unwrap().regions, 0);
        assert_eq!(app.capture_workspace().unwrap(), initial);
        for (index, value) in [-1., f32::NAN, 1_000_000.].into_iter().enumerate() {
            let mut invalid = insets;
            invalid[index] = value;
            assert!(app.dispatch(UiAction::MeasureTitlebar { insets: invalid }).is_err());
            assert_eq!(app.state.workspace.layout.titlebar_insets, insets);
        }
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Layers,
            target: DockTarget::Float {
                position: [420., 180.],
            },
            viewport,
        })
        .unwrap();
        invoke(&mut app, CommandId::UndoWorkspace);
        invoke(&mut app, CommandId::RedoWorkspace);
        assert_eq!(app.state.workspace.layout.bottom_inset, 36.);
        let saved = app.capture_workspace().unwrap();
        for revision in saved.history.unsaved.values() {
            assert_eq!(revision.layout.bottom_inset, 0.);
            assert_eq!(revision.layout.titlebar_insets, [0.; 3]);
        }
        app.begin_workspace_transition().unwrap();
        app.begin_workspace_layout_preview().unwrap();
        app.preview_workspace_layout(initial.history.layout())
            .unwrap();
        assert_eq!(app.state.workspace.layout.bottom_inset, 36.);
        // A window can change its native clearance during a library preview.
        app.dispatch(UiAction::MeasureWorkspaceBottom { inset: 48. })
            .unwrap();
        app.cancel_workspace_layout_preview();
        app.end_workspace_transition();
        assert_eq!(app.state.workspace.layout.bottom_inset, 48.);
        assert_eq!(app.state.workspace.layout.titlebar_insets, insets);
        app.adopt_workspace(PreparedWorkspace::new(saved).unwrap())
            .unwrap();
        assert_eq!(app.state.workspace.layout.bottom_inset, 48.);
        assert_eq!(app.state.workspace.layout.titlebar_insets, insets);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState::default()),
        })
        .unwrap();
        assert_eq!(app.state.workspace.layout.bottom_inset, 48.);
        assert_eq!(app.state.workspace.layout.titlebar_insets, insets);
        let encoded = serde_json::to_value(&app.state.workspace).unwrap();
        assert!(encoded["layout"].get("bottom_inset").is_none());
        assert_eq!(app.durable_workspace().layout.bottom_inset, 0.);
        app.dispatch(UiAction::MeasureWorkspaceBottom { inset: 0. })
            .unwrap();
        app.dispatch(UiAction::MeasureTitlebar { insets: [0.; 3] }).unwrap();
        assert_eq!(
            serde_json::to_value(app.layout(viewport)).unwrap(),
            serde_json::to_value(original).unwrap()
        );
    }

    #[test]
    fn history_preview_never_changes_capture() {
        let mut s = session(Platform::Gtk);
        let starting = s.capture_workspace().unwrap();
        for position in [[410., 170.], [520., 220.]] {
            s.dispatch(UiAction::MovePanel {
                panel: Panel::Layers,
                target: DockTarget::Float { position },
                viewport: [1200., 900.],
            })
            .unwrap();
        }
        invoke(&mut s, CommandId::UndoWorkspace);
        s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
        invoke(&mut s, CommandId::ZenMode);
        let original = s.capture_workspace().unwrap();
        assert!(!original.history.head.redo.is_empty());
        let document = s.engine.document().clone();
        let durable = s.durable_workspace();
        assert!(s.begin_workspace_layout_preview().is_err());
        s.begin_workspace_transition().unwrap();
        s.begin_workspace_layout_preview().unwrap();
        assert!(s.begin_workspace_layout_preview().is_err());
        for layout in [
            starting.history.layout(),
            original.history.layout(),
            starting.history.layout(),
        ] {
            s.preview_workspace_layout(layout).unwrap();
            assert_eq!(durable_layout(&s.state.workspace.layout), *layout);
            assert!(!s.state.workspace.zen_mode);
            assert_eq!(s.capture_workspace().unwrap(), original);
            assert_eq!(s.durable_workspace(), durable);
            assert_eq!(
                s.workspace_layout_generation(),
                Some(original.history.head.generation)
            );
        }
        assert!(s.dispatch(UiAction::SetBrushSize { value: 99. }).is_err());
        s.cancel_workspace_layout_preview();
        s.end_workspace_transition();
        assert_eq!(s.capture_workspace().unwrap(), original);
        assert!(s.state.workspace.zen_mode);
        assert_eq!(s.engine.document(), &document);
        s.begin_workspace_transition().unwrap();
        s.begin_workspace_layout_preview().unwrap();
        s.preview_workspace_layout(starting.history.layout()).unwrap();
        s.adopt_workspace(PreparedWorkspace::new(starting.clone()).unwrap()).unwrap();
        assert_eq!(s.cancel_workspace_layout_preview().regions, 0, "adoption replaces the preview and its baseline");
        s.end_workspace_transition();
        assert_eq!(s.capture_workspace().unwrap().history, starting.history);
    }

    #[test]
    fn history_names_affected_panels_and_toolbars() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::MovePanel {
            panel: Panel::Layers,
            target: DockTarget::Float {
                position: [410., 170.],
            },
            viewport: [1200., 900.],
        })
        .unwrap();
        let history = s.capture_workspace().unwrap().history;
        assert_eq!(
            history.head.current.description.display(s.localization()),
            "Moved Layers panel"
        );
        customize(&mut s, CustomizationAction::SetPanelVisible {
            panel: Panel::Layers,
            visible: false,
        });
        let history = s.capture_workspace().unwrap().history;
        assert_eq!(
            history.head.current.description.display(s.localization()),
            "Hid Layers panel"
        );
        let mut toolbar = s
            .state
            .workspace
            .layout
            .panel(Panel::Toolbar)
            .unwrap()
            .clone();
        if let PanelContent::Toolbar { name, .. } = &mut toolbar.content {
            *name = Some("Inking".into());
        }
        let (panel, _) = s.install_workspace_toolbar(toolbar, None, None, false).unwrap();
        let history = s.capture_workspace().unwrap().history;
        assert_eq!(
            history.head.current.description.display(s.localization()),
            "Added Inking toolbar"
        );
        let mut after = history.layout().clone();
        after.panels.retain(|p| p.id != panel);
        assert_eq!(
            layout_change_description(history.layout(), &after).display(s.localization()),
            "Deleted Inking toolbar"
        );
        let before_settings = s.capture_workspace().unwrap().history;
        s.dispatch(UiAction::SetBrushSize { value: 82. }).unwrap();
        assert_eq!(s.capture_workspace().unwrap().history, before_settings);
    }

    #[test]
    fn managed_window_menu_saves_workspaces_without_separate_layout_controls() {
        let mut s = session(Platform::Gtk);
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(),
            name: "Painting".into(),
            baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), choices: Vec::new(),
        })
        .unwrap();
        let menu = s.workspace_menu();
        assert!(matches!(
            menu.sections[1][0].action,
            Some(UiAction::Invoke {
                command: CommandId::UndoWorkspace
            })
        ));
        assert!(matches!(
            menu.sections[1][1].action,
            Some(UiAction::Invoke {
                command: CommandId::RedoWorkspace
            })
        ));
        assert_eq!(menu.sections[2][0].label, "Workspaces");
        assert!(
            menu.sections[2][0]
                .sections
                .iter()
                .flatten()
                .any(|i| i.label == "Reset All Brushes…")
        );
        assert!(menu.sections[3].iter().any(|i| i.label == "Layers"));
        assert!(
            menu.sections[3]
                .iter()
                .all(|i| !i.label.ends_with(" panel"))
        );
        assert_eq!(menu.sections.len(), 5);
        assert!(matches!(menu.sections[4][0].action, Some(UiAction::Invoke { command: CommandId::Drawings })));
        let workspaces = &menu.sections[2][0];
        assert_eq!(
            workspaces
                .sections
                .iter()
                .skip(1)
                .map(|section| {
                    section
                        .iter()
                        .map(|item| item.label.as_str())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>(),
            vec![
                vec!["New Workspace…", "Manage Workspaces…"],
                vec!["Layout History…", "Restore Starting Layout…"],
                vec!["Reset All Brushes…"],
            ]
        );
        assert_eq!(workspaces.sections[1][1].action, Some(UiAction::WorkspaceManager { command: WorkspaceCommand::Manage }));
        assert!(
            s.command(CommandId::ResetLayout)
                .tooltip
                .contains("Restore Starting Layout")
        );
        assert_eq!(menu.sections[2].len(), 2);
        let toolbars = &menu.sections[2][1];
        assert_eq!(toolbars.label, "Quick Access Toolbars");
        assert!(
            toolbars.sections[0]
                .iter()
                .all(|i| !i.label.ends_with(" toolbar"))
        );
        assert_eq!(toolbars.sections[1][0].label, "New Toolbar…");
        for platform in Platform::ALL {
            s.set_platform(platform);
            let context = s
                .context_menu(ContextTarget::Panel {
                    panel: Panel::Toolbar,
                })
                .unwrap();
            assert!(
                context.sections.iter().flatten().any(|item| matches!(
                    item.action,
                    Some(UiAction::WorkspaceManager {
                        command: WorkspaceCommand::SaveToolbar { .. }
                    })
                )), "{platform:?}"
            );
        }
    }

    #[test]
    fn read_only_workspace_rejects_new_contacts_and_keys_but_finishes_existing_ink() {
        let mut s = session(Platform::Gtk);
        let before = s.engine.document().clone();
        s.set_workspace_read_only(true);
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        s.pen(event(&s, 2, PenPhase::Move, 1.));
        s.pen(event(&s, 3, PenPhase::Up, 1.));
        s.frame(4, 4).unwrap();
        assert_eq!(s.engine.document(), &before);
        let reply = s
            .input(UiInput::Key {
                latin: None,
                key: "b".into(),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
                editing: false,
                divider: None,
            })
            .unwrap();
        assert!(reply.handled && s.interaction.keys.is_empty());
        s.set_workspace_read_only(false);
        s.pen(event(&s, 5, PenPhase::Down, 1.));
        s.frame(6, 6).unwrap();
        s.set_workspace_read_only(true);
        s.pen(event(&s, 7, PenPhase::Up, 1.));
        s.frame(8, 8).unwrap();
        assert_ne!(s.engine.document(), &before);
        s.require_workspace_idle().unwrap();
        s.set_workspace_read_only(false);
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
    }

    #[test]
    fn read_only_workspace_disables_commands_until_it_is_ready() {
        let mut s = session(Platform::Android);
        assert!(s.command_flags(CommandId::OpenDocument).0);
        s.set_workspace_read_only(true);
        assert!(!s.command_flags(CommandId::OpenDocument).0);
        assert!(!s.state.commands.iter().find(|c| c.id == CommandId::OpenDocument).unwrap().enabled);
        assert_eq!(s.disabled_reason_unchecked(CommandId::OpenDocument).as_ref(), "The workspace is still loading");
        assert_eq!(
            s.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap_err(),
            "The workspace is still loading. Try again when it is ready."
        );
        s.set_workspace_read_only(false);
        assert!(s.command_flags(CommandId::OpenDocument).0);
        assert!(s.state.commands.iter().find(|c| c.id == CommandId::OpenDocument).unwrap().enabled);
    }

    #[test]
    fn pending_workspace_adoption_blocks_new_input_without_touching_artwork() {
        let mut s = session(Platform::Gtk);
        let capture = s.capture_workspace().unwrap();
        let before = s.engine.document().clone();
        s.begin_workspace_transition().unwrap();
        assert!(s.begin_workspace_transition().is_err());
        assert!(s.dispatch(UiAction::SetBrushSize { value: 50. }).is_err());
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.document(), &before);
        s.adopt_workspace(PreparedWorkspace::new(capture).unwrap())
            .unwrap();
        s.end_workspace_transition();
        s.dispatch(UiAction::SetBrushSize { value: 50. }).unwrap();
        assert_eq!(s.state.brush.diameter, 50.);
        assert_eq!(s.engine.document(), &before);
    }

    #[test]
    fn reset_all_brushes_preserves_layout_color_tool_and_document() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
        invoke(&mut s, CommandId::Eraser);
        s.dispatch(UiAction::SetBrushOpacity { value: 0.35 })
            .unwrap();
        s.dispatch(UiAction::SetColor {
            rgba: [0.2, 0.4, 0.6, 1.],
        })
        .unwrap();
        invoke(&mut s, CommandId::Move);
        let before = s.capture_workspace().unwrap();
        let document = s.engine.document().clone();
        let editing = s.editing_state();
        assert_eq!(editing.tools.overrides.len(), 2);
        s.reset_brushes().unwrap();
        let after = s.capture_workspace().unwrap();
        let reset = s.editing_state();
        assert!(reset.tools.overrides.is_empty());
        assert_eq!(after.history, before.history);
        assert_eq!(reset.colors, editing.colors);
        assert_eq!(reset.preset, editing.preset);
        assert_eq!(reset.canvas_tool, editing.canvas_tool);
        assert_eq!(s.engine.document(), &document);
        assert_eq!(
            s.state.brush.opacity,
            default_brush(DefaultBrushPreset::Eraser).opacity
        );
        invoke(&mut s, CommandId::Pen);
        assert_eq!(
            s.state.brush.diameter,
            default_brush(DefaultBrushPreset::GPen).diameter
        );
        let unchanged = s.capture_workspace().unwrap();
        s.reset_brushes().unwrap();
        assert_eq!(s.capture_workspace().unwrap(), unchanged);
        s.begin_workspace_transition().unwrap();
        s.begin_workspace_layout_preview().unwrap();
        assert!(s.reset_brushes().is_err());
        s.cancel_workspace_layout_preview();
        s.end_workspace_transition();
    }

    #[test]
    fn library_copies_remap_tiles_and_full_reset_recovers_toolbar_customization() {
        let mut s = session(Platform::Gtk);
        let initial = s.capture_workspace().unwrap();
        let baseline = initial.history.layout().clone();
        let source = baseline
            .panels
            .iter()
            .find(|p| p.id.kind() == PanelKind::Tiles && !p.tiles().is_empty())
            .unwrap()
            .clone();
        let mut library = source.clone();
        if let PanelContent::Toolbar { name, tiles } = &mut library.content {
            *name = Some("Library Tools".into());
            tiles[0].control = ToolbarControl::Size { tenths: 200 };
        }
        s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
        invoke(&mut s, CommandId::ZenMode);
        let working = s.workspace_working_state();
        let (copy, _) = s
            .install_workspace_toolbar(library.clone(), None, None, false)
            .unwrap();
        assert_ne!(copy, source.id);
        assert_eq!(s.state.workspace.layout.panel(source.id).unwrap(), &source);
        let installed = s.state.workspace.layout.panel(copy).unwrap();
        assert_eq!(
            installed.tiles()[0].control,
            ToolbarControl::Size { tenths: 200 }
        );
        assert!(
            installed
                .tiles()
                .iter()
                .all(|tile| source.tiles().iter().all(|old| old.id != tile.id))
        );
        if let PanelContent::Toolbar { tiles, .. } = &mut library.content {
            tiles[0].control = ToolbarControl::Size { tenths: 300 };
        }
        let placement = s.state.workspace.layout.panel_group(copy);
        s.install_workspace_toolbar(library, Some(copy), None, false)
            .unwrap();
        assert_eq!(s.state.workspace.layout.panel_group(copy), placement);
        assert_eq!(s.workspace_working_state(), working);
    }

    #[test]
    fn host_acknowledgements_finish_during_workspace_transition_and_ownership_recovery() {
        let mut s = session(Platform::Gtk);
        for read_only in [false, true] {
            s.set_workspace_read_only(false);
            s.dispatch(UiAction::SetTheme {
                theme: Some(Theme::Dark),
            })
            .unwrap();
            let request = s
                .state
                .requests
                .iter()
                .find(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }))
                .unwrap()
                .id;
            let artwork = s.engine.document().clone();
            if read_only {
                s.set_workspace_read_only(true);
            } else {
                s.begin_workspace_transition().unwrap();
            }
            s.dispatch(UiAction::CompleteRequest {
                id: request,
                error: None,
            })
            .unwrap();
            assert!(!s.state.requests.iter().any(|r| r.id == request));
            let workspace = s.capture_workspace().unwrap();
            let mut settings = s.state.settings.clone();
            settings.theme = Some(Theme::Light);
            s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
            assert_eq!(s.state.settings.theme, Some(Theme::Light));
            assert_eq!(s.capture_workspace().unwrap(), workspace);
            assert!(s.dispatch(UiAction::SetBrushSize { value: 79. }).is_err());
            assert_eq!(s.engine.document(), &artwork);
            s.end_workspace_transition();
        }
    }

    #[test]
    fn replacing_a_toolbar_with_an_empty_library_entry_preserves_placement_and_undo() {
        let mut s = session(Platform::Gtk);
        let before = s.capture_workspace().unwrap();
        let source = before
            .history
            .layout()
            .panels
            .iter()
            .find(|p| p.id.kind() == PanelKind::Tiles && !p.tiles().is_empty())
            .unwrap()
            .clone();
        let placement = s.state.workspace.layout.panel_group(source.id);
        let mut empty = source.clone();
        if let PanelContent::Toolbar { name, tiles } = &mut empty.content {
            *name = Some("Empty Library Toolbar".into());
            tiles.clear();
        }
        let artwork = s.engine.document().clone();
        s.install_workspace_toolbar(empty, Some(source.id), None, false)
            .unwrap();
        assert!(
            s.state
                .workspace
                .layout
                .panel(source.id)
                .unwrap()
                .tiles()
                .is_empty()
        );
        assert_eq!(s.state.workspace.layout.panel_group(source.id), placement);
        assert_eq!(s.workspace_working_state(), before.working);
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace.layout.panel(source.id).unwrap(), &source);
        invoke(&mut s, CommandId::RedoWorkspace);
        assert!(
            s.state
                .workspace
                .layout
                .panel(source.id)
                .unwrap()
                .tiles()
                .is_empty()
        );
        assert_eq!(s.workspace_working_state(), before.working);
        assert_eq!(s.engine.document(), &artwork);
    }

    #[test]
    fn durable_workspace_history_resumes_redo_and_keeps_abandoned_revisions() {
        let mut s = session(Platform::Gtk);
        let original = s.state.workspace.layout.clone();
        s.dispatch(UiAction::MovePanel {
            panel: Panel::Sizes,
            target: DockTarget::Float {
                position: [400., 200.],
            },
            viewport: [1200., 900.],
        })
        .unwrap();
        let moved = s.state.workspace.layout.clone();
        s.dispatch(UiAction::SetBrushSize { value: 83. }).unwrap();
        invoke(&mut s, CommandId::ZenMode);
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace.layout, original);
        assert!(s.state.workspace.zen_mode);
        assert_eq!(s.state.brush.diameter, 83.);
        let captured = s.capture_workspace().unwrap();
        assert_eq!(captured.history.unsaved.len(), 2);
        let encoded = serde_json::to_string(&captured).unwrap();
        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(s.editing_state()).unwrap();
        reopened
            .adopt_workspace(
                PreparedWorkspace::new(serde_json::from_str(&encoded).unwrap()).unwrap(),
            )
            .unwrap();
        let document = reopened.engine.document().clone();
        invoke(&mut reopened, CommandId::RedoWorkspace);
        assert_eq!(reopened.state.workspace.layout, moved);
        assert!(reopened.state.workspace.zen_mode);
        assert_eq!(reopened.state.brush.diameter, 83.);
        invoke(&mut reopened, CommandId::UndoWorkspace);
        reopened
            .dispatch(UiAction::MovePanel {
                panel: Panel::Sizes,
                target: DockTarget::Float {
                    position: [600., 300.],
                },
                viewport: [1200., 900.],
            })
            .unwrap();
        let recovered = reopened.capture_workspace().unwrap();
        assert!(recovered.history.head.redo.is_empty());
        assert!(
            recovered
                .history
                .unsaved
                .values()
                .any(|r| r.layout == moved)
        );
        assert_eq!(reopened.engine.document(), &document);
        assert!(!reopened.engine.can_undo());
    }

    #[test]
    fn workspace_switch_keeps_shared_editing_values_and_document_history() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::AddLayer);
            let document = s.engine.document().clone();
            s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.32 }).unwrap();
            let mut editing = s.editing_state();
            editing.colors.set_rgba([0.1, 0.2, 0.3, 1.]).unwrap();
            editing.mask_colors.set_rgba([0.7, 0.7, 0.7, 1.]).unwrap();
            editing.colors.shape = ColorShape::Triangle;
            editing.colors.readout = ColorReadout::Rgb;
            editing.selection.feather = 8.;
            editing.selection.brush = serde_json::from_value(serde_json::json!({"size": 75.})).unwrap();
            editing.selection.tonal.softness = 0.4;
            editing.region_values.insert("tolerance".into(), 0.31);
            editing.region_sources = [RegionSource::Visible, RegionSource::Editing, RegionSource::Reference];
            editing.gradient = GradientToolSettings {definition:Some(layer_core::GradientDefinition::default()),shape:layer_core::GradientShape::Reflected};
            editing.figure = (FigureShape::Ellipse, FigurePaint::Both);
            let palette = editing.color_library.active;
            let color = editing.colors.definition();
            for name in ["First", "Second"] {
                editing.color_library.apply(ColorLibraryAction::Store { palette, name: name.into(), color }).unwrap();
            }
            editing.color_library.record_use(color);
            s.restore_editing(editing).unwrap();
            let editing = s.editing_state();
            for preset in WorkspacePreset::ALL {
                let mut capture = WorkspaceCapture::from_template(&preset.layout(platform)).unwrap();
                capture.working.zen_mode = preset == WorkspacePreset::Painter;
                let presentation = capture.working.clone();
                s.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
                assert_eq!(s.workspace_working_state(), presentation);
                assert_eq!(s.editing_state(), editing);
                assert_eq!(s.engine.document(), &document);
                assert!(s.engine.can_undo());
                assert_eq!(s.engine.configured_brush().flow, 0.32);
            }
            let mut restored = session(platform);
            restored.restore_editing(serde_json::from_slice(&serde_json::to_vec(&editing).unwrap()).unwrap()).unwrap();
            assert_eq!(restored.editing_state(), editing);
        }
    }

    #[test]
    fn sparse_overrides_only_reset_the_setting_explicitly_edited() {
        let mut s = session(Platform::Gtk);
        let id = s.state.brush.preset;
        let defaults = layer_core::default_brush(preset(id).unwrap());
        let mut saved = s.editing_state();
        saved.tools.overrides.insert(id, [("flow".into(), defaults.flow)].into());
        s.restore_editing(saved).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 91. }).unwrap();
        assert_eq!(
            s.editing_state().tools.overrides[&id]["flow"],
            defaults.flow
        );
        s.dispatch(UiAction::SelectBrush {
            id: Tool::Eraser.default_preset(),
        })
        .unwrap();
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        assert_eq!(s.state.brush.diameter, 91.);
        s.dispatch(UiAction::SetToolSetting {
            id: "flow".into(),
            value: defaults.flow,
        })
        .unwrap();
        assert!(!s.editing_state().tools.overrides[&id].contains_key("flow"));
        s.dispatch(UiAction::SetBrushSize {
            value: defaults.diameter,
        })
        .unwrap();
        assert!(s.editing_state().tools.overrides.is_empty());
        assert_eq!(s.capture_workspace().unwrap().history.unsaved.len(), 1);
    }

    #[test]
    fn workspace_adoption_rejects_invalid_state_and_active_artwork_without_side_effects() {
        let mut s = session(Platform::Gtk);
        let captured = s.capture_workspace().unwrap();
        let mut invalid = captured.clone();
        invalid.history.head.current.id.clear();
        assert!(PreparedWorkspace::new(invalid).is_err());
        let before = s.editing_state();
        let mut invalid = before.clone();
        invalid.tools.overrides.insert(0, [("future_setting".into(), 0.2)].into());
        assert!(s.restore_editing(invalid).is_err());
        assert_eq!(s.editing_state(), before);
        let prepared = PreparedWorkspace::new(captured.clone()).unwrap();
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        let document = s.engine.document().clone();
        let working = s.workspace_working_state();
        assert!(s.adopt_workspace(prepared).is_err());
        assert_eq!(s.engine.document(), &document);
        assert_eq!(s.workspace_working_state(), working);
        s.pen(event(&s, 2, PenPhase::Cancel, 0.));
        s.frame(3, 3).unwrap();
        s.workspace_history.begin(&s.state.workspace);
        assert!(s.capture_workspace().is_err());
        assert!(
            s.adopt_workspace(PreparedWorkspace::new(captured).unwrap())
                .is_err()
        );
        s.workspace_history.cancel(&mut s.state.workspace);
    }

    #[test]
    fn document_save_keeps_sources_and_tracks_the_saved_undo_state() {
        let mut s = UiSession::new(
            Recorder { tiled_sources: true, ..Default::default() },
            Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            [1000, 1000],
            Platform::Gtk,
        )
        .unwrap();
        let source = layer_core::color::source::rgba8_source([1, 1], |_, _| [200, 20, 90, 128]);
        s.import_layer_source("Image", std::sync::Arc::unwrap_or_clone(source)).unwrap();
        let occurrence = s.engine.document().working.occurrence.unwrap();
        let image = match s.engine.document().scene().occurrence(occurrence).unwrap().content { OccurrenceContent::Paint(paint) => paint, _ => unreachable!() };
        let identity = s.engine.document().artwork.paint.id(image).unwrap();
        let retained = |artwork: &layer_core::Artwork| artwork.paint.get(artwork.paint.resolve(identity).unwrap()).unwrap().base.as_ref().unwrap().image.storage().clone();
        assert!(s.state.document_file.modified);
        invoke(&mut s, CommandId::SaveDocument);
        let id = s.files.pending.as_ref().unwrap().0;
        assert!(s.complete_document_request(id, Ok(true)).is_err());
        let location = DocumentLocation {
            uri: "file:///drawing.capy".into(),
            name: "drawing.capy".into(),
        };
        assert!(s.retarget_project_save(id, location.clone()).is_err());
        let first = DocumentLocation {
            uri: "file:///first.capy".into(),
            name: "first.capy".into(),
        };
        let project = s.capture_project_save(id, first).unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &retained(&project.artwork),
            &retained(&s.engine.document().artwork)
        ));
        assert!(s.capture_project_save(id, location.clone()).is_err());
        let invalid = DocumentLocation { uri: String::new(), ..location.clone() };
        assert!(s.retarget_project_save(id, invalid).is_err());
        assert!(s.retarget_project_save(id + 1, location.clone()).is_err());
        s.retarget_project_save(id, location.clone()).unwrap();
        // The writer holds its snapshot while drawing/editing continues.
        invoke(&mut s, CommandId::AddLayer);
        s.complete_document_request(id, Ok(true)).unwrap();
        assert_eq!(s.state.document_file.location, Some(location));
        assert_eq!(s.state.tabs[0].title, "drawing.capy");
        assert!(s.state.document_file.modified);
        invoke(&mut s, CommandId::Undo);
        assert!(!s.state.document_file.modified);
        invoke(&mut s, CommandId::Redo);
        assert!(s.state.document_file.modified);
        let stream = package_bytes(&project);
        let decoded = reopen_capture(&project);
        let reopened = UiSession::from_project(
            Recorder { tiled_sources: true, ..Default::default() },
            decoded,
            s.state.document_file.location.clone(),
            [800, 600],
            Platform::Gtk,
        )
        .unwrap();
        assert!(!reopened.state.document_file.modified);
        assert_eq!(retained(&reopened.engine.document().artwork), retained(&project.artwork));
        let reopened_stream = package_bytes(&reopened.capture_artwork().unwrap());
        assert_eq!(reopened_stream, stream);
    }

    #[test]
    fn prepared_drawings_validate_their_location_and_reject_edited_relocation() {
        let project = crate::new_drawing(64, 48, &Localizer::shared(UiLanguage::English)).unwrap();
        let mut s = UiSession::from_project(Recorder::default(), project, None, [800, 600], Platform::Gtk).unwrap();
        let location = |uri: &str, name: &str| DocumentLocation { uri: uri.into(), name: name.into() };
        for (uri, name) in [("", "a.capy"), ("file:///a.capy", ""), ("file:///a\0.capy", "a.capy"), ("file:///a.capy", "a\n")] {
            assert!(s.initialize_document_location(Some(location(uri, name))).is_err());
        }
        s.initialize_document_location(Some(location("file:///a.capy", "a.capy"))).unwrap();
        assert_eq!(s.state.document_file.title(), "a.capy");
        assert!(!s.state.document_file.modified);
        invoke(&mut s, CommandId::AddLayer);
        assert!(s.initialize_document_location(None).is_err());
    }

    #[test]
    fn normal_parking_keeps_unsubmitted_ink_and_restores_the_same_editor() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        assert!(s.park_document().is_err());
        assert!(!s.rendering_suspended());
        s.frame(10_000_000, 18_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        assert!(s.park_document().is_err());
        s.pen(event(&s, 2, PenPhase::Up, 0.7));
        assert!(s.park_document().is_err());
        s.frame(30_000_000, 38_000_000).unwrap();
        let saved = s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).unwrap().id;
        s.dispatch(UiAction::CompleteRequest { id: saved, error: None }).unwrap();
        let document = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        s.park_document().unwrap();
        assert!(s.rendering_suspended());
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(!s.rendering_suspended());
        assert_eq!(s.engine.document(), &document);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Redo);
        assert_live_artwork_eq(s.engine.document(), &document);
    }

    #[test]
    fn renderer_replacement_retains_saved_checkpoint_history_and_live_contact() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        let checkpoint = s.engine.checkpoint();
        let layer = s.engine.document().working.occurrence.unwrap();
        let target = s.engine.document().scene().source_target(layer).unwrap();
        let root = s.engine.document().target_raster(target).unwrap().clone();
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        s.frame(10_000_000, 18_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(s.engine.has_active_stroke());
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.document().working.occurrence, Some(layer));
        assert_eq!(*s.engine.document().target_raster(target).unwrap(), root);
        assert!(s.state.document_file.modified);
        s.frame(20_000_000, 28_000_000).unwrap();
        assert!(s.renderer_mut().dabs > 0);
        s.pen(event(&s, 2, PenPhase::Up, 0.7));
        s.frame(30_000_000, 38_000_000).unwrap();
        assert!(!s.engine.has_active_stroke());
        let committed = s.engine.document().target_raster(target).unwrap().clone();
        assert_ne!(committed.identity(), root.identity());
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(*s.engine.document().target_raster(target).unwrap(), root);
        invoke(&mut s, CommandId::Undo);
        assert!(!s.state.document_file.modified);
        invoke(&mut s, CommandId::Redo);
        assert!(s.state.document_file.modified);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(*s.engine.document().target_raster(target).unwrap(), committed);
    }

    #[test]
    fn a_contact_on_a_clean_document_announces_the_modification_when_it_finishes() {
        let mut s = session(Platform::Android);
        s.frame(0, 0).unwrap();
        let revision = s.state.revision;
        s.pen(event(&s, 1, PenPhase::Down, 0.3));
        let change = s.frame(10_000_000, 18_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        assert!(s.state.document_file.modified);
        assert_eq!(change.regions & regions::DOCUMENT, 0);
        assert_ne!(change.regions & regions::SETTINGS, 0);
        assert!(s.state.settings.pen_seen);
        assert!(s.state.revision > revision, "first admitted pen publishes its detected state once");
        let revision = s.state.revision;
        s.pen(event(&s, 1, PenPhase::Up, 0.3));
        let change = s.frame(20_000_000, 28_000_000).unwrap();
        assert!(!s.engine.has_active_stroke());
        assert!(s.state.document_file.modified);
        assert_ne!(change.regions & regions::DOCUMENT, 0);
        assert!(s.state.revision > revision);
    }

    #[test]
    fn save_during_contact_uses_the_committed_boundary_and_keeps_live_ink_dirty() {
        let mut s = session(Platform::Gtk);
        let target = s.engine.document().drawing_target().unwrap();
        let SourceTarget::Paint(paint) = target else { unreachable!() };
        let identity = s.engine.document().artwork.paint.id(paint).unwrap();
        let initial = s.engine.document().target_raster(target).unwrap().identity();
        s.pen(event(&s, 1, PenPhase::Down, 0.3));
        s.frame(10_000_000, 18_000_000).unwrap();
        assert!(s.state.document_file.modified);
        assert!(s.command(CommandId::SaveDocument).enabled);
        assert!(s.request_document_close().is_err());
        invoke(&mut s, CommandId::SaveDocument);
        let id = s.state.requests.last().unwrap().id;
        let snapshot = s
            .capture_project_save(
                id,
                DocumentLocation {
                    uri: "file:///tmp/active.capy".into(),
                    name: "active.capy".into(),
                },
            )
            .unwrap();
        assert_eq!(snapshot.artwork.paint.get(paint).unwrap().raster.identity(), initial);
        let recovery = s.capture_artwork().unwrap();
        let worker = std::thread::spawn(move || {
            reopen_capture(&recovery)
        });
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(
            s.state.document_file.modified,
            "save must not acknowledge active samples"
        );
        s.pen(event(&s, 2, PenPhase::Up, 0.7));
        s.frame(20_000_000, 28_000_000).unwrap();
        assert!(s.state.document_file.modified);
        let recovered = worker.join().unwrap();
        assert!(recovered.artwork.paint.get(recovered.artwork.paint.resolve(identity).unwrap()).unwrap().raster.is_empty());
        let committed = s.engine.document().target_raster(target).unwrap().identity();
        assert_ne!(committed, initial);
        invoke(&mut s, CommandId::Undo);
        assert!(!s.state.document_file.modified);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), committed);
        assert!(s.state.document_file.modified);
    }

    #[test]
    fn in_place_new_and_open_share_unsaved_and_save_completion_policy() {
        let mut s = session(Platform::Gtk);
        s.set_document_replacement(true);
        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::NewDocument);
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Cancel).unwrap();
        assert!(s.files.pending.is_none());
        assert!(s.state.document_file.modified);
        invoke(&mut s, CommandId::OpenDocument);
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Save).unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        s.capture_project_save(
            id,
            DocumentLocation {
                uri: "file:///fixture.capy".into(),
                name: "fixture.capy".into(),
            },
        )
        .unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(!s.state.document_file.modified);
        assert!(!s.state.document_file.close_ready);
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::Document {
                request: DocumentRequest::Open
            }
        ));
        let id = s.files.pending.as_ref().unwrap().0;
        s.complete_document_request(id, Ok(false)).unwrap();
        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::NewDocument);
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Discard)
            .unwrap();
        assert!(
            s.state.document_file.modified,
            "The host has not replaced the document yet"
        );
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::Document {
                request: DocumentRequest::New
            }
        ));
    }

    #[test]
    fn closing_while_another_drawing_opens_keeps_both_drawings() {
        for opening in [false, true] {
            let mut s = session(Platform::Web);
            s.request_document_open(opening).unwrap();
            let id = s.files.pending.as_ref().unwrap().0;
            s.refresh_commands();
            assert!(!s.command(CommandId::CloseDocument).enabled);
            assert!(s.request_document_close().is_err());
            s.complete_document_request(id, Ok(true)).unwrap();
            assert!(!s.state.document_file.close_ready, "the opened drawing never closes the one that requested it");
            s.refresh_commands();
            assert!(s.command(CommandId::CloseDocument).enabled);
            s.request_document_close().unwrap();
            assert!(s.state.document_file.close_ready);
        }
    }

    #[test]
    fn close_save_cancel_failure_and_concurrent_edits_never_discard_work() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        let location = DocumentLocation {
            uri: "file:///drawing.capy".into(),
            name: "drawing.capy".into(),
        };
        for outcome in [Ok(false), Err("Disk full".into())] {
            s.request_document_close().unwrap();
            let id = s.files.pending.as_ref().unwrap().0;
            s.respond_document_close(id, CloseDecision::Save).unwrap();
            let id = s.files.pending.as_ref().unwrap().0;
            s.capture_project_save(id, location.clone()).unwrap();
            s.complete_document_request(id, outcome).unwrap();
            assert!(s.state.document_file.modified);
            assert!(!s.state.document_file.close_ready);
            assert!(!s.state.document_file.busy);
        }
        s.request_document_close().unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Cancel).unwrap();
        assert!(!s.state.document_file.close_ready);
        invoke(&mut s, CommandId::SaveDocument);
        let id = s.files.pending.as_ref().unwrap().0;
        s.capture_project_save(id, location.clone()).unwrap();
        s.request_document_close().unwrap(); // do not interrupt the write
        invoke(&mut s, CommandId::AddLayer);
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.state.document_file.modified);
        assert!(!s.state.document_file.close_ready);
        let id = s.files.pending.as_ref().unwrap().0;
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::Document {
                request: DocumentRequest::ConfirmClose { .. }
            }
        ));
        s.respond_document_close(id, CloseDecision::Save).unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        s.capture_project_save(id, location).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.state.document_file.close_ready);
        assert!(!s.state.document_file.modified);
    }

    #[test]
    fn export_snapshot_freezes_the_master_without_acknowledging_save() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        s.engine.render_frame_at(1_000_000_000).unwrap();
        s.engine.render_frame_at(2_500_000_000).unwrap();
        let checkpoint = s.engine.checkpoint();
        assert!(s.capture_project_export(123).is_err());
        invoke(&mut s, CommandId::ExportDocument);
        let id = s.state.requests.last().unwrap().id;
        let export = s.capture_project_export(id).unwrap();
        let captured = Document::from_artwork((*export.capture.artwork).clone()).unwrap();
        let mut expected = s.engine.document().clone();
        expected.artwork.outputs.get_mut(expected.artwork.default_output).unwrap().context = captured.output().context.clone();
        assert_live_artwork_eq(&captured, &expected);
        assert_eq!(export.capture.checkpoint.edit_checkpoint, checkpoint);
        assert_eq!(captured.output().context.elapsed, 1.5);
        assert_eq!(export.time, 1.5);
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.state.document_file.modified);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert!(s.state.document_file.location.is_none());
        invoke(&mut s, CommandId::ExportDocument);
        let id = s.state.requests.last().unwrap().id;
        s.complete_document_request(id, Ok(false)).unwrap();
        assert!(s.state.document_file.modified);
        assert!(s.state.host_error.is_none());
        expected.artwork.outputs.get_mut(expected.artwork.default_output).unwrap().context = s.engine.document().output().context.clone();
        assert_live_artwork_eq(s.engine.document(), &expected);
    }

    #[test]
    fn file_requests_are_single_flight_and_new_open_do_not_replace_artwork() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        let document = s.engine.document().clone();
        for command in [
            CommandId::NewDocument,
            CommandId::OpenDocument,
            CommandId::ExportDocument,
        ] {
            invoke(&mut s, command);
            let id = s.files.pending.as_ref().unwrap().0;
            assert!(s.request_save(false).is_err());
            assert!(
                s.dispatch(UiAction::CompleteRequest { id, error: None })
                    .is_err()
            );
            s.complete_document_request(id, Ok(true)).unwrap();
            assert_eq!(s.engine.document(), &document);
            assert!(s.state.document_file.modified);
            assert!(s.complete_document_request(id, Ok(true)).is_err());
        }
        s.request_document_close().unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Discard)
            .unwrap();
        assert!(s.state.document_file.close_ready);
        assert_eq!(s.engine.document(), &document);
        assert!(new_drawing(0, 10, &Localizer::shared(UiLanguage::English)).is_err());
        assert!(new_drawing(10, 8193, &Localizer::shared(UiLanguage::English)).is_err());
        assert_eq!(new_drawing(512, 128, &Localizer::shared(UiLanguage::English)).unwrap().composition().size[0], 512);
    }

    #[test]
    fn save_completion_during_a_live_stroke_defers_close_until_pen_up() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::SaveDocument);
        let id = s.state.requests.last().unwrap().id;
        s.capture_project_save(
            id,
            DocumentLocation {
                uri: "file:///live.capy".into(),
                name: "live.capy".into(),
            },
        )
        .unwrap();
        s.request_document_close().unwrap();
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        s.frame(10_000_000, 18_000_000).unwrap();
        let saved = s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).unwrap().id;
        s.dispatch(UiAction::CompleteRequest { id: saved, error: None }).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(!s.state.document_file.close_ready);
        assert!(s.state.requests.is_empty());
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        s.frame(20_000_000, 28_000_000).unwrap();
        assert!(s.state.document_file.modified);
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::Document {
                request: DocumentRequest::ConfirmClose { .. }
            }
        ));
    }

    #[test]
    fn navigator_drags_without_jump_and_outside_click_recenters() {
        let mut s = UiSession::new(
            Recorder::default(),
            Document::new(layer_core::PortableId::random(), 2048, 1536, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            [1000, 1000],
            Platform::Gtk,
        )
        .unwrap();
        s.state.camera.work_area = [200.0, 50.0, 400.0, 300.0];
        s.state.camera.zoom = 2.0;
        s.state.camera.rotation = 0.3;
        s.state.camera.center_on([1000.0, 700.0]);
        let doc_revision = s.engine.document().revision;
        for flipped in [[false, false], [true, false], [false, true], [true, true]] {
            s.state.camera.flipped = flipped;
            s.state.camera.center_on([1000.0, 700.0]);
            let doc = s.engine.document();
            let g =
                NavigatorGeometry::new(&s.state.camera, doc.composition().size, [264.0, 200.0])
                    .unwrap();
            let middle = [
                g.work_area.iter().map(|p| p[0]).sum::<f32>() * 0.25 + 2.0,
                g.work_area.iter().map(|p| p[1]).sum::<f32>() * 0.25,
            ];
            let action = |phase, position| UiAction::Navigator {
                phase,
                position,
                viewport: [264.0, 200.0],
            };
            let before = s.state.camera.translation;
            s.dispatch(action(ContactPhase::Down, middle)).unwrap();
            assert!(
                before
                    .into_iter()
                    .zip(s.state.camera.translation)
                    .all(|(a, b)| (a - b).abs() < 0.001)
            );
            let moved = [middle[0] + 16.0, middle[1] + 8.0];
            s.dispatch(action(ContactPhase::Move, moved)).unwrap();
            let [x, y] = s.state.camera.work_area_center();
            let center = s
                .state
                .camera
                .input_transform()
                .map(layer_core::Point { x, y });
            assert!((center.x - 1128.0).abs() < 0.001 && (center.y - 764.0).abs() < 0.001);
            s.dispatch(action(ContactPhase::Up, moved)).unwrap();
            let before = s.state.camera.clone();
            s.dispatch(action(ContactPhase::Move, middle)).unwrap();
            assert_eq!(s.state.camera, before);
            let point = [g.image.x + 5.0, g.image.y + 5.0];
            s.dispatch(action(ContactPhase::Down, point)).unwrap();
            let center = s
                .state
                .camera
                .input_transform()
                .map(layer_core::Point { x, y });
            let expected = g.document_point(point);
            assert!(
                (center.x - expected[0]).abs() < 0.001 && (center.y - expected[1]).abs() < 0.001
            );
            s.dispatch(action(ContactPhase::Cancel, point)).unwrap();
        }
        for id in [
            CommandId::ZoomIn,
            CommandId::ZoomOut,
            CommandId::RotateLeft,
            CommandId::RotateRight,
            CommandId::FlipHorizontal,
            CommandId::FlipVertical,
        ] {
            let change = invoke(&mut s, id);
            assert!(change.canvas_wake && change.regions & regions::CAMERA != 0);
        }
        assert_eq!(s.engine.document().revision, doc_revision);
    }

    #[test]
    fn editing_region_reads_constant_fill_without_authored_appearance_or_history_changes() {
        use layer_core::{Edit, authored::{CoverageSource, MaskUse, RecordChange, SceneScope}};
        for masked in [false, true] {
            let mut s = session(Platform::Gtk);
            let handle = occurrence_handle(2).unwrap();
            s.dispatch(UiAction::SelectLayer { id: 2 }).unwrap();
            let document = s.engine.document();
            let mut occurrence = document.scene().occurrence(handle).unwrap().clone();
            let program = layer_core::bundled_effect_catalog().get("solid_color").unwrap().program();
            let instance = layer_core::EffectInstance::new(program.clone());
            let application = RecordChange::insert(&document.artwork.effects, layer_core::EffectApplication::new(program, instance.values, document.composition().size));
            occurrence.content = layer_core::authored::OccurrenceContent::Effect(application.handle);
            occurrence.visible = false;
            occurrence.opacity = 0.25;
            occurrence.blend = layer_core::LayerBlend::Multiply;
            occurrence.attachment = layer_core::Attachment::Clip;
            occurrence.locked = true;
            let root = document.composition().result;
            let mut stack = document.artwork.stacks.get(root).unwrap().clone();
            stack.entries.swap(0, 1);
            let mut edits = vec![Edit::Effect(application), Edit::Stack(RecordChange::replace(&document.artwork.stacks, root, Some(stack)).unwrap())];
            if masked {
                let coverage = RecordChange::insert(&document.artwork.coverage, CoverageSource {
                    domain: document.composition().size, default_coverage: 0.,
                    raster: Default::default(), operations: Default::default(),
                });
                occurrence.mask = Some(MaskUse { source: coverage.handle, enabled: true, linked: true,
                    inverted: false, offset: [0, 0] });
                edits.push(Edit::Coverage(coverage));
            }
            edits.push(Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, handle, Some(occurrence)).unwrap()));
            s.layer_edit(Edit::Batch(edits)).unwrap();
            s.dispatch(UiAction::Layer { action: LayerAction::Tool {
                tool: LayerCanvasTool::SelectColor { source: crate::RegionSource::Editing },
            } }).unwrap();
            let artwork = s.engine.document().artwork.clone();
            let working = s.engine.document().working.clone();
            let checkpoint = s.engine.checkpoint();
            assert!(s.engine.document().drawing_target().is_none());
            assert!(s.engine.document().active_target().is_none());
            pen_at(&mut s, 10, PenPhase::Down, [48., 72.]);
            pen_at(&mut s, 11, PenPhase::Up, [48., 72.]);
            s.frame(1, 1).unwrap();
            assert_eq!(s.renderer_mut().region_requests.len(), 1);
            let request = s.renderer_mut().region_requests.last().unwrap().clone();
            let layer_render::RegionSource::Scene { snapshot, scope } = &request.source else { panic!("constant fill scene"); };
            assert_eq!(scope, &SceneScope::Members(vec![handle].into()));
            let occurrence = snapshot.view().occurrence(handle).unwrap();
            assert!(occurrence.visible && occurrence.opacity == 1.);
            assert_eq!(occurrence.blend, layer_core::LayerBlend::Normal);
            assert!(occurrence.attachment == layer_core::Attachment::None && occurrence.mask.is_none());
            assert_eq!(snapshot.view().effect(handle).unwrap(), s.engine.document().scene().effect(handle).unwrap());
            assert_eq!(s.engine.document().artwork, artwork);
            assert_eq!(s.engine.document().working, working);
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn connected_tools_share_sources_history_and_stale_reply_policy() {
        use layer_core::{Edit, Selection, SelectionPixels, authored::{RecordChange,SceneScope}};
        use layer_render::{RegionResult, RegionSource};
        use std::sync::Arc;
        let coverage =
            Arc::new(SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444]).unwrap());
        let mut s = session(Platform::Gtk);
        let send = |s: &mut UiSession<Recorder>, phase| {
            pen_at(s, 10, phase, [48., 72.]);
        };
        invoke(&mut s, CommandId::AutoSelect);
        assert_eq!(s.state.tool_set.subtools.len(), 8);
        assert_eq!(s.state.tool_settings[0].id, "tolerance");
        assert_eq!(s.state.tool_settings.len(), 2);
        assert!(s.region_tools.refinement.smooth_edges);
        invoke(&mut s, CommandId::CloseGapsOff);
        invoke(&mut s, CommandId::EdgesGrowShrink);
        s.dispatch(UiAction::SetToolSetting { id: "edge_offset".into(), value: -2. }).unwrap();
        assert_eq!(s.state.tool_settings.iter().find(|c| c.id == "edge_offset").unwrap().value, -2.);
        let refinement = s.region_tools.refinement;
        for (id, value) in [
            ("edge_offset", 33.),
            ("edge_offset", -33.),
            ("edge_offset", 1.5),
            ("gap_closing", 0.),
            ("expansion", 0.),
            ("smoothing", f32::NAN),
        ] {
            assert!(
                s.dispatch(UiAction::SetToolSetting {
                    id: id.into(),
                    value
                })
                .is_err()
            );
            assert_eq!(s.region_tools.refinement, refinement);
        }
        send(&mut s, PenPhase::Down);
        send(&mut s, PenPhase::Up);
        assert!(s.frame_demand() != layer_render::FrameDemand::Wait);
        s.frame(1, 1).unwrap();
        let request = s.renderer_mut().region_requests[0].clone();
        assert_eq!(request.position, [48, 72]);
        assert_eq!(request.refinement, refinement);
        let RegionSource::Scene {snapshot,scope}= &request.source.sources()[0] else{panic!("visible scene snapshot")};
        assert_eq!(scope,&SceneScope::All);
        assert_eq!(snapshot.artwork,s.engine.document().artwork);
        assert!(request.limit.is_none());
        s.renderer_mut().region_reply = Some(RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id: request.request_id,
            pixels: coverage.clone(),
        });
        assert!(
            s.frame(2, 2).unwrap().canvas_wake,
            "reply schedules the frame that displays the selection"
        );
        assert_eq!(
            s.engine.document().working.selection,
            Some(Selection::pixels(coverage.clone()))
        );
        s.frame(3, 3).unwrap();
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        invoke(&mut s, CommandId::Redo);
        assert!(s.engine.document().working.selection.is_some());

        let id = s.engine.document().working.occurrence.unwrap();
        let target=s.engine.document().scene().source_target(id).unwrap();
        let mut occurrence=s.engine.document().scene().occurrence(id).unwrap().clone();
        occurrence.offset=[8, 12];
        let edit=Edit::Occurrence(RecordChange::replace(&s.engine.document().artwork.occurrences,id,Some(occurrence)).unwrap());
        s.layer_edit(edit).unwrap();
        s.frame(4, 4).unwrap();
        invoke(&mut s, CommandId::Fill);
        invoke(&mut s, CommandId::SelectionEditing);
        s.dispatch(UiAction::SetToolSetting {
            id: "tolerance".into(),
            value: 0.2,
        })
        .unwrap();
        send(&mut s, PenPhase::Down);
        send(&mut s, PenPhase::Up);
        s.frame(5, 5).unwrap();
        let request = s.renderer_mut().region_requests.last().unwrap().clone();
        assert_eq!(request.position, [48, 72], "placed layer reads use document coordinates");
        let RegionSource::Scene {snapshot,scope}= &request.source else{panic!("raw scene snapshot")};
        assert_eq!(scope,&SceneScope::Raw(target));
        assert_eq!(snapshot.artwork,s.engine.document().artwork);
        assert_eq!(request.tolerance, 0.2);
        assert_eq!(
            request.refinement, refinement,
            "Fill uses the same Rust settings"
        );
        assert_eq!(
            request.limit.as_ref().unwrap().affine,
            layer_core::Affine::IDENTITY
        );
        s.renderer_mut().region_reply = Some(RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id: request.request_id,
            pixels: coverage.clone(),
        });
        assert!(s.frame(6, 6).unwrap().canvas_wake);
        let operation = &s.engine.document().target_operations(target).unwrap()[0];
        assert_eq!(
            operation.coverage.selection,
            Some(Selection::pixels(coverage.clone()).translated(Point { x: -8., y: -12. })),
            "document-space placed pixels convert to target-local coverage once"
        );
        s.frame(7, 7).unwrap();
        invoke(&mut s, CommandId::Undo);
        assert!(
            s.engine.document().target_operations(target).unwrap().is_empty()
        );

        // Esc cancels the gesture/request; changing tools also rejects an
        // already submitted reply. Neither creates an empty history entry.
        invoke(&mut s, CommandId::AutoSelect);
        send(&mut s, PenPhase::Down);
        assert!(s.cancel_layer_gesture().unwrap());
        send(&mut s, PenPhase::Up);
        s.frame(8, 8).unwrap();
        assert_eq!(s.renderer_mut().region_requests.len(), 2);
        send(&mut s, PenPhase::Down);
        send(&mut s, PenPhase::Up);
        s.frame(9, 9).unwrap();
        let request = s.renderer_mut().region_requests.last().unwrap().clone();
        let before = s.engine.document().working.selection.clone();
        invoke(&mut s, CommandId::Hand);
        s.renderer_mut().region_reply = Some(RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id: request.request_id,
            pixels: coverage.clone(),
        });
        s.frame(10, 10).unwrap();
        assert_eq!(s.engine.document().working.selection, before);
        assert!(!s.region_tools.busy());

        invoke(&mut s, CommandId::AutoSelect);
        invoke(&mut s, CommandId::SelectionReference);
        s.set_references([id].into()).unwrap();
        send(&mut s, PenPhase::Down);
        send(&mut s, PenPhase::Up);
        s.frame(12, 12).unwrap();
        let request = s.renderer_mut().region_requests.last().unwrap().clone();
        assert_eq!(
            request.position,
            [48, 72],
            "reference composition uses document coordinates"
        );
        let RegionSource::Scene {snapshot,scope} = &request.source.sources()[0] else {
            panic!("reference snapshot")
        };
        assert_eq!(
            snapshot.view().with_scope(scope).order().iter().copied().filter(|h| snapshot.view().with_scope(scope).includes(*h) && snapshot.view().occurrence(*h).unwrap().visible).collect::<Vec<_>>(),
            [id]
        );
        s.renderer_mut().region_reply = Some(RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id: request.request_id,
            pixels: coverage.clone(),
        });
        s.frame(13, 13).unwrap();
        assert_eq!(
            s.engine.document().working.selection.as_ref().unwrap().affine,
            layer_core::Affine::IDENTITY
        );

        // Parameter edits during async detection apply only to the next fill.
        invoke(&mut s, CommandId::Fill);
        s.dispatch(UiAction::SetToolSetting {
            id: "opacity".into(),
            value: 0.25,
        })
        .unwrap();
        send(&mut s, PenPhase::Down);
        send(&mut s, PenPhase::Up);
        s.frame(14, 14).unwrap();
        let request = s.renderer_mut().region_requests.last().unwrap().clone();
        s.dispatch(UiAction::SetToolSetting {
            id: "opacity".into(),
            value: 0.75,
        })
        .unwrap();
        s.renderer_mut().region_reply = Some(RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id: request.request_id,
            pixels: coverage.clone(),
        });
        s.frame(15, 15).unwrap();
        let layer_core::RasterOperationKind::Fill { color, .. } = s
            .engine
            .document()
            .target_operations(target)
            .unwrap()
            .last()
            .unwrap()
            .kind
        else {
            panic!("fill")
        };
        assert_eq!(color[3], 0.25);
    }

    #[test]
    fn a_wand_request_in_flight_leaves_frames_to_the_renderer_and_holds_speculative_compiles() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AutoSelect);
        pen_at(&mut s, 10, PenPhase::Down, [48., 72.]);
        pen_at(&mut s, 10, PenPhase::Up, [48., 72.]);
        assert!(s.frame_demand() == layer_render::FrameDemand::Work, "a queued tap needs a frame to reach the renderer");
        s.frame(1, 1).unwrap();
        s.frame(2, 2).unwrap();
        assert_eq!(s.renderer_mut().region_requests.len(), 1);
        assert!(s.region_tools.busy());
        assert!(s.frame_demand() != layer_render::FrameDemand::Work, "the renderer, not the tool, asks for frames while its request runs");
        assert!(!s.renderer_mut().shader_idle.get().1, "speculative compiles wait while a region request sleeps");
        let request_id = s.renderer_mut().region_requests[0].request_id;
        s.renderer_mut().region_reply = Some(layer_render::RegionResult { translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id,
            pixels: std::sync::Arc::new(layer_core::SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444]).unwrap()) });
        s.frame(3, 3).unwrap();
        assert!(!s.region_tools.busy());
    }

    #[test]
    fn switching_tools_or_re_tapping_cancels_in_flight_region_request() {
        let mut s = session(Platform::Gtk);
        let target = s.engine.document().active_target().unwrap();
        invoke(&mut s, CommandId::AutoSelect);
        pen_at(&mut s, 10, PenPhase::Down, [48., 72.]);
        pen_at(&mut s, 10, PenPhase::Up, [48., 72.]);
        s.frame(1, 1).unwrap();
        assert_eq!(s.renderer_mut().region_requests.len(), 1);
        assert_eq!(s.renderer_mut().region_cancels, 0);
        assert!(s.region_tools.busy());

        pen_at(&mut s, 11, PenPhase::Down, [52., 80.]);
        pen_at(&mut s, 11, PenPhase::Up, [52., 80.]);
        s.frame(2, 2).unwrap();
        assert_eq!(s.renderer_mut().region_cancels, 1);
        assert_eq!(s.renderer_mut().region_requests.len(), 2);

        invoke(&mut s, CommandId::Fill);
        assert_eq!(s.renderer_mut().region_cancels, 2);
        assert!(!s.region_tools.busy());

        pen_at(&mut s, 12, PenPhase::Down, [40., 60.]);
        pen_at(&mut s, 12, PenPhase::Up, [40., 60.]);
        s.frame(3, 3).unwrap();
        assert_eq!(s.renderer_mut().region_requests.len(), 3);

        let request_id = s.renderer_mut().region_requests[2].request_id;
        s.renderer_mut().region_reply = Some(layer_render::RegionResult {
            translucent_seed: false,
            colour_on_solid: false,
            gaps: None,
            underfill: None,
            tonal_sample: None,
            placement: layer_core::Affine::IDENTITY,
            request_id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444]).unwrap(),
            ),
        });
        s.frame(4, 4).unwrap();
        assert!(!s.engine.document().target_operations(target).unwrap().is_empty());
        assert!(!s.region_tools.requesting());
    }

    #[test]
    fn ruler_tools_preview_edit_cancel_and_undo_without_repainting() {
        use layer_core::RulerGeometry;
        let mut s = session(Platform::Gtk);
        s.set_viewport([600., 500.], [1200, 1000]).unwrap();
        s.state.camera.rotation = 0.3;
        s.state.camera.flipped = [true, true];
        s.state.camera.zoom = 2.;
        s.sync_camera();
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::Ruler);
        assert!(s.state.tool_set.groups.is_empty());
        assert_eq!(s.state.tool_set.subtools.len(), 3);
        assert_eq!(s.state.tool_actions.len(), 3);
        assert!(s.command(CommandId::ShowRulers).checkable);
        assert!(s.command(CommandId::SnapRulers).checkable);
        let composites = s.renderer_mut().composites;
        let send = |s: &mut UiSession<Recorder>, phase, p: [f32; 2]| {
            pen_at(s, 1, phase, p);
            s.frame(1, 1).unwrap();
            assert!(s.state.host_error.is_none(), "{:?}", s.state.host_error);
        };
        for (index, y) in [(0, 100.), (1, 400.), (2, 700.)] {
            s.dispatch(s.state.tool_set.subtools[index].action.clone())
                .unwrap();
            send(&mut s, PenPhase::Down, [100., y]);
            send(&mut s, PenPhase::Move, [300., y + 50.]);
            assert_eq!(
                s.engine.document().rulers().count(),
                index,
                "preview is not history"
            );
            let mut plain = Vec::new();
            s.append_layer_overlay(&mut plain);
            assert!(!plain.is_empty());
            if index < 2 {
                let reply = key(&mut s, "Shift_L", true, false, false);
                assert!(reply.change.canvas_wake);
                let mut snapped = Vec::new();
                s.append_layer_overlay(&mut snapped);
                assert_ne!(format!("{plain:?}"), format!("{snapped:?}"));
                key(&mut s, "Shift_L", false, false, false);
            }
            send(&mut s, PenPhase::Up, [300., y + 50.]);
            assert_eq!(s.engine.document().rulers().count(), index + 1);
            let geometry = s.engine.document().rulers().nth(index).unwrap().geometry;
            invoke(&mut s, CommandId::Undo);
            s.frame(1, 1).unwrap();
            assert_eq!(s.engine.document().rulers().count(), index);
            invoke(&mut s, CommandId::Redo);
            s.frame(1, 1).unwrap();
            assert_eq!(s.engine.document().rulers().nth(index).unwrap().geometry, geometry);
        }
        let saved = s.engine.document().rulers().collect::<Vec<_>>();
        // Drag the straight guide's body, then edit its start handle.
        send(&mut s, PenPhase::Down, [200., 125.]);
        send(&mut s, PenPhase::Up, [200., 160.]);
        let (a, b) = s.engine.document().rulers().next().unwrap().geometry.handles();
        assert!((a.y - 135.).abs() < 0.001);
        send(&mut s, PenPhase::Down, [a.x, a.y]);
        send(&mut s, PenPhase::Up, [a.x - 20., a.y + 20.]);
        let (moved, end) = s.engine.document().rulers().next().unwrap().geometry.handles();
        assert!((moved.x - 80.).abs() < 0.001);
        assert_eq!(end, b);
        let before = s.engine.document().rulers().collect::<Vec<_>>();
        send(&mut s, PenPhase::Down, [moved.x, moved.y]);
        send(&mut s, PenPhase::Move, [50., 10.]);
        key(&mut s, "Escape", true, false, false);
        s.frame(1, 1).unwrap();
        assert_eq!(
            s.engine.document().rulers().collect::<Vec<_>>(),
            before,
            "cancel never commits a guide"
        );
        assert_eq!(
            s.renderer_mut().composites,
            composites,
            "guide edits must not repaint"
        );
        assert_eq!(s.renderer_mut().dabs, 0);
        invoke(&mut s, CommandId::DeleteRuler);
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.document().rulers().count(), 2);
        invoke(&mut s, CommandId::Undo);
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.document().rulers().collect::<Vec<_>>(), before);
        invoke(&mut s, CommandId::ShowRulers);
        let mut hidden = Vec::new();
        s.append_layer_overlay(&mut hidden);
        assert!(hidden.is_empty());
        assert!(
            !s.state
                .commands
                .iter()
                .find(|c| c.id == CommandId::SnapRulers)
                .unwrap()
                .enabled
        );
        invoke(&mut s, CommandId::ShowRulers);
        assert!(
            s.state
                .commands
                .iter()
                .find(|c| c.id == CommandId::SnapRulers)
                .unwrap()
                .selected
        );
        invoke(&mut s, CommandId::SnapRulers);
        assert!(!s.rulers.snapping);
        assert!(matches!(saved[2].geometry, RulerGeometry::Radial { .. }));
        // Operation edits existing guides, but never creates a ruler and
        // never moves the paint layer while a ruler handle owns contact.
        invoke(&mut s, CommandId::Move);
        let artwork=s.engine.document().artwork.clone();
        let end = s.engine.document().rulers().next().unwrap().geometry.handles().1.unwrap();
        send(&mut s, PenPhase::Down, [end.x, end.y]);
        send(&mut s, PenPhase::Up, [end.x + 25., end.y + 30.]);
        assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Move);
        let after=&s.engine.document().artwork;
        assert_eq!(after.occurrences.iter().collect::<Vec<_>>(),artwork.occurrences.iter().collect::<Vec<_>>());
        assert_eq!(after.paint.iter().collect::<Vec<_>>(),artwork.paint.iter().collect::<Vec<_>>());
        assert_eq!(after.coverage.iter().collect::<Vec<_>>(),artwork.coverage.iter().collect::<Vec<_>>());
        assert_eq!(after.stacks.iter().collect::<Vec<_>>(),artwork.stacks.iter().collect::<Vec<_>>());
        assert_ne!(s.engine.document().rulers().collect::<Vec<_>>(), before);
        invoke(&mut s, CommandId::Undo);
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.document().rulers().collect::<Vec<_>>(), before);
        send(&mut s, PenPhase::Down, [1900., 1300.]);
        send(&mut s, PenPhase::Up, [1900., 1300.]);
        assert_eq!(s.engine.document().rulers().collect::<Vec<_>>(), before);
    }

    #[test]
    fn figure_tools_use_shared_controls_constrain_cancel_and_commit_once() {
        use layer_core::{Edit, RasterOperationKind};
        let mut s = session(Platform::Gtk);
        assert!(key(&mut s, "u", true, false, false).handled);
        key(&mut s, "u", false, false, false);
        assert_eq!(s.state.tool_set.groups.len(), 6);
        assert_eq!(s.state.tool_set.subtools.len(), 1);
        assert_eq!(
            s.state
                .tool_settings
                .iter()
                .map(|c| c.label.as_ref())
                .collect::<Vec<_>>(),
            ["Line width", "Opacity"]
        );
        let id=s.engine.document().working.occurrence.unwrap();
        let target=s.engine.document().scene().source_target(id).unwrap();
        let mut layer=s.engine.document().scene().occurrence(id).unwrap().clone();
        layer.offset = [10, 20];
        layer.alpha_locked = true;
        let edit=Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences,id,Some(layer)).unwrap());
        s.layer_edit(edit).unwrap();
        s.dispatch(UiAction::SetColor {
            rgba: [1., 0., 0., 1.],
        })
        .unwrap();
        s.dispatch(UiAction::SetToolSetting {
            id: "opacity".into(),
            value: 0.4,
        })
        .unwrap();
        s.dispatch(UiAction::SetToolSetting {
            id: "size".into(),
            value: 8.,
        })
        .unwrap();
        s.state.camera.rotation = 0.3;
        s.state.camera.flipped = [true, false];
        s.frame(1, 1).unwrap();
        let send = |s: &mut UiSession<Recorder>, phase, p: [f32; 2]| {
            pen_at(s, 1, phase, p);
        };
        for index in 0..3 {
            let action = s.state.tool_set.groups[index].action.clone();
            s.dispatch(action).unwrap();
            let count = if index == 0 { 1 } else { 3 };
            assert_eq!(s.state.tool_set.subtools.len(), count);
            for mode in 0..count {
                let action = s.state.tool_set.subtools[mode].action.clone();
                s.dispatch(action).unwrap();
                let remembered = s.layer_interaction.tool;
                invoke(&mut s, CommandId::Hand);
                invoke(&mut s, CommandId::Figure);
                assert_eq!(s.layer_interaction.tool, remembered);
                assert_eq!(s.state.tool_settings.len(), if mode == 1 { 1 } else { 2 } + usize::from(index == 1), "Rectangle adds its corner radius");
                send(&mut s, PenPhase::Down, [30., 40.]);
                for i in 0..100 {
                    send(&mut s, PenPhase::Move, [50. + i as f32, 90.]);
                }
                assert_eq!(s.layer_interaction.path.len(), 2);
                let before = s
                    .engine
                    .document()
                    .target_operations(target).unwrap()
                    .len();
                let plain = s.current_figure().unwrap();
                let change = s
                    .input(UiInput::Key {
                        latin: None,
                        key: "Shift_L".into(),
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers {
                            shift: true,
                            ..Default::default()
                        },
                        editing: false,
                        divider: None,
                    })
                    .unwrap();
                assert!(change.change.canvas_wake);
                let constrained = s.current_figure().unwrap();
                assert_ne!(plain.end, constrained.end);
                let mut guide = Vec::new();
                s.append_layer_overlay(&mut guide);
                assert!(!guide.is_empty());
                s.input(UiInput::Key {
                    latin: None,
                    key: "Shift_L".into(),
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                    editing: false,
                    divider: None,
                })
                .unwrap();
                assert_eq!(
                    s.current_figure().unwrap().end,
                    plain.end,
                    "release ignores stale GDK modifier bit"
                );
                key(&mut s, "shift", true, false, false);
                send(&mut s, PenPhase::Up, [130., 90.]);
                s.frame(2, 2).unwrap();
                key(&mut s, "shift", false, false, false);
                let committed = s.engine.document().target_raster(target).unwrap().identity();
                assert!(
                    s.engine
                        .document()
                        .target_operations(target).unwrap()
                        .is_empty()
                );
                let ops = &s.engine.backend().pending_operations;
                assert_eq!(ops.len(), 1);
                let RasterOperationKind::Figure(f) = &ops.last().unwrap().1.kind else {
                    panic!("figure");
                };
                assert!((f.start.x - 20.).abs() < 0.001 && (f.start.y - 20.).abs() < 0.001);
                assert_eq!(f.colors[0], [1., 0., 0., 0.4]);
                assert!(f.alpha_locked);
                assert!(!f.erase);
                assert_eq!(f.width, 8.);
                if index != 0 {
                    assert!(
                        ((f.end.x - f.start.x).abs() - (f.end.y - f.start.y).abs()).abs() < 0.001
                    );
                }
                assert_operation_undo_redo(&mut s, target, before, committed, [3, 4]);
                assert!(s.engine.backend().pending_operations.is_empty());
                assert_eq!(s.renderer_mut().dabs, 0, "no brush stamping for figures");
            }
        }
        let before = s
            .engine
            .document()
            .target_operations(target).unwrap()
            .len();
        for cancel in 0..3 {
            abandon_layer_drag(&mut s, cancel);
            s.frame(5, 5).unwrap();
            assert_eq!(
                s.engine
                    .document()
                    .target_operations(target).unwrap()
                    .len(),
                before
            );
        }
        send(&mut s, PenPhase::Down, [30., 40.]);
        send(&mut s, PenPhase::Up, [30., 40.]);
        s.frame(6, 6).unwrap();
        assert_eq!(
            s.engine
                .document()
                .target_operations(target).unwrap()
                .len(),
            before
        );
        s.dispatch(UiAction::Color {
            action: ColorAction::Select {
                slot: ColorSlot::Transparent,
            },
        })
        .unwrap();
        send(&mut s, PenPhase::Down, [30., 40.]);
        send(&mut s, PenPhase::Move, [90., 100.]);
        assert!(s.current_figure().unwrap().erase);
        send(&mut s, PenPhase::Cancel, [90., 100.]);
        s.frame(7, 7).unwrap();
        for mask in [false,true] {
            let token=occurrence_token(id);
            s.dispatch(UiAction::Layer{action:LayerAction::Lock{id:token,value:!mask}}).unwrap();
            if mask {
                s.dispatch(UiAction::Layer{action:LayerAction::AddMask{id:token,replace:false}}).unwrap();
                s.dispatch(UiAction::Layer{action:LayerAction::Select{id:token,mask:true}}).unwrap();
            }
            send(&mut s, PenPhase::Down, [30., 40.]);
            send(&mut s, PenPhase::Move, [90., 100.]);
            send(&mut s, PenPhase::Up, [90., 100.]);
            s.frame(7, 7).unwrap();
            assert_eq!(s.engine.document().target_operations(target).unwrap().len(),before);
        }
    }

    #[test]
    fn gradient_tools_commit_once_with_local_selection_and_cancel_cleanly() {
        use layer_core::{Edit, RasterOperationKind, Selection};
        let mut s = session(Platform::Gtk);
        assert!(key(&mut s, "g", true, false, false).handled);
        key(&mut s, "g", false, false, false);
        assert_eq!(s.state.tool_set.subtools.len(), 3);
        assert_eq!(s.state.tool_settings.iter().map(|field| field.id).collect::<Vec<_>>(), ["opacity", "grain_depth"]);
        let action = s.state.tool_set.subtools[2].action.clone();
        s.dispatch(action).unwrap();
        let tool = s.layer_interaction.tool;
        invoke(&mut s, CommandId::Hand);
        invoke(&mut s, CommandId::Gradient);
        assert_eq!(s.layer_interaction.tool, tool, "remember gradient variant");
        s.dispatch(UiAction::SetColor {
            rgba: [1.0, 0.0, 0.0, 1.0],
        })
        .unwrap();
        s.dispatch(UiAction::SetToolSetting {
            id: "opacity".into(),
            value: 0.4,
        })
        .unwrap();
        assert!(
            s.dispatch(UiAction::SetToolSetting {
                id: "size".into(),
                value: 20.0
            })
            .is_err()
        );
        let id=s.engine.document().working.occurrence.unwrap();
        let target=s.engine.document().scene().source_target(id).unwrap();
        let mut layer=s.engine.document().scene().occurrence(id).unwrap().clone();
        layer.offset = [10, 20];
        layer.alpha_locked = true;
        let edit=Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences,id,Some(layer)).unwrap());
        s.layer_edit(edit).unwrap();
        let selection = Selection::polygon(vec![
            Point { x: 10.0, y: 20.0 },
            Point { x: 100.0, y: 20.0 },
            Point { x: 100.0, y: 100.0 },
        ])
        .unwrap();
        s.layer_edit({let mut working=s.engine.document().working.clone();working.selection=Some(selection);Edit::Working(working)}).unwrap();
        s.state.camera.rotation = 0.4;
        s.state.camera.flipped = [true, false];
        s.frame(1, 1).unwrap();
        let send = |s: &mut UiSession<Recorder>, phase, p: [f32; 2]| {
            pen_at(s, 1, phase, p);
        };
        send(&mut s, PenPhase::Down, [30.0, 40.0]);
        for i in 0..100 {
            send(&mut s, PenPhase::Move, [50.0 + i as f32, 70.0]);
        }
        s.frame(2, 2).unwrap();
        assert_eq!(
            s.layer_interaction.path.len(),
            2,
            "guide stores endpoints, not a stroke path"
        );
        assert!(!s.command(CommandId::Undo).enabled);
        assert!(
            s.engine
                .document()
                .target_operations(target).unwrap()
                .is_empty()
        );
        send(&mut s, PenPhase::Up, [130.0, 140.0]);
        s.frame(3, 3).unwrap();
        let committed = s.engine.document().target_raster(target).unwrap().identity();
        let operations: Vec<_> = s
            .engine
            .backend()
            .pending_operations
            .iter()
            .map(|(_, op)| op)
            .collect();
        assert_eq!(operations.len(), 1);
        let RasterOperationKind::Gradient {
            start,
            end,
            ref gradient,
            shape, reverse, opacity,
            alpha_locked, ..
        } = operations[0].kind
        else {
            panic!("gradient")
        };

        for (actual,expected) in [(start,Point{x:30.,y:40.}),(end,Point{x:130.,y:140.}),
            (operations[0].placement.map(start),Point{x:20.,y:20.}),
            (operations[0].placement.map(end),Point{x:120.,y:120.})] {
            assert!((actual.x-expected.x).abs()<0.001 && (actual.y-expected.y).abs()<0.001);
        }
        assert_eq!(shape,layer_core::GradientShape::Reflected);assert!(alpha_locked);assert!(!reverse);assert_eq!(opacity,0.4);
        assert_eq!(gradient.stops[0].color,s.state.colors.foreground);assert_eq!(gradient.stops[1].color,s.state.colors.background);
        let selection = operations[0].coverage.selection.as_ref().unwrap();

        let first = selection.contours()[0][0];
        assert_eq!(selection.affine.map(first), Point::default());
        assert!(s.layer_interaction.path.is_empty());
        assert_eq!(s.renderer_mut().dabs, 0);
        assert_operation_undo_redo(&mut s, target, 0, committed, [4, 5]);
        for cancel in [0, 1, 2] {
            let handled = abandon_layer_drag(&mut s, cancel);
            if cancel == 1 { assert!(handled); }
            s.frame(6, 6).unwrap();
            assert!(s.layer_interaction.path.is_empty());
            assert_eq!(
                s.engine.document().target_raster(target).unwrap().identity(),
                committed
            );
        }
        send(&mut s, PenPhase::Down, [30.0, 40.0]);
        send(&mut s, PenPhase::Up, [30.0, 40.0]);
        s.frame(7, 7).unwrap();
        assert_eq!(
            s.engine.document().target_raster(target).unwrap().identity(),
            committed,
            "tap is not a whole-layer fill"
        );
        assert!(s.state.host_error.is_none());
    }

    #[test]
    fn hand_uses_shared_pointer_and_touch_navigation_without_painting() {
        for kind in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch] {
            let mut s = session(Platform::Gtk);
            assert!(key(&mut s, "h", true, false, false).handled);
            key(&mut s, "h", false, false, false);
            assert!(s.command(CommandId::Hand).selected);
            let before = s.state.camera.clone();
            let revision = s.engine.document().revision;
            let p = before.input_transform().map(Point { x: 200.0, y: 300.0 });
            for (phase, position) in [
                (ContactPhase::Down, [200.0, 300.0]),
                (ContactPhase::Move, [260.0, 340.0]),
                (ContactPhase::Up, [260.0, 340.0]),
            ] {
                let reply = s
                    .input(pointer_input(1, phase, kind, PointerButton::Primary, position, 0))
                    .unwrap();
                assert!(!reply.paint && reply.pan_cursor);
            }
            let after = s
                .state
                .camera
                .input_transform()
                .map(Point { x: 260.0, y: 340.0 });
            assert!((after.x - p.x).abs() < 0.001 && (after.y - p.y).abs() < 0.001);
            assert_eq!(s.state.camera.zoom, before.zoom);
            s.frame(1_000_000, 1_000_000).unwrap();
            assert_eq!(s.renderer_mut().dabs, 0);
            assert_eq!(s.engine.document().revision, revision);
            assert!(!s.command(CommandId::Undo).enabled);
        }
    }

    #[test]
    fn sdr_host_sample_area_cancels_stale_results_and_keeps_document_and_opacity() {
        use layer_render::{ColorSample, ColorSampleArea, ColorSampleSource};
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Eyedropper);
        let revision = s.engine.document().revision;
        let opacity = s.state.brush.opacity;
        s.eyedropper.queue(ColorSampleSource::Composite, [32, 32]);
        s.frame(1, 1).unwrap();
        let old = *s.renderer_mut().sample_requests.last().unwrap();
        s.dispatch(UiAction::SetColorSampleSize { width: 5 }).unwrap();
        assert_eq!(s.state.color_picker.sample_width, 5);
        assert!(s.dispatch(UiAction::SetColorSampleSize { width: 4 }).is_err());
        let color = s.state.colors.rgba();
        s.renderer_mut().sample_reply = Some(ColorSample { request_id: old.request_id, rgba: [1.; 4] });
        s.eyedropper.queue(ColorSampleSource::Composite, [32, 32]);
        s.frame(2, 2).unwrap();
        assert_eq!(s.state.colors.rgba(), color);
        let next = *s.renderer_mut().sample_requests.last().unwrap();
        assert_eq!(next.area, ColorSampleArea::Circle5);
        assert_ne!(next.request_id, old.request_id);
        s.renderer_mut().sample_reply = Some(ColorSample { request_id: next.request_id, rgba: [0.25, 0.5, 0.75, 0.2] });
        s.frame(3, 3).unwrap();
        assert_eq!(s.state.colors.rgba(), color);
        assert!(s.state.color_picker.preview.is_some());
        assert_eq!(s.state.colors.rgba()[3], 1.);
        assert_eq!(s.state.brush.opacity, opacity);
        assert_eq!(s.engine.document().revision, revision);
    }

    #[test]
    fn operation_controls_support_active_masks_and_linked_paint_without_host_logic() {
        use layer_core::RasterOperationKind;
        for linked in [false, true] {
            let mut s = session(Platform::Gtk);
            let area = rectangle([100., 100., 300., 300.]);
            s.fill_selection(area.clone()).unwrap();
            s.layer_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(area); layer_core::Edit::Working(working) }).unwrap();
            let occurrence = s.engine.document().working.occurrence.unwrap();
            let id = occurrence_token(occurrence);
            let paint = s.engine.document().scene().source_target(occurrence).unwrap();
            layer(&mut s, LayerAction::AddMask { id, replace: false });
            layer(&mut s, LayerAction::LinkMask { id, value: linked });
            s.frame(1, 1).unwrap();
            let before = s.engine.document().clone();
            let mask = before.working.target.unwrap();
            assert!(mask.is_coverage());
            assert!(s.command(CommandId::ScaleRotate).enabled);
            invoke(&mut s, CommandId::ScaleRotate);
            s.frame(2, 2).unwrap();
            assert_eq!(s.renderer_mut().transform.as_ref().unwrap().target, mask);
            s.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: 24. }).unwrap();
            invoke(&mut s, CommandId::ApplyTransform);
            s.frame(2, 2).unwrap();
            let after = s.engine.document().scene();
            let shift = layer_core::offsets::checked_sub(after.target_origin(mask), before.scene().target_origin(mask)).unwrap();
            assert!(shift != [0, 0] && shift[1] == 0, "a whole-pixel move changes only the mask offset: {shift:?}");
            assert_eq!(after.target_origin(paint) != before.scene().target_origin(paint), linked, "a linked mask moves its paint");
            assert_eq!(after.raster(paint).unwrap().identity(), before.scene().raster(paint).unwrap().identity());
            assert_eq!(after.raster(mask).unwrap().identity(), before.scene().raster(mask).unwrap().identity());
            assert!(s.engine.backend().pending_operations.iter().all(|(_, op)| !matches!(op.kind, RasterOperationKind::Transform(_))));
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before);
            s.layer_edit({ let mut working = s.engine.document().working.clone(); working.target = Some(paint); working.inspect_mask = None; layer_core::Edit::Working(working) }).unwrap();
            assert!(s.command(CommandId::ScaleRotate).enabled);
            invoke(&mut s, CommandId::ScaleRotate);
            s.dispatch(UiAction::SetToolSetting { id: "transform_width".into(), value: 1.2 }).unwrap();
            invoke(&mut s, CommandId::CancelTransform);
            assert_live_artwork_eq(s.engine.document(), &before);
        }
    }

    #[test]
    fn window_blur_and_pen_cancel_keep_the_transform_and_roll_back_only_the_drag() {
        use layer_core::Point;
        let mut s = session(Platform::Gtk);
        let selection = rectangle([100., 100., 300., 300.]);
        s.fill_selection(selection.clone()).unwrap();
        s.layer_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(selection); layer_core::Edit::Working(working) })
            .unwrap();
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::ScaleRotate);
        s.dispatch(UiAction::SetToolSetting {
            id: "transform_x".into(),
            value: 230.,
        })
        .unwrap();
        s.frame(2, 2).unwrap();
        let preview = |s: &mut UiSession<Recorder>| s.renderer_mut().transform.clone().unwrap().transform;
        let settled = preview(&mut s);
        for interrupt in [None, Some(PenPhase::Cancel)] {
            s.transform_pen(event(&s, 1, PenPhase::Down, 1.), Point { x: 200., y: 180. })
                .unwrap();
            s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: 250., y: 220. })
                .unwrap();
            s.frame(3, 3).unwrap();
            assert_ne!(preview(&mut s), settled);
            assert!(s.hold_canvas_backdrop());
            match interrupt {
                None => assert!(s.input(UiInput::Blur).unwrap().cancel_paint),
                Some(phase) => s
                    .transform_pen(event(&s, 3, phase, 1.), Point { x: 290., y: 250. })
                    .unwrap(),
            }
            s.frame(4, 4).unwrap();
            assert!(!s.hold_canvas_backdrop());
            assert!(s.operation.active());
            assert_eq!(preview(&mut s), settled);
            assert!(s.layer_interaction.path.is_empty());
        }
        assert!(!s.input(UiInput::Blur).unwrap().cancel_paint);
        assert!(s.operation.active());
        invoke(&mut s, CommandId::ApplyTransform);
        assert!(!s.operation.active());
    }

    #[test]
    fn operation_controls_preview_cancel_apply_and_undo_share_one_transaction() {
        use layer_core::{Affine, Point};
        let mut s = session(Platform::Gtk);
        let selection = rectangle([100., 100., 300., 300.]);
        s.fill_selection(selection.clone()).unwrap();
        s.layer_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(selection.clone()); layer_core::Edit::Working(working) })
            .unwrap();
        s.frame(1, 1).unwrap();
        let original = s.engine.document().clone();
        invoke(&mut s, CommandId::ScaleRotate);
        assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Transform);
        assert_eq!(s.state.tool_settings.len(), 6);
        assert!(s.state.tool_set.groups.is_empty());
        assert_eq!(s.state.tool_set.subtools.len(), 4);
        for (id, value) in [
            ("transform_x", 30.),
            ("transform_width", 1.5),
            ("transform_angle", 0.3),
        ] {
            assert!(
                s.dispatch(UiAction::SetToolSetting {
                    id: id.into(),
                    value
                })
                .unwrap()
                .canvas_wake
            );
        }
        s.frame(2, 2).unwrap();
        let preview = s.renderer_mut().transform.clone().unwrap();
        assert_eq!(s.engine.document().revision, original.revision);
        assert!(!preview.transform.is_identity());
        let mut overlay = Vec::new();
        s.append_layer_overlay(&mut overlay);
        assert_eq!(overlay.iter().filter(|s| s.marker == 2.).count(), 9);
        invoke(&mut s, CommandId::ApplyTransform);
        s.frame(3, 3).unwrap();
        assert!(!s.operation.active());
        let op = &s.engine.backend().pending_operations.last().unwrap().1;
        assert_eq!(
            op.kind,
            layer_core::RasterOperationKind::Transform(preview.transform)
        );
        assert_ne!(s.engine.document().working.selection.as_ref(), Some(&selection));
        invoke(&mut s, CommandId::Undo);
        s.frame(4, 4).unwrap();
        assert_live_artwork_eq(s.engine.document(), &original);
        assert_eq!(s.engine.document().working.selection, original.working.selection);
        for action in [
            UiAction::Invoke {
                command: CommandId::CancelTransform,
            },
            UiAction::Invoke {
                command: CommandId::Pen,
            },
            UiAction::Layer {
                action: LayerAction::AlphaLock {
                    id: occurrence_token(original.working.occurrence.unwrap()),
                    value: true,
                },
            },
        ] {
            invoke(&mut s, CommandId::ScaleRotate);
            s.dispatch(UiAction::SetToolSetting {
                id: "transform_x".into(),
                value: 80.,
            })
            .unwrap();
            let accepts = matches!(&action, UiAction::Invoke { command: CommandId::Pen });
            assert!(s.dispatch(action).unwrap().canvas_wake);
            s.frame(5, 5).unwrap();
            assert!(!s.operation.active());
            assert!(s.renderer_mut().transform.is_none());
            assert!(
                s.state
                    .tool_settings
                    .iter()
                    .all(|c| !c.id.starts_with("transform_"))
            );
            if accepts {
                assert_ne!(s.engine.document().working.selection, original.working.selection);
                assert!(s.engine.can_undo());
                invoke(&mut s, CommandId::Undo);
                s.frame(5, 5).unwrap();
                assert_live_artwork_eq(s.engine.document(), &original);
                assert_eq!(s.engine.document().working.selection, original.working.selection);
            }
        }
        invoke(&mut s, CommandId::ScaleRotate);
        s.frame(6, 6).unwrap();
        let before = s.renderer_mut().transform.clone();
        let quad = s.operation.quad();
        let reference = [(quad[0].x + quad[2].x) * 0.5, (quad[0].y + quad[2].y) * 0.5];
        assert!(
            s.dispatch(UiAction::SetToolSetting {
                id: "transform_width".into(),
                value: 0.
            })
            .is_err()
        );
        s.frame(7, 7).unwrap();
        assert_eq!(s.renderer_mut().transform, before);
        for (phase, point) in [
            (PenPhase::Down, Point { x: 256., y: 256. }),
            (PenPhase::Move, Point { x: 296., y: 276. }),
        ] {
            let mut e = event(&s, 1, phase, 1.);
            e.surface_position = Affine(s.state.camera.document_to_surface()).map(point);
            s.pen(e);
            s.frame(7, 7).unwrap();
        }
        assert!(
            key(&mut s, "Shift_L", true, false, false)
                .change
                .canvas_wake
        );
        let size = |s: &UiSession<Recorder>, id: &str| {
            s.state
                .tool_settings
                .iter()
                .find(|c| c.id == id)
                .unwrap()
                .value
        };
        assert!((size(&s, "transform_width") - size(&s, "transform_height")).abs() < 0.001);
        assert!(key(&mut s, "Alt_L", true, false, true).change.canvas_wake);
        assert!((size(&s, "transform_x") - reference[0]).abs() < 0.001);
        assert!((size(&s, "transform_y") - reference[1]).abs() < 0.001);
        key(&mut s, "escape", true, false, false);
        s.frame(8, 8).unwrap();
        assert!(!s.operation.active());
    }

    #[test]
    fn brush_class_browses_all_sets_and_remembers_tools_and_settings() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
            let mut s = session(platform);
            s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(platform),
                ..WorkspaceState::default()
            }) }).unwrap();
            let id = s.state.workspace.layout.header.entries().find(|e|
                e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }).unwrap().id;
            s.dispatch(UiAction::MeasureHeader {
                height: 60.,
                items: vec![HeaderItemBounds { id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. } }],
            }).unwrap();
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            let drawer = s.state.customization.drawer.clone().unwrap();
            assert_eq!(drawer.columns, [vec![Panel::BrushSets], vec![Panel::Tools], vec![Panel::ToolSettings]]);
            assert_eq!(drawer.column_widths(1200.), [160., 242., 242.]);
            let sets = s.state.tool_panels.brush_sets.groups.clone();
            assert_eq!(sets.len(), 7);
            assert!(sets.iter().all(|set| !matches!(set.label.as_ref(), "Eraser" | "Blend" | "Liquify")));
            let mut remembered = Vec::new();
            for set in sets {
                s.dispatch(set.action).unwrap();
                assert_eq!(s.state.customization.drawer.as_ref(), Some(&drawer));
                assert_eq!(s.state.tool_panels.brush_sets.groups.iter().filter(|g| g.selected).count(), 1);
                let tool = s.state.tool_set.subtools.last().unwrap().clone();
                s.dispatch(tool.action).unwrap();
                let preset = tool.preview.unwrap();
                let size = preset as f32 + 12.;
                s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
                remembered.push((tools::group(preset), preset, size));
                assert!(s.state.customization.drawer.is_some());
                assert!(!s.state.tool_settings.is_empty());
            }
            for (group, preset, size) in remembered {
                s.dispatch(UiAction::SelectBrushSet { group }).unwrap();
                assert_eq!((s.state.brush.preset, s.state.brush.diameter), (preset, size));
            }
            let remembered = (s.state.brush.preset, s.state.brush.diameter);
            invoke(&mut s, CommandId::Lasso);
            assert!(s.state.customization.drawer.is_none());
            assert!(s.state.tool_panels.brush_sets.groups.iter().all(|g| !g.selected));
            assert!(!crate::header::tool_state(&s.state, ToolbarControl::Command { command: CommandId::DrawingBrush }).1);
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            assert_eq!((s.state.brush.preset, s.state.brush.diameter), remembered);
            assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
            assert!(s.state.customization.drawer.is_none(), "First click selects the class");
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            assert_eq!(s.state.customization.drawer, Some(drawer));
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            assert!(s.state.customization.drawer.is_none(), "Clicking the opener again closes it");
            let capture = s.capture_workspace().unwrap();
            let mut restored = session(Platform::Gtk);
            restored.restore_editing(s.editing_state()).unwrap();
            restored.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
            assert_eq!((restored.state.brush.preset, restored.state.brush.diameter), remembered);
        }
    }

    #[test]
    fn sculpt_and_brush_restore_separate_selections_across_workspace_reload() {
        for platform in [Platform::Gtk, Platform::Android, Platform::Web, Platform::Windows] {
            let mut s = session(platform);
            s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(platform), ..WorkspaceState::default()
            }) }).unwrap();
            let id = s.state.workspace.layout.header.entries().find(|e|
                e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Sculpt } }).unwrap().id;
            s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
                id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. }
            }] }).unwrap();
            invoke(&mut s, CommandId::Pencil);
            s.dispatch(UiAction::SetBrushSize { value: 23. }).unwrap();
            let drawing = s.state.brush.preset;
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            assert!(s.state.customization.drawer.is_none());
            assert_eq!(s.state.brush.tool, Tool::Blend);
            s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            let drawer = s.state.customization.drawer.clone().unwrap();
            assert_eq!(drawer.columns, [vec![Panel::SculptSets], vec![Panel::Tools], vec![Panel::ToolSettings]]);
            assert_eq!(s.state.tool_panels.sculpt_sets.groups.iter().map(|s| s.label.as_ref()).collect::<Vec<_>>(), ["Blend", "Paint mixing", "Effects", "Liquify", "Retouch"]);
            for set in s.state.tool_panels.sculpt_sets.groups.clone() {
                s.dispatch(set.action).unwrap();
                assert_eq!(s.state.customization.drawer.as_ref(), Some(&drawer));
                assert!(s.command(CommandId::Sculpt).selected);
                assert!(!s.command(CommandId::DrawingBrush).selected);
                assert!(s.state.tool_panels.brush_sets.groups.iter().all(|s| !s.selected));
                s.dispatch(s.state.tool_set.subtools.last().unwrap().action.clone()).unwrap();
            }
            s.dispatch(UiAction::SetBrushSize { value: 79. }).unwrap();
            let sculpt = s.state.brush.preset;
            invoke(&mut s, CommandId::Eraser);
            assert!(!s.command(CommandId::Sculpt).selected);
            assert!(!s.command(CommandId::DrawingBrush).selected);
            assert_eq!(s.command(CommandId::DrawingBrush).icon, Some("pencil"));
            assert_eq!(s.command(CommandId::Sculpt).icon, Some("clone"));
            assert_eq!(s.header_view().items.iter().find(|item| item.id == id).unwrap().icon, "clone");
            let eraser = s.state.workspace.layout.header.entries().find(|e|
                e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } }).unwrap().id;
            s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
                id: eraser, bounds: Bounds { x: 850., y: 0., width: 40., height: 60. }
            }] }).unwrap();
            s.dispatch(UiAction::ActivateHeaderItem { id: eraser }).unwrap();
            assert_eq!(s.state.customization.drawer.as_ref().unwrap().columns,
                [vec![Panel::ToolSettings]]);
            let capture = s.capture_workspace().unwrap();
            let json = serde_json::to_string(&capture).unwrap();
            let mut restored = session(platform);
            restored.restore_editing(serde_json::from_str(&serde_json::to_string(&s.editing_state()).unwrap()).unwrap()).unwrap();
            restored.adopt_workspace(PreparedWorkspace::new(serde_json::from_str(&json).unwrap()).unwrap()).unwrap();
            assert_eq!(restored.command(CommandId::DrawingBrush).icon, Some("pencil"));
            assert_eq!(restored.command(CommandId::Sculpt).icon, Some("clone"));
            invoke(&mut restored, CommandId::DrawingBrush);
            assert_eq!((restored.state.brush.preset, restored.state.brush.diameter), (drawing, 23.));
            invoke(&mut restored, CommandId::Sculpt);
            assert_eq!((restored.state.brush.preset, restored.state.brush.diameter), (sculpt, 79.));
        }
    }

    #[test]
    fn tool_groups_remember_subtools_edits_and_never_change_paint_color() {
        let mut s = session(Platform::Gtk);
        let color = [0.2, 0.5, 0.8, 1.0];
        s.dispatch(UiAction::SetColor { rgba: color }).unwrap();
        let mut remembered = Vec::new();
        for tool in Tool::ALL {
            invoke(&mut s, tool.command());
            assert_eq!(s.state.brush.tool, tool);
            for group in ToolGroup::ALL.into_iter().filter(|group| group.holds(tool)) {
                s.dispatch(UiAction::SelectToolGroup { group }).unwrap();
                let id = tools::group_presets(group).filter(|&id| tools::tool(id) == tool).last().unwrap();
                s.dispatch(UiAction::SelectBrush { id }).unwrap();
                assert_eq!(s.state.brush.preset, id);
                let size = id as f32 + 10.0;
                s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
                s.dispatch(UiAction::SetToolSetting {
                    id: "angle".into(),
                    value: 0.23,
                })
                .unwrap();
                remembered.push((tool, tools::group(id), id, size));
                assert_eq!(
                    s.state
                        .tool_set
                        .subtools
                        .iter()
                        .filter(|b| b.selected)
                        .count(),
                    usize::from(!s.state.tool_set.subtools.is_empty())
                );
                assert_eq!(s.state.brush.color, color);
            }
        }
        for tool in Tool::ALL {
            invoke(&mut s, tool.command());
            assert_eq!(
                s.state.brush.preset,
                remembered.iter().rfind(|r| r.0 == tool).unwrap().2
            );
            assert!(s.command(tool.command()).selected);
            assert_eq!(
                Tool::ALL
                    .iter()
                    .filter(|t| s.command(t.command()).selected)
                    .count(),
                1
            );
            for &(_, group, id, size) in remembered.iter().filter(|r| r.0 == tool) {
                s.dispatch(UiAction::SelectToolGroup { group }).unwrap();
                assert_eq!(s.state.brush.preset, id);
                assert_eq!(s.state.brush.diameter, size);
                assert_eq!(s.engine.configured_brush().angle_radians, 0.23);
            }
        }
        invoke(&mut s, CommandId::Hand);
        assert!(s.state.tool_settings.is_empty());
        assert!(
            s.state
                .tool_set
                .subtools
                .iter()
                .all(|b| b.preview.is_none())
        );
        let before = serde_json::to_value(s.state()).unwrap();
        assert!(s.dispatch(UiAction::SelectBrush { id: u32::MAX }).is_err());
        assert!(
            s.dispatch(UiAction::SelectToolGroup {
                group: ToolGroup::Pen
            })
            .is_err()
        );
        assert_eq!(serde_json::to_value(s.state()).unwrap(), before);
        invoke(&mut s, CommandId::Pen);
        assert!(!s.state.tool_settings.is_empty());
        assert_eq!(s.state.brush.color, color);
    }

    #[test]
    fn tool_switch_keeps_active_stroke_snapshot_and_restores_next_stroke_settings() {
        let mut s = session(Platform::Gtk);
        let original = s.engine.configured_brush().clone();
        let mut active = original.clone();
        let [a, b, ..] = s.state.camera.document_to_surface();
        active.stabilization.input_scale = a.hypot(b);
        active.taper = active.taper.for_input(true);
        let enabled: Vec<_> = s.state.commands.iter().map(|c| c.enabled).collect();
        s.pen(event(&s, 1, PenPhase::Down, 1.0));
        s.frame(10_000_000, 18_000_000).unwrap();
        invoke(&mut s, CommandId::Liquify);
        assert_eq!(
            s.state
                .commands
                .iter()
                .map(|c| c.enabled)
                .collect::<Vec<_>>(),
            enabled,
            "stroke protection does not restyle commands"
        );
        assert!(
            s.state
                .commands
                .iter()
                .any(|c| c.id == CommandId::Liquify && c.selected)
        );
        assert!(
            !s.state
                .commands
                .iter()
                .any(|c| c.id == CommandId::Pen && c.selected)
        );
        assert_eq!(s.engine.brush(), &active);
        assert_eq!(
            s.engine.configured_brush().execution_class(),
            layer_core::BrushExecution::Liquify
        );
        s.pen(event(&s, 2, PenPhase::Up, 1.0));
        s.frame(20_000_000, 28_000_000).unwrap();
        assert_eq!(
            s.engine.backend().last_style.as_ref().unwrap().execution,
            original.execution_class()
        );
        invoke(&mut s, CommandId::Pen);
        assert_eq!(s.engine.configured_brush(), &original);
    }

    #[test]
    fn tool_family_keys_cycle_in_toolbar_order_and_direct_bindings_stay_direct() {
        let mut s = session(Platform::Gtk);
        for (letter, family) in [
            ("p", ToolFamily::Ink),
            ("b", ToolFamily::Paint),
            ("j", ToolFamily::Blend),
        ] {
            invoke(&mut s, CommandId::Eraser);
            for &command in family
                .commands()
                .iter()
                .cycle()
                .take(family.commands().len() * 2)
            {
                assert!(key(&mut s, letter, true, false, false).handled);
                assert!(s.command(command).selected);
                assert_eq!(s.command(command).shortcut, letter.to_uppercase());
                key(&mut s, letter, false, false, false);
            }
        }
        let panel = s.state.workspace.layout.panel_mut(Panel::Toolbar).unwrap();
        let tiles = panel.tiles_mut().unwrap();
        tiles.clear();
        for (i, command) in [
            CommandId::Airbrush,
            CommandId::Brush,
            CommandId::Airbrush,
        ]
        .into_iter()
        .enumerate()
        {
            tiles.push(ToolbarTile { slider_style: Default::default(),
                id: i as u32 + 1,
                control: ToolbarControl::Command { command },
            });
        }
        invoke(&mut s, CommandId::Eraser);
        for command in [
            CommandId::Airbrush,
            CommandId::Brush,
            CommandId::Airbrush,
            CommandId::Brush,
        ] {
            s.dispatch(UiAction::CycleTool {
                family: ToolFamily::Paint,
            })
            .unwrap();
            assert!(s.command(command).selected);
        }
        let mut settings = s.state.settings.clone();
        settings.shortcuts.insert(
            CommandId::Airbrush.shortcut_id(),
            vec![KeyChord::new("k", Modifiers::default())],
        );
        s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        for _ in 0..3 {
            key(&mut s, "k", true, false, false);
            assert!(s.command(CommandId::Airbrush).selected);
            key(&mut s, "k", false, false, false);
        }
        key(&mut s, "b", true, false, true);
        assert!(
            s.command(CommandId::Airbrush).selected,
            "typing in a field does not select tools"
        );
    }

    #[test]
    fn tool_edits_preserve_other_parameters_and_the_live_stroke() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        let original = s.engine.configured_brush().clone();
        let mut active = original.clone();
        let [a, b, ..] = s.state.camera.document_to_surface();
        active.stabilization.input_scale = a.hypot(b);
        active.taper = active.taper.for_input(true);
        s.pen(event(&s, 1, PenPhase::Down, 1.0));
        s.frame(10_000_000, 18_000_000).unwrap();
        for (id, value) in [("flow", 0.35), ("spacing", 0.2), ("size_jitter", 0.3)] {
            s.dispatch(UiAction::SetToolSetting {
                id: id.into(),
                value,
            })
            .unwrap();
        }
        s.dispatch(UiAction::SetBrushSize { value: 40.0 }).unwrap();
        s.dispatch(UiAction::SetColor {
            rgba: [0.8, 0.1, 0.2, 1.],
        })
        .unwrap();
        assert_eq!(s.engine.configured_brush().flow, 0.35);
        assert_eq!(s.engine.configured_brush().spacing, 0.2);
        assert_eq!(s.engine.configured_brush().shape.size_jitter, 0.3);
        assert_eq!(s.engine.configured_brush().diameter, 40.0);
        assert_eq!(s.engine.brush(), &active);
        s.pen(event(&s, 2, PenPhase::Up, 1.0));
        s.frame(20_000_000, 28_000_000).unwrap();
        assert_eq!(
            s.engine.backend().last_style.as_ref().unwrap().execution,
            original.execution_class()
        );
        s.pen(event(&s, 3, PenPhase::Down, 1.0));
        s.pen(event(&s, 4, PenPhase::Up, 1.0));
        s.frame(40_000_000, 48_000_000).unwrap();
        s.frame(41_000_000, 49_000_000).unwrap();
        s.frame(73_000_000, 81_000_000).unwrap();
        assert_eq!(s.engine.metrics().committed_strokes, 2);
        assert_eq!(s.engine.configured_brush().flow, 0.35);
        assert_eq!(s.engine.configured_brush().diameter, 40.0);
    }

    #[test]
    fn shared_color_slots_drive_transparent_paint_without_changing_the_tip() {
        let mut s = session(Platform::Gtk);
        let preset = s.state.brush.preset;
        s.dispatch(UiAction::Color {
            action: ColorAction::Select {
                slot: ColorSlot::Background,
            },
        })
        .unwrap();
        s.dispatch(UiAction::SetColor {
            rgba: [0.1, 0.8, 0.3, 1.],
        })
        .unwrap();
        assert_eq!(s.state.colors.background.rgba, s.state.brush.color);
        s.dispatch(UiAction::Color {
            action: ColorAction::Select {
                slot: ColorSlot::Transparent,
            },
        })
        .unwrap();
        s.pen(event(&s, 1, PenPhase::Down, 1.0));
        s.pen(event(&s, 2, PenPhase::Up, 1.0));
        s.frame(20_000_000, 28_000_000).unwrap();
        assert_eq!(
            s.engine.backend().last_style.as_ref().unwrap().mode,
            layer_render::DabMode::Erase
        );
        assert_eq!(s.state.brush.preset, preset);
        s.dispatch(UiAction::Color {
            action: ColorAction::Definition {
                color: layer_core::color::RgbColor::new(
                    layer_core::color::RgbSpace::Srgb,
                    [0., 0., 1., 1.],
                )
                .unwrap(),
            },
        })
        .unwrap();
        assert_eq!(s.state.colors.slot, ColorSlot::Background);
        s.pen(event(&s, 3, PenPhase::Down, 1.0));
        s.pen(event(&s, 4, PenPhase::Up, 1.0));
        s.frame(40_000_000, 48_000_000).unwrap();
        assert_eq!(
            s.engine.backend().last_style.as_ref().unwrap().mode,
            layer_render::DabMode::Paint
        );
    }

    #[test]
    fn unchanged_library_refresh_does_not_validate_or_lock_document_commands() {
        use layer_core::{EffectInstallMode};
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let package = package_json(s.effect_catalog.categories().to_vec(), s.effect_catalog.filters().to_vec());
        let revision = s.state.filter_catalog_revision;
        let commands = [CommandId::NewDocument, CommandId::OpenDocument, CommandId::ExportDocument];
        let enabled = commands.map(|id| s.command(id).enabled);
        let change = s.load_effect_package(&package,
            |_| panic!("inline sources"), EffectInstallMode::Merge).unwrap();
        assert!(!change.canvas_wake);
        assert_eq!(s.state.filter_catalog_revision, revision);
        assert!(!s.state.filter_load.pending);
        assert!(s.renderer_mut().validation.is_none());
        assert!(s.require_document_idle().is_ok());
        assert_eq!(commands.map(|id| s.command(id).enabled), enabled);
    }

    #[test]
    fn background_readback_waits_for_contacts_and_pending_filters() {
        use layer_core::{EffectInstallMode};
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.pen(event(&s, 1, PenPhase::Down, 1.0));
        assert!(!s.background_readback_idle());
        s.pen(event(&s, 2, PenPhase::Up, 1.0));
        s.frame(1, 1).unwrap();
        assert!(!s.engine.has_pending_input());
        assert!(s.background_readback_idle());
        s.frame(2, 2).unwrap();
        assert!(s.background_readback_idle());
        let package = package_json(s.effect_catalog.categories().to_vec(), vec![custom_filter("unsharp_mask")]);
        s.load_effect_package(
            &package,
            |_| panic!("inline sources"),
            EffectInstallMode::Merge,
        )
        .unwrap();
        assert!(s.state.filter_load.pending && s.filter_previews_idle());
        assert!(!s.background_readback_idle());
        assert!(s.renderer_mut().validation.is_some());
        assert_eq!(s.engine.backend().shader_idle.get(), (true, false), "speculative compiles hold while the validation is pending, and its required recipes still compile");
    }

    #[test]
    fn background_readback_preserves_queued_input_and_document_edit_guards() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        assert!(s.background_readback_idle());
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        assert!(s.pen_contact);
        assert!(!s.background_readback_idle());
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        s.frame(1, 1).unwrap();
        s.frame(2, 2).unwrap();
        assert!(s.background_readback_idle());
        let queued = event(&s, 3, PenPhase::Move, 0.);
        s.pen.push(queued).unwrap();
        assert!(s.filter_previews_idle() && s.engine.has_pending_input());
        assert!(!s.background_readback_idle());
        s.frame(3, 3).unwrap();
        assert!(!s.engine.has_pending_input());
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        assert!(s.engine.has_pending_document_edits());
        assert!(!s.background_readback_idle());
    }

    #[test]
    fn host_reports_do_not_postpone_background_shaders() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let inputs = s.engine.backend().shader_inputs;
        for frame in 1..4 {
            for report in [
                UiAction::MeasureDrawerTiles { measurements: vec![] },
                UiAction::MeasureColumnDrawers { measurements: vec![] },
                UiAction::MeasureHeader { height: 48., items: vec![] },
                UiAction::SystemThemeChanged { theme: Theme::Dark, accent: None },
            ] {
                assert!(report.is_host_report());
                s.dispatch(report).unwrap();
            }
            s.frame(frame, frame).unwrap();
        }
        assert_eq!(s.engine.backend().shader_inputs, inputs);
        s.dispatch(UiAction::SetBrushSize { value: 30. }).unwrap();
        assert_eq!(s.engine.backend().shader_inputs, inputs + 1);
    }

    #[test]
    fn shader_catalogue_yields_to_canvas_motion_without_blocking_visible_previews() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
        insert_effect(&mut s, "domain_warp");
        let layer = occurrence_token(s.engine.document().working.occurrence.unwrap());
        s.dispatch(UiAction::Effect { action: EffectAction::Set {
            layer, key: "animate".into(), value: layer_core::EffectValue::Toggle(false),
        }}).unwrap();
        s.frame(1, 1).unwrap();
        assert!(!s.engine.document().has_animated_effects());
        assert!(s.engine.frame_demand() != layer_render::FrameDemand::Wait);
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
        s.dispatch(UiAction::Effect { action: EffectAction::Set {
            layer, key: "animate".into(), value: layer_core::EffectValue::Toggle(true),
        }}).unwrap();
        s.frame(3, 3).unwrap();
        assert!(s.engine.document().has_animated_effects() && s.engine.frame_demand() != layer_render::FrameDemand::Wait);
        assert!(s.filter_previews_idle());
        assert_eq!(s.engine.backend().shader_idle.get(), (true, false));
        s.dispatch(UiAction::SetLayerVisibility { id: layer, visible: false }).unwrap();
        s.frame(4, 4).unwrap();
        assert!(!s.engine.document().has_animated_effects());
        assert!(s.engine.frame_demand() != layer_render::FrameDemand::Wait);
        s.frame(5, 5).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
        s.dispatch(UiAction::SetLayerVisibility { id: layer, visible: true }).unwrap();
        s.frame(6, 6).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, false));
        s.dispatch(UiAction::Effect { action: EffectAction::Set {
            layer, key: "animate".into(), value: layer_core::EffectValue::Toggle(false),
        }}).unwrap();
        s.frame(7, 7).unwrap();
        assert!(s.engine.frame_demand() != layer_render::FrameDemand::Wait);
        s.frame(8, 8).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
        s.renderer_mut().refining = true;
        s.frame(9, 9).unwrap();
        assert!(s.filter_previews_idle() && s.engine.frame_demand() != layer_render::FrameDemand::Wait);
        assert!(s.background_readback_idle());
        assert_eq!(s.engine.backend().shader_idle.get(), (true, false));
        s.renderer_mut().refining = false;
        s.frame(10, 10).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
    }

    #[test]
    fn frame_demand_restores_speculative_idle_when_backend_settles() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
        s.renderer_mut().refining = true;
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.backend().shader_idle.get(), (true, false));
        s.renderer_mut().refining = false;
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
    }

    #[test]
    fn runtime_filter_publication_is_atomic_and_uses_current_values() {
        use layer_core::{EffectInstallMode, EffectValue};
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        insert_effect(&mut s, "unsharp_mask");
        s.frame(0, 0).unwrap();
        let id = s.engine.document().working.occurrence.unwrap();
        let original = effects::effect_draft(s.engine.document(),id).unwrap();
        let mut definition = custom_filter("unsharp_mask");
        Arc::make_mut(&mut definition.program).label = "Runtime sharpness".into();
        let parameters = Arc::make_mut(&mut Arc::make_mut(&mut definition.program).parameters);
        parameters[0].label = "Runtime radius".into();
        let package = package_json(s.effect_catalog.categories().to_vec(), vec![definition]);
        let json = package;
        let change = s
            .load_effect_package(
                &json,
                |_| panic!("inline sources"),
                EffectInstallMode::Merge,
            )
            .unwrap();
        assert!(change.canvas_wake);
        assert_eq!(s.state.filter_catalog_revision, 0);
        assert_eq!(
            effects::effect_draft(s.engine.document(),id).unwrap(),
            original
        );
        assert!(
            s.load_effect_package(&json, |_| panic!(), EffectInstallMode::Merge)
                .is_err()
        );
        s.dispatch(UiAction::Effect {
            action: EffectAction::Set {
                layer: occurrence_token(id),
                key: "amount".into(),
                value: EffectValue::Number(175.),
            },
        })
        .unwrap();
        s.frame(1, 1).unwrap();
        let request = s.renderer_mut().validation.take().unwrap();
        assert_eq!(request.programs.len(), 1);
        s.renderer_mut().validation_result = Some(layer_render::EffectValidationResult {
            request_id: request.request_id,
            result: Ok(()),
        });
        s.pen.push(event(&s, 1, PenPhase::Hover, 0.)).unwrap();
        assert!(s.frame(2, 2).unwrap().canvas_wake);
        assert!(
            s.state.filter_load.pending,
            "publication waits for pending pen input"
        );
        s.frame(3, 3).unwrap();
        assert!(!s.state.filter_load.pending);
        assert!(s.state.filter_load.error.is_none());
        assert_eq!(s.state.filter_catalog_revision, 1);
        let current = effects::effect_draft(s.engine.document(),id).unwrap();
        assert_eq!(current.program,original.program);
        assert_eq!(s.effect_catalog.get("test:unsharp_mask").unwrap().label(),&layer_core::ResourceLabel::from("Runtime sharpness"));
        assert_eq!(current.value("amount"), Some(&EffectValue::Number(175.)));
        assert_ne!(s.state.layer_properties.controls[0].label, "Runtime radius");
        assert_eq!(s.filter_preview_revision(), 1);
        s.frame(4, 4).unwrap();
        // Device-side compilation failure must not publish any metadata or layers.
        let mut changed:serde_json::Value=serde_json::from_str(&json).unwrap();
        changed["filters"][0]["program"]["label"]=serde_json::json!("Rejected update");
        s.load_effect_package(&changed.to_string(), |_| panic!(), EffectInstallMode::Merge).unwrap();
        let request_id = s.state.filter_load.request_id;
        s.renderer_mut().validation_result = Some(layer_render::EffectValidationResult {
            request_id,
            result: Err("Invalid WGSL".into()),
        });
        s.frame(5, 5).unwrap();
        assert_eq!(s.state.filter_load.error.as_deref(), Some(s.localization().text(MessageId::RESOURCES_PACKAGE_VALIDATION_FAILED).as_ref()));
        assert_eq!(s.state.filter_catalog_revision, 1);
        assert_eq!(
            effects::effect_draft(s.engine.document(),id).unwrap(),
            current
        );
        let document = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        s.renderer_mut().validation = None;
        let change = s.load_effect_package(&json, |_| panic!(), EffectInstallMode::Merge).unwrap();
        assert_ne!(change.regions & regions::DOCUMENT, 0);
        assert!(!s.state.filter_load.pending);
        assert!(s.renderer_mut().validation.is_none());
        s.set_localization(Localizer::shared(crate::UiLanguage::Japanese));
        assert!(s.state.filter_load.error.is_none());
        assert_eq!(s.state.filter_catalog_revision, 1);
        assert_eq!(s.engine.document(), &document);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn runtime_filter_add_refreshes_catalog_and_shared_controls() {
        use layer_core::{EffectCategory, EffectInstallMode};
        use std::sync::Arc;
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let mut s = session(platform);
            let mut definition = custom_filter("brightness_contrast");
            s.frame(0, 0).unwrap();
            let program = Arc::make_mut(&mut definition.program);
            program.id = "test:runtime".into();
            program.label = "Runtime test".into();
            definition.category = "examples".into();
            let package = package_json(vec![EffectCategory { id: "examples".into(), label: "Examples".into(), }], vec![definition]);
            s.load_effect_package(
                &package,
                |_| panic!(),
                EffectInstallMode::Add,
            )
            .unwrap();
            let request_id = s.state.filter_load.request_id;
            s.renderer_mut().validation_result = Some(layer_render::EffectValidationResult {
                request_id,
                result: Ok(()),
            });
            s.frame(0, 0).unwrap();
            assert_eq!(s.state.adjustments.len(), s.effect_catalog.filters().len());
            assert_eq!(
                s.state.filter_categories.last().unwrap().label.as_ref(),
                "Examples"
            );
            let menu = s.application_menu(ApplicationMenu::Filter);
            let category = menu
                .sections
                .iter()
                .flatten()
                .find(|i| i.label == "Examples")
                .unwrap();
            let filter = &category.sections[0][0];
            assert_eq!(filter.label, "Runtime test");
            s.dispatch(filter.action.clone().unwrap()).unwrap();
            assert_eq!(s.state.layer_properties.controls.len(), 2);
        }
    }
    #[test]
    fn runtime_filter_add_preserves_a_document_only_program() {
        use layer_core::{EffectInstallMode, EffectInstance};
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        let mut definition = custom_filter("brightness_contrast");
        Arc::make_mut(&mut definition.program).id = "document:custom".into();
        let (id,edit)=effect_insertion(s.engine.document(),EffectInstance::new(definition.program()),"Document-only filter");
        s.layer_edit(edit).unwrap();
        s.frame(0, 0).unwrap();
        let original = effects::effect_draft(s.engine.document(),id).unwrap();
        Arc::make_mut(&mut definition.program).label = "Different definition".into();
        let package = package_json(s.effect_catalog.categories().to_vec(), vec![definition]);
        s.load_effect_package(&package, |_| panic!(), EffectInstallMode::Add).unwrap();
        s.renderer_mut().validation_result=Some(layer_render::EffectValidationResult {request_id:s.state.filter_load.request_id,result:Ok(())});
        s.frame(1,1).unwrap();
        assert_eq!(effects::effect_draft(s.engine.document(),id).unwrap(),original);
        assert_eq!(s.effect_catalog.get("document:custom").unwrap().label(),&layer_core::ResourceLabel::from("Different definition"));
    }

    #[test]
    fn clean_close_during_library_warmup_preserves_document_and_input_guards() {
        use layer_core::{EffectInstallMode};
        {
            for dirty in [false, true] {
                for interaction in [false, true] {
                    let mut s = session(Platform::Web);
                    s.set_document_replacement(true);
                    if dirty {
                        invoke(&mut s, CommandId::AddLayer);
                        s.frame(0, 0).unwrap();
                    }
                    s.frame(0, 0).unwrap();
                    let mut definition = custom_filter("unsharp_mask");
                    std::sync::Arc::make_mut(&mut definition.program).label = "Changed library program".into();
                    let package = package_json(s.effect_catalog.categories().to_vec(), vec![definition]);
                    let manifest = package;
                    s.load_effect_package(&manifest, |_| panic!(), EffectInstallMode::Merge).unwrap();
                    assert!(s.state.filter_load.pending);
                    // A pending read-only library does not make document
                    // replacement safe: its validation still belongs to this session.
                    assert!(s.request_document_open(false).is_err());
                    assert!(s.request_document_open(true).is_err());
                    let checkpoint = s.engine.checkpoint();
                    if interaction { s.pen.push(event(&s, 1, PenPhase::Hover, 0.)).unwrap(); }
                    assert_eq!(s.require_workspace_idle().is_ok(), !interaction);
                    let accepted = !interaction;
                    let can_close = accepted && !dirty;
                    s.refresh_commands();
                    assert_eq!(s.command(CommandId::CloseDocument).enabled, accepted);
                    assert_eq!(s.request_document_close().is_ok(), accepted);
                    if accepted && dirty {
                        let id = s.files.pending.as_ref().unwrap().0;
                        s.respond_document_close(id, CloseDecision::Cancel).unwrap();
                        assert!(s.state.document_file.modified);
                    }
                    assert_eq!(s.state.document_file.close_ready, can_close);
                    assert_eq!(s.engine.checkpoint(), checkpoint);
                    assert!(s.state.filter_load.pending);
                    s.frame(0, 0).unwrap();
                    // If application termination is cancelled, completion remains
                    // valid and a later unsaved prompt still preserves edits.
                    if can_close {
                        s.reset_document_close();
                    }
                    s.renderer_mut().validation_result =
                        Some(layer_render::EffectValidationResult {
                            request_id: s.state.filter_load.request_id,
                            result: Ok(()),
                        });
                    s.frame(1, 1).unwrap();
                    assert!(!s.state.filter_load.pending);
                    assert_eq!(s.engine.checkpoint(), checkpoint);
                    if !can_close {
                        s.request_document_close().unwrap();
                        if dirty {
                            let id = s.files.pending.as_ref().unwrap().0;
                            s.respond_document_close(id, CloseDecision::Cancel).unwrap();
                            assert!(!s.state.document_file.close_ready);
                            assert!(s.state.document_file.modified);
                        } else {
                            assert!(s.state.document_file.close_ready);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn save_and_close_during_library_warmup_waits_for_the_saved_checkpoint() {
        use layer_core::{EffectInstallMode};
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::AddLayer);
        s.frame(0, 0).unwrap();
        let document = s.engine.document().clone();
        let mut definition = custom_filter("unsharp_mask");
        Arc::make_mut(&mut definition.program).label = "New library version".into();
        let package = package_json(s.effect_catalog.categories().to_vec(), vec![definition]);
        s.load_effect_package(
            &package,
            |_| panic!(),
            EffectInstallMode::Merge,
        )
        .unwrap();
        s.request_document_close().unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        s.respond_document_close(id, CloseDecision::Save).unwrap();
        let id = s.files.pending.as_ref().unwrap().0;
        let project = s
            .capture_project_save(
                id,
                DocumentLocation {
                    uri: "fixture.capy".into(),
                    name: "fixture.capy".into(),
                },
            )
            .unwrap();
        let captured = Document::from_artwork((*project.artwork).clone()).unwrap();
        let mut expected = document.clone();
        expected.artwork.outputs.get_mut(expected.artwork.default_output).unwrap().context = captured.output().context.clone();
        assert_live_artwork_eq(&captured, &expected);
        assert!(s.state.filter_load.pending);
        assert!(s.state.document_file.modified);
        assert!(!s.state.document_file.close_ready);
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.state.filter_load.pending);
        assert!(!s.state.document_file.modified);
        assert!(s.state.document_file.close_ready);
        assert_eq!(s.engine.document(), &document);
    }

    #[test]
    fn startup_filter_library_does_not_rewrite_saved_programs() {
        use layer_core::{EffectInstallMode};
        use std::sync::Arc;
        let mut s = session(Platform::Gtk);
        insert_effect(&mut s, "unsharp_mask");
        s.frame(0, 0).unwrap();
        let document = s.engine.document().clone();
        let handle=document.working.occurrence.unwrap();
        let (_,application)=effects::effect_application(&document,handle).unwrap();
        let original=application.program.clone();
        let checkpoint = s.engine.checkpoint();
        let mut definition = custom_filter("unsharp_mask");
        Arc::make_mut(&mut definition.program).label = "New library version".into();
        let package = package_json(s.effect_catalog.categories().to_vec(), vec![definition]);
        s.load_effect_package(
            &package,
            |_| panic!(),
            EffectInstallMode::Merge,
        )
        .unwrap();
        assert!(
            s.renderer_mut()
                .validation
                .as_ref()
                .unwrap()
                .retained_programs
                .contains(&original)
        );
        s.renderer_mut().validation_result = Some(layer_render::EffectValidationResult {
            request_id: s.state.filter_load.request_id,
            result: Ok(()),
        });
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.document(), &document);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(
            s.effect_catalog.get("test:unsharp_mask").unwrap().label(),
            &layer_core::ResourceLabel::from("New library version")
        );
    }

    #[test]
    fn filter_picker_search_and_categories_are_ui_only() {
        let mut s = session(Platform::Gtk);
        let revision = s.engine.document().revision;
        let update = s
            .dispatch(UiAction::FilterPicker {
                action: FilterPickerAction::Search {
                    query: "  COLOR   balance ".into(),
                },
            })
            .unwrap();
        assert!(!update.canvas_wake);
        assert_eq!(s.state.adjustments.len(), 1);
        assert_eq!(s.state.adjustments[0].id, "color_balance".into());
        s.dispatch(UiAction::FilterPicker {
            action: FilterPickerAction::Category {
                category: Some("tone".into()),
            },
        })
        .unwrap();
        assert!(s.state.adjustments.is_empty());
        s.dispatch(UiAction::FilterPicker {
            action: FilterPickerAction::ToggleSearch,
        })
        .unwrap();
        assert!(s.state.filter_picker.search.is_none());
        assert!(
            s.state
                .adjustments
                .iter()
                .all(|f| f.category == "tone".into())
        );
        s.dispatch(UiAction::FilterPicker {
            action: FilterPickerAction::Category { category: None },
        })
        .unwrap();
        assert_eq!(
            s.state.adjustments.len(),
            layer_core::bundled_effect_catalog().filters().len()
        );
        assert_eq!(s.engine.document().revision, revision);
        for choice in &s.state.adjustments {
            assert_eq!(
                choice.animated,
                s.effect_catalog.get(&choice.id).unwrap().program.time
            );
            assert_eq!(choice.tooltip.contains("Animated"), choice.animated);
        }
    }

    #[test]
    fn group_isolation_returns_to_normal_and_protects_attached_content() {
        let mut s = session(Platform::Gtk);
        layer(&mut s, LayerAction::New { group: true, clipped: false });
        let group = s.engine.document().working.occurrence.unwrap();
        let id = occurrence_token(group);
        layer(&mut s, LayerAction::Blend { id, value: layer_core::LayerBlend::Multiply.code() });
        layer(&mut s, LayerAction::TogglePassThrough { id });
        assert!(s.engine.document().scene().occurrence(group).unwrap().passes_through());
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::AlphaLock { id, value: true } }).is_err());
        layer(&mut s, LayerAction::TogglePassThrough { id });
        assert_eq!(s.engine.document().scene().occurrence(group).unwrap().blend, layer_core::LayerBlend::Normal);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(group).unwrap().passes_through());
        invoke(&mut s, CommandId::Redo);
        layer(&mut s, LayerAction::New { group: false, clipped: true });
        let paint = s.engine.document().working.occurrence.unwrap();
        assert_eq!(s.engine.document().scene().parent(paint), s.engine.document().scene().parent(group));
        assert_eq!(s.engine.document().scene().clipping_base(paint), Some(group));
        let before = s.engine.document().artwork.clone();
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::TogglePassThrough { id } }).is_err());
        assert_eq!(s.engine.document().artwork, before);
    }

    #[test]
    fn attached_effect_moves_with_its_owner_and_detaches_in_one_undo_step() {
        let mut s = session(Platform::Gtk);
        let base = s.engine.document().working.occurrence.unwrap();
        insert_effect(&mut s, "curves");
        let effect = s.engine.document().working.occurrence.unwrap();
        let before_attach=s.engine.document().artwork.clone();
        assert_eq!(s.layer_drop_preview(occurrence_token(effect),occurrence_token(base),0.5,LayerDropSurface::Thumbnail),Some(LayerDropHint{target:occurrence_token(base),position:LayerDropPosition::Attach, effect_owner: Some(occurrence_token(base))}));
        assert_eq!(s.engine.document().artwork,before_attach);
        layer(&mut s, LayerAction::Drop { id: occurrence_token(effect), target: occurrence_token(base), fraction: 0.5, surface: LayerDropSurface::Thumbnail });
        assert_eq!(s.engine.document().scene().effect_owner(effect), Some(base));
        layer(&mut s, LayerAction::Select { id: occurrence_token(base), mask: false });
        layer(&mut s, LayerAction::New { group: false, clipped: true });
        let clipped = s.engine.document().working.occurrence.unwrap();
        assert_eq!(s.engine.document().scene().clipping_base(clipped), Some(base));
        assert!(s.engine.document().scene().position(clipped) < s.engine.document().scene().position(effect));
        let before = s.engine.document().artwork.clone();
        layer(&mut s, LayerAction::Clip { id: occurrence_token(effect), value: false });
        let scene = s.engine.document().scene();
        assert_eq!(scene.effect_owner(effect), None);
        assert_eq!(scene.clipping_base(clipped), Some(base));
        assert!(scene.position(effect) < scene.position(clipped));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().artwork, before);
        layer(&mut s, LayerAction::New { group: true, clipped: false });
        let group = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::Drop { id: occurrence_token(base), target: occurrence_token(group), fraction: 0.5, surface: LayerDropSurface::Row, });
        let scene = s.engine.document().scene();
        for id in [clipped, effect, base] { assert_eq!(scene.parent(id), Some(group)); }
        assert_eq!(scene.effect_owner(effect), Some(base));
        assert_eq!(scene.clipping_base(clipped), Some(base));
    }

    #[test]
    fn filter_insertion_preserves_clipping_stack_and_delete_capabilities() {
        let mut s = session(Platform::Gtk);
        let base=s.engine.document().working.occurrence.unwrap();
        let paper=s.engine.document().scene().order()[1];
        for _ in 0..2 {
            layer(&mut s, LayerAction::New { group: false, clipped: true, });
        }
        let scene=s.engine.document().scene();
        let clips:Vec<_>=scene.order().iter().copied().filter(|h|scene.occurrence(*h).unwrap().attachment == layer_core::Attachment::Clip).collect();
        let top = clips[0];
        s.dispatch(UiAction::SetLayerVisibility {
            id: occurrence_token(top),
            visible: false,
        })
        .unwrap();
        for selected in [base, clips[1], top] {
            s.dispatch(UiAction::SelectLayer { id: occurrence_token(selected) })
                .unwrap();
            assert!(
                s.state.layer_tools.can_delete,
                "deleting a base carries its clipping run"
            );
            s.dispatch(UiAction::Effect {
                action: EffectAction::Insert {
                    effect: "heat_haze".into(),
                },
            })
            .unwrap();
            let doc = s.engine.document();
            assert_eq!(doc.scene().order()[0], doc.working.occurrence.unwrap());
            assert_eq!(doc.scene().order()[1], top);
            for clip in &clips {
                assert_eq!(doc.clipping_base(*clip), Some(base));
            }
            assert!(s.state.layer_tools.can_delete);
            layer(&mut s, LayerAction::DeleteSelected);
            assert_eq!(s.engine.document().scene().order()[0], top);
        }
        s.dispatch(UiAction::SelectLayer { id: occurrence_token(paper) }).unwrap();
        assert!(s.state.layer_tools.can_delete, "unlocked paper can be deleted");
    }

    #[test]
    fn layer_row_selection_references_and_editing_are_independent() {
        let mut s = session(Platform::Gtk);
        let send = layer;
        send(
            &mut s,
            LayerAction::New {
                group: false,
                clipped: false,
            },
        );
        let second = s.engine.document().working.occurrence.unwrap();
        send(
            &mut s,
            LayerAction::AddMask {
                id: occurrence_token(second),
                replace: false,
            },
        );
        send(&mut s, LayerAction::ToggleSelection { id: 1 });
        assert_eq!(s.state.layers.iter().filter(|l| l.selected).count(), 2);
        assert_eq!(s.engine.document().working.occurrence.unwrap(), second);
        assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
        send(&mut s, LayerAction::ReferenceSelection);
        assert_eq!(s.engine.document().scene().references().len(), 2);
        assert!(s.state.layer_tools.references_selected);
        assert_eq!(s.state.layers.iter().filter(|l| l.selected).count(), 1);
        assert_eq!(
            s.state
                .layer_tools
                .editing_layer
                .as_ref()
                .unwrap()
                .selection_icon,
            "layer-reference-symbolic"
        );
        send(&mut s, LayerAction::ToggleSelection { id: 1 });
        assert!(
            s.state
                .layers
                .iter()
                .filter(|l| l.selected)
                .all(|l| l.selection_icon == "layer-selection-checked-symbolic")
        );
        // The editing target can be unselected and remains editable.
        send(&mut s, LayerAction::ToggleSelection { id: occurrence_token(second) });
        assert!(
            s.state
                .layers
                .iter()
                .any(|l| l.editing && !l.selected && l.mask_selected)
        );
        assert_eq!(
            s.state
                .layers
                .iter()
                .find(|l| l.id == 1)
                .unwrap()
                .selection_icon,
            "layer-selection-checked-symbolic"
        );
        assert_eq!(
            s.state
                .layers
                .iter()
                .find(|l| l.editing)
                .unwrap()
                .selection_icon,
            "layer-reference-symbolic"
        );
        // A checked reference is an add operation, never a surprising removal.
        send(&mut s, LayerAction::ReferenceSelection);
        assert_eq!(s.engine.document().scene().references().len(), 2);
        assert_eq!(s.state.layers.iter().filter(|l| l.selected).count(), 1);
        assert_eq!(s.engine.document().working.occurrence.unwrap(), second);
        assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
        // Only the sole editing target toggles reference use off.
        assert_eq!(
            s.state.layer_tools.reference_action_label.as_ref(),
            "Stop using this layer as a reference"
        );
        send(&mut s, LayerAction::ReferenceSelection);
        assert_eq!(
            s.engine.document().scene().references(),
            std::collections::BTreeSet::from([occurrence_handle(1).unwrap()])
        );
        s.engine.undo().unwrap();
        assert_eq!(s.engine.document().scene().references().len(), 2);
        send(&mut s, LayerAction::Delete { id: 1 });
        assert!(!s.engine.document().scene().references().contains(&occurrence_handle(1).unwrap()));
        s.engine.undo().unwrap();
        assert_eq!(s.engine.document().scene().references().len(), 2);
        send(&mut s, LayerAction::Select { id: 1, mask: false });
        assert_eq!(s.state.layers.iter().filter(|l| l.selected).count(), 1);
        assert!(s.state.layers.iter().any(|l| l.id == 1 && l.editing));
        assert_eq!(
            s.state
                .layers
                .iter()
                .find(|l| l.id == 1)
                .unwrap()
                .selection_icon,
            "layer-reference-symbolic"
        );
    }

    #[test]
    fn layer_row_navigation_preserves_mask_target_and_uses_visible_range() {
        let mut s = session(Platform::Gtk);
        let base = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        let top = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::AddMask { id: occurrence_token(top), replace: false });
        let mask = s.engine.document().working.target;
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(base), extend: false, toggle: true });
        let checked = s.selected_layers().clone();
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(top), extend: false, toggle: false });
        assert_eq!(s.selected_layers(), &checked);
        assert_eq!(s.engine.document().working.target, mask);
        assert!(!s.state.layers.iter().find(|row| row.id == occurrence_token(top)).unwrap().content_selected);
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(base), extend: false, toggle: false });
        assert_eq!(s.selected_layers(), &checked);
        assert_eq!(s.engine.document().working.occurrence, Some(base));
        assert!(s.state.layers.iter().find(|row| row.id == occurrence_token(base)).unwrap().content_selected);
        layer(&mut s, LayerAction::Select { id: occurrence_token(base), mask: false });
        layer(&mut s, LayerAction::New { group: true, clipped: false });
        let group = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        let child = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(top) });
        layer(&mut s, LayerAction::Collapse { id: occurrence_token(group) });
        assert_eq!(s.engine.document().working.occurrence, Some(group));
        assert!(!s.selected_layers().contains(&child));
        assert!(s.selected_layers().contains(&group));
        layer(&mut s, LayerAction::SelectAllLayers { selected: true });
        assert!(!s.selected_layers().contains(&child));
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(top), extend: true, toggle: true });
        let rows: Vec<_> = s.state.layers.iter().map(|row| occurrence_handle(row.id).unwrap()).collect();
        let start = rows.iter().position(|id| *id == group).unwrap();
        let end = rows.iter().position(|id| *id == top).unwrap();
        assert_eq!(s.selected_layers(), &rows[start.min(end)..=start.max(end)].iter().copied().collect());
        assert_eq!(s.engine.document().working.occurrence, Some(group));
        layer(&mut s, LayerAction::Collapse { id: occurrence_token(group) });
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(top), extend: false, toggle: false });
        for _ in 0..2 { layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(child) }); }
        layer(&mut s, LayerAction::Collapse { id: occurrence_token(group) });
        assert_eq!(s.engine.document().working.layer_anchor, Some(child));
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(top), extend: true, toggle: false });
        assert_eq!(s.engine.document().working.layer_anchor, Some(top));
        assert_eq!(s.selected_layers(), &[top].into());
        layer(&mut s, LayerAction::SelectRow { id: occurrence_token(group), extend: true, toggle: false });
        assert_eq!(s.selected_layers(), &rows[start.min(end)..=start.max(end)].iter().copied().collect());
        assert_eq!(s.engine.document().working.occurrence, Some(top));
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(child).is_none());
    }

    #[test]
    fn layer_duplicate_delete_and_expanded_folder_restore_checked_rows() {
        let mut s = session(Platform::Gtk);
        let base = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(base) });
        let original = s.selected_layers().clone();
        layer(&mut s, LayerAction::DuplicateSelected);
        let copies = s.selected_layers().clone();
        assert_eq!(copies.len(), 2);
        assert!(copies.is_disjoint(&original));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.selected_layers(), &original);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.selected_layers(), &copies);
        layer(&mut s, LayerAction::GroupSelected);
        let group = s.engine.document().working.occurrence.unwrap();
        assert_eq!(s.selected_layers(), &[group].into());
        layer(&mut s, LayerAction::DeleteSelected);
        assert!(s.engine.document().scene().occurrence(group).is_none());
        for &id in &copies { assert_eq!(s.engine.document().scene().parent(id), None); }
        let after_delete = s.selected_layers().clone();
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.selected_layers(), &[group].into());
        for &id in &copies { assert_eq!(s.engine.document().scene().parent(id), Some(group)); }
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.selected_layers(), &after_delete);
    }

    #[test]
    fn solo_retains_hidden_descendants_and_restores_its_history_snapshot() {
        let mut s = session(Platform::Gtk);
        layer(&mut s, LayerAction::New { group: true, clipped: false });
        let group = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        let hidden = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::Visibility { id: occurrence_token(hidden), value: false });
        layer(&mut s, LayerAction::Select { id: occurrence_token(group), mask: false });
        let visibility = |s: &UiSession<Recorder>| s.engine.document().scene().order().iter().map(|id|
            (*id, s.engine.document().scene().occurrence(*id).unwrap().visible)).collect::<std::collections::BTreeMap<_,_>>();
        let before = visibility(&s);
        layer(&mut s, LayerAction::SoloSelected);
        let solo = visibility(&s);
        assert!(!solo[&hidden]);
        assert!(s.engine.document().working.solo_visibility.is_some());
        invoke(&mut s, CommandId::Undo);
        assert_eq!(visibility(&s), before);
        assert!(s.engine.document().working.solo_visibility.is_none());
        invoke(&mut s, CommandId::Redo);
        assert_eq!(visibility(&s), solo);
        assert!(s.engine.document().working.solo_visibility.is_some());
        layer(&mut s, LayerAction::SoloSelected);
        assert_eq!(visibility(&s), before);
        assert!(s.engine.document().working.solo_visibility.is_none());
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.solo_visibility.is_some());
        layer(&mut s, LayerAction::ShowAll);
        assert!(s.engine.document().working.solo_visibility.is_none());
        assert!(visibility(&s).values().all(|value| *value));
    }

    #[test]
    fn common_opacity_gestures_preserve_effect_parameters_and_history() {
        for platform in [Platform::Mac, Platform::Ios] {
        for (effect, attached) in [(None, false), (Some("threshold"), false), (Some("threshold"), true),
            (Some("gaussian_blur"), false), (Some("gaussian_blur"), true)] {
            let mut s = session(platform);
            let owner = s.engine.document().working.occurrence.unwrap();
            if let Some(effect) = effect {
                let action = if attached { EffectAction::InsertAttached {effect: effect.into(),
                    owner: occurrence_token(owner), epoch: s.state.document_file.epoch} }
                    else { EffectAction::Insert {effect: effect.into()} };
                s.dispatch(UiAction::Effect {action}).unwrap();
            }
            let handle = s.engine.document().working.occurrence.unwrap();
            let id = occurrence_token(handle);
            let original = s.engine.document().scene().occurrence(handle).unwrap().clone();
            let application = s.engine.document().scene().effect_application(handle).cloned();
            assert_eq!(s.engine.document().scene().effect_owner(handle), attached.then_some(owner));
            assert!(s.state.layer_tools.controls.opacity);
            let gesture = |phase, opacity| serde_json::from_value::<UiAction>(serde_json::json!({
                "type":"effect", "action":{"op":"gesture", "phase":phase,
                    "action":{"op":"layer_opacity", "layer":id, "opacity":opacity}}
            })).unwrap();
            let checkpoint = s.engine.checkpoint();
            s.dispatch(gesture(ContactPhase::Down, original.opacity)).unwrap();
            s.dispatch(gesture(ContactPhase::Move, 0.35)).unwrap();
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap().opacity, 0.35);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            for phase in [ContactPhase::Move, ContactPhase::Up] {
                s.dispatch(UiAction::Effect {action: EffectAction::Gesture {phase,
                    action: Box::new(EffectAction::Set {layer: id, key: "opacity".into(), value: layer_core::EffectValue::Number(0.8)}),
                }}).unwrap();
                assert_eq!(s.engine.document().scene().occurrence(handle).unwrap().opacity, 0.35);
                assert_eq!(s.engine.checkpoint(), checkpoint);
            }
            s.dispatch(gesture(ContactPhase::Cancel, 0.35)).unwrap();
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap(), &original);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            s.dispatch(gesture(ContactPhase::Down, original.opacity)).unwrap();
            s.dispatch(gesture(ContactPhase::Move, 0.55)).unwrap();
            s.dispatch(gesture(ContactPhase::Up, 0.55)).unwrap();
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap().opacity, 0.55);
            assert_eq!(s.engine.document().scene().effect_application(handle).cloned(), application);
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap(), &original);
            invoke(&mut s, CommandId::Redo);
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap().opacity, 0.55);
            if effect.is_some() {
            let parameter = s.state.layer_properties.controls.iter().find(|control|
                matches!(&control.value, layer_core::EffectValue::Number(_))).unwrap();
            let key = parameter.key.clone();
            let value = parameter.value.clone();
            let parameter_gesture = |phase| UiAction::Effect {action: EffectAction::Gesture {phase,
                action: Box::new(EffectAction::Set {layer: id, key: key.clone(), value: value.clone()}),
            }};
            s.dispatch(parameter_gesture(ContactPhase::Down)).unwrap();
            s.dispatch(gesture(ContactPhase::Move, 0.8)).unwrap();
            s.dispatch(gesture(ContactPhase::Up, 0.8)).unwrap();
            assert_eq!(s.engine.document().scene().occurrence(handle).unwrap().opacity, 0.55);
            s.dispatch(parameter_gesture(ContactPhase::Cancel)).unwrap();
            assert_eq!(s.engine.document().scene().effect_application(handle).cloned(), application);
            }
            layer(&mut s, LayerAction::Lock {id, value: true});
            assert!(s.dispatch(gesture(ContactPhase::Down, 0.55)).is_err());
        }
        }
    }

    #[test]
    fn property_opacity_uses_layer_lock_and_validation_policy() {
        let property = |layer, opacity| UiAction::Effect {
            action: EffectAction::Set {
                layer,
                key: "opacity".into(),
                value: layer_core::EffectValue::Number(opacity),
            },
        };
        for kind in ["paint", "group", "inherited"] {
            let mut s = session(Platform::Gtk);
            let paint = occurrence_token(s.engine.document().working.occurrence.unwrap());
            let mut target = paint;
            let mut lock = paint;
            if kind != "paint" {
                layer(&mut s, LayerAction::New { group: true, clipped: false, });
                lock = occurrence_token(s.engine.document().working.occurrence.unwrap());
                target = lock;
                if kind == "inherited" {
                    layer(&mut s, LayerAction::Drop { id: paint, target: lock, fraction: 0.5,  surface: LayerDropSurface::Row, });
                    target = paint;
                }
            }
            s.dispatch(property(target, 0.35)).unwrap();
            layer(&mut s, LayerAction::Lock { id: lock, value: true, });
            let revision = s.engine.document().revision;
            for action in [
                property(target, 0.55),
                UiAction::Effect {
                    action: EffectAction::Reset {
                        layer: target,
                        key: "opacity".into(),
                    },
                },
                UiAction::Effect {
                    action: EffectAction::Number {
                        layer: target,
                        key: "opacity".into(),
                        operation: NumericOperation::Step { steps: 1. },
                    },
                },
                UiAction::SetLayerOpacity {
                    id: Some(target),
                    opacity: 0.55,
                },
            ] {
                assert!(
                    s.dispatch(action).is_err(),
                    "{kind} must reject a locked opacity edit"
                );
                assert_eq!(
                    s.engine.document().revision,
                    revision,
                    "Rejected edits must not add history"
                );
                assert_eq!(
                    s.engine.document().scene().occurrence(occurrence_handle(target).unwrap()).unwrap().opacity,
                    0.35
                );
            }
            layer(&mut s, LayerAction::Lock { id: lock, value: false, });
            s.dispatch(property(target, 0.55)).unwrap();
            assert_eq!(
                s.engine.document().scene().occurrence(occurrence_handle(target).unwrap()).unwrap().opacity,
                0.55
            );
        }
        let mut s = session(Platform::Gtk);
        let target = occurrence_token(s.engine.document().working.occurrence.unwrap());
        let revision = s.engine.document().revision;
        for opacity in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            assert!(s.dispatch(property(target, opacity)).is_err());
            assert_eq!(s.engine.document().revision, revision);
        }
        let mut s = UiSession::from_project(
            Recorder::default(),
            new_drawing(64, 64, &Localizer::shared(UiLanguage::English)).unwrap(),
            None,
            [128, 128],
            Platform::Gtk,
        )
        .unwrap();
        let paper = 2;
        s.dispatch(UiAction::SetLayerOpacity { id: Some(paper), opacity: 0.4 }).unwrap();
        assert_eq!(
            s.engine.document().scene().occurrence(occurrence_handle(paper).unwrap()).unwrap().opacity,
            0.4
        );
        invoke(&mut s, CommandId::Undo);
        assert_eq!(
            s.engine.document().scene().occurrence(occurrence_handle(paper).unwrap()).unwrap().opacity,
            1.
        );
    }

    #[test]
    fn canvas_tools_are_shared_toolbar_commands() {
        let mut s = session(Platform::Gtk);
        for (command, tool) in [
            (CommandId::Lasso, LayerCanvasTool::Select),
            (CommandId::Move, LayerCanvasTool::Move),
            (CommandId::Brush, LayerCanvasTool::Paint),
        ] {
            s.dispatch(UiAction::Invoke { command }).unwrap();
            assert_eq!(s.state.layer_tools.tool, tool);
            for candidate in [
                CommandId::Lasso,
                CommandId::Move,
                CommandId::Brush,
                CommandId::Eraser,
            ] {
                assert_eq!(s.command(candidate).selected, candidate == command);
            }
        }
    }

    #[test]
    fn layer_context_preserves_checks_and_bulk_duplicate_keeps_clipping_stacks() {
        let mut s = session(Platform::Gtk);
        let send = layer;
        send(
            &mut s,
            LayerAction::New {
                group: false,
                clipped: true,
            },
        );
        let shade = s.engine.document().working.occurrence.unwrap();
        send(&mut s, LayerAction::ToggleSelection { id: 1 });
        send(
            &mut s,
            LayerAction::Context {
                id: occurrence_token(shade),
                mask: false,
            },
        );
        assert_eq!(s.engine.document().working.layer_selection.len(), 2);
        send(&mut s, LayerAction::DuplicateSelected);
        let doc = s.engine.document();
        let copies: Vec<_> = doc.ordered_layers().iter().copied().take(2).collect();
        assert_eq!(doc.scene().occurrence(copies[0]).unwrap().attachment, layer_core::Attachment::Clip);
        assert_eq!(doc.clipping_base(copies[0]), Some(copies[1]));
        assert_eq!(doc.clipping_base(shade), Some(occurrence_handle(1).unwrap()));
        assert_eq!(s.engine.document().working.layer_selection.len(), 2);
        send(&mut s, LayerAction::DeleteSelected);
        assert_eq!(s.engine.document().scene().order().len(), 3);
        s.engine.undo().unwrap();
        assert_eq!(s.engine.document().scene().order().len(), 5);
    }

    #[test]
    fn layer_context_selects_the_requested_target_without_reselecting_it() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            layer(&mut s, LayerAction::AddMask { id: 1, replace: false });
            for mask in [true, false, true] {
                layer(&mut s, LayerAction::Context { id: 1, mask });
                assert_eq!(s.state.layer_tools.editing_layer.as_ref().unwrap().mask_selected, mask);
                let generation = s.engine.document().working.generation;
                layer(&mut s, LayerAction::Context { id: 1, mask });
                assert_eq!(s.engine.document().working.generation, generation);
            }
        }
    }

    #[test]
    fn paper_stays_at_the_bottom_without_a_mask() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectLayer { id: 2 }).unwrap();
        let paper_handle = occurrence_handle(2).unwrap();
        let paper = s.engine.document().scene().occurrence(paper_handle).unwrap();
        assert_eq!((paper.kind(), paper.name.as_ref()), (LayerKind::Effect, "Paper"));
        assert!(paper.mask.is_none());
        assert_eq!(s.engine.document().scene().effect(paper_handle).unwrap().constant_color(), Some(layer_core::color::RgbColor::WHITE));
        let controls = s.state.layer_tools.controls;
        assert!(controls.opacity && !controls.mask && controls.blend && controls.edit_lock);
        let row = s.state.layers.iter().find(|l| l.id == 2).unwrap();
        assert!(row.has_thumbnail);
        assert_eq!(row.content_icon.as_deref(), Some("layer-paper-symbolic"));
        assert_eq!(s.engine.document().drawing_target(), s.engine.document().scene().source_target(occurrence_handle(1).unwrap()));
        assert!(!row.can_drop_below);
        for kind in [PointerKind::Mouse, PointerKind::Touch, PointerKind::Pen] {
            assert!(!row.can_drag(kind, false, true));
            assert!(!row.can_drag(kind, true, true));
        }
        assert_eq!(s.layer_drop_preview(2, 1, 0., LayerDropSurface::Row), None);
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::Drop { id: 2, target: 1, fraction: 0., surface: LayerDropSurface::Row } }).is_err());
        layer(&mut s, LayerAction::Drop { id: 1, target: 2, fraction: 1., surface: LayerDropSurface::Row, });
        assert_eq!(s.state.layers.last().unwrap().id, 2);
        let document = s.engine.document();
        let paint = layer_core::authored::RecordChange::insert(&document.artwork.paint, layer_core::authored::PaintSource { color_mode: Default::default(),
            domain: document.composition().size, base: None, raster: Default::default(), operations: Default::default(),
        });
        let occurrence = layer_core::authored::RecordChange::insert(&document.artwork.occurrences,
            layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Paint(paint.handle), "Bottom"));
        let bottom = occurrence.handle;
        let root = document.composition().result;
        let mut stack = document.artwork.stacks.get(root).unwrap().clone();
        stack.entries.push(bottom);
        let stack = layer_core::authored::RecordChange::replace(&document.artwork.stacks, root, Some(stack)).unwrap();
        let before = s.engine.document().clone();
        assert!(s.engine.apply_edit(layer_core::Edit::Batch(vec![layer_core::Edit::Paint(paint), layer_core::Edit::Occurrence(occurrence), layer_core::Edit::Stack(stack)])).is_err());
        test_support::assert_live_artwork_eq(s.engine.document(), &before);
    }

    #[test]
    fn copied_masks_keep_full_canvas_geometry_and_linkage_across_offset_owners() {
        for linked in [false, true] {
            let mut s = session(Platform::Gtk);
            layer(&mut s, LayerAction::AddMask { id: 1, replace: false });
            let source = occurrence_handle(1).unwrap();
            let mut original = s.engine.document().scene().occurrence(source).unwrap().clone();
            original.offset = [23, -11];
            let mask = original.mask.as_mut().unwrap();
            mask.offset = [39, 8]; mask.linked = linked; mask.enabled = false; mask.inverted = true;
            s.engine.apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, source, Some(original.clone())).unwrap())).unwrap();
            let geometry = s.engine.document().target_offset(SourceTarget::Coverage(original.mask.as_ref().unwrap().source));
            layer(&mut s, LayerAction::CopyMask { id: 1 });
            layer(&mut s, LayerAction::New { group: false, clipped: false });
            let target = s.engine.document().working.occurrence.unwrap();
            let mut destination = s.engine.document().scene().occurrence(target).unwrap().clone();
            destination.offset = [-17, 31];
            s.engine.apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, target, Some(destination)).unwrap())).unwrap();
            let before = s.engine.document().clone();
            layer(&mut s, LayerAction::PasteMask { id: occurrence_token(target) });
            let doc = s.engine.document(); let copy = doc.scene().occurrence(target).unwrap().mask.as_ref().unwrap();
            assert_eq!((copy.linked, copy.enabled, copy.inverted), (linked, false, true));
            assert_ne!(copy.source, original.mask.as_ref().unwrap().source);
            assert_eq!(doc.target_offset(SourceTarget::Coverage(copy.source)), geometry);
            let accepted = doc.clone(); s.engine.undo().unwrap(); test_support::assert_live_artwork_eq(s.engine.document(), &before);
            s.engine.redo().unwrap(); test_support::assert_live_artwork_eq(s.engine.document(), &accepted);
        }
    }

    #[test]
    fn copied_masks_are_independent_and_keep_their_canvas_position() {
        let mut s = session(Platform::Gtk);
        let send = layer;
        send(
            &mut s,
            LayerAction::AddMask {
                id: 1,
                replace: false,
            },
        );
        for (seq, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
            s.pen(event(&s, seq, phase, 1.));
        }
        s.frame(30_000_000, 38_000_000).unwrap();
        let mut source = s.engine.document().scene().occurrence(occurrence_handle(1).unwrap()).unwrap().clone();
        source.mask.as_mut().unwrap().offset = [11, 17];
        s.engine
            .apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, occurrence_handle(1).unwrap(), Some(source.clone())).unwrap()))
            .unwrap();
        send(&mut s, LayerAction::Lock { id: 1, value: true });
        send(&mut s, LayerAction::CopyMask { id: 1 });
        send(
            &mut s,
            LayerAction::New {
                group: true,
                clipped: false,
            },
        );
        let parent = s.engine.document().working.occurrence.unwrap();
        let mut group = s.engine.document().scene().occurrence(parent).unwrap().clone();
        group.offset = [30, 50];
        s.engine
            .apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, parent, Some(group)).unwrap()))
            .unwrap();
        send(
            &mut s,
            LayerAction::New {
                group: false,
                clipped: false,
            },
        );
        let target = s.engine.document().working.occurrence.unwrap();
        send(&mut s, LayerAction::PasteMask { id: occurrence_token(target) });
        let doc = s.engine.document();
        let original = doc.scene().occurrence(occurrence_handle(1).unwrap()).unwrap().mask.as_ref().unwrap();
        let copy = doc.scene().occurrence(target).unwrap().mask.as_ref().unwrap();
        assert_ne!(original.source, copy.source);
        assert_eq!(doc.target_offset(layer_core::authored::SourceTarget::Coverage(original.source)), doc.target_offset(layer_core::authored::SourceTarget::Coverage(copy.source)));
        assert!(!doc.artwork.coverage.get(original.source).unwrap().raster.is_empty());
        assert_eq!(doc.artwork.coverage.get(original.source).unwrap().raster.identity(), doc.artwork.coverage.get(copy.source).unwrap().raster.identity());
        s.engine.undo().unwrap();
        assert!(s.engine.document().scene().occurrence(target).unwrap().mask.is_none());
        assert_eq!(
            s.engine.document().scene().occurrence(occurrence_handle(1).unwrap()).unwrap().mask,
            source.mask
        );
    }

    #[test]
    fn layer_drop_preview_rejects_invalid_moves_and_does_not_create_history() {
        let mut s = session(Platform::Gtk);
        let paper=occurrence_token(s.engine.document().scene().order()[1]);
        let original = s.engine.document().clone();
        layer(&mut s, LayerAction::New { group: false, clipped: false, });
        let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
        let created = s.engine.document().clone();
        assert_eq!(s.layer_drop_preview(id, 1, 0.0, LayerDropSurface::Row), None);
        assert_eq!(s.layer_drop_preview(id, id, 0.5, LayerDropSurface::Row), None);
        assert_eq!(s.layer_drop_preview(0, id, 0.0, LayerDropSurface::Row), None);
        assert_eq!(s.layer_drop_preview(id, u64::MAX, 0.0, LayerDropSurface::Row), None);
        for fraction in [f32::NAN, f32::INFINITY, -0.1, 1.1] {
            assert_eq!(s.layer_drop_preview(id, 1, fraction, LayerDropSurface::Row), None);
        }
        assert_eq!(s.layer_drop_preview(id,1,1.0,LayerDropSurface::Row),Some(LayerDropHint{target:paper,position:LayerDropPosition::Above, effect_owner: None}));
        test_support::assert_live_artwork_eq(s.engine.document(), &created);
        layer(&mut s, LayerAction::Drop { id, target: 1, fraction: 0.0,  surface: LayerDropSurface::Row, });
        // The no-op drop must not consume Undo ahead of the preceding New layer.
        s.engine.undo().unwrap();
        test_support::assert_live_artwork_eq(s.engine.document(), &original);
        s.engine.redo().unwrap();
        test_support::assert_live_artwork_eq(s.engine.document(), &created);
        layer(&mut s, LayerAction::Drop { id, target: 1, fraction: 1.0,  surface: LayerDropSurface::Row, });
        let moved = s.engine.document().clone();
        assert_ne!(moved.artwork.stacks, created.artwork.stacks);
        s.engine.undo().unwrap();
        test_support::assert_live_artwork_eq(s.engine.document(), &created);
        s.engine.redo().unwrap();
        test_support::assert_live_artwork_eq(s.engine.document(), &moved);
    }

    #[test]
    fn layer_drop_preview_shares_parent_lock_cycle_and_clipping_validation() {
        let mut s = session(Platform::Gtk);
        for _ in 0..2 {
            layer(&mut s, LayerAction::New { group: true, clipped: false, });
        }
        let child = s.engine.document().working.occurrence.unwrap();
        let parent = s.engine.document().scene().parent(child).unwrap();
        assert_eq!(s.layer_drop_preview(occurrence_token(parent), occurrence_token(child), 0.5, LayerDropSurface::Row), None);
        assert_eq!(
            s.layer_drop_preview(1, occurrence_token(child), 0.5, LayerDropSurface::Row),
            Some(LayerDropHint { target: occurrence_token(child), position: LayerDropPosition::Into, effect_owner: None })
        );
        layer(&mut s, LayerAction::Lock { id: occurrence_token(parent), value: true, });
        assert_eq!(s.layer_drop_preview(1, occurrence_token(child), 0.5, LayerDropSurface::Row), None);
        assert_eq!(s.layer_drop_preview(occurrence_token(child), 1, 0.0, LayerDropSurface::Row), None);
        layer(&mut s, LayerAction::Lock { id: occurrence_token(parent), value: false, });
        layer(&mut s, LayerAction::Select { id: 1, mask: false });
        layer(&mut s, LayerAction::New { group: false, clipped: true, });
        let clipped = occurrence_token(s.engine.document().working.occurrence.unwrap());
        assert_eq!(s.layer_drop_preview(1, occurrence_token(child), 0.5, LayerDropSurface::Row), Some(LayerDropHint { target: occurrence_token(child), position: LayerDropPosition::Into, effect_owner: None }));
        assert_eq!(s.layer_drop_preview(clipped, occurrence_token(child), 0.5, LayerDropSurface::Row), Some(LayerDropHint { target: occurrence_token(child), position: LayerDropPosition::Into, effect_owner: None }));
    }

    #[test]
    fn dropping_into_a_closed_group_expands_it_without_changing_edit_target() {
        let mut s = session(Platform::Gtk);
        layer(&mut s, LayerAction::New { group: true, clipped: false, });
        let group = s.engine.document().working.occurrence.unwrap();
        for action in [
            LayerAction::Collapse { id: occurrence_token(group) },
            LayerAction::Select { id: 1, mask: false },
            LayerAction::Drop {
                id: 1,
                target: occurrence_token(group),
                fraction: 0.5,
             surface: LayerDropSurface::Row, },
        ] {
            layer(&mut s, action);
        }
        assert!(!s.layer_interaction.collapsed.contains(&group));
        assert_eq!(s.engine.document().working.occurrence.unwrap(), occurrence_handle(1).unwrap());
        assert!(
            s.state
                .layers
                .iter()
                .any(|l| l.id == 1 && l.depth == 1 && l.editing)
        );
    }

    #[test]
    fn layer_mask_creation_deletion_apply_and_targets_round_trip_history() {
        use layer_core::{RasterOperationKind, Selection};
        let mut s = session(Platform::Gtk);
        let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
        let selection = Selection::polygon(vec![
            Point { x: 0., y: 0. },
            Point { x: 100., y: 0. },
            Point { x: 100., y: 100. },
        ])
        .unwrap();
        s.engine
            .apply_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(selection.clone()); layer_core::Edit::Working(working) })
            .unwrap();
        s.layer_action(LayerAction::AddMask { id, replace: false })
            .unwrap();
        assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
        assert!(s.engine.document().working.selection.is_none());
        s.engine.undo().unwrap();
        assert!(!matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
        assert_eq!(s.engine.document().working.selection, Some(selection));
        s.engine.redo().unwrap();
        assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
        let mask = s.engine.document().scene().occurrence(occurrence_handle(id).unwrap()).unwrap().mask.clone();
        for apply in [false, true] {
            s.layer_action(if apply {
                LayerAction::ApplyMask { id }
            } else {
                LayerAction::DeleteMask { id }
            })
            .unwrap();
            assert!(!matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
            let l = s.engine.document().scene().occurrence(occurrence_handle(id).unwrap()).unwrap();
            assert!(l.mask.is_none());
            if apply {
                assert_eq!(
                    s.engine.document().scene().paint_source(occurrence_handle(id).unwrap()).unwrap().operations.last().unwrap().kind,
                    RasterOperationKind::ApplyMask
                );
            }
            s.engine.undo().unwrap();
            assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
            assert_eq!(s.engine.document().scene().occurrence(occurrence_handle(id).unwrap()).unwrap().mask, mask);
        }
    }

    #[test]
    fn undo_mask_removal_after_navigating_restores_the_owner_target() {
        let mut s = session(Platform::Gtk);
        let first = s.engine.document().working.occurrence.unwrap();
        s.layer_action(LayerAction::New {
            group: false,
            clipped: false,
        })
        .unwrap();
        let second = s.engine.document().working.occurrence.unwrap();
        s.layer_action(LayerAction::AddMask {
            id: occurrence_token(second),
            replace: false,
        })
        .unwrap();
        s.layer_action(LayerAction::DeleteMask { id: occurrence_token(second) })
            .unwrap();
        s.layer_action(LayerAction::Select {
            id: occurrence_token(first),
            mask: false,
        })
        .unwrap();
        s.engine.undo().unwrap();
        assert_eq!(s.engine.document().working.occurrence.unwrap(), second);
        assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    }

    #[test]
    fn reparent_keeps_world_position_and_group_rows_travel_together() {
        let mut s = session(Platform::Gtk);
        let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
        s.layer_action(LayerAction::AddMask { id, replace: false })
            .unwrap();
        s.layer_action(LayerAction::New {
            group: true,
            clipped: false,
        })
        .unwrap();
        let group = s.engine.document().working.occurrence.unwrap();
        let edit = s
            .engine
            .document()
            .move_target_edit([50, 90])
            .unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.layer_action(LayerAction::Reparent {
            id,
            parent: Some(occurrence_token(group)),
            index: 0,
        })
        .unwrap();
        let doc = s.engine.document();
        assert_eq!(doc.layer_offset(occurrence_handle(id).unwrap()), [0, 0]);
        assert_eq!(
            doc.target_offset(layer_core::authored::SourceTarget::Coverage(doc.scene().occurrence(occurrence_handle(id).unwrap()).unwrap().mask.as_ref().unwrap().source)),
            [0, 0]
        );
        let rows = doc.ordered_layers();
        let g = rows.iter().position(|id| *id == group).unwrap();
        assert_eq!(rows[g + 1], occurrence_handle(id).unwrap());
        assert!(
            s.layer_action(LayerAction::Reparent {
                id: occurrence_token(group),
                parent: Some(id),
                index: 0
            })
            .is_err()
        );
        s.layer_action(LayerAction::Select { id: occurrence_token(group), mask: false }).unwrap();
        s.layer_action(LayerAction::SoloSelected).unwrap();
        assert!(s.engine.document().scene().occurrence(occurrence_handle(id).unwrap()).unwrap().visible);
    }
    #[test]
    fn workspace_management_is_shared_transactional_and_independent_of_artwork() {
        let mut s = session(Platform::Gtk);
        let original = s.state.workspace.clone();
        let revision = s.engine.document().revision;
        let edit = customize;
        let mut menu = s.workspace_menu();
        assert_eq!(menu.sections[0][0].label, "Customize Title Bar…");
        assert!(!format!("{menu:?}").contains("Show Menu Bar"));
        menu.sections.remove(0);
        assert_eq!(
            menu.sections[1].len(),
            Panel::ALL
                .iter()
                .filter(|p| p.kind() == PanelKind::Content)
                .count()
        );
        assert_eq!(
            menu.sections[2].len(),
            2
        );
        assert_eq!(
            menu.sections[1]
                .iter()
                .filter(|i| i.selected == Some(true))
                .count(),
            5
        );
        assert!(!menu.sections[0][0].enabled);
        assert_eq!(menu.sections[0][0].hint, "Ctrl+Alt+Z");
        edit(
            &mut s,
            CustomizationAction::SetPanelVisible {
                panel: Panel::Brushes,
                visible: false,
            },
        );
        assert!(
            s.state
                .workspace
                .layout
                .panel_group(Panel::Brushes)
                .is_none()
        );
        assert_eq!(
            s.state.workspace.layout.panel(Panel::Brushes).unwrap(),
            original.layout.panel(Panel::Brushes).unwrap()
        );
        assert_eq!(
            s.workspace_menu()
                .sections
                .iter()
                .flatten()
                .find(|item| matches!(
                    item.action,
                    Some(UiAction::Customize {
                        action: CustomizationAction::SetPanelVisible {
                            panel: Panel::Brushes,
                            ..
                        }
                    })
                ))
                .unwrap()
                .selected,
            Some(false)
        );
        let saved = s.state.workspace.clone();
        saved.validate().unwrap();
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace, original);
        invoke(&mut s, CommandId::RedoWorkspace);
        assert_eq!(s.state.workspace, saved);
        edit(
            &mut s,
            CustomizationAction::AddPanel {
                panel: Panel::Brushes,
                group: 8,
            },
        );
        assert_eq!(
            s.state.workspace.layout.group_panels(8).unwrap(),
            &[
                Panel::Layers,
                Panel::Adjustments,
                Panel::Properties,
                Panel::Brushes
            ]
        );
        assert!(!s.command(CommandId::RedoWorkspace).enabled);
        edit(
            &mut s,
            CustomizationAction::DuplicateToolbar {
                panel: Panel::Toolbar,
            },
        );
        let proposed = s.toolbar_prompt().unwrap().name.unwrap();
        assert_eq!(proposed, "Tools Copy");
        edit(
            &mut s,
            CustomizationAction::ToolbarName {
                name: " ".into(),
            },
        );
        assert!(!s.toolbar_prompt().unwrap().can_confirm);
        let before = s.state.workspace.clone();
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        assert_eq!(s.state.workspace, before);
        edit(&mut s, CustomizationAction::ToolbarName { name: proposed });
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        let copied = s.state.workspace.layout.panels.last().unwrap().clone();
        assert_eq!(
            copied.tiles().len(),
            original.layout.panel(Panel::Toolbar).unwrap().tiles().len()
        );
        assert_ne!(
            copied.tiles()[0].id,
            original.layout.panel(Panel::Toolbar).unwrap().tiles()[0].id
        );
        edit(
            &mut s,
            CustomizationAction::SetTileStyle {
                panel: copied.id,
                style: TileStyle::Labeled,
            },
        );
        let labeled = s.state.workspace.clone();
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(
            s.state
                .workspace
                .layout
                .panel(copied.id)
                .unwrap()
                .tile_style,
            TileStyle::Small
        );
        invoke(&mut s, CommandId::RedoWorkspace);
        assert_eq!(s.state.workspace, labeled);
        edit(
            &mut s,
            CustomizationAction::RenameToolbar { panel: copied.id },
        );
        edit(
            &mut s,
            CustomizationAction::ToolbarName {
                name: "Painting".into(),
            },
        );
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        assert_eq!(
            s.state.workspace.layout.panel(copied.id).unwrap().canonical_title(),
            "Painting"
        );
        edit(
            &mut s,
            CustomizationAction::DeleteToolbar { panel: copied.id },
        );
        let prompt = s.toolbar_prompt().unwrap();
        assert!(prompt.destructive && prompt.name.is_none());
        assert!(prompt.message.contains("Undo Layout Change (Ctrl+Alt+Z)"));
        let before = s.state.workspace.clone();
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        assert!(s.state.workspace.layout.panel(copied.id).is_err());
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace, before);
        assert_eq!(s.engine.document().revision, revision);
        assert!(!s.command(CommandId::Undo).enabled);
        assert!(
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::DeleteToolbar {
                    panel: Panel::Layers
                }
            })
            .is_err()
        );
        s.state.workspace.validate().unwrap();
        let replaced = durable_layout(&s.state.workspace.layout);
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(saved.clone()),
        })
        .unwrap();
        assert_eq!(durable_layout(&s.state.workspace.layout), durable_layout(&saved.layout));
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(durable_layout(&s.state.workspace.layout), replaced, "a restored layout is one layout undo step");
    }

    #[test]
    fn toolbar_manager_selects_hidden_toolbars_and_deletes_with_confirmation_and_undo() {
        let mut s = session(Platform::Gtk);
        let edit = customize;
        edit(
            &mut s,
            CustomizationAction::DuplicateToolbar {
                panel: Panel::Toolbar,
            },
        );
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        let copy = s.state.workspace.layout.panels.last().unwrap().id;
        edit(
            &mut s,
            CustomizationAction::SetPanelVisible {
                panel: copy,
                visible: false,
            },
        );
        let saved = s.state.workspace.clone();
        let revision = s.engine.document().revision;
        invoke(&mut s, CommandId::ManageToolbars);
        assert!(s.state.customization.is_open());
        assert_eq!(s.state.workspace, saved);
        let view = s.toolbar_manager().unwrap();
        assert_eq!(view.toolbars.len(), 2);
        assert!(view.delete_action.is_none());
        assert!(
            view.toolbars
                .iter()
                .find(|p| p.panel == copy)
                .unwrap()
                .subtitle
                .ends_with("Hidden")
        );
        assert_eq!(
            s.workspace_menu()
                .sections
                .iter()
                .find(|section| section.first().is_some_and(|i| i.label == "New Toolbar…"))
                .unwrap()
                .iter()
                .map(|i| i.label.as_str())
                .collect::<Vec<_>>(),
            ["New Toolbar…", "Manage Toolbars…"]
        );
        let options = s.panel_view(Panel::Toolbar).unwrap().toolbar_options;
        assert!(
            !options
                .iter()
                .flatten()
                .any(|i| i.label.starts_with("Delete "))
        );
        let menu = s
            .context_menu(ContextTarget::Ribbon {
                panel: Panel::Toolbar,
            })
            .unwrap();
        assert!(
            !menu
                .sections
                .iter()
                .flatten()
                .any(|i| i.label.starts_with("Delete "))
        );
        assert!(
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::SelectManagedToolbar {
                    panel: Some(Panel::Layers)
                }
            })
            .is_err()
        );
        assert!(s.toolbar_manager().unwrap().selected.is_none());
        edit(
            &mut s,
            CustomizationAction::SelectManagedToolbar { panel: Some(copy) },
        );
        let delete = s.toolbar_manager().unwrap().delete_action.unwrap();
        edit(&mut s, delete.clone());
        assert!(s.toolbar_prompt().unwrap().destructive);
        edit(&mut s, CustomizationAction::CancelToolbar);
        assert_eq!(s.state.workspace, saved);
        assert_eq!(s.toolbar_manager().unwrap().selected, Some(copy));
        edit(&mut s, delete);
        edit(&mut s, CustomizationAction::ConfirmToolbar);
        assert!(s.state.workspace.layout.panel(copy).is_err());
        assert_eq!(s.toolbar_manager().unwrap().toolbars.len(), 1);
        assert!(s.toolbar_manager().unwrap().delete_action.is_none());
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace, saved);
        assert!(s.toolbar_manager().is_none());
        invoke(&mut s, CommandId::ManageToolbars);
        for panel in [Panel::Toolbar, copy] {
            edit(
                &mut s,
                CustomizationAction::SelectManagedToolbar { panel: Some(panel) },
            );
            edit(&mut s, CustomizationAction::DeleteToolbar { panel });
            edit(&mut s, CustomizationAction::ConfirmToolbar);
        }
        let empty = s.toolbar_manager().unwrap();
        assert!(empty.toolbars.is_empty() && empty.delete_action.is_none());
        edit(&mut s, CustomizationAction::CloseToolbarManager);
        assert!(!s.state.customization.is_open());
        assert_eq!(s.engine.document().revision, revision);
        assert!(!s.command(CommandId::Undo).enabled);
    }

    #[test]
    fn workspace_resize_history_coalesces_and_cancel_restores_geometry() {
        let mut s = session(Platform::Gtk);
        let viewport = [1200.0, 900.0];
        let before = s.state.workspace.clone();
        let d = s.layout(viewport).dividers[0].clone();
        let point = [
            d.bounds.x + d.bounds.width / 2.0,
            d.bounds.y + d.bounds.height / 2.0,
        ];
        for end in [ContactPhase::Cancel, ContactPhase::Up] {
            for (phase, offset) in [
                (ContactPhase::Down, 0.0),
                (ContactPhase::Move, 20.0),
                (ContactPhase::Move, 40.0),
                (end, 40.0),
            ] {
                s.dispatch(UiAction::DragDivider {
                    id: d.id,
                    phase,
                    position: [point[0] + offset, point[1]],
                    viewport,
                })
                .unwrap();
            }
            if end == ContactPhase::Cancel {
                assert_eq!(s.state.workspace, before);
                assert!(!s.command(CommandId::UndoWorkspace).enabled);
            } else {
                assert_ne!(s.state.workspace, before);
                invoke(&mut s, CommandId::UndoWorkspace);
                assert_eq!(s.state.workspace, before);
                assert!(!s.command(CommandId::UndoWorkspace).enabled);
            }
        }
    }

    #[test]
    fn zen_context_menu_contains_only_icon_customization() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let target = ContextTarget::ZenMode;
            let capy = s.header_view().model.entries().find(|entry| entry.item == HeaderItem::Capy).unwrap().id;
            assert_eq!(s.context_menu(target).unwrap().sections, s.context_menu(ContextTarget::Header { id: Some(capy) }).unwrap().sections);
            invoke(&mut s, CommandId::ZenMode);
            let menu = s.context_menu(target).unwrap();
            assert_eq!(menu.title, "Zen mode");
            assert_eq!(menu.sections.len(), 1);
            assert_eq!(menu.sections[0].len(), 1);
            assert_eq!(menu.sections[0][0].label, "Change icon…");
            let saved = s.state.settings.clone();
            let requests = s.state.requests.len();
            s.dispatch(menu.sections[0][0].action.clone().unwrap())
                .unwrap();
            let view = s.preferences().unwrap();
            assert_eq!(view.page, SettingsPage::Appearance);
            assert_eq!(view.reveal, Some(PreferenceId::ZenIcon));
            assert_eq!(s.state.settings, saved);
            assert_eq!(s.state.requests.len(), requests);
        }
    }

    #[test]
    fn zen_icon_changes_update_the_retained_control_and_preserve_the_camera() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let camera = s.state.camera.clone();
            for zen in [false, true] {
                s.state.workspace.zen_mode = zen;
                for (index, (icon, _)) in ZenIcon::CHOICES.into_iter().enumerate() {
                    let change = s.dispatch(UiAction::Preferences { action: PreferenceAction::Edit {
                        id: PreferenceId::ZenIcon, value: PreferenceValue::Choice(index as u32),
                    } }).unwrap();
                    assert_eq!(s.header_view().capy.icon, Some(icon.icon()));
                    assert_eq!(s.state.commands.iter().find(|c| c.id == CommandId::ZenMode).unwrap().icon, Some(icon.icon()));
                    assert_eq!(s.state.settings.zen_icon, icon);
                    assert_eq!(s.state.workspace.zen_mode, zen);
                    assert_eq!(s.state.camera, camera);
                    assert_eq!(change.regions & regions::CAMERA, 0);
                    assert!(crate::icon_ships(icon.icon()));
                }
            }
        }
    }

    #[test]
    fn tab_toggles_zen_but_preserves_editor_navigation_and_custom_bindings() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            assert_eq!(s.command(CommandId::ZenMode).shortcut, "Tab");
            assert!(!key(&mut s, "Tab", true, false, true).handled);
            key(&mut s, "Tab", false, false, true);
            assert!(!s.state.workspace.zen_mode);
            invoke(&mut s, CommandId::Settings);
            assert!(!key(&mut s, "Tab", true, false, false).handled);
            key(&mut s, "Tab", false, false, false);
            s.dispatch(UiAction::CloseSettings).unwrap();
            assert!(key(&mut s, "Tab", true, false, false).handled);
            assert!(s.state.workspace.zen_mode);
            key(&mut s, "Tab", false, false, false);
            assert!(key(&mut s, "Tab", true, false, false).handled);
            assert!(!s.state.workspace.zen_mode);
            key(&mut s, "Tab", false, false, false);
            s.state.settings.shortcuts.insert(
                CommandId::ZenMode.shortcut_id(),
                vec![KeyChord::new("z", Modifiers::default())],
            );
            assert!(!key(&mut s, "Tab", true, false, false).handled);
            assert!(key(&mut s, "z", true, false, false).handled);
            assert!(s.state.workspace.zen_mode);
        }
    }

    #[test]
    fn escape_leaves_zen_once_and_keeps_the_controls_visible() {
        for platform in Platform::ALL { for show in [false, true] {
            let mut s = session(platform);
            s.state.settings.zen_show_capy = show;
            invoke(&mut s, CommandId::ZenMode);
            let workspace = s.state.workspace.clone();
            let camera = s.state.camera.clone();
            let document = s.engine.document().clone();
            assert!(chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden);
            let reply = key(&mut s, "Escape", true, false, false);
            assert!(reply.handled && !reply.chrome_hidden && !reply.keep_zen_button);
            assert!(!reply.change.canvas_wake);
            assert!(!s.state.workspace.zen_mode, "{platform:?}/show={show}");
            for repeat in [false, true, false] {
                let reply = s.input(UiInput::Key {
                    latin: None,
                    key: "Escape".into(), pressed: true, repeat,
                    modifiers: Modifiers::default(), editing: false, divider: None,
                }).unwrap();
                assert!(!reply.chrome_hidden && !reply.change.canvas_wake);
                assert!(!chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden);
                assert!(!s.state.workspace.zen_mode);
            }
            key(&mut s, "Escape", false, false, false);
            key(&mut s, "Escape", true, false, false);
            key(&mut s, "Escape", false, false, false);
            assert!(!s.state.workspace.zen_mode);
            assert_eq!(s.state.workspace.layout, workspace.layout);
            assert_eq!(s.state.camera, camera);
            assert_eq!(s.engine.document(), &document);
            assert!(key(&mut s, "Tab", true, false, false).handled);
            assert!(s.state.workspace.zen_mode);
        } }
    }

    #[test]
    fn escape_in_zen_preserves_hidden_open_columns_and_closes_visible_owners_first() {
        let viewport = [1440., 1000.];
        for platform in Platform::ALL { for visibility in 0..3 {
            let mut s = session(platform);
            s.state.workspace.layout = WorkspacePreset::Illustrator.layout(platform);
            s.state.workspace.layout.open_default_columns(platform);
            let column = s.state.workspace.layout.column_stacks.iter().find_map(|stack| stack.open_column).unwrap();
            let group = s.state.workspace.layout.panels.iter().filter_map(|panel| s.state.workspace.layout.panel_group(panel.id))
                .find(|group| s.state.workspace.layout.collapsed_column_for_group(*group) == Some(column)).unwrap();
            if visibility == 2 {
                s.state.workspace.layout.add_panel_to_group(Panel::Toolbar, group).unwrap();
                customize(&mut s, CustomizationAction::SetShowInZen { panel: Panel::Toolbar, shown: true });
            }
            s.set_viewport(viewport, [1440, 1000]).unwrap();
            invoke(&mut s, CommandId::ZenMode);
            if visibility == 1 {
                let (start, end) = match s.state.workspace.layout.group_edge(group).unwrap() {
                    Edge::Left => ([4., 500.], [64., 500.]),
                    Edge::Right => ([1436., 500.], [1376., 500.]),
                    Edge::Top => ([720., 4.], [720., 64.]),
                    Edge::Bottom => ([720., 996.], [720., 936.]),
                };
                s.edge_swipe(99, ContactPhase::Down, start);
                assert!(s.edge_swipe(99, ContactPhase::Move, end));
                s.edge_swipe(99, ContactPhase::Up, end);
            }
            assert_eq!(s.zen_keeps(group), visibility != 0);
            let layout = s.state.workspace.layout.clone();
            let camera = s.state.camera.clone();
            let reply = key(&mut s, "Escape", true, false, false);
            assert!(reply.handled);
            if visibility == 0 {
                assert!(!s.state.workspace.zen_mode, "{platform:?}: hidden columns cannot consume Escape");
                assert_eq!(s.state.workspace.layout, layout);
                assert_eq!(s.state.camera, camera);
            } else {
                assert!(s.state.workspace.zen_mode, "{platform:?}: a visible owner closes before Zen exits");
                assert!(s.state.workspace.layout.column_stack(column).open_column.is_none());
                key(&mut s, "Escape", false, false, false);
                key(&mut s, "Escape", true, false, false);
                assert!(!s.state.workspace.zen_mode);
            }
        } }
    }

    #[test]
    fn escape_cancels_before_leaving_zen_and_waits_for_a_fresh_press() {
        for platform in Platform::ALL { for owner in 0..6 {
            let mut s = session(platform);
            invoke(&mut s, CommandId::ZenMode);
            match owner {
                1 => { chrome(&mut s, ChromeEvent::Refresh, ChromeFacts { popup_open: true, ..Default::default() }); }
                2 => { invoke(&mut s, CommandId::Settings); }
                3 => { customize(&mut s, CustomizationAction::ShowAllControls { panel: Panel::Brushes }); }
                4 => { invoke(&mut s, CommandId::Eyedropper); }
                5 => { invoke(&mut s, CommandId::Crop); assert!(s.cropping()); }
                _ => (),
            }
            key(&mut s, "Escape", true, false, owner == 0);
            assert!(s.state.workspace.zen_mode, "{platform:?}/owner={owner}");
            match owner {
                1 => { chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()); }
                2 => { s.dispatch(UiAction::CloseSettings).unwrap(); }
                3 => { assert!(!s.state.customization.has_drawer()); }
                4 => { assert!(s.eyedropper.picking.previous.is_none()); }
                5 => { assert!(!s.cropping()); }
                _ => (),
            }
            for repeat in [false, true] {
                let hidden = chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()).chrome_hidden;
                let reply = s.input(UiInput::Key { latin: None, key: "Escape".into(), pressed: true, repeat,
                    modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
                assert!(s.state.workspace.zen_mode, "held Escape: {platform:?}/owner={owner}/repeat={repeat}");
                assert_eq!(reply.chrome_hidden, hidden);
                assert_eq!(chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden, hidden);
            }
            key(&mut s, "Escape", false, false, false);
            assert!(key(&mut s, "Escape", true, false, false).handled);
            assert!(!s.state.workspace.zen_mode, "fresh Escape: {platform:?}/owner={owner}");
        } }
    }

    #[test]
    fn zen_preserves_header_camera_layout_and_fit_without_canvas_work() {
        for platform in Platform::ALL {
            for size in HeaderSize::ALL {
                for capy in [true, false] {
                    let mut s = session(platform);
                    s.state.workspace.layout.header.size = size;
                    s.set_viewport([1000.; 2], [1000; 2]).unwrap();
                    preference(&mut s, PreferenceAction::Edit {
                        id: PreferenceId::ZenShowCapy, value: PreferenceValue::Bool(capy),
                    });
                    let layout = s.state.workspace.layout.clone();
                    let camera = s.state.camera.clone();
                    let normal = s.header_view().model;
                    chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default());
                    assert!(!invoke(&mut s, CommandId::ZenMode).canvas_wake);
                    assert!(s.interaction.hidden);
                    assert_eq!(s.header_view().model, normal);
                    let contacts = [[600., 450.], [600., 6.], [600., 898.],
                        [6., 450.], [1198., 450.], [24., 24.]].into_iter()
                        .map(|position| ChromeEvent::Contact { position, canvas: true });
                    for event in [ChromeEvent::Refresh, ChromeEvent::Motion].into_iter().chain(contacts) {
                        let reply = chrome(&mut s, event, ChromeFacts::default());
                        assert!(reply.chrome_hidden);
                        assert_eq!(reply.keep_zen_button, capy);
                        assert!(!reply.handled);
                    }
                    assert_eq!(s.state.workspace.layout, layout);
                    assert_eq!(s.state.camera, camera);
                    assert!(!invoke(&mut s, CommandId::ZenMode).canvas_wake);
                    assert!(!chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()).chrome_hidden);
                    assert!(!s.state.workspace.zen_mode);
                    invoke(&mut s, CommandId::FitCanvas);
                    assert_eq!(s.state.camera.viewport, [1000, 1000]);
                    assert_eq!(s.state.camera.translation, camera.translation);
                    assert_eq!(s.state.camera.zoom, camera.zoom);
                    let mut full = session(platform);
                    full.set_viewport([2000.; 2], [2000; 2]).unwrap();
                    invoke(&mut full, CommandId::FitCanvas);
                    assert!(full.state.camera.zoom > camera.zoom);
                }
            }
        }
    }

    #[test]
    fn zen_visibility_events_keep_capy_neutral_for_every_pin_combination() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            for zen in [false, true] { for show in [false, true] { for mask in 0..256 {
                let [held, dragging, popup_open, until_contact, settings, customization, read_only, transitioning] =
                    std::array::from_fn(|bit| mask & (1 << bit) != 0);
                let facts = ChromeFacts { held, dragging, popup_open, ..Default::default() };
                for input in [ChromeEvent::Refresh, ChromeEvent::Motion,
                    ChromeEvent::Contact { position: [600., 450.], canvas: false },
                    ChromeEvent::Contact { position: [600., 450.], canvas: true }]
                    .map(|event| UiInput::Chrome { event, facts, viewport: [1200., 900.] })
                    .into_iter().chain([UiInput::Blur, UiInput::CursorLeave]) {
                    s.state.workspace.zen_mode = zen;
                    s.state.settings.zen_show_capy = show;
                    s.state.settings_open = settings;
                    s.state.customization.toolbar_manager = customization.then(Default::default);
                    s.workspace_read_only = read_only;
                    s.workspace_transition = transitioning;
                    s.interaction.keep_chrome_until_contact = until_contact;
                    s.interaction.facts = facts;
                    s.refresh_chrome();
                    s.refresh_commands();
                    let contact = matches!(input, UiInput::Chrome { event: ChromeEvent::Contact { .. }, .. });
                    let blocked = transitioning || (read_only && contact);
                    let blur = matches!(input, UiInput::Blur) && !blocked;
                    let pinned = (held && !blur) || dragging || popup_open || settings || customization
                        || ((blocked || !contact) && until_contact);
                    let hidden = zen && !pinned;
                    let reply = s.input(input.clone()).unwrap();
                    assert_eq!(reply.chrome_hidden, hidden, "{platform:?}/{zen}/{show}/{mask}/{input:?}");
                    assert_eq!(reply.keep_zen_button, hidden && show);
                    let canvas = matches!(input, UiInput::Chrome { event: ChromeEvent::Contact { canvas: true, .. }, .. });
                    assert_eq!(reply.dismiss_popups, !blocked && canvas && facts.popup_open);
                    assert_eq!(reply.handled, blocked || (canvas && (popup_open || (until_contact && hidden))));
                    assert_eq!(s.command(CommandId::ZenMode).selected, zen && !read_only);
                    let view = s.header_view();
                    assert_eq!(view.capy.enabled, s.command(CommandId::ZenMode).enabled);
                    assert!(!view.capy.selected);
                    let capy = view.model.entries().find(|entry| entry.item == HeaderItem::Capy).unwrap().id;
                    let button = view.items.iter().find(|item| item.id == capy).unwrap();
                    assert_eq!(button.enabled, s.command(CommandId::ZenMode).enabled);
                    assert!(!button.selected,
                        "Capy must have no retained selection fill: {platform:?}/{zen}/{mask}/{input:?}");
                }
            } } }
        }
    }
    #[test]
    fn native_editor_escape_preserves_popups_and_drawers() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            customize(&mut s, CustomizationAction::ShowAllControls { panel: Panel::Brushes });
            assert!(s.state.customization.expanded.is_some());
            let reply = key(&mut s, "Escape", true, false, true);
            assert!(!reply.handled);
            assert!(!reply.dismiss_popups);
            assert_eq!(s.state.customization.expanded, Some(Panel::Brushes));
            key(&mut s, "Escape", false, false, true);
            let reply = key(&mut s, "Escape", true, false, false);
            assert!(reply.handled && reply.dismiss_popups);
            assert!(s.state.customization.expanded.is_none());
            key(&mut s, "Escape", false, false, false);
            s.dispatch(UiAction::DoubleClickPanelHandle { group: 5, viewport: [1200., 900.] }).unwrap();
            let column = s.state.workspace.layout.collapsed_column_for_group(5).unwrap();
            s.state.workspace.layout.column_stack_mut(column).drawers = true;
            customize(&mut s, CustomizationAction::ToggleColumnDrawer { group: 5, panel: Panel::Brushes });
            assert!(!s.state.customization.column_drawers.is_empty());
            let reply = key(&mut s, "Escape", true, false, true);
            assert!(!reply.handled && !reply.dismiss_popups);
            assert!(!s.state.customization.column_drawers.is_empty());
            key(&mut s, "Escape", false, false, true);
            assert!(key(&mut s, "Escape", true, false, false).handled);
            assert!(s.state.customization.column_drawers.is_empty());
        }
    }

    #[test]
    fn shortcuts_share_modifiers_editing_guards_and_repeat_policy() {
        let mut s = session(Platform::Gtk);
        assert!(key(&mut s, "e", true, true, false).handled, "Ctrl+E is Merge Down");
        key(&mut s, "e", false, true, false);
        s.frame(1, 1).unwrap();
        assert_ne!(s.state.brush.tool, Tool::Eraser);
        assert!(!key(&mut s, "e", true, false, true).handled);
        key(&mut s, "e", false, false, true);
        assert!(key(&mut s, "E", true, false, false).handled);
        assert_eq!(s.state.brush.tool, Tool::Eraser);
        assert!(key(&mut s, "Tab", true, false, false).handled);
        assert!(s.state.workspace.zen_mode);
        key(&mut s, "Tab", true, false, false);
        assert!(s.state.workspace.zen_mode, "repeat cannot retoggle Zen");
        key(&mut s, "Tab", false, false, false);
        key(&mut s, "Tab", true, false, false);
        assert!(!s.state.workspace.zen_mode);
        chrome(
            &mut s,
            ChromeEvent::Refresh,
            ChromeFacts {
                popup_open: true,
                ..ChromeFacts::default()
            },
        );
        assert!(!key(&mut s, " ", true, false, false).pan_cursor);
        key(&mut s, " ", false, false, false);
        chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default());
        assert!(key(&mut s, " ", true, false, false).pan_cursor);
        assert!(
            !key(&mut s, " ", false, false, true).pan_cursor,
            "release always clears Space even after focus changed"
        );
        invoke(&mut s, CommandId::Settings);
        assert!(key(&mut s, "b", true, false, false).handled);
        assert_eq!(
            s.preferences().unwrap().query,
            "b",
            "typing searches instead of selecting a tool"
        );
        s.dispatch(UiAction::CloseSettings).unwrap();
        s.input(UiInput::Blur).unwrap();
        assert!(key(&mut s, "b", true, false, false).handled);
    }
    #[test]
    fn pointer_ownership_keeps_pan_and_ink_stable_through_modifier_changes() {
        use ContactPhase::*;
        use PointerButton::*;
        let mut s = session(Platform::Gtk);
        let before = s.state.camera.clone();
        key(&mut s, " ", true, false, false);
        assert!(!pointer(&mut s, 1, Down, [300.0; 2], Primary).paint);
        pointer(&mut s, 1, Move, [320.0, 340.0], Primary);
        key(&mut s, " ", false, false, false);
        assert!(!pointer(&mut s, 2, Down, [300.0; 2], Primary).handled);
        assert!(!pointer(&mut s, 1, Up, [350.0, 360.0], Primary).paint);
        assert_eq!(
            s.state.camera.translation,
            [before.translation[0] + 50.0, before.translation[1] + 60.0]
        );
        assert!(pointer(&mut s, 3, Down, [400.0; 2], Primary).paint);
        key(&mut s, " ", true, false, false);
        assert!(pointer(&mut s, 3, Move, [420.0; 2], Primary).paint);
        assert_eq!(
            s.scroll([100.0; 2], [0.0, 40.0], 1.0, false, false)
                .unwrap()
                .regions,
            0
        );
        let cancel = s.input(UiInput::Blur).unwrap();
        assert!(cancel.cancel_paint && !cancel.pan_cursor);
        assert!(!pointer(&mut s, 3, Move, [430.0; 2], Primary).paint);
        assert!(pointer(&mut s, 4, Down, [400.0; 2], Pan).handled);
        assert!(!pointer(&mut s, 4, Cancel, [400.0; 2], Pan).paint);
    }
    #[test]
    fn routed_strokes_can_queue_back_to_back_before_a_frame() {
        let mut s = session(Platform::Gtk);
        for (index, phase) in [
            ContactPhase::Down,
            ContactPhase::Up,
            ContactPhase::Down,
            ContactPhase::Up,
        ]
        .into_iter()
        .enumerate()
        {
            assert!(pointer(&mut s, 1, phase, [500.0; 2], PointerButton::Primary).paint);
            s.pen(event(&s, index as u64 + 1, pen_phase(phase), 1.0));
        }
        s.frame(50_000_000, 58_000_000).unwrap();
        assert!(s.engine.has_pending_input());
        s.frame(60_000_000, 68_000_000).unwrap();
        assert_eq!(s.engine.metrics().committed_strokes, 2);
        assert!(!s.engine.has_pending_input());
    }
    #[test]
    fn startup_viewport_fit_waits_for_the_managed_workspace_layout() {
        for platform in [Platform::Ios, Platform::Android] {
            for navigate in [false, true] {
                let mut s = UiSession::blank_on_screen(Recorder::default(), [1, 1], platform,
                    Localizer::shared(UiLanguage::English), Some(crate::ScreenInfo { extent: [1206, 2622], ppi: None })).unwrap();
                s.set_workspace_read_only(true);
                let stamp = s.session_stamp();
                s.set_viewport([402., 874.], [1206, 2622]).unwrap();
                assert!(s.initial_fit);
                let layout = WorkspacePreset::Painter.layout(platform);
                s.adopt_workspace(crate::PreparedWorkspace::new(crate::WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
                if navigate { s.gesture([100.; 2], [120.; 2], 1.2, 0.).unwrap(); }
                let mut expected = s.state.camera.clone();
                if !navigate { expected.fit(s.engine.document().composition().size); }
                let change = s.finish_workspace_startup();
                assert!(!s.initial_fit);
                assert_eq!(s.state.camera.zoom, expected.zoom);
                assert_eq!(s.state.camera.translation, expected.translation);
                assert_eq!(change.canvas_wake, !navigate);
                assert_eq!(s.can_replace_startup_session(&stamp), !navigate);
                if !navigate { assert!(s.state.camera.zoom > crate::camera::MIN_ZOOM); }
            }
        }
    }

    #[test]
    fn viewport_owns_initial_fit_and_layout_bounds_without_refitting_edits() {
        let mut s = session(Platform::Gtk);
        let logical = [1200.0, 900.0];
        let physical = [2400, 1800];
        assert!(s.set_viewport(logical, physical).unwrap().canvas_wake);
        let b = s.layout(logical).work_area;
        assert_eq!(
            s.state.camera.work_area,
            [b.x, b.y, b.width, b.height].map(|v| v * 2.0)
        );
        let mut expected = Camera::new([1000; 2], physical);
        expected.work_area = s.state.camera.work_area;
        expected.fit([1000; 2]);
        assert_eq!(s.state.camera.translation, expected.translation);
        assert_eq!(s.state.camera.zoom, expected.zoom);
        assert_eq!(s.set_viewport(logical, physical).unwrap().regions, 0);
        s.gesture([100.0; 2], [200.0; 2], 1.2, 0.4).unwrap();
        let camera = s.state.camera.clone();
        s.dispatch(UiAction::NudgeDivider {
            id: 3,
            forward: true,
            viewport: logical,
        })
        .unwrap();
        assert_ne!(s.state.camera.work_area, camera.work_area);
        assert_eq!(s.state.camera.translation, camera.translation);
        assert_eq!(s.state.camera.rotation, camera.rotation);
        assert_eq!(s.state.camera.revision, camera.revision);
        let before = s.state.camera.clone();
        for (logical, physical) in [
            ([f32::NAN, 900.0], physical),
            ([0.0; 2], physical),
            (logical, [0, 100]),
        ] {
            assert!(s.set_viewport(logical, physical).is_err());
            assert_eq!(s.state.camera, before);
        }
    }

    #[test]
    fn divider_lifecycle_preserves_grab_offset_and_uses_shared_nudges() {
        let mut s = session(Platform::Gtk);
        let viewport = [1200.0, 900.0];
        for d in s.layout(viewport).dividers {
            let pointer = [d.bounds.x + 1.0, d.bounds.y + 1.0];
            let before = s.state.workspace.layout.clone();
            s.dispatch(UiAction::DragDivider {
                id: d.id,
                phase: ContactPhase::Down,
                position: pointer,
                viewport,
            })
            .unwrap();
            for _ in 0..3 {
                s.dispatch(UiAction::DragDivider {
                    id: d.id,
                    phase: ContactPhase::Move,
                    position: pointer,
                    viewport,
                })
                .unwrap();
                assert_eq!(s.state.workspace.layout, before);
            }
            let axis = usize::from(d.axis == Axis::Vertical);
            let mut to = pointer;
            to[axis] += 12.0;
            s.dispatch(UiAction::DragDivider {
                id: d.id,
                phase: ContactPhase::Up,
                position: to,
                viewport,
            })
            .unwrap();
            let dragged = s.state.workspace.layout.clone();
            assert!(
                s.dispatch(UiAction::DragDivider {
                    id: d.id,
                    phase: ContactPhase::Move,
                    position: to,
                    viewport
                })
                .is_ok()
            );
            assert_eq!(s.state.workspace.layout, dragged);
            s.require_workspace_idle().unwrap();
            s.state.workspace.layout = before;
            s.dispatch(UiAction::NudgeDivider {
                id: d.id,
                forward: true,
                viewport,
            })
            .unwrap();
            assert_eq!(s.state.workspace.layout, dragged);
        }
    }
    #[test]
    fn workspace_roundtrips_into_a_fresh_session_without_document_changes() {
        let mut source = session(Platform::Gtk);
        let viewport = [1200.0, 900.0];
        for action in [
            UiAction::MovePanel {
                panel: Panel::Toolbar,
                target: DockTarget::Edge {
                    edge: Edge::Left,
                    outer: true,
                },
                viewport,
            },
            UiAction::MovePanel {
                panel: Panel::Sizes,
                target: DockTarget::Tab {
                    group: 5,
                    index: Some(0),
                },
                viewport,
            },
            UiAction::SelectPanelTab {
                group: 5,
                panel: Panel::Brushes,
            },
            UiAction::Invoke {
                command: CommandId::ZenMode,
            },
            UiAction::NudgeDivider {
                id: 7,
                forward: false,
                viewport,
            },
        ] {
            source.dispatch(action).unwrap();
        }
        for zen_mode in [true, false] {
            if !zen_mode {
                invoke(&mut source, CommandId::ZenMode);
            }
            let saved = serde_json::to_string(&source.state.workspace).unwrap();
            let mut restored = session(Platform::Gtk);
            let camera = restored.state.camera.clone();
            let revision = restored.engine.document().revision;
            let change = restored
                .dispatch(UiAction::RestoreWorkspace {
                    workspace: Box::new(serde_json::from_str(&saved).unwrap()),
                })
                .unwrap();
            assert_ne!(change.regions & regions::LAYOUT, 0);
            assert!(!change.canvas_wake);
            assert_eq!(restored.engine.document().revision, revision);
            assert_eq!(restored.state.camera, camera);
            assert_eq!(restored.state.workspace, source.state.workspace);
            assert_eq!(restored.command(CommandId::ZenMode).selected, zen_mode);
            for viewport in [[1200.0, 900.0], [680.0, 480.0], [900.0, 1200.0]] {
                assert_eq!(
                    serde_json::to_value(source.layout(viewport)).unwrap(),
                    serde_json::to_value(restored.layout(viewport)).unwrap()
                );
            }
            // The saved ID allocator remains safe for subsequent editing.
            restored
                .dispatch(UiAction::MovePanel {
                    panel: Panel::Sizes,
                    target: DockTarget::Edge {
                        edge: Edge::Left,
                        outer: false,
                    },
                    viewport,
                })
                .unwrap();
            restored.state.workspace.validate().unwrap();
        }
    }
    #[test]
    fn same_slot_drag_and_tearoff_restore_geometry_without_history() {
        let viewport = [1200.0, 900.0];
        for tearoff in [false, true] {
            let mut app = session(Platform::Gtk);
            let baseline = app.state.workspace.clone();
            let item = DockItem::Group { group: 5 };
            let bounds = find_group(&app, viewport, |g| g.id == 5).bounds;
            let drag = |app: &mut UiSession<_>, phase, position| {
                drag(app, item, phase, position, viewport);
            };
            drag(
                &mut app,
                ContactPhase::Down,
                [bounds.x + 70.0, bounds.y + 12.0],
            );
            if tearoff {
                drag(&mut app, ContactPhase::Move, [600.0, 400.0]);
                assert_eq!(app.state.workspace.layout.floating.len(), 1);
            }
            let neighbor = find_group(&app, viewport, |g| g.id == 6).bounds;
            let destination = [neighbor.x + neighbor.width * 0.5, HEADER_HEIGHT * 0.5];
            drag(&mut app, ContactPhase::Move, destination);
            drag(&mut app, ContactPhase::Up, destination);
            assert_eq!(app.state.workspace, baseline, "tearoff={tearoff}");
            assert!(!app.command(CommandId::UndoWorkspace).enabled);
            assert!(app.workspace_drag.is_none());
        }
    }

    #[test]
    fn floating_preview_crosses_edges_without_resizing_and_finishes_fitted() {
        let viewport = [1200., 900.];
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Brushes,
            viewport,
            target: DockTarget::Float {
                position: [600., 300.],
            },
        })
        .unwrap();
        let baseline = app.state.workspace.clone();
        let source = find_group(&app, viewport, |g| g.active == Panel::Brushes).bounds;
        let offset = [37., 12.];
        let press = [source.x + offset[0], source.y + offset[1]];
        let drag = |app: &mut UiSession<_>, phase, position| {
            drag(
                app,
                DockItem::Panel { panel: Panel::Brushes },
                phase,
                position,
                viewport,
            );
        };
        let preview =
            |app: &UiSession<_>| app.workspace_update().drag.unwrap().group.unwrap().bounds;
        drag(&mut app, ContactPhase::Down, press);
        for point in [
            [600., 899.],
            [1199., 400.],
            [1., 400.],
            [600., 1.],
            [600., 899.],
        ] {
            drag(&mut app, ContactPhase::Move, point);
            assert_eq!(
                preview(&app),
                Bounds {
                    x: point[0] - offset[0],
                    y: point[1] - offset[1],
                    ..source
                }
            );
        }
        // A late native natural-height measurement must not move the grabbed
        // header or resize the live preview (including its retained handles).
        app.dispatch(UiAction::MeasurePanels {
            measurements: measured_batch(&app,viewport,vec![PanelMeasurement {
                minimum_height: None, panel: Panel::Brushes,
                tab_widths:[120.,36.],
                content_height: 1800.,
                scroll: None,
            }]),
        })
        .unwrap();
        assert_eq!(preview(&app).height, source.height);
        assert_eq!(preview(&app).y, 887.);
        drag(&mut app, ContactPhase::Cancel, [600., 899.]);
        assert_eq!(
            durable_layout(&app.state.workspace.layout),
            durable_layout(&baseline.layout)
        );
        let mut reset=measured_batch(&app,viewport,baseline.layout.measurements.clone());
        reset.context.generation=2;
        for report in &mut reset.reports {report.context.generation=2;}
        app.dispatch(UiAction::MeasurePanels {measurements:reset})
        .unwrap();
        assert_eq!(app.state.workspace, baseline);
        assert!(app.workspace_update().drag.is_none());

        drag(&mut app, ContactPhase::Down, press);
        drag(&mut app, ContactPhase::Move, [600., 899.]);
        assert!(app.workspace_update().drag.unwrap().drop_hint.is_none());
        drag(&mut app, ContactPhase::Up, [600., 899.]);
        let placed = find_group(&app, viewport, |g| g.active == Panel::Brushes).bounds;
        assert_eq!([placed.width, placed.height], [source.width, source.height]);
        assert!(placed.y + placed.height <= viewport[1] - WORKSPACE_SPACING);
        let after = app.state.workspace.clone();
        invoke(&mut app, CommandId::UndoWorkspace);
        assert_eq!(app.state.workspace, baseline);
        invoke(&mut app, CommandId::RedoWorkspace);
        assert_eq!(app.state.workspace, after);
    }

    #[test]
    fn unseen_floating_tabs_fit_once_and_manual_resize_retires_refitting() {
        let viewport = [1200., 900.];
        let mut app = session(Platform::Mac);
        app.state.workspace.layout = WorkspacePreset::Photographer.layout(Platform::Mac);
        app.state.workspace.layout.open_default_columns(Platform::Mac);
        let group = app.state.workspace.layout.panel_group(Panel::Histogram).unwrap();
        app.state.workspace.layout.move_panel(viewport, Panel::Layers, DockTarget::Tab { group, index: None }).unwrap();
        app.state.workspace.layout.move_panel(viewport, Panel::Proof, DockTarget::Tab { group, index: None }).unwrap();
        let measurement = |panel, content_height| PanelMeasurement { minimum_height: None, panel, tab_widths:[100.,36.], content_height, scroll: None };
        app.dispatch(UiAction::MeasurePanels { measurements: measured_batch(&app,viewport,vec![
            measurement(Panel::Histogram, 320.), measurement(Panel::Waveform, 0.),
            measurement(Panel::Layers, 0.), measurement(Panel::Proof, 0.),
        ]) }).unwrap();
        let source = app.layout(viewport).groups.into_iter().find(|placed| placed.id == group).unwrap().bounds;
        let item = DockItem::Group { group };
        app.drag_workspace(item, ContactPhase::Down, [source.x + 40., source.y + 12.], viewport, Default::default()).unwrap();
        app.drag_workspace(item, ContactPhase::Move, [600., 400.], viewport, Default::default()).unwrap();
        app.drag_workspace(item, ContactPhase::Up, [600., 400.], viewport, Default::default()).unwrap();
        let placed = |app: &UiSession<_>| app.layout(viewport).groups.into_iter().find(|placed| placed.id == group).unwrap().bounds;
        let before = placed(&app);
        app.dispatch(UiAction::MeasurePanels { measurements: measured_batch(&app,viewport,vec![
            measurement(Panel::Histogram, 320.), measurement(Panel::Waveform, 520.),
            measurement(Panel::Layers, 0.), measurement(Panel::Proof, 0.),
        ]) }).unwrap();
        let fitted = placed(&app);
        assert!(fitted.height > before.height);
        app.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Waveform }).unwrap();
        assert_eq!(placed(&app), fitted);

        let edge = ResizeEdge::Bottom;
        let press = [fitted.x + fitted.width * 0.5, fitted.y + fitted.height];
        let resized = [press[0], press[1] - 100.];
        for (phase, position) in [(ContactPhase::Down, press), (ContactPhase::Move, resized), (ContactPhase::Cancel, resized)] {
            app.dispatch(UiAction::ResizeFloating { group, edge, phase, position, viewport }).unwrap();
        }
        app.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers }).unwrap();
        app.dispatch(UiAction::MeasurePanels { measurements: measured_batch(&app,viewport,vec![
            measurement(Panel::Histogram, 320.), measurement(Panel::Waveform, 520.),
            measurement(Panel::Layers, 700.), measurement(Panel::Proof, 0.),
        ]) }).unwrap();
        let first_fit = placed(&app);
        assert!(first_fit.height > fitted.height);

        let press = [first_fit.x + first_fit.width * 0.5, first_fit.y + first_fit.height];
        let resized = [press[0], press[1] - 100.];
        for (phase, position) in [(ContactPhase::Down, press), (ContactPhase::Move, resized), (ContactPhase::Up, resized)] {
            app.dispatch(UiAction::ResizeFloating { group, edge, phase, position, viewport }).unwrap();
        }
        let manual = placed(&app);
        app.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Proof }).unwrap();
        app.dispatch(UiAction::MeasurePanels { measurements: measured_batch(&app,viewport,vec![
            measurement(Panel::Histogram, 320.), measurement(Panel::Waveform, 520.),
            measurement(Panel::Layers, 700.), measurement(Panel::Proof, 800.),
        ]) }).unwrap();
        assert_eq!(placed(&app), manual);
    }

    #[test]
    fn tear_off_preserves_visible_panel_size_but_icons_use_content_size() {
        let viewport = [1200., 900.];
        for icon in [false, true] {
            let mut app = session(Platform::Gtk);
            let panel = Panel::Brushes;
            let group = app.state.workspace.layout.panel_group(panel).unwrap();
            app.dispatch(UiAction::MeasurePanels {
                measurements: measured_batch(&app,viewport,vec![PanelMeasurement {
                    minimum_height: None, panel,
                    tab_widths:[120.,36.],
                    content_height: 1800.,
                    scroll: None,
                }]),
            })
            .unwrap();
            if icon {
                app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                    .unwrap();
            }
            let resolved = app.layout(viewport);
            let source = if icon {
                resolved
                    .collapsed
                    .iter()
                    .flat_map(|c| &c.groups)
                    .flat_map(|g| &g.icons)
                    .find(|i| i.panel == panel)
                    .unwrap()
                    .bounds
            } else {
                resolved
                    .groups
                    .iter()
                    .find(|g| g.id == group)
                    .unwrap()
                    .bounds
            };
            let before = app.state.workspace.clone();
            let drag = |app: &mut UiSession<_>, phase, position| {
                drag(app, DockItem::Panel { panel }, phase, position, viewport);
            };
            drag(
                &mut app,
                ContactPhase::Down,
                [source.x + 18., source.y + 12.],
            );
            drag(&mut app, ContactPhase::Move, [600., 700.]);
            let preview = app.workspace_update().drag.unwrap().group.unwrap().bounds;
            if icon {
                assert!(preview.height > source.height * 3.);
                assert!(preview.width > source.width * 3.);
            } else {
                assert_eq!(
                    [preview.width, preview.height],
                    [source.width, source.height]
                );
            }
            let floating = &app.state.workspace.layout.floating[0];
            assert_eq!(floating.height.is_some(), !icon);
            drag(&mut app, ContactPhase::Cancel, [600., 700.]);
            assert_eq!(app.state.workspace, before);
        }
    }

    #[test]
    fn floating_gestures_update_live_preserve_grab_offset_and_coalesce_history() {
        let viewport = [1200.0, 900.0];
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Brushes,
            viewport,
            target: DockTarget::Float {
                position: [600.0, 210.0],
            },
        })
        .unwrap();
        let baseline = app.state.workspace.clone();
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(baseline.clone()),
        })
        .unwrap();
        let group = baseline.layout.panel_group(Panel::Brushes).unwrap();
        let bounds = |app: &UiSession<_>| {
            find_group(app, viewport, |g| g.id == group).bounds
        };
        let start = bounds(&app);
        let point = [start.x + 23.0, start.y + 12.0];
        let drag = |app: &mut UiSession<_>, edge: Option<ResizeEdge>, phase, position| {
            let changed = app
                .dispatch(if let Some(edge) = edge {
                    UiAction::ResizeFloating {
                        group,
                        edge,
                        phase,
                        position,
                        viewport,
                    }
                } else {
                    UiAction::DragWorkspace {
                        item: DockItem::Panel {
                            panel: Panel::Brushes,
                        },
                        phase,
                        position,
                        viewport,
                        tabs: Default::default(),
                    }
                })
                .unwrap();
            assert!(!changed.canvas_wake);
        };
        drag(&mut app, None, ContactPhase::Down, point);
        for delta in [1.0, 10.0, 24.0, 50.0] {
            drag(
                &mut app,
                None,
                ContactPhase::Move,
                [point[0] + delta, point[1] + delta],
            );
            assert_eq!(
                bounds(&app),
                Bounds {
                    x: start.x + delta,
                    y: start.y + delta,
                    ..start
                }
            );
            assert!(!app.command(CommandId::UndoWorkspace).enabled);
        }
        drag(
            &mut app,
            None,
            ContactPhase::Up,
            [point[0] + 50.0, point[1] + 50.0],
        );
        let moved = app.state.workspace.clone();
        assert_ne!(moved, baseline);
        let steps = app.capture_workspace().unwrap().history.head.undo.len();
        invoke(&mut app, CommandId::UndoWorkspace);
        assert_eq!(app.state.workspace, baseline);
        assert_eq!(app.capture_workspace().unwrap().history.head.undo.len(), steps - 1, "the drag is one layout undo step");
        invoke(&mut app, CommandId::RedoWorkspace);
        assert_eq!(app.state.workspace, moved);
        let b = bounds(&app);
        let corner = [b.x + b.width - 4.0, b.y + b.height - 7.0];
        drag(
            &mut app,
            Some(ResizeEdge::BottomRight),
            ContactPhase::Down,
            corner,
        );
        drag(
            &mut app,
            Some(ResizeEdge::BottomRight),
            ContactPhase::Move,
            [corner[0] + 40.0, corner[1] + 30.0],
        );
        assert_eq!(bounds(&app).width, b.width + 40.0);
        assert_eq!(bounds(&app).height, b.height + 30.0);
        drag(
            &mut app,
            Some(ResizeEdge::BottomRight),
            ContactPhase::Cancel,
            corner,
        );
        assert_eq!(app.state.workspace, moved);
        drag(&mut app, None, ContactPhase::Down, point);
        drag(
            &mut app,
            None,
            ContactPhase::Move,
            [point[0] - 20.0, point[1] + 15.0],
        );
        assert_ne!(app.state.workspace, moved);
        let changed = app.input(UiInput::Blur).unwrap().change;
        assert_ne!(changed.regions & regions::LAYOUT, 0);
        assert_eq!(app.state.workspace, moved);
        assert!(app.workspace_drag.is_none());
        // Releasing over a dock merges in the same undo transaction.
        let layers = find_group(&app, viewport, |g| g.active == Panel::Layers);
        let target = [
            layers.bounds.x + layers.bounds.width * 0.5,
            layers.bounds.y + layers.bounds.height * 0.5,
        ];
        drag(&mut app, None, ContactPhase::Down, point);
        drag(&mut app, None, ContactPhase::Move, target);
        assert_eq!(app.state.workspace.layout.floating.len(), 1);
        drag(&mut app, None, ContactPhase::Up, target);
        assert!(app.state.workspace.layout.floating.is_empty());
        assert_eq!(
            app.state.workspace.layout.panel_group(Panel::Brushes),
            Some(layers.id)
        );
        invoke(&mut app, CommandId::UndoWorkspace);
        assert_eq!(app.state.workspace, moved);
    }

    #[test]
    fn removing_edge_most_panel_shifts_its_neighbor_without_expanding_it() {
        let viewport = [1600.0, 1200.0];
        for edge in [Edge::Left, Edge::Right] {
            for separate_bands in [false, true] {
                for float in [false, true] {
                    let mut app = session(Platform::Gtk);
                    let layout = &mut app.state.workspace.layout;
                    layout.set_panel_visible(Panel::Toolbar, false).unwrap();
                    layout.set_panel_visible(Panel::Sizes, false).unwrap();
                    for panel in [Panel::Adjustments, Panel::Properties] {
                        layout.set_panel_visible(panel, false).unwrap();
                    }
                    let group = layout.panel_group(Panel::Brushes).unwrap();
                    // Place Brushes on this edge, then Layers closest to
                    // the edge, either within its split or in another band.
                    layout
                        .move_panel(
                            viewport,
                            Panel::Brushes,
                            DockTarget::Edge { edge, outer: false },
                        )
                        .unwrap();
                    layout
                        .move_panel(
                            viewport,
                            Panel::Layers,
                            if separate_bands {
                                DockTarget::Edge { edge, outer: true }
                            } else {
                                DockTarget::Split { group, edge }
                            },
                        )
                        .unwrap();
                    let before = app.state.workspace.clone();
                    let bounds = |app: &UiSession<_>| {
                        find_group(app, viewport, |g| g.active == Panel::Brushes).bounds
                    };
                    let original = bounds(&app);
                    if float {
                        app.dispatch(UiAction::MovePanel {
                            panel: Panel::Layers,
                            viewport,
                            target: DockTarget::Float {
                                position: [800.0, 600.0],
                            },
                        })
                        .unwrap();
                    } else {
                        app.interaction.viewport = Some(viewport);
                        customize(&mut app, CustomizationAction::SetPanelVisible {
                            panel: Panel::Layers,
                            visible: false,
                        });
                    }
                    let after = bounds(&app);
                    assert!(
                        (after.width - original.width).abs() < 0.01,
                        "{edge:?} separate={separate_bands} float={float}: {original:?} -> {after:?}"
                    );
                    if edge == Edge::Left {
                        assert_eq!(after.x, WORKSPACE_SPACING);
                        assert!(after.x < original.x);
                    } else {
                        assert_eq!(after.x + after.width, viewport[0] - WORKSPACE_SPACING);
                        assert!(after.x > original.x);
                    }
                    invoke(&mut app, CommandId::UndoWorkspace);
                    assert_eq!(app.state.workspace, before);
                }
            }
        }
    }

    #[test]
    fn application_menus_reuse_live_models_and_selection_commands_are_undoable() {
        let mut app = session(Platform::Gtk);
        assert_eq!(
            ApplicationMenu::ALL.map(|m| m.canonical_label().to_string()),
            [
                "File", "Edit", "Image", "Layer", "Select", "Filter", "View", "Window"
            ]
        );
        for menu in ApplicationMenu::ALL {
            assert!(!app.application_menu(menu).sections.is_empty());
        }
        assert_eq!(
            app.application_menu(ApplicationMenu::Primary).sections[0].iter().map(|item| item.label.as_str()).collect::<Vec<_>>(),
            ["File", "Edit", "Image", "Layer", "Select", "Filter", "View", "Window"]
        );
        for (command, link) in [
            (CommandId::Website, ApplicationLink::Website),
            (CommandId::SourceCode, ApplicationLink::SourceCode),
        ] {
            invoke(&mut app, command);
            let request = app.state.requests.last().unwrap();
            assert!(
                matches!(request.kind, HostRequestKind::OpenLink { link: actual } if actual == link)
            );
            app.dispatch(UiAction::CompleteRequest {
                id: request.id,
                error: None,
            })
            .unwrap();
        }
        let serialize = |menu: ContextMenu| serde_json::to_value(menu.sections).unwrap();
        let doc = app.engine.document();
        let mut row = app.layer_menu(occurrence_token(doc.working.occurrence.unwrap()), matches!(doc.working.target,Some(SourceTarget::Coverage(_)))).unwrap();
        let filter = row.sections[0].remove(1);
        assert_eq!(filter.label, app.localization().text(MessageId::RESOURCES_LAYER_ADD_FILTER).as_ref());
        assert_eq!(serialize(app.application_menu(ApplicationMenu::Layer)), serialize(row));
        assert_eq!(
            serialize(app.application_menu(ApplicationMenu::Window)),
            serialize(app.workspace_menu())
        );
        let all_filters = serialize(app.application_menu(ApplicationMenu::Filter));
        app.dispatch(UiAction::FilterPicker {
            action: FilterPickerAction::Search {
                query: "no such filter".into(),
            },
        })
        .unwrap();
        assert!(app.state.adjustments.is_empty());
        assert_eq!(
            serialize(app.application_menu(ApplicationMenu::Filter)),
            all_filters
        );
        assert!(!app.command(CommandId::FillSelection).enabled);
        assert!(!app.command(CommandId::Deselect).enabled);
        let saved = app.engine.checkpoint();
        invoke(&mut app, CommandId::SelectAll);
        assert_eq!(
            app.engine.checkpoint(),
            saved,
            "selection is not saved artwork"
        );
        assert!(app.command(CommandId::FillSelection).enabled);
        let all = app.engine.document().working.selection.clone().unwrap();
        assert_eq!(all.contours()[0].len(), 4);
        invoke(&mut app, CommandId::InvertSelection);
        assert!(app.engine.document().working.selection.as_ref().unwrap().inverted);
        invoke(&mut app, CommandId::Undo);
        assert_eq!(app.engine.document().working.selection.as_ref(), Some(&all));
        invoke(&mut app, CommandId::FillSelection);
        app.frame(1, 1).unwrap();
        let painted = app.engine.document().clone();
        assert!(app.engine.checkpoint() != saved);
        invoke(&mut app, CommandId::ClearLayer);
        assert!(
            app.engine.document().target_operations(app.engine.document().working.target.unwrap()).unwrap().is_empty()
        );
        invoke(&mut app, CommandId::Undo);
        assert_live_artwork_eq(app.engine.document(), &painted);
        invoke(&mut app, CommandId::Deselect);
        assert!(app.engine.document().working.selection.is_none());
        let mask_layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
        invoke(&mut app, CommandId::SelectAll);
        app.dispatch(UiAction::Layer {
            action: LayerAction::Lock {
                id: mask_layer,
                value: true,
            },
        })
        .unwrap();
        assert!(!app.command(CommandId::ClearLayer).enabled);
        assert!(!app.command(CommandId::FillSelection).enabled);
        for id in [CommandId::ClearLayer, CommandId::FillSelection] {
            assert!(
                !app.state
                    .commands
                    .iter()
                    .find(|c| c.id == id)
                    .unwrap()
                    .enabled,
                "locked-layer actions remain visibly unavailable"
            );
        }
        app.dispatch(UiAction::Layer {
            action: LayerAction::Lock {
                id: mask_layer,
                value: false,
            },
        })
        .unwrap();
        app.dispatch(UiAction::Layer {
            action: LayerAction::AddMask {
                id: mask_layer,
                replace: false,
            },
        })
        .unwrap();
        app.dispatch(UiAction::Layer {
            action: LayerAction::Select {
                id: mask_layer,
                mask: true,
            },
        })
        .unwrap();
        assert!(!app.command(CommandId::ClearLayer).enabled);
        let doc = app.engine.document();
        let menu = serialize(app.application_menu(ApplicationMenu::Layer));
        let row = serialize(app.layer_menu(occurrence_token(doc.working.occurrence.unwrap()), true).unwrap());
        assert_eq!(menu[0][0]["label"], app.localization().text(MessageId::RESOURCES_LAYER_MENU_NEW).as_ref(), "New stays while a mask is edited");
        assert_eq!(menu.as_array().unwrap()[1..], row.as_array().unwrap()[..]);
        let filters = app.application_menu(ApplicationMenu::Filter);
        assert!(filters.sections[0].iter().flat_map(|c| c.sections.iter().flatten()).all(|item| item.enabled));
        app.pen.push(event(&app, 1, PenPhase::Hover, 0.)).unwrap();
        assert!(!app.command(CommandId::SelectAll).enabled);
        assert_eq!(app.application_menu(ApplicationMenu::Filter), filters, "pending input keeps the published filters");
    }

    #[test]
    fn group_tab_presentation_selection_moves_and_history_are_shared() {
        let viewport = [1600.0, 1000.0];
        let mut app = session(Platform::Gtk);
        let group = app
            .state
            .workspace
            .layout
            .panel_group(Panel::Brushes)
            .unwrap();
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Sizes,
            target: DockTarget::Tab { group, index: None },
            viewport,
        })
        .unwrap();
        for style in TabStyle::ALL {
            let before = app.state.workspace.clone();
            customize(&mut app, CustomizationAction::SetTabStyle { group, style });
            let after = app.state.workspace.clone();
            if before != after {
                invoke(&mut app, CommandId::UndoWorkspace);
                assert_eq!(app.state.workspace, before);
                invoke(&mut app, CommandId::RedoWorkspace);
                assert_eq!(app.state.workspace, after);
            }
            for active in [Panel::Brushes, Panel::Sizes] {
                app.dispatch(UiAction::SelectPanelTab {
                    group,
                    panel: active,
                })
                .unwrap();
                for panel in [Panel::Brushes, Panel::Sizes] {
                    let tab = app.state.workspace.layout.tab_presentation(panel);
                    assert_eq!(tab.show_icon, style != TabStyle::Name);
                    assert_eq!(
                        tab.show_name,
                        matches!(
                            style,
                            TabStyle::Name | TabStyle::IconName
                        ) || (style == TabStyle::ActiveName && active == panel)
                    );
                }
            }
            let saved = serde_json::to_string(&app.state.workspace).unwrap();
            assert_eq!(
                serde_json::from_str::<WorkspaceState>(&saved).unwrap(),
                app.state.workspace
            );
            app.dispatch(UiAction::MoveGroup {
                group,
                viewport,
                target: DockTarget::Float {
                    position: [800.0, 300.0],
                },
            })
            .unwrap();
            assert_eq!(
                app.state.workspace.layout.group_tab_style(group).unwrap(),
                style
            );
        }
        let destination = app
            .state
            .workspace
            .layout
            .panel_group(Panel::Layers)
            .unwrap();
        customize(&mut app, CustomizationAction::SetTabStyle {
            group: destination,
            style: TabStyle::Name,
        });
        app.dispatch(UiAction::MoveGroup {
            group,
            viewport,
            target: DockTarget::Tab {
                group: destination,
                index: None,
            },
        })
        .unwrap();
        for panel in [Panel::Brushes, Panel::Sizes, Panel::Layers] {
            assert_eq!(
                (app.state.workspace.layout.tab_presentation(panel).show_icon, app.state.workspace.layout.tab_presentation(panel).show_name),
                (false, true)
            );
        }
        // Splitting a tab creates a fresh group's default, not a per-panel preference.
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Sizes,
            viewport,
            target: DockTarget::Float {
                position: [600.0, 400.0],
            },
        })
        .unwrap();
        let detached = app
            .state
            .workspace
            .layout
            .panel_group(Panel::Sizes)
            .unwrap();
        assert_eq!(
            app.state
                .workspace
                .layout
                .group_tab_style(detached)
                .unwrap(),
            TabStyle::Automatic
        );
        assert_eq!(
            app.state
                .workspace
                .layout
                .group_tab_style(destination)
                .unwrap(),
            TabStyle::Name
        );
        let before = app.state.workspace.clone();
        assert!(
            app.dispatch(UiAction::Customize {
                action: CustomizationAction::SetTabStyle {
                    group: u32::MAX,
                    style: TabStyle::Icon
                }
            })
            .is_err()
        );
        assert_eq!(app.state.workspace, before);
        assert!(serde_json::from_value::<CustomizationAction>(serde_json::json!({"type":"set_tab_style","target":{"kind":"panel","panel":"sizes"},"style":"icon"})).is_err());
        assert!(
            serde_json::to_value(app.state.workspace.layout.panel(Panel::Sizes).unwrap())
                .unwrap()
                .get("tab_style")
                .is_none()
        );
    }

    #[test]
    fn dragging_panels_preserves_tab_visibility_and_history() {
        let viewport = [1600.0, 1200.0];
        for style in TabStyle::ALL {
            for hidden in [false, true] {
                for destination in ["float", "edge", "merge", "cancel"] {
                    let mut app = session(Platform::Gtk);
                    let panel = Panel::Sizes;
                    let group = app.state.workspace.layout.panel_group(panel).unwrap();
                    for action in [
                        CustomizationAction::SetTabStyle { group, style },
                        CustomizationAction::SetTabHidden { panel, hidden },
                    ] {
                        app.dispatch(UiAction::Customize { action }).unwrap();
                    }
                    let before = app.state.workspace.clone();
                    for target in [
                        ContextTarget::Panel { panel },
                        ContextTarget::Group { group },
                    ] {
                        let menu = app.context_menu(target).unwrap();
                        assert_eq!(
                            menu.sections[0]
                                .iter()
                                .map(|i| i.label.as_str())
                                .collect::<Vec<_>>(),
                            if matches!(target, ContextTarget::Group { .. }) {
                                TabStyle::ALL.map(TabStyle::label).to_vec()
                            } else {
                                vec!["Show tab bar"]
                            }
                        );
                        assert_eq!(
                            menu.sections[0]
                                .iter()
                                .filter(|i| i.selected == Some(true))
                                .count(),
                            if matches!(target, ContextTarget::Group { .. }) {
                                1
                            } else {
                                usize::from(!hidden)
                            }
                        );
                        let hide = menu
                            .sections
                            .iter()
                            .flatten()
                            .find(|i| i.label == "Show tab bar")
                            .unwrap();
                        assert_eq!(hide.selected, Some(!hidden));
                        if hidden {
                            assert!(menu.sections.iter().flatten().any(|i| i.label
                                == "Configure Brush size panel…"
                                && matches!(
                                    i.action,
                                    Some(UiAction::Customize {
                                        action: CustomizationAction::ShowAllControls {
                                            panel: Panel::Sizes
                                        }
                                    })
                                )));
                        }
                    }
                    let source = find_group(&app, viewport, |g| g.id == group);
                    assert_eq!(source.tabs_visible, !hidden);
                    assert_eq!(source.footer_grip.is_some(), hidden);
                    let press = [source.bounds.x + 50.0, source.bounds.y + 12.0];
                    let drag = |app: &mut UiSession<_>, phase, position| {
                        drag(app, DockItem::Panel { panel }, phase, position, viewport);
                    };
                    drag(&mut app, ContactPhase::Down, press);
                    drag(&mut app, ContactPhase::Move, [800.0, 550.0]);
                    let floating = find_group(&app, viewport, |g| g.panels.contains(&panel));
                    assert!(floating.floating);
                    assert_eq!(floating.tabs_visible, !hidden);
                    assert_eq!(floating.footer_grip.is_some(), hidden);
                    assert_eq!(app.state.workspace.layout.panels, before.layout.panels);
                    let position = match destination {
                        "edge" => [1599.0, 600.0],
                        "merge" => {
                            let b = find_group(&app, viewport, |g| g.active == Panel::Brushes)
                                .bounds;
                            [b.x + b.width * 0.5, b.y + 10.0]
                        }
                        _ => [800.0, 550.0],
                    };
                    drag(
                        &mut app,
                        if destination == "cancel" {
                            ContactPhase::Cancel
                        } else {
                            ContactPhase::Up
                        },
                        position,
                    );
                    if destination == "cancel" {
                        assert_eq!(app.state.workspace, before);
                        continue;
                    }
                    let config = app.state.workspace.layout.panel(panel).unwrap();
                    let current_group = app.state.workspace.layout.panel_group(panel).unwrap();
                    assert_eq!(
                        app.state
                            .workspace
                            .layout
                            .group_tab_style(current_group)
                            .unwrap(),
                        if destination == "merge" {
                            TabStyle::default()
                        } else {
                            style
                        }
                    );
                    assert_eq!(config.hide_tab, hidden);
                    assert_eq!(app.state.workspace.layout.panels, before.layout.panels);
                    let result = find_group(&app, viewport, |g| g.panels.contains(&panel));
                    assert_eq!(result.floating, destination == "float");
                    assert_eq!(result.tabs_visible, destination == "merge" || !hidden);
                    if destination == "merge" {
                        assert!(result.panels.len() > 1);
                        assert!(
                            app.context_menu(ContextTarget::Group { group: result.id })
                                .unwrap()
                                .sections
                                .iter()
                                .flatten()
                                .all(|i| i.label != "Show tab bar")
                        );
                        assert!(
                            app.dispatch(UiAction::Customize {
                                action: CustomizationAction::SetTabHidden {
                                    panel,
                                    hidden: true
                                }
                            })
                            .is_err()
                        );
                    }
                    let after = app.state.workspace.clone();
                    invoke(&mut app, CommandId::UndoWorkspace);
                    assert_eq!(app.state.workspace, before);
                    invoke(&mut app, CommandId::RedoWorkspace);
                    assert_eq!(app.state.workspace, after);
                }
            }
        }
    }

    #[test]
    fn collapsed_icon_drag_uses_shared_history_and_cancellation() {
        let viewport = [1600., 1200.];
        for cancel in [false, true] {
            let mut app = session(Platform::Gtk);
            let group = app
                .state
                .workspace
                .layout
                .panel_group(Panel::Layers)
                .unwrap();
            customize(&mut app, CustomizationAction::SetColumnCollapsed {
                group,
                collapsed: true,
            });
            let source = app
                .layout(viewport)
                .collapsed
                .into_iter()
                .flat_map(|c| c.groups)
                .flat_map(|g| g.icons)
                .find(|i| i.panel == Panel::Layers)
                .unwrap()
                .bounds;
            let before = serde_json::to_value(&app.state.workspace).unwrap();
            let point = [750., 500.];
            for (phase, position) in [
                (
                    ContactPhase::Down,
                    [source.x + source.width / 2., source.y + source.height / 2.],
                ),
                (ContactPhase::Move, point),
                (
                    if cancel {
                        ContactPhase::Cancel
                    } else {
                        ContactPhase::Up
                    },
                    point,
                ),
            ] {
                drag(
                    &mut app,
                    DockItem::Panel { panel: Panel::Layers },
                    phase,
                    position,
                    viewport,
                );
            }
            if !cancel {
                let after = serde_json::to_value(&app.state.workspace).unwrap();
                assert_ne!(after, before);
                assert_eq!(app.state.workspace.layout.floating.len(), 1);
                invoke(&mut app, CommandId::UndoWorkspace);
                assert_eq!(serde_json::to_value(&app.state.workspace).unwrap(), before);
                invoke(&mut app, CommandId::RedoWorkspace);
                assert_eq!(serde_json::to_value(&app.state.workspace).unwrap(), after);
                invoke(&mut app, CommandId::UndoWorkspace);
            }
            assert_eq!(serde_json::to_value(&app.state.workspace).unwrap(), before);
            assert!(app.workspace_drag.is_none());
        }
    }

    #[test]
    fn tear_off_threshold_singleton_identity_and_multi_tab_cancel_are_shared() {
        let viewport = [1600.0, 1200.0];
        let mut app = session(Platform::Gtk);
        let group = app
            .state
            .workspace
            .layout
            .panel_group(Panel::Sizes)
            .unwrap();
        let source = find_group(&app, viewport, |g| g.id == group).bounds;
        let baseline = app.state.workspace.clone();
        let drag = |app: &mut UiSession<_>, phase, position| {
            let changed = drag(
                app,
                DockItem::Panel { panel: Panel::Sizes },
                phase,
                position,
                viewport,
            );
            assert!(!changed.canvas_wake);
        };
        let press = [source.x + 30.0, source.y + 12.0];
        drag(&mut app, ContactPhase::Down, press);
        assert!(app.dragging_attached_tab());
        drag(
            &mut app,
            ContactPhase::Move,
            [source.x + source.width + 80.0, press[1]],
        );
        assert!(app.state.workspace.layout.floating.is_empty());
        assert!(app.dragging_attached_tab());
        drag(
            &mut app,
            ContactPhase::Move,
            [source.x + source.width + 81.0, press[1]],
        );
        assert_eq!(app.state.workspace.layout.floating[0].root.id(), group);
        assert!(!app.dragging_attached_tab());
        drag(&mut app, ContactPhase::Up, [700.0, 450.0]);
        assert!(!app.dragging_attached_tab());
        let floated = app.state.workspace.clone();
        assert_eq!(floated.layout.floating.len(), 1);
        invoke(&mut app, CommandId::UndoWorkspace);
        assert_eq!(app.state.workspace, baseline);
        invoke(&mut app, CommandId::RedoWorkspace);
        assert_eq!(app.state.workspace, floated);
        // A singleton tab immediately moves its entire float, without
        // waiting for tear-off or replacing its identity/default size.
        let b = find_group(&app, viewport, |g| g.id == group).bounds;
        drag(&mut app, ContactPhase::Down, [b.x + 20.0, b.y + 10.0]);
        assert!(!app.dragging_attached_tab());
        drag(&mut app, ContactPhase::Move, [b.x + 30.0, b.y + 25.0]);
        assert_eq!(app.state.workspace.layout.floating[0].root.id(), group);
        assert_eq!(
            app.state.workspace.layout.floating[0].position,
            [b.x + 10.0, b.y + 15.0]
        );
        drag(&mut app, ContactPhase::Cancel, [0.0; 2]);
        assert_eq!(app.state.workspace, floated);
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Brushes,
            viewport,
            target: DockTarget::Tab { group, index: None },
        })
        .unwrap();
        let multi = app.state.workspace.clone();
        let b = find_group(&app, viewport, |g| g.id == group).bounds;
        drag(&mut app, ContactPhase::Down, [b.x + 20.0, b.y + 10.0]);
        assert!(app.dragging_attached_tab());
        drag(
            &mut app,
            ContactPhase::Move,
            [b.x + b.width + 101.0, b.y + 10.0],
        );
        assert_eq!(app.state.workspace.layout.floating.len(), 2);
        assert!(!app.dragging_attached_tab());
        assert_eq!(
            app.state.workspace.layout.panel_group(Panel::Brushes),
            Some(group)
        );
        assert_ne!(
            app.state.workspace.layout.panel_group(Panel::Sizes),
            Some(group)
        );
        drag(&mut app, ContactPhase::Cancel, [0.0; 2]);
        assert!(!app.dragging_attached_tab());
        assert_eq!(app.state.workspace, multi);
    }

    #[test]
    fn column_width_reset_is_one_undoable_action() {
        let viewport = [1600., 1000.];
        for collapsed in [false, true] {
            let mut app = session(Platform::Gtk);
            app.state.workspace.layout.bands[0].extent = 400.;
            if collapsed {
                app.state
                    .workspace
                    .layout
                    .set_column_collapsed(5, true, viewport)
                    .unwrap();
            }
            let before = app.state.workspace.clone();
            let action = UiAction::ResetColumnWidth { id: 3, viewport };
            app.dispatch(action.clone()).unwrap();
            let after = app.state.workspace.clone();
            assert_eq!(
                after.layout.resolved(viewport).groups.iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds.width,
                Panel::Brushes.default_width(viewport[0])
            );
            assert!(after.layout.collapsed.is_empty());
            // A repeated reset is a no-op, not a second undo entry.
            app.dispatch(action).unwrap();
            invoke(&mut app, CommandId::UndoWorkspace);
            assert_eq!(app.state.workspace, before);
            invoke(&mut app, CommandId::RedoWorkspace);
            assert_eq!(app.state.workspace, after);
        }
    }

    #[test]
    fn windows_column_handles_collapse_with_workspace_history() {
        let viewport = [1200.0, 900.0];
        let mut app = session(Platform::Windows);
        let panel = Panel::Sizes;
        let group = app.state.workspace.layout.panel_group(panel).unwrap();
        for style in TabStyle::ALL {
            customize(&mut app, CustomizationAction::SetTabStyle { group, style });
            let before = app.state.workspace.clone();
            assert_eq!(
                before.layout.panel_handle_target(DockItem::Panel { panel }),
                None,
                "A tab label keeps its activation behavior"
            );
            let change = app
                .dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap();
            assert!(!change.canvas_wake);
            assert!(
                app.state
                    .workspace
                    .layout
                    .collapsed_column_for_group(group)
                    .is_some()
            );
            assert_eq!(
                app.state.workspace.layout.panel(panel).unwrap().hide_tab,
                before.layout.panel(panel).unwrap().hide_tab
            );
            let collapsed = app.state.workspace.clone();
            let json = serde_json::to_string(&collapsed).unwrap();
            assert_eq!(
                serde_json::from_str::<WorkspaceState>(&json).unwrap(),
                collapsed
            );
            invoke(&mut app, CommandId::UndoWorkspace);
            assert_eq!(app.state.workspace, before);
            invoke(&mut app, CommandId::RedoWorkspace);
            assert_eq!(app.state.workspace, collapsed);
            invoke(&mut app, CommandId::UndoWorkspace);
        }
    }

    #[test]
    fn configure_from_collapsed_column_reveals_the_ordinary_panel() {
        let mut s = session(Platform::Gtk);
        let viewport = [1200., 900.];
        s.dispatch(UiAction::DoubleClickPanelHandle { group: 5, viewport })
            .unwrap();
        customize(&mut s, CustomizationAction::ToggleColumnDrawer {
            group: 5,
            panel: Panel::Brushes,
        });
        customize(&mut s, CustomizationAction::ShowAllControls { panel: Panel::Brushes });
        assert_eq!(s.state.customization.expanded, Some(Panel::Brushes));
        assert!(s.state.customization.column_drawers.is_empty());
        assert!(s.state.workspace.layout.collapsed.is_empty());
        assert!(
            s.layout(viewport)
                .groups
                .iter()
                .any(|g| g.active == Panel::Brushes)
        );
    }

    #[test]
    fn collapsed_drawer_pins_revealed_total_zen_but_explicit_zen_closes_it() {
        let mut s = session(Platform::Gtk);
        for column in [4, 8] {
            s.state.workspace.layout.column_stack_mut(column).drawers = true;
        }
        let viewport = [1200., 900.];
        s.dispatch(UiAction::DoubleClickPanelHandle { group: 5, viewport })
            .unwrap();
        invoke(&mut s, CommandId::ZenMode);
        assert!(chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden);
        customize(&mut s, CustomizationAction::ToggleColumnDrawer {
            group: 5,
            panel: Panel::Brushes,
        });
        assert!(!chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden);
        assert!(!s.state.customization.blocks_shortcuts());
        customize(&mut s, CustomizationAction::ToggleColumnDrawer {
            group: 5,
            panel: Panel::Brushes,
        });
        // Closing chrome retains the existing one-contact guard: the next
        // canvas press may hide it, but cannot also begin a stroke.
        let reply = s
            .input(UiInput::Chrome {
                event: ChromeEvent::Contact {
                    position: [600., 500.],
                    canvas: true,
                },
                facts: ChromeFacts::default(),
                viewport,
            })
            .unwrap();
        assert!(reply.chrome_hidden && reply.handled);
        invoke(&mut s, CommandId::ZenMode);
        customize(&mut s, CustomizationAction::ToggleColumnDrawer {
            group: 5,
            panel: Panel::Brushes,
        });
        invoke(&mut s, CommandId::ZenMode);
        assert!(s.state.customization.column_drawers.is_empty());
        assert!(chrome(&mut s, ChromeEvent::Motion, ChromeFacts::default()).chrome_hidden);
    }

    #[test]
    fn incoming_panels_groups_and_toolbars_share_collapsed_drop_targets() {
        let viewport = [1200., 900.];
        for item in [
            DockItem::Panel {
                panel: Panel::Properties,
            },
            DockItem::Group { group: 8 },
            DockItem::Group { group: 2 },
        ] {
            for slot in 0..3 {
                let mut s = session(Platform::Gtk);
                s.dispatch(UiAction::DoubleClickPanelHandle { group: 5, viewport })
                    .unwrap();
                let resolved = s.layout(viewport);
                let c = &resolved.collapsed[0];
                let point = [
                    c.bounds.x + TILE_SIZE * 0.5,
                    match slot {
                        0 => c.groups[0].bounds.y + 14.,
                        1 => c.groups[1].bounds.y - 3.,
                        _ => c.empty.y + 5.,
                    },
                ];
                let hint = s.drop_hint(viewport, point, &[], item, None).unwrap();
                match (&hint.target, slot) {
                    (DockTarget::Tab { group: 5, .. }, 0) => {}
                    (
                        DockTarget::Split {
                            group: 6,
                            edge: Edge::Top,
                        },
                        1,
                    ) => {}
                    (
                        DockTarget::StackColumn {
                            column: 4,
                            before: false,
                        },
                        2,
                    ) => {}
                    _ => panic!("Wrong collapsed insertion: {:?}", hint.target),
                }
                s.dispatch(item.move_action(hint.target, viewport)).unwrap();
                s.state.workspace.validate().unwrap();
                assert!(s.state.workspace.layout.floating.is_empty());
                let resolved = s.layout(viewport);
                let c = &resolved.collapsed[0];
                assert_eq!(c.id, 4);
                assert_eq!(c.groups.len(), if slot == 1 { 3 } else { 2 });
                assert_eq!(resolved.collapsed.len(), if slot == 2 { 2 } else { 1 });
                let moved = match item {
                    DockItem::Panel { panel } => panel,
                    DockItem::Group { group: 8 } => Panel::Layers,
                    _ => Panel::Toolbar,
                };
                assert!(
                    resolved
                        .collapsed
                        .iter()
                        .flat_map(|c| &c.groups)
                        .flat_map(|g| &g.icons)
                        .any(|i| i.panel == moved)
                );
                assert!(
                    !s.layout(viewport)
                        .groups
                        .iter()
                        .any(|g| g.panels.contains(&moved))
                );
            }
        }
    }
    #[test]
    fn panels_and_groups_drop_in_new_columns_beside_collapsed_sidebars() {
        let viewport = [1600., 1000.];
        for right in [false, true] {
            for whole in [false, true] {
                let mut s = session(Platform::Gtk);
                s.state
                    .workspace
                    .layout
                    .add_panel_to_group(Panel::ToolSettings, 5)
                    .unwrap();
                let (target, source, panel) = if right {
                    (8, 5, Panel::Brushes)
                } else {
                    (5, 8, Panel::Properties)
                };
                let item = if whole {
                    DockItem::Group { group: source }
                } else {
                    DockItem::Panel { panel }
                };
                s.state
                    .workspace
                    .layout
                    .set_column_collapsed(target, true, viewport)
                    .unwrap();
                let before = s.state.workspace.clone();
                let root = before.layout.column_for_group(target).unwrap();
                let band = before
                    .layout
                    .bands
                    .iter()
                    .find(|b| b.root.id() == root)
                    .unwrap();
                let moved = if whole {
                    before.layout.group_panels(source).unwrap().to_vec()
                } else {
                    vec![panel]
                };
                let g = find_group(&s, viewport, |g| g.id == source);
                let start = [g.bounds.x + 20., g.bounds.y + 20.];
                let drag = |s: &mut UiSession<Recorder>, phase, position| {
                    drag(s, item, phase, position, viewport);
                };
                for cancel in [true, false] {
                    drag(&mut s, ContactPhase::Down, start);
                    drag(&mut s, ContactPhase::Move, [800., 500.]);
                    let c = s
                        .layout(viewport)
                        .collapsed
                        .into_iter()
                        .find(|c| c.id == root)
                        .unwrap();
                    let point = [
                        if right {
                            c.bounds.x - 20.
                        } else {
                            c.bounds.x + c.bounds.width + 20.
                        },
                        c.bounds.y + c.bounds.height * 0.5,
                    ];
                    drag(&mut s, ContactPhase::Move, point);
                    assert_eq!(
                        s.drop_hint(viewport, point, &[], item, None)
                            .unwrap()
                            .target,
                        DockTarget::BesideBand { band: band.id }
                    );
                    drag(
                        &mut s,
                        if cancel {
                            ContactPhase::Cancel
                        } else {
                            ContactPhase::Up
                        },
                        point,
                    );
                    if cancel {
                        assert_eq!(s.state.workspace, before);
                        assert!(!s.command(CommandId::UndoWorkspace).enabled);
                        continue;
                    }
                    let after = s.state.workspace.clone();
                    after.validate().unwrap();
                    assert!(after.layout.floating.is_empty());
                    assert_eq!(after.layout.collapsed, before.layout.collapsed);
                    let index = after
                        .layout
                        .bands
                        .iter()
                        .position(|b| b.id == band.id)
                        .unwrap();
                    assert_eq!(after.layout.bands[index], *band);
                    let new_column = &after.layout.bands[index + 1];
                    assert_eq!(new_column.edge, band.edge);
                    assert_eq!(
                        after.layout.group_panels(new_column.root.id()).unwrap(),
                        moved
                    );
                    assert!(
                        after
                            .layout
                            .collapsed_column_for_group(new_column.root.id())
                            .is_none()
                    );
                    let r = s.layout(viewport);
                    let c = r.collapsed.iter().find(|c| c.id == root).unwrap();
                    let g = r
                        .groups
                        .iter()
                        .find(|g| g.id == new_column.root.id())
                        .unwrap();
                    assert!(if right {
                        g.bounds.x + g.bounds.width <= c.bounds.x
                    } else {
                        g.bounds.x >= c.bounds.x + c.bounds.width
                    });
                    invoke(&mut s, CommandId::UndoWorkspace);
                    assert_eq!(s.state.workspace, before);
                    assert!(!s.command(CommandId::UndoWorkspace).enabled);
                    invoke(&mut s, CommandId::RedoWorkspace);
                    assert_eq!(s.state.workspace, after);
                }
            }
        }
    }

    #[test]
    fn collapsed_column_drop_reaches_the_full_canvas_side_snap_zone() {
        let viewport = [1200., 900.];
        for right in [false, true] {
            for structure in ["stacked", "nested", "single"] {
                for collapsed in [false, true] {
                    let mut s = session(Platform::Gtk);
                    let stacked = structure != "single";
                    let (source, band) = if stacked { (8, 3) } else { (5, 7) };
                    let layout = &mut s.state.workspace.layout;
                    for b in &mut layout.bands {
                        if matches!(b.edge, Edge::Left | Edge::Right) {
                            b.edge = if (b.id == band) == right {
                                Edge::Right
                            } else {
                                Edge::Left
                            };
                        }
                    }
                    if structure == "nested" {
                        layout
                            .move_panel(
                                viewport,
                                Panel::Properties,
                                DockTarget::Split {
                                    group: 5,
                                    edge: Edge::Right,
                                },
                            )
                            .unwrap();
                    }
                    layout.set_column_collapsed(source, true, viewport).unwrap();
                    if collapsed {
                        let root = layout
                            .bands
                            .iter()
                            .find(|b| b.id == band)
                            .unwrap()
                            .root
                            .id();
                        layout.set_column_collapsed(root, true, viewport).unwrap();
                    }
                    let column = layout.column_for_group(source).unwrap();
                    let original = s.state.workspace.clone();
                    let r = s.layout(viewport);
                    let divider = r.dividers.iter().find(|d| d.id == band).unwrap();
                    let x = if right {
                        divider.bounds.x
                    } else {
                        divider.bounds.x + divider.bounds.width
                    };
                    let sign = if right { -1. } else { 1. };
                    let item = DockItem::Column { column };
                    for distance in 0..=80 {
                        for fraction in [0.2, 0.5, 0.8] {
                            let point = [
                                x + sign * distance as f32,
                                divider.bounds.y + divider.bounds.height * fraction,
                            ];
                            let hint = s.drop_hint(viewport, point, &[], item, None).unwrap_or_else(|| {
                                panic!("missing column target: right={right}, structure={structure}, collapsed={collapsed}, distance={distance}, fraction={fraction}")
                            });
                            assert_eq!(hint.bounds.height, divider.bounds.height);
                        }
                    }
                    let y = divider.bounds.y + divider.bounds.height * 0.5;
                    assert!(
                        s.drop_hint(viewport, [x + sign * 90., y], &[], item, None)
                            .is_none()
                    );
                    let grip = r.collapsed.iter().find(|c| c.id == column).unwrap().grip;
                    for (phase, position) in [
                        (
                            ContactPhase::Down,
                            [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5],
                        ),
                        (ContactPhase::Move, [x + sign * 20., y]),
                        (ContactPhase::Up, [x + sign * 20., y]),
                    ] {
                        drag(&mut s, item, phase, position, viewport);
                    }
                    let moved = s.state.workspace.clone();
                    assert_ne!(moved, original);
                    assert_eq!(
                        moved.layout.collapsed.len(),
                        original.layout.collapsed.len()
                    );
                    for column in &original.layout.collapsed {
                        assert!(moved.layout.collapsed.contains(column));
                    }
                    assert!(moved.layout.floating.is_empty());
                    assert_eq!(
                        moved.layout.group_edge(source),
                        Some(if right { Edge::Right } else { Edge::Left })
                    );
                    moved.validate().unwrap();
                    invoke(&mut s, CommandId::UndoWorkspace);
                    assert_eq!(s.state.workspace, original);
                    invoke(&mut s, CommandId::RedoWorkspace);
                    assert_eq!(s.state.workspace, moved);
                }
            }
        }
    }

    #[test]
    fn collapsed_column_drag_never_tears_off_and_is_one_undo_transaction() {
        let mut s = session(Platform::Gtk);
        let viewport = [1200., 900.];
        s.dispatch(UiAction::DoubleClickPanelHandle { group: 5, viewport })
            .unwrap();
        let original = s.state.workspace.clone();
        let grip = s.layout(viewport).collapsed[0].grip;
        let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
        let item = DockItem::Column { column: 4 };
        let drag = |s: &mut UiSession<Recorder>, phase, position| {
            drag(s, item, phase, position, viewport);
        };
        drag(&mut s, ContactPhase::Down, start);
        drag(&mut s, ContactPhase::Move, [600., 400.]);
        assert_eq!(s.state.workspace, original);
        assert!(
            s.drop_hint(viewport, [600., 400.], &[], item, None)
                .is_none()
        );
        drag(&mut s, ContactPhase::Up, [600., 400.]);
        assert_eq!(s.state.workspace, original);
        let right = find_group(&s, viewport, |g| g.id == 8).bounds;
        let point = [right.x - 2., right.y + 200.];
        drag(&mut s, ContactPhase::Down, start);
        drag(&mut s, ContactPhase::Move, point);
        assert!(s.drop_hint(viewport, point, &[], item, None).is_some());
        drag(&mut s, ContactPhase::Up, point);
        let moved = s.state.workspace.clone();
        assert!(moved.layout.floating.is_empty());
        assert_eq!(moved.layout.group_edge(5), Some(Edge::Right));
        invoke(&mut s, CommandId::UndoWorkspace);
        assert_eq!(s.state.workspace, original);
        invoke(&mut s, CommandId::RedoWorkspace);
        assert_eq!(s.state.workspace, moved);
    }
    #[test]
    fn resize_collapse_preserves_history_and_pre_gesture_width() {
        let viewport = [1200., 900.];
        for platform in Platform::ALL {
            for (cancel, group) in [(false, 5), (false, 8), (true, 5), (true, 8)] {
                let mut s = session(platform);
                let original = s.state.workspace.clone();
                let root = original.layout.column_for_group(group).unwrap();
                let width = original
                    .layout
                    .column_width_before_resize(root, viewport)
                    .unwrap();
                let band = original
                    .layout
                    .bands
                    .iter()
                    .find(|b| b.root.id() == root)
                    .unwrap();
                let divider = s
                    .layout(viewport)
                    .dividers
                    .into_iter()
                    .find(|d| d.id == band.id)
                    .unwrap();
                let start = [
                    divider.bounds.x + divider.bounds.width * 0.5,
                    divider.bounds.y + 20.,
                ];
                let minimum = original.layout.group_min_width(group).max(TILE_SIZE);
                let x_for_width = |width| {
                    if divider.reversed {
                        divider.parent.x + divider.parent.width - width - WORKSPACE_SPACING * 0.5
                    } else {
                        divider.parent.x + width + WORKSPACE_SPACING * 0.5
                    }
                };
                let drag = |s: &mut UiSession<Recorder>, phase, x| {
                    s.dispatch(UiAction::DragDivider {
                        id: band.id,
                        phase,
                        position: [x, start[1]],
                        viewport,
                    })
                    .unwrap();
                };
                drag(&mut s, ContactPhase::Down, start[0]);
                let threshold = (minimum - 108.).max(TILE_SIZE);
                for width in [minimum, minimum - 72., threshold + 0.5] {
                    drag(&mut s, ContactPhase::Move, x_for_width(width));
                    assert!(!s.state.workspace.layout.is_collapsed(root));
                }
                drag(
                    &mut s,
                    ContactPhase::Move,
                    x_for_width(threshold),
                );
                assert!(s.state.workspace.layout.is_collapsed(root));
                let collapsed = s.state.workspace.clone();
                drag(
                    &mut s,
                    ContactPhase::Move,
                    x_for_width(threshold - 1.),
                );
                assert_eq!(s.state.workspace, collapsed, "Hold below the threshold");
                drag(
                    &mut s,
                    if cancel {
                        ContactPhase::Cancel
                    } else {
                        ContactPhase::Up
                    },
                    x_for_width(threshold - 1.),
                );
                if cancel {
                    assert_eq!(s.state.workspace, original);
                    assert!(!s.command(CommandId::UndoWorkspace).enabled);
                } else {
                    assert_eq!(s.state.workspace.layout.collapsed[0].expanded_width, width);
                    invoke(&mut s, CommandId::UndoWorkspace);
                    assert_eq!(s.state.workspace, original);
                    invoke(&mut s, CommandId::RedoWorkspace);
                    assert_eq!(s.state.workspace, collapsed);
                    customize(&mut s, CustomizationAction::SetColumnCollapsed {
                        group: root,
                        collapsed: false,
                    });
                    assert!(
                        (s.state
                            .workspace
                            .layout
                            .column_width_before_resize(root, viewport)
                            .unwrap()
                            - width)
                            .abs()
                            < 0.5
                    );
                }
            }
        }
    }

    struct CollapsedResizeTest {
        session: UiSession<Recorder>,
        viewport: [f32; 2],
        id: u32,
        root: u32,
        start: [f32; 2],
        center: f32,
        outward: f32,
        saved_width: f32,
        minimum: f32,
    }
    impl CollapsedResizeTest {
        fn new(right: bool, nested: Option<bool>) -> Self {
            let mut session = session(Platform::Gtk);
            let viewport = [1600., 1000.];
            session.set_viewport(viewport,viewport.map(|value|value as u32)).unwrap();
            let (id, root) = if let Some(second) = nested {
                let band = &mut session.state.workspace.layout.bands[0];
                band.extent = 560.;
                band.edge = if right { Edge::Right } else { Edge::Left };
                let DockNode::Split { axis, .. } = &mut band.root else {
                    unreachable!();
                };
                *axis = Axis::Horizontal;
                (4, if second { 6 } else { 5 })
            } else if right {
                session.state.workspace.layout.bands[1].extent = 400.;
                (7, 8)
            } else {
                session.state.workspace.layout.bands[0].extent = 400.;
                (3, 4)
            };
            let saved_width = session
                .state
                .workspace
                .layout
                .column_width_before_resize(root, viewport)
                .unwrap();
            let minimum = session.state.workspace.layout
                .group_min_width(if root == 4 { 5 } else { root }).max(TILE_SIZE);
            session
                .state
                .workspace
                .layout
                .set_column_collapsed(root, true, viewport)
                .unwrap();
            let d = session.divider(id, viewport).unwrap();
            Self {
                session,
                viewport,
                id,
                root,
                // Grab off center to exercise the native divider's hit-area offset.
                start: [d.bounds.x + 1., d.bounds.y + 20.],
                center: d.bounds.x + d.bounds.width * 0.5,
                outward: if nested.unwrap_or(right) { -1. } else { 1. },
                saved_width,
                minimum,
            }
        }
        fn drag(&mut self, phase: ContactPhase, distance: f32) {
            self.session
                .dispatch(UiAction::DragDivider {
                    id: self.id,
                    phase,
                    position: [self.start[0] + self.outward * distance, self.start[1]],
                    viewport: self.viewport,
                })
                .unwrap();
        }
        fn edge_distance(&self) -> f32 {
            let d = self.session.divider(self.id, self.viewport).unwrap();
            (d.bounds.x + d.bounds.width * 0.5 - self.center) * self.outward
        }
        fn width(&self) -> f32 {
            self.session
                .state
                .workspace
                .layout
                .column_width_before_resize(self.root, self.viewport)
                .unwrap()
        }

        fn check_opening(&mut self, outside: bool) {
            let before = self.session.state.workspace.clone();
            self.drag(ContactPhase::Down, 0.);
            let hesitant: &[f32] = if outside { &[35.5] } else { &[35.5, -80., 0.] };
            for &distance in hesitant {
                self.drag(ContactPhase::Move, distance);
                assert_eq!(self.session.state.workspace, before);
            }
            self.drag(ContactPhase::Move, 36.);
            assert!(!self.session.state.workspace.layout.is_collapsed(self.root));
            if outside { assert!(self.width() >= self.minimum && self.width() < self.saved_width); }
            let expanded = self.session.state.workspace.clone();
            let edge = self.edge_distance();
            if edge > 36. {
                if outside { assert!((self.width() - self.minimum).abs() < 0.01); }
                self.drag(ContactPhase::Move, edge - 0.5);
                assert_eq!(self.session.state.workspace, expanded);
                self.drag(ContactPhase::Move, 35.5);
                assert_eq!(self.session.state.workspace, before);
                self.drag(ContactPhase::Move, 36.);
                assert_eq!(self.session.state.workspace, expanded);
            }
            self.drag(ContactPhase::Move, edge + 20.);
            assert!((self.edge_distance() - edge - 20.).abs() < 0.01);
            self.drag(ContactPhase::Cancel, if outside { 0. } else { edge + 20. });
            assert_eq!(self.session.state.workspace, before);
        }
    }

    #[test]
    fn collapsed_divider_does_not_move_or_record_history_below_opening_threshold() {
        for right in [false, true] {
            for end in [ContactPhase::Up, ContactPhase::Cancel] {
                let mut t = CollapsedResizeTest::new(right, None);
                let before = t.session.state.workspace.clone();
                t.drag(ContactPhase::Down, 0.);
                for distance in [0., 18., 35.5, -100., 35.5] {
                    t.drag(ContactPhase::Move, distance);
                    assert_eq!(
                        t.session.state.workspace, before,
                        "collapsed dock must stay fixed"
                    );
                    assert_eq!(t.edge_distance(), 0.);
                }
                t.drag(end, 35.5);
                assert_eq!(t.session.state.workspace, before);
                assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
            }
        }
    }

    #[test]
    fn expanded_divider_waits_for_pointer_then_resizes_and_can_collapse_again() {
        for right in [false, true] {
            let mut t = CollapsedResizeTest::new(right, None);
            let before = t.session.state.workspace.clone();
            t.drag(ContactPhase::Down, 0.);
            t.drag(ContactPhase::Move, 36.);
            assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            assert!(t.saved_width > t.minimum);
            assert!((t.width() - t.minimum).abs() < 0.01);
            let expanded = t.session.state.workspace.clone();
            let edge = t.edge_distance();
            assert!(edge > 36.);
            for distance in [36., 40., edge - 0.5, 36.] {
                t.drag(ContactPhase::Move, distance);
                assert_eq!(
                    t.session.state.workspace, expanded,
                    "use the opening threshold until the pointer reaches the edge"
                );
            }
            for distance in [35.5, 0., -40., 35.5] {
                t.drag(ContactPhase::Move, distance);
                assert_eq!(t.session.state.workspace, before);
                assert_eq!(t.edge_distance(), 0.);
            }
            t.drag(ContactPhase::Move, 36.);
            assert_eq!(t.session.state.workspace, expanded);
            t.drag(ContactPhase::Move, edge);
            assert_eq!(t.session.state.workspace, expanded);
            t.drag(ContactPhase::Move, edge + 45.);
            assert!((t.width() - t.minimum - 45.).abs() < 0.01);
            let minimum = t.minimum;
            let threshold = (minimum - 108.).max(TILE_SIZE) - TILE_SIZE;
            for distance in [minimum - TILE_SIZE - 72., threshold + 0.5] {
                t.drag(ContactPhase::Move, distance);
                assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            }
            t.drag(ContactPhase::Move, threshold);
            let collapsed = t.session.state.workspace.clone();
            assert!(collapsed.layout.is_collapsed(t.root));
            assert_eq!(collapsed.layout.collapsed[0].expanded_width, t.saved_width);
            // Reversing this collapse resumes immediately, even before the
            // pointer has reached the minimum-width edge.
            t.drag(ContactPhase::Move, threshold + 0.5);
            assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            assert!((t.width() - t.minimum).abs() < 0.01);
            t.drag(ContactPhase::Move, threshold - 0.5);
            assert_eq!(t.session.state.workspace, collapsed);
            t.drag(ContactPhase::Up, edge + 100.);
            assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            assert!((t.width() - t.minimum - 100.).abs() < 0.01);
        }
    }

    #[test]
    fn reversing_an_opening_before_the_edge_restores_the_collapsed_layout_without_history() {
        for right in [false, true] {
            for end in [ContactPhase::Up, ContactPhase::Cancel] {
                for release_crosses_threshold in [false, true] {
                    let mut t = CollapsedResizeTest::new(right, None);
                    let mut before = t.session.state.workspace.clone();
                    t.drag(ContactPhase::Down, 0.);
                    for cycle in 0..3 {
                        t.drag(ContactPhase::Move, 36.);
                        if cycle == 0 {
                            let measurements=measured_batch(&t.session,t.viewport,vec![crate::PanelMeasurement {
                                minimum_height: None, panel: Panel::Brushes,
                                tab_widths:[120.,36.],
                                content_height: 200.,
                                scroll: None,
                            }]);
                            t.session.dispatch(UiAction::MeasurePanels { measurements }).unwrap();
                            before.layout.measurements=LayoutResolveInput::new(&before.layout,None)
                                .with_cache(t.session.panel_measurements.clone()).measured_layout(t.viewport).measurements;
                            before.layout.column_scroll.push((t.root, 12.));
                            t.session
                                .state
                                .workspace
                                .layout
                                .column_scroll
                                .clone_from(&before.layout.column_scroll);
                        }
                        assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
                        assert!(t.session.layout_resolve_input().resolve(t.viewport).measurement_requests.iter()
                            .find(|request|request.identity.panel==Panel::Brushes).unwrap().body_measured);
                        assert!((t.width() - t.minimum).abs() < 0.01);
                        t.drag(ContactPhase::Move, 35.5);
                        assert_eq!(t.session.state.workspace, before);
                        assert_eq!(t.edge_distance(), 0.);
                    }
                    if release_crosses_threshold {
                        t.drag(ContactPhase::Move, 36.);
                    }
                    t.drag(end, 35.5);
                    assert_eq!(t.session.state.workspace, before);
                    assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
                }
            }
        }
    }

    #[test]
    fn reversing_an_opening_closes_it_without_opening_the_inner_neighbor() {
        for right in [false, true] {
            // Open the anchored subcolumn first so its edge moves outward.
            let mut t = CollapsedResizeTest::new(right, Some(right));
            let other = if right { 5 } else { 6 };
            t.session
                .state
                .workspace
                .layout
                .add_panel_to_group(Panel::ToolSettings, 6)
                .unwrap();
            t.session
                .state
                .workspace
                .layout
                .set_column_collapsed(other, true, t.viewport)
                .unwrap();
            let d = t.session.divider(t.id, t.viewport).unwrap();
            t.start[0] = d.bounds.x + 1.;
            t.center = d.bounds.x + d.bounds.width * 0.5;
            let before = t.session.state.workspace.clone();
            t.drag(ContactPhase::Down, 0.);
            t.drag(ContactPhase::Move, 36.);
            assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            assert!(t.edge_distance() > 36.);
            t.drag(ContactPhase::Move, -36.);
            assert!(t.session.state.workspace.layout.is_collapsed(t.root));
            assert!(t.session.state.workspace.layout.is_collapsed(other), "the gap belongs to the outer column");
            t.drag(ContactPhase::Cancel, -36.);
            assert_eq!(t.session.state.workspace, before);
        }
    }

    #[test]
    fn drag_collapse_reverses_at_its_original_threshold_without_an_edge_wait() {
        for right in [false, true] {
            for nested in [None, Some(right)] {
                for finish in 0..3 {
                    let mut t = CollapsedResizeTest::new(right, nested);
                    t.session
                        .state
                        .workspace
                        .layout
                        .set_column_collapsed(t.root, false, t.viewport)
                        .unwrap();
                    let before = t.session.state.workspace.clone();
                    let d = t.session.divider(t.id, t.viewport).unwrap();
                    t.start = [d.bounds.x + 1., d.bounds.y + 20.];
                    t.center = d.bounds.x + d.bounds.width * 0.5;
                    let origin = if t.outward < 0. {
                        d.parent.x + d.parent.width - WORKSPACE_SPACING * 0.5
                    } else {
                        d.parent.x + WORKSPACE_SPACING * 0.5
                    };
                    let base = (origin - t.center) * t.outward;
                    let distance = |width| base + width;
                    let threshold = (t.minimum - 108.).max(TILE_SIZE);
                    t.drag(ContactPhase::Down, 0.);
                    // Jump directly from a wide column across the threshold.
                    // Nested columns must retain the pre-collapse parent edge.
                    for _ in 0..3 {
                        t.drag(ContactPhase::Move, distance(threshold - 0.5));
                        assert!(t.session.state.workspace.layout.is_collapsed(t.root));
                        let collapsed = t.session.state.workspace.clone();
                        t.drag(ContactPhase::Move, distance(threshold - 10.));
                        assert_eq!(t.session.state.workspace, collapsed);
                        t.drag(ContactPhase::Move, distance(threshold));
                        assert!(
                            t.session.state.workspace.layout.is_collapsed(t.root),
                            "the collapse threshold is inclusive"
                        );
                        t.drag(ContactPhase::Move, distance(threshold + 0.5));
                        assert!(
                            !t.session.state.workspace.layout.is_collapsed(t.root),
                            "right={right}, nested={nested:?}"
                        );
                        if nested.is_none() || nested == Some(false) {
                            assert!((t.width() - t.minimum).abs() < 0.01);
                        }
                        // The next iteration returns inside the threshold
                        // without ever catching up to the expanded edge.
                    }
                    let after = t.session.state.workspace.clone();
                    match finish {
                        0 => {
                            t.drag(ContactPhase::Up, distance(threshold + 0.5));
                            invoke(&mut t.session, CommandId::UndoWorkspace);
                            assert_eq!(t.session.state.workspace, before);
                            assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
                            invoke(&mut t.session, CommandId::RedoWorkspace);
                            assert_eq!(t.session.state.workspace, after);
                        }
                        1 => t.drag(ContactPhase::Cancel, distance(threshold + 0.5)),
                        _ => {
                            t.session.input(UiInput::Blur).unwrap();
                        }
                    }
                    if finish != 0 {
                        assert_eq!(t.session.state.workspace, before);
                        assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn collapsed_divider_expansion_preserves_history_cancel_and_blur() {
        for right in [false, true] {
            for skip_to_edge in [false, true] {
                for finish in 0..3 {
                    let mut t = CollapsedResizeTest::new(right, None);
                    let before = t.session.state.workspace.clone();
                    t.drag(ContactPhase::Down, 0.);
                    let distance = if skip_to_edge {
                        t.minimum - TILE_SIZE + 70.
                    } else {
                        36.
                    };
                    // Repeated tentative openings still form a single history action.
                    t.drag(ContactPhase::Move, 36.);
                    t.drag(ContactPhase::Move, 35.5);
                    assert_eq!(t.session.state.workspace, before);
                    // Include a release that is the first event past the threshold.
                    if finish == 0 {
                        t.drag(ContactPhase::Up, distance);
                    } else {
                        t.drag(ContactPhase::Move, distance);
                    }
                    assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
                    assert!(
                        (t.width() - t.minimum - if skip_to_edge { 70. } else { 0. }).abs() < 0.01
                    );
                    let after = t.session.state.workspace.clone();
                    match finish {
                        0 => {
                            invoke(&mut t.session, CommandId::UndoWorkspace);
                            assert_eq!(t.session.state.workspace, before);
                            assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
                            invoke(&mut t.session, CommandId::RedoWorkspace);
                            assert_eq!(t.session.state.workspace, after);
                        }
                        1 => t.drag(ContactPhase::Cancel, distance),
                        _ => {
                            t.session.input(UiInput::Blur).unwrap();
                        }
                    }
                    if finish != 0 {
                        assert_eq!(t.session.state.workspace, before);
                        assert!(!t.session.command(CommandId::UndoWorkspace).enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn a_gap_between_columns_waits_then_opens_only_its_outer_column() {
        for right in [false, true] {
            CollapsedResizeTest::new(right, Some(right)).check_opening(false);
            let mut inner = CollapsedResizeTest::new(right, Some(!right));
            let before = inner.session.state.workspace.clone();
            inner.drag(ContactPhase::Down, 0.);
            for distance in [36., 100., 200.] {
                inner.drag(ContactPhase::Move, distance);
                assert!(inner.session.state.workspace.layout.is_collapsed(inner.root), "the inner column opens from its own edge");
            }
            inner.drag(ContactPhase::Cancel, 0.);
            assert_eq!(inner.session.state.workspace, before);
        }
    }

    #[test]
    fn adjacent_collapsed_columns_do_not_latch_the_expanding_neighbor() {
        for right in [false, true] {
            let second = right;
            let mut t = CollapsedResizeTest::new(right, Some(second));
            let other = if second { 5 } else { 6 };
            t.session
                .state
                .workspace
                .layout
                .set_column_collapsed(other, true, t.viewport)
                .unwrap();
            let d = t.session.divider(t.id, t.viewport).unwrap();
            t.start[0] = d.bounds.x + 1.;
            t.center = d.bounds.x + d.bounds.width * 0.5;
            let before = t.session.state.workspace.clone();
            t.drag(ContactPhase::Down, 0.);
            t.drag(ContactPhase::Move, 35.5);
            assert_eq!(t.session.state.workspace, before);
            t.drag(ContactPhase::Move, 36.);
            assert!(!t.session.state.workspace.layout.is_collapsed(t.root));
            assert!(t.session.state.workspace.layout.is_collapsed(other));
            t.drag(ContactPhase::Move, t.edge_distance().max(36.));
            let d = t.session.divider(t.id, t.viewport).unwrap();
            let x = if second {
                d.parent.x + d.parent.width - TILE_SIZE * 0.5
            } else {
                d.parent.x + TILE_SIZE * 0.5
            };
            t.drag(ContactPhase::Move, (x - t.center) * t.outward);
            assert!(t.session.state.workspace.layout.is_collapsed(t.root));
            assert!(t.session.state.workspace.layout.is_collapsed(other));
            t.drag(ContactPhase::Cancel, 0.);
            assert_eq!(t.session.state.workspace, before);
        }
    }

    #[test]
    fn outside_band_handle_opens_its_collapsed_subcolumn() {
        for right in [false, true] {
            let mut t = CollapsedResizeTest::new(right, Some(!right));
            t.id = 3;
            t.outward = if right { -1. } else { 1. };
            let d = t.session.divider(t.id, t.viewport).unwrap();
            t.start[0] = d.bounds.x + 1.;
            t.center = d.bounds.x + d.bounds.width * 0.5;
            t.check_opening(true);
        }
    }

    #[test]
    fn column_drawer_anchor_follows_tab_and_sidebar_selection() {
        let mut s = session(Platform::Gtk);
        for column in [4, 8] {
            s.state.workspace.layout.column_stack_mut(column).drawers = true;
        }
        let viewport = [1200., 900.];
        s.dispatch(UiAction::DoubleClickPanelHandle { group: 8, viewport })
            .unwrap();
        let toggle = |s: &mut UiSession<Recorder>, panel| {
            customize(s, CustomizationAction::ToggleColumnDrawer { group: 8, panel });
        };
        toggle(&mut s, Panel::Layers);
        s.dispatch(UiAction::SelectPanelTab {
            group: 8,
            panel: Panel::Properties,
        })
        .unwrap();
        let drawer = &s.state.customization.column_drawers[0];
        assert!(matches!(
            drawer.anchor,
            DrawerAnchor::Column {
                origin: Panel::Properties,
                ..
            }
        ));
        assert_eq!(drawer.columns, vec![vec![Panel::Properties]]);
        let layout = &s.state.workspace.layout;
        let resolved = layout.resolved(viewport);
        let column = &resolved.collapsed[0];
        let expected = column
            .groups
            .iter()
            .flat_map(|g| &g.icons)
            .find(|i| i.panel == Panel::Properties)
            .unwrap()
            .bounds
            .intersection(column.content)
            .unwrap();
        assert_eq!(
            drawer.placement(layout, viewport, &[500.]).unwrap().anchor,
            expected
        );
        // The former opening button switches back; the current one closes the drawer.
        toggle(&mut s, Panel::Layers);
        assert_eq!(s.state.customization.column_drawers.len(), 1);
        assert!(matches!(
            s.state.customization.column_drawers[0].anchor,
            DrawerAnchor::Column {
                origin: Panel::Layers,
                ..
            }
        ));
        toggle(&mut s, Panel::Layers);
        assert!(s.state.customization.column_drawers.is_empty());
    }

    #[test]
    fn collapsed_drawers_are_persistent_per_column_and_follow_tab_selection() {
        let mut s = session(Platform::Gtk);
        for column in [4, 8] {
            s.state.workspace.layout.column_stack_mut(column).drawers = true;
        }
        let viewport = [1200., 900.];
        let collapse = |s: &mut UiSession<Recorder>, group| {
            s.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap()
        };
        collapse(&mut s, 5);
        collapse(&mut s, 8);
        assert_eq!(s.state.workspace.layout.collapsed.len(), 2);
        let open = |s: &mut UiSession<Recorder>, group, panel| {
            customize(s, CustomizationAction::ToggleColumnDrawer { group, panel })
        };
        open(&mut s, 8, Panel::Layers);
        open(&mut s, 5, Panel::Brushes);
        assert_eq!(s.state.customization.column_drawers.len(), 2);
        let width = s.state.customization.column_drawers[0].column_widths(viewport[0]);
        assert_eq!(
            width,
            vec![
                (PANEL_MIN_WIDTH + TILE_SIZE + TILE_GAP)
                    .max(Panel::Properties.default_width(viewport[0]))
                    .max(Panel::Adjustments.default_width(viewport[0]))
            ]
        );
        s.dispatch(UiAction::SelectPanelTab {
            group: 8,
            panel: Panel::Properties,
        })
        .unwrap();
        let d = &s.state.customization.column_drawers[0];
        assert_eq!(d.tabs.as_ref().unwrap().active, Panel::Properties);
        assert_eq!(d.column_widths(viewport[0]), width);
        assert_eq!(d.dismissal, DrawerDismissal::Explicit);
        s.input(UiInput::Chrome {
            event: ChromeEvent::Contact {
                position: [600., 500.],
                canvas: true,
            },
            facts: ChromeFacts::default(),
            viewport,
        })
        .unwrap();
        assert_eq!(s.state.customization.column_drawers.len(), 2);
        // Re-selecting the active drawer tab never opens configuration.
        s.dispatch(UiAction::SelectPanelTab {
            group: 8,
            panel: Panel::Properties,
        })
        .unwrap();
        assert!(s.state.customization.expanded.is_none());
        open(&mut s, 8, Panel::Properties);
        assert_eq!(s.state.customization.column_drawers.len(), 1);
        open(&mut s, 6, Panel::Sizes);
        assert_eq!(s.state.customization.column_drawers.len(), 1);
        assert_eq!(
            s.state.customization.column_drawers[0].columns,
            vec![vec![Panel::Sizes]]
        );
        customize(&mut s, CustomizationAction::SetColumnCollapsed { group: 4, collapsed: false });
        assert!(s.state.customization.column_drawers.is_empty());
        assert!(!s.state.workspace.layout.is_collapsed(4));
    }

    #[test]
    fn column_drawer_drag_tear_off_cancel_dock_and_history() {
        let viewport = [1200., 900.];
        for (platform, (group, panel, whole)) in [Platform::Gtk, Platform::Windows]
            .into_iter()
            .flat_map(|platform| {
                [
                    (5, Panel::Brushes, false),
                    (8, Panel::Properties, false),
                    (8, Panel::Layers, true),
                ]
                .map(|case| (platform, case))
            })
        {
            let mut s = session(platform);
            for column in [4, 8] {
                s.state.workspace.layout.column_stack_mut(column).drawers = true;
            }
            s.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap();
            customize(&mut s, CustomizationAction::ToggleColumnDrawer { group, panel });
            let drawer = s.state.customization.column_drawers[0].clone();
            let bounds = drawer
                .placement(&s.state.workspace.layout, viewport, &[450.])
                .unwrap()
                .bounds;
            let before = s.state.workspace.clone();
            let item = if whole {
                DockItem::Group { group }
            } else {
                DockItem::Panel { panel }
            };
            let measure = |s: &mut UiSession<Recorder>| {
                s.dispatch(UiAction::MeasureColumnDrawers {
                    measurements: vec![ColumnDrawerMeasurement { group, bounds }],
                })
                .unwrap();
            };
            let drag = |s: &mut UiSession<Recorder>, phase, position| {
                drag(s, item, phase, position, viewport);
            };
            let press = [bounds.x + bounds.width * 0.5, bounds.y + 18.];
            let away = [600., 500.];
            measure(&mut s);
            drag(&mut s, ContactPhase::Down, press);
            drag(&mut s, ContactPhase::Move, [press[0] + 12., press[1]]);
            assert_eq!(s.state.workspace, before);
            assert_eq!(
                s.state.customization.column_drawers,
                std::slice::from_ref(&drawer)
            );
            drag(&mut s, ContactPhase::Move, away);
            assert_eq!(s.state.workspace.layout.floating.len(), 1);
            assert!(s.state.customization.column_drawers.is_empty());
            drag(&mut s, ContactPhase::Cancel, away);
            assert_eq!(s.state.workspace, before);
            assert_eq!(
                s.state.customization.column_drawers,
                std::slice::from_ref(&drawer)
            );
            for dock in [false, true] {
                measure(&mut s);
                drag(&mut s, ContactPhase::Down, press);
                drag(&mut s, ContactPhase::Move, away);
                let point = if dock {
                    let target =
                        find_group(&s, viewport, |g| g.id == if group == 5 { 8 } else { 5 });
                    [
                        target.bounds.x + target.bounds.width * 0.5,
                        target.bounds.y + 18.,
                    ]
                } else {
                    away
                };
                drag(&mut s, ContactPhase::Move, point);
                drag(&mut s, ContactPhase::Up, point);
                assert_eq!(s.state.workspace.layout.floating.len(), usize::from(!dock));
                if dock {
                    let target = if group == 5 { 8 } else { 5 };
                    assert_eq!(s.state.workspace.layout.panel_group(panel), Some(target));
                    if whole {
                        for panel in before.layout.group_panels(group).unwrap() {
                            assert_eq!(s.state.workspace.layout.panel_group(*panel), Some(target));
                        }
                    }
                }
                s.state.workspace.layout.validate().unwrap();
                let after = s.state.workspace.clone();
                invoke(&mut s, CommandId::UndoWorkspace);
                assert_eq!(s.state.workspace, before);
                invoke(&mut s, CommandId::RedoWorkspace);
                assert_eq!(s.state.workspace, after);
                invoke(&mut s, CommandId::UndoWorkspace);
                s.state.customization.column_drawers = vec![drawer.clone()];
            }
        }
    }

    #[test]
    fn tab_detachment_measures_every_direction_from_the_strip() {
        let viewport = [1200., 900.];
        for platform in Platform::ALL {
            for whole in [false, true] {
                for direction in 0..4 {
                    let mut s = session(platform);
                    let group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
                    let source = find_group(&s, viewport, |g| g.id == group);
                    assert!(source.tabs_visible);
                    let bounds = source.bounds;
                    let press = [bounds.x + 30., bounds.y + TAB_BAR_HEIGHT * 0.5];
                    let edge = match direction {
                        0 => [press[0], bounds.y],
                        1 => [press[0], bounds.y + TAB_BAR_HEIGHT],
                        2 => [bounds.x, press[1]],
                        _ => [bounds.x + bounds.width, press[1]],
                    };
                    let offset = match direction {
                        0 => [0., -1.],
                        1 => [0., 1.],
                        2 => [-1., 0.],
                        _ => [1., 0.],
                    };
                    let point = |distance| [edge[0] + offset[0] * distance, edge[1] + offset[1] * distance];
                    let item = if whole { DockItem::Group { group } }
                        else { DockItem::Panel { panel: Panel::Layers } };
                    let before = s.state.workspace.clone();
                    s.drag_workspace(item, ContactPhase::Down, press, viewport, Default::default()).unwrap();
                    let near = point(crate::layout::WORKSPACE_PROXIMITY);
                    s.drag_workspace(item, ContactPhase::Move, near, viewport, Default::default()).unwrap();
                    assert_eq!(s.state.workspace, before, "{platform:?}/{whole}/{direction}: threshold stays attached");
                    let away = point(crate::layout::WORKSPACE_PROXIMITY + 1.);
                    s.drag_workspace(item, ContactPhase::Move, away, viewport, Default::default()).unwrap();
                    let drag = s.workspace_drag.unwrap();
                    assert!(drag.torn_off, "{platform:?}/{whole}/{direction}: beyond the strip threshold detaches");
                    let preview = drag.preview.unwrap();
                    assert_eq!([preview.width, preview.height], [bounds.width, bounds.height]);
                    assert_eq!([preview.x, preview.y], [away[0] - drag.offset[0], away[1] - drag.offset[1]]);
                    s.drag_workspace(item, ContactPhase::Cancel, away, viewport, Default::default()).unwrap();
                    assert_eq!(s.state.workspace, before);
                    s.drag_workspace(item, ContactPhase::Down, press, viewport, Default::default()).unwrap();
                    s.drag_workspace(item, ContactPhase::Up, [600., 450.], viewport, Default::default()).unwrap();
                    assert_eq!(s.state.workspace.layout.floating.len(), 1);
                    let after = s.state.workspace.clone();
                    invoke(&mut s, CommandId::UndoWorkspace);
                    assert_eq!(s.state.workspace, before);
                    invoke(&mut s, CommandId::RedoWorkspace);
                    assert_eq!(s.state.workspace, after);
                }
            }
        }
    }

    #[test]
    fn attached_tab_slides_hide_the_hint_and_detached_tabs_keep_it() {
        let viewport = [1200., 900.];
        for platform in Platform::ALL {
            for direction in [-1., 1.] {
                let mut s = session(platform);
                let group = s.state.workspace.layout.panel_group(Panel::Adjustments).unwrap();
                let bounds = find_group(&s, viewport, |g| g.id == group).bounds;
                let tabs: Vec<_> = (0..3).map(|index| TabHit {
                    group,
                    index,
                    bounds: Bounds {
                        x: bounds.x + index as f32 * 60.,
                        width: 60.,
                        height: TAB_BAR_HEIGHT,
                        ..bounds
                    },
                }).collect();
                let press = [bounds.x + 90., bounds.y + 18.];
                let item = DockItem::Panel { panel: Panel::Adjustments };
                s.drag_workspace(item, ContactPhase::Down, press, viewport, tabs.as_slice().into()).unwrap();
                let point = [press[0] + direction * 70., press[1]];
                s.drag_workspace(item, ContactPhase::Move, point, viewport, tabs.as_slice().into()).unwrap();
                assert!(s.drop_hint(viewport, point, &tabs, item, None).is_some(), "{platform:?} {direction}");
                assert!(s.workspace_update().drag.unwrap().drop_hint.is_some(), "{platform:?} {direction}");
                s.begin_tab_drag(&tabs, bounds);
                let presentation = s.workspace_update().drag.unwrap();
                assert!(presentation.tab.is_some());
                assert!(presentation.drop_hint.is_none(), "{platform:?} {direction}");
                s.drag_workspace(item, ContactPhase::Move, [600., 450.], viewport, tabs.as_slice().into()).unwrap();
                assert!(!s.dragging_attached_tab());
                s.drag_workspace(item, ContactPhase::Move, point, viewport, tabs.as_slice().into()).unwrap();
                let presentation = s.workspace_update().drag.unwrap();
                assert!(presentation.tab.is_none());
                assert!(matches!(presentation.drop_hint.unwrap().target, DockTarget::Tab { group: target, .. } if target == group));
            }
        }
    }

    #[test]
    fn attached_tab_release_uses_frozen_halfway_points() {
        for platform in Platform::ALL {
            for (delta, insertion, order) in [
                (
                    31.,
                    3,
                    [Panel::Layers, Panel::Properties, Panel::Adjustments],
                ),
                (
                    -41.,
                    0,
                    [Panel::Adjustments, Panel::Layers, Panel::Properties],
                ),
                (
                    -110.,
                    0,
                    [Panel::Adjustments, Panel::Layers, Panel::Properties],
                ),
            ] {
                let mut s = session(platform);
                let viewport = [1200., 900.];
                let group = 8;
                let bounds = find_group(&s, viewport, |g| g.id == group).bounds;
                let mut tabs: Vec<_> = [80., 36., 60.]
                    .into_iter()
                    .enumerate()
                    .scan(bounds.x, |x, (index, width)| {
                        let tab = TabHit {
                            group,
                            index,
                            bounds: Bounds {
                                x: *x,
                                width,
                                height: TAB_BAR_HEIGHT,
                                ..bounds
                            },
                        };
                        *x += width;
                        Some(tab)
                    })
                    .collect();
                let press = [bounds.x + 98., bounds.y + 18.];
                let item = DockItem::Panel {
                    panel: Panel::Adjustments,
                };
                let before = s.state.workspace.clone();
                s.drag_workspace(item, ContactPhase::Down, press, viewport, tabs.as_slice().into())
                    .unwrap();
                s.begin_tab_drag(&tabs, bounds);
                s.drag_workspace(
                    item,
                    ContactPhase::Move,
                    [press[0] + 9., press[1]],
                    viewport,
                    tabs.as_slice().into(),
                )
                .unwrap();
                assert_eq!(s.state.workspace, before);
                // Even a changed host measurement cannot change the chosen slot.
                for tab in &mut tabs {
                    tab.bounds.x += 100.;
                }
                let release = [press[0] + delta, press[1]];
                assert_eq!(s.tab_drag_preview(release).unwrap().insertion, insertion);
                assert_eq!(
                    s.drop_hint(viewport, release, &tabs, item, None)
                        .map(|hint| hint.target),
                    Some(DockTarget::Tab {
                        group,
                        index: Some(insertion)
                    }),
                    "{platform:?}, delta {delta}"
                );
                // Release can cross a switch without an intervening move event.
                s.drag_workspace(item, ContactPhase::Up, release, viewport, tabs.as_slice().into())
                    .unwrap();
                assert_eq!(
                    s.state.workspace.layout.group_panels(group).unwrap(),
                    &order
                );
                assert!(s.tab_drag_preview(release).is_none());
                invoke(&mut s, CommandId::UndoWorkspace);
                assert_eq!(s.state.workspace, before);
            }
        }
    }

    #[test]
    fn column_drawer_tabs_reorder_and_reject_stale_geometry() {
        for platform in [Platform::Gtk, Platform::Windows] {
            let mut s = session(platform);
            for column in [4, 8] {
                s.state.workspace.layout.column_stack_mut(column).drawers = true;
            }
            let viewport = [1200., 900.];
            let group = 8;
            s.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap();
            customize(&mut s, CustomizationAction::ToggleColumnDrawer {
                group,
                panel: Panel::Layers,
            });
            let bounds = s.state.customization.column_drawers[0]
                .placement(&s.state.workspace.layout, viewport, &[450.])
                .unwrap()
                .bounds;
            s.dispatch(UiAction::MeasureColumnDrawers {
                measurements: vec![ColumnDrawerMeasurement { group, bounds }],
            })
            .unwrap();
            let before = s.state.workspace.clone();
            let tabs: Vec<_> = (0..3)
                .map(|index| TabHit {
                    group,
                    index,
                    bounds: Bounds {
                        x: bounds.x + index as f32 * 90.,
                        y: bounds.y,
                        width: 90.,
                        height: TAB_BAR_HEIGHT,
                    },
                })
                .collect();
            let item = DockItem::Panel {
                panel: Panel::Properties,
            };
            for (phase, position) in [
                (ContactPhase::Down, [bounds.x + 220., bounds.y + 18.]),
                (ContactPhase::Move, [bounds.x + 10., bounds.y + 18.]),
                (ContactPhase::Up, [bounds.x + 10., bounds.y + 18.]),
            ] {
                s.dispatch(UiAction::DragWorkspace {
                    item,
                    phase,
                    position,
                    viewport,
                    tabs: tabs.as_slice().into(),
                })
                .unwrap();
            }
            assert_eq!(
                s.state.workspace.layout.group_panels(group).unwrap(),
                &[Panel::Properties, Panel::Layers, Panel::Adjustments]
            );
            assert!(s.state.workspace.layout.is_collapsed(group));
            assert!(s.state.workspace.layout.floating.is_empty());
            assert_eq!(s.state.customization.column_drawers.len(), 1);
            invoke(&mut s, CommandId::UndoWorkspace);
            assert_eq!(s.state.workspace, before);
            s.state.customization.column_drawers.clear();
            assert!(
                s.dispatch(UiAction::DragWorkspace {
                    item,
                    phase: ContactPhase::Down,
                    position: [bounds.x + 10., bounds.y + 18.],
                    viewport,
                    tabs: tabs.into(),
                })
                .is_err()
            );
            assert!(
                serde_json::to_value(&s.state.customization)
                    .unwrap()
                    .get("column_drawer_bounds")
                    .is_none()
            );
        }
    }

    #[test]
    fn collapsed_toolbar_tiles_use_live_origins_and_keep_the_parent_drawer() {
        let viewport = [1200., 900.];
        for group in [5, 8] {
            let mut s = session(Platform::Gtk);
            for column in [4, 8] {
                s.state.workspace.layout.column_stack_mut(column).drawers = true;
            }
            s.dispatch(UiAction::MovePanel {
                panel: Panel::Toolbar,
                target: DockTarget::Tab { group, index: None },
                viewport,
            })
            .unwrap();
            s.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap();
            customize(&mut s, CustomizationAction::ToggleColumnDrawer {
                group,
                panel: Panel::Toolbar,
            });
            let DrawerAnchor::Column { column, .. } =
                s.state.customization.column_drawers[0].anchor
            else {
                panic!()
            };
            let tile = s
                .state
                .workspace
                .layout
                .panel(Panel::Toolbar)
                .unwrap()
                .tiles()[0]
                .id;
            let anchor = TileAnchor {
                panel: Panel::Toolbar,
                tile,
            };
            let activate = UiAction::ActivateTile {
                panel: anchor.panel,
                tile,
            };
            s.dispatch(activate.clone()).unwrap(); // First press selects Brush.
            assert!(s.state.customization.drawer.is_none());
            assert!(s.dispatch(activate.clone()).is_err()); // No visible native origin yet.
            let before = s.state.workspace.clone();
            let measure = |s: &mut UiSession<Recorder>, y| {
                s.dispatch(UiAction::MeasureDrawerTiles {
                    measurements: vec![DrawerTileMeasurement {
                        column,
                        anchor,
                        bounds: Bounds {
                            x: if group == 5 { 80. } else { 1000. },
                            y,
                            width: 36.,
                            height: 36.,
                        },
                    }],
                })
                .unwrap()
            };
            measure(&mut s, 200.);
            assert_eq!(s.state.workspace, before);
            s.dispatch(activate.clone()).unwrap();
            let placement = |s: &UiSession<Recorder>| {
                s.state
                    .customization
                    .drawer_placement(
                        s.state.customization.drawer.as_ref().unwrap(),
                        &s.layout_resolve_input(),
                        viewport,
                        &[400., 450.],
                    )
                    .unwrap()
            };
            let first = placement(&s);
            assert_eq!(
                first.direction,
                if group == 5 { Edge::Right } else { Edge::Left }
            );
            assert!(first.connection().is_some());
            measure(&mut s, 160.); // Scrolling/animation updates the same open drawer.
            let current = placement(&s);
            assert_eq!(current.anchor.y, 160.);
            assert_eq!(s.state.customization.column_drawers.len(), 1);
            let reply = s
                .input(UiInput::Chrome {
                    event: ChromeEvent::Contact {
                        position: [current.anchor.x + 4., 164.],
                        canvas: false,
                    },
                    facts: ChromeFacts {
                        content_drawer: Some(current.bounds),
                        ..Default::default()
                    },
                    viewport,
                })
                .unwrap();
            assert!(!reply.handled);
            assert!(s.state.customization.drawer.is_some());
            s.dispatch(activate.clone()).unwrap(); // Original tile closes only its child.
            assert!(s.state.customization.drawer.is_none());
            assert_eq!(s.state.customization.column_drawers.len(), 1);
            s.dispatch(activate.clone()).unwrap();
            let reply = s
                .input(UiInput::Chrome {
                    event: ChromeEvent::Contact {
                        position: [600., 850.],
                        canvas: true,
                    },
                    facts: ChromeFacts {
                        content_drawer: Some(placement(&s).bounds),
                        ..Default::default()
                    },
                    viewport,
                })
                .unwrap();
            assert!(reply.handled);
            assert!(s.state.customization.drawer.is_none());
            assert_eq!(s.state.customization.column_drawers.len(), 1);
            s.dispatch(activate.clone()).unwrap();
            let other = if group == 5 {
                Panel::Brushes
            } else {
                Panel::Layers
            };
            s.dispatch(UiAction::SelectPanelTab {
                group,
                panel: other,
            })
            .unwrap();
            assert!(s.state.customization.drawer.is_none());
            // Old bounds from the hidden tab must not create a phantom origin.
            assert!(
                s.state
                    .customization
                    .drawer_tile_at([current.anchor.x + 4., 164.])
                    .is_none()
            );
            let projected = serde_json::to_value(&s.state.customization).unwrap();
            assert!(projected.get("drawer_tiles").is_none());
        }
    }

    #[test]
    fn docked_toolbar_handles_restore_minimum_lanes() {
        for viewport in [[1600.0, 1200.0], [640.0, 480.0]] {
            for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
                for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
                    let mut app = session(Platform::Gtk);
                    customize(&mut app, CustomizationAction::SetTileStyle {
                        panel: Panel::Toolbar,
                        style,
                    });
                    app.dispatch(UiAction::MovePanel {
                        panel: Panel::Toolbar,
                        viewport,
                        target: DockTarget::Edge { edge, outer: true },
                    })
                    .unwrap();
                    let group = app
                        .state
                        .workspace
                        .layout
                        .panel_group(Panel::Toolbar)
                        .unwrap();
                    let natural = find_group(&app, viewport, |g| g.id == group);
                    app.state
                        .workspace
                        .layout
                        .bands
                        .iter_mut()
                        .find(|b| b.root.id() == group)
                        .unwrap()
                        .extent += 120.0;
                    let before = app.state.workspace.clone();
                    app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                        .unwrap();
                    let fitted = find_group(&app, viewport, |g| g.id == group);
                    assert_eq!(fitted.bounds, natural.bounds, "{edge:?} {style:?} {viewport:?}");
                    assert_eq!(
                        fitted.tiles.as_ref().unwrap().tiles,
                        natural.tiles.as_ref().unwrap().tiles
                    );
                    assert!(!fitted.tabs_visible && !fitted.floating);
                    let after = app.state.workspace.clone();
                    invoke(&mut app, CommandId::UndoWorkspace);
                    assert_eq!(app.state.workspace, before);
                    invoke(&mut app, CommandId::RedoWorkspace);
                    assert_eq!(app.state.workspace, after);
                    app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                        .unwrap();
                    assert_eq!(
                        app.state.workspace, after,
                        "Repeated reset is idempotent, never a floating layout cycle"
                    );
                }
            }
        }
    }

    #[test]
    fn floating_drag_area_toggles_panel_headers_after_resetting_custom_sizes() {
        let viewport = [1600.0, 1200.0];
        let panel = Panel::Sizes;
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::MovePanel {
            panel,
            viewport,
            target: DockTarget::Float {
                position: [500.0, 200.0],
            },
        })
        .unwrap();
        let group = app.state.workspace.layout.panel_group(panel).unwrap();
        app.state
            .workspace
            .layout
            .reset_floating_size(group)
            .unwrap();
        let initial = app.state.workspace.clone();
        for step in 0..2 {
            let before = app.state.workspace.clone();
            let change = app
                .dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
                .unwrap();
            assert!(!change.canvas_wake);
            assert_eq!(
                app.state.workspace.layout.panel(panel).unwrap().hide_tab,
                step == 0
            );
            let after = app.state.workspace.clone();
            assert_ne!(before, after);
            invoke(&mut app, CommandId::UndoWorkspace);
            assert_eq!(app.state.workspace, before);
            invoke(&mut app, CommandId::RedoWorkspace);
            assert_eq!(app.state.workspace, after);
            let json = serde_json::to_string(&after).unwrap();
            assert_eq!(
                serde_json::from_str::<WorkspaceState>(&json).unwrap(),
                after
            );
        }
        assert_eq!(app.state.workspace, initial);
        // Custom size gets one reset before cycling/toggling. Geometry,
        // not the presence of an explicit size, determines "default".
        let floating = &mut app.state.workspace.layout.floating[0];
        floating.width = 480.0;
        floating.height = Some(500.0);
        app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
            .unwrap();
        assert_eq!(app.state.workspace, initial);
        let bounds = find_group(&app, viewport, |g| g.id == group).bounds;
        let floating = &mut app.state.workspace.layout.floating[0];
        floating.width = bounds.width;
        floating.height = Some(bounds.height);
        app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
            .unwrap();
        assert_ne!(app.state.workspace, initial);
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Brushes,
            viewport,
            target: DockTarget::Tab { group, index: None },
        })
        .unwrap();
        let before = app.state.workspace.clone();
        app.dispatch(UiAction::DoubleClickPanelHandle { group, viewport })
            .unwrap();
        assert_eq!(
            app.state.workspace, before,
            "Multi-tab groups do not hide their header"
        );
    }

    #[test]
    fn zen_hidden_docks_only_allow_floating_tab_targets() {
        let viewport = [1200.0, 900.0];
        let mut app = session(Platform::Gtk);
        let panel = Panel::Toolbar;
        let item = DockItem::Panel { panel };
        app.dispatch(UiAction::MovePanel {
            panel,
            viewport,
            target: DockTarget::Float {
                position: [600.0, 400.0],
            },
        })
        .unwrap();
        invoke(&mut app, CommandId::ZenMode);
        assert!(
            chrome(
                &mut app,
                ChromeEvent::Motion,
                ChromeFacts::default()
            )
            .chrome_hidden
        );
        let drag = |app: &mut UiSession<_>, phase, position| {
            drag(app, item, phase, position, viewport);
            chrome(app, ChromeEvent::Refresh, ChromeFacts::default())
        };
        for point in [
            [600.0, 899.0],
            [600.0, crate::HEADER_HEIGHT + 50.0],
            [100.0, 450.0],
            [1100.0, 450.0],
        ] {
            assert!(drag(&mut app, ContactPhase::Down, [600.0, 450.0]).chrome_hidden);
            assert!(drag(&mut app, ContactPhase::Move, point).chrome_hidden);
            assert!(
                app.drop_hint(viewport, point, &[], item, None).is_none(),
                "{point:?}"
            );
            assert!(drag(&mut app, ContactPhase::Up, point).chrome_hidden);
            assert_eq!(app.state.workspace.layout.floating.len(), 1);
        }
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Sizes,
            viewport,
            target: DockTarget::Float {
                position: [950.0, 750.0],
            },
        })
        .unwrap();
        let target = app
            .state
            .workspace
            .layout
            .panel_group(Panel::Sizes)
            .unwrap();
        let floating = app
            .state
            .workspace
            .layout
            .floating
            .iter_mut()
            .find(|f| f.root.id() == target)
            .unwrap();
        floating.position = [850.0, 730.0];
        floating.width = 200.0;
        floating.height = Some(100.0);
        assert!(drag(&mut app, ContactPhase::Down, [600.0, 450.0]).chrome_hidden);
        // Including near the bottom edge: a closer hidden screen edge must
        // not steal the float's merge target. Floats never split side by side.
        for point in [
            [851.0, 780.0],
            [1049.0, 780.0],
            [950.0, 829.0],
            [950.0, 880.0],
        ] {
            assert!(drag(&mut app, ContactPhase::Move, point).chrome_hidden);
            assert_eq!(
                app.drop_hint(viewport, point, &[], item, None)
                    .unwrap()
                    .target,
                DockTarget::Tab {
                    group: target,
                    index: if point[1] < 830. { Some(0) } else { None }
                }
            );
        }
        assert!(drag(&mut app, ContactPhase::Up, [950.0, 880.0]).chrome_hidden);
        assert_eq!(app.state.workspace.layout.panel_group(panel), Some(target));
        assert_eq!(app.state.workspace.layout.floating.len(), 1);
        invoke(&mut app, CommandId::UndoWorkspace);
        assert_eq!(app.state.workspace.layout.floating.len(), 2);
        invoke(&mut app, CommandId::RedoWorkspace);
        assert_eq!(app.state.workspace.layout.panel_group(panel), Some(target));
    }

    #[test]
    fn zen_floating_drag_stays_hidden_at_edges() {
        let viewport = [1200.0, 900.0];
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Sizes,
            viewport,
            target: DockTarget::Float {
                position: [640.0, 250.0],
            },
        })
        .unwrap();
        invoke(&mut app, CommandId::ZenMode);
        let facts = ChromeFacts::default();
        let center = [650.0, 440.0];
        assert!(
            chrome(&mut app, ChromeEvent::Motion, facts).chrome_hidden
        );
        let drag = |app: &mut UiSession<_>, phase, position| {
            drag(app, DockItem::Panel { panel: Panel::Sizes }, phase, position, viewport);
            chrome(app, ChromeEvent::Refresh, facts)
        };
        let start = find_group(&app, viewport, |g| g.floating).bounds;
        let grip = [start.x + 110.0, start.y + 12.0];
        assert!(drag(&mut app, ContactPhase::Down, grip).chrome_hidden);
        assert!(drag(&mut app, ContactPhase::Move, center).chrome_hidden);
        assert!(drag(&mut app, ContactPhase::Up, center).chrome_hidden);
        assert!(!app.interaction.keep_chrome_until_contact);
        let hidden_panel = find_group(&app, viewport, |g| g.active == Panel::Brushes);
        assert!(
            app.drop_hint(
                viewport,
                [
                    hidden_panel.bounds.x + hidden_panel.bounds.width + 20.0,
                    450.0
                ],
                &[],
                DockItem::Panel {
                    panel: Panel::Sizes
                },
                None
            )
            .is_none()
        );
        for edge in [[40., 450.], [1160., 450.], [600., 6.], [600., 898.]] {
            assert!(drag(&mut app, ContactPhase::Down, center).chrome_hidden);
            assert!(drag(&mut app, ContactPhase::Move, edge).chrome_hidden);
            assert!(app.drop_hint(viewport, edge, &[], DockItem::Panel { panel: Panel::Sizes }, None).is_none());
            assert!(drag(&mut app, ContactPhase::Move, center).chrome_hidden);
            assert!(drag(&mut app, ContactPhase::Up, center).chrome_hidden);
            assert!(!app.interaction.keep_chrome_until_contact);
            assert!(find_group(&app, viewport, |g| g.active == Panel::Sizes).floating);
        }
    }

    #[test]
    fn malformed_workspace_restore_is_atomic() {
        let mut app = session(Platform::Gtk);
        let valid = serde_json::to_value(&app.state.workspace).unwrap();
        let mut invalid = Vec::new();
        let mut value = valid.clone();
        value["layout"]["next_id"] = 1.into();
        invalid.push(value);
        let mut value = valid.clone();
        value["layout"]["bands"][0]["extent"] = (-1).into();
        invalid.push(value);
        let mut value = valid.clone();
        value["layout"]["bands"][0]["root"]["fraction"] = 1.into();
        invalid.push(value);
        let mut value = valid.clone();
        value["layout"]["bands"][0]["root"]["first"]["active"] = "layers".into();
        invalid.push(value);
        let mut value = valid.clone();
        value["layout"]["bands"][0]["root"]["second"]["panels"] = serde_json::json!(["brushes"]);
        invalid.push(value);
        let mut value = valid.clone();
        value["layout"]["bands"][1]["id"] = 3.into();
        invalid.push(value);
        let mut value = valid.clone();
        // Missing placement is now valid (hidden); missing registry data is not.
        value["layout"]["panels"].as_array_mut().unwrap().remove(1);
        invalid.push(value);
        for value in invalid {
            let before = serde_json::to_value(&app.state).unwrap();
            assert!(
                app.dispatch(UiAction::RestoreWorkspace {
                    workspace: Box::new(serde_json::from_value(value).unwrap())
                })
                .is_err()
            );
            assert_eq!(serde_json::to_value(&app.state).unwrap(), before);
        }
        let mut nan = app.state.workspace.clone();
        nan.layout.bands[0].extent = f32::NAN;
        assert!(
            app.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(nan)
            })
            .is_err()
        );
        assert_eq!(serde_json::to_value(&app.state.workspace).unwrap(), valid);
    }

    #[test]
    fn choice_and_toggle_effect_properties_set_reset_and_undo() {
        use layer_core::EffectValue;
        let mut s = session(Platform::Gtk);
        for (effect, key, value) in [
            (None, "blend", EffectValue::Choice(2)),
            (Some("black_white"), "tint", EffectValue::Toggle(true)),
        ] {
            if let Some(effect) = effect {
                s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: effect.into() } }).unwrap();
            }
            let layer = s.state.layer_properties.layer.unwrap();
            let control = |s: &UiSession<Recorder>| {
                s.state.layer_properties.controls.iter().find(|c| c.key == key).unwrap().clone()
            };
            let (before, default) = (control(&s).value, control(&s).default);
            assert_ne!(before, value);
            s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: key.into(), value: value.clone() } })
                .unwrap();
            assert_eq!(control(&s).value, value);
            invoke(&mut s, CommandId::Undo);
            assert_eq!(control(&s).value, before);
            invoke(&mut s, CommandId::Redo);
            assert_eq!(control(&s).value, value);
            s.dispatch(UiAction::Effect { action: EffectAction::Reset { layer, key: key.into() } }).unwrap();
            assert_eq!(control(&s).value, default);
        }
    }

    #[test]
    fn effect_gestures_preview_commit_once_and_cancel_without_losing_redo() {
        use layer_core::{EffectValue, GradientStop, color::{RgbColor, RgbSpace}};
        fn color([r, g, b, a]: [f32; 4]) -> RgbColor {
            // Preserve deliberately invalid samples for the dispatch rejection
            // case below; valid upstream fixtures described linear sRGB.
            let [r, g, b] = [r, g, b].map(|v| RgbSpace::Srgb.encode(v as f64) as f32);
            RgbColor { linear_rgb: None, space: RgbSpace::Srgb, rgba: [r, g, b, a] }
        }
        for effect in [
            "curves",
            "gradient_map",
            "brightness_contrast",
            "split_tone",
            "paint",
            "paper",
        ] {
            let mut app = session(Platform::Gtk);
            if effect == "paper" {
                let id = 2;
                app.dispatch(UiAction::SelectLayer { id }).unwrap();
            } else if effect != "paint" {
                app.dispatch(UiAction::Effect {
                    action: EffectAction::Insert {
                        effect: effect.into(),
                    },
                })
                .unwrap();
            }
            let controls = &app.state.layer_properties.controls;
            let index = controls
                .iter()
                .position(|c| {
                    matches!(
                        &c.value,
                        EffectValue::Curve(_)
                            | EffectValue::Gradient(_)
                            | EffectValue::Number(_)
                            | EffectValue::Color(_)
                    )
                })
                .unwrap();
            let key = controls[index].key.clone();
            let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
            let initial = if effect == "curves" {
                EffectValue::Curve(vec![[0., 0.], [0.5, 0.75], [1., 1.]])
            } else if matches!(effect, "split_tone" | "paper") {
                EffectValue::Color(color([0.5, 0.25, 0.75, 1.]))
            } else if effect != "gradient_map" {
                EffectValue::Number(0.5)
            } else {
                EffectValue::Gradient(layer_core::GradientDefinition::new(vec![
                    GradientStop {
                        position: 0.,
                        color: color([0., 0., 0., 1.]),
                    },
                    GradientStop {
                        position: 0.5,
                        color: color([0.5, 0.5, 0.5, 1.]),
                    },
                    GradientStop {
                        position: 1.,
                        color: color([1., 1., 1., 1.]),
                    },
                ]))
            };
            app.dispatch(UiAction::Effect {
                action: EffectAction::Set {
                    layer,
                    key: key.clone(),
                    value: initial.clone(),
                },
            })
            .unwrap();
            let gesture = |phase, position, gradient_epoch| UiAction::Effect {
                action: EffectAction::Gesture {
                    phase,
                    action: Box::new(if effect == "curves" {
                        EffectAction::CurvePoint {
                            layer,
                            key: key.clone(),
                            index: Some(1),
                            point: [position, 0.75],
                            remove: false,
                        }
                    } else if effect == "gradient_map" {
                        EffectAction::Gradient {target:crate::GradientDestination::Effect {layer,key:key.clone(),epoch:gradient_epoch},edit:crate::GradientEdit::Stop {
                            index: Some(1),
                            position,
                            color: None,
                            remove: false,
                        }}
                    } else {
                        EffectAction::Set {
                            layer,
                            key: key.clone(),
                            value: if matches!(effect, "split_tone" | "paper") {
                                EffectValue::Color(color([position, 0.25, 0.75, 1.]))
                            } else {
                                EffectValue::Number(position)
                            },
                        }
                    }),
                },
            };
            let checkpoint = app.engine.checkpoint();
            app.dispatch(gesture(ContactPhase::Down, 0.5, app.state.layer_properties.epoch)).unwrap();
            for i in 1..=20 {
                app.dispatch(gesture(ContactPhase::Move, 0.5 + i as f32 * 0.01, app.state.layer_properties.epoch))
                    .unwrap();
            }
            assert_eq!(
                app.engine.checkpoint(),
                checkpoint,
                "Preview must not consume history"
            );
            let preview = app.state.layer_properties.controls[index].value.clone();
            assert_ne!(preview, initial);
            assert!(
                app.require_document_snapshot_idle().is_err(),
                "A save must wait for the gesture to finish"
            );
            assert!(
                app.dispatch(UiAction::SelectLayer { id: 1 }).is_err(),
                "Another document operation must not overwrite the preview"
            );
            app.dispatch(gesture(ContactPhase::Up, 0.7, app.state.layer_properties.epoch)).unwrap();
            app.require_document_snapshot_idle().unwrap();
            assert_ne!(app.engine.checkpoint(), checkpoint);
            invoke(&mut app, CommandId::Undo);
            assert_eq!(
                app.state.layer_properties.controls[index].value, initial,
                "One Undo restores the whole drag"
            );
            invoke(&mut app, CommandId::Redo);
            assert_eq!(app.state.layer_properties.controls[index].value, preview);
            invoke(&mut app, CommandId::Undo);
            for end in [
                "cancel",
                "blur",
                "escape",
                "readonly",
                "invalid",
                "unchanged",
            ] {
                app.dispatch(gesture(ContactPhase::Down, 0.5, app.state.layer_properties.epoch)).unwrap();
                if end != "unchanged" {
                    app.dispatch(gesture(ContactPhase::Move, 0.65, app.state.layer_properties.epoch)).unwrap();
                }
                match end {
                    "cancel" => {
                        app.dispatch(gesture(ContactPhase::Cancel, 0.65, app.state.layer_properties.epoch)).unwrap();
                    }
                    "blur" => {
                        app.input(UiInput::Blur).unwrap();
                    }
                    "escape" => {
                        app.input(UiInput::Key {
                            latin: None,
                            key: "escape".into(),
                            pressed: true,
                            repeat: false,
                            modifiers: Default::default(),
                            editing: false,
                            divider: None,
                        })
                        .unwrap();
                    }
                    "readonly" => {
                        app.set_workspace_read_only(true);
                        app.dispatch(gesture(ContactPhase::Up, 0.65, app.state.layer_properties.epoch)).unwrap();
                        assert!(app.dispatch(gesture(ContactPhase::Down, 0.5, app.state.layer_properties.epoch)).is_err());
                        app.set_workspace_read_only(false);
                    }
                    "invalid" => {
                        assert!(app.dispatch(gesture(ContactPhase::Move, f32::NAN, app.state.layer_properties.epoch)).is_err());
                    }
                    _ => {
                        app.dispatch(gesture(ContactPhase::Up, 0.5, app.state.layer_properties.epoch)).unwrap();
                    }
                }
                app.dispatch(gesture(ContactPhase::Up, 0.8, app.state.layer_properties.epoch)).unwrap();
                assert_eq!(app.state.layer_properties.controls[index].value, initial);
                assert_eq!(app.engine.checkpoint(), checkpoint);
                app.require_document_snapshot_idle().unwrap();
                assert!(
                    app.engine.can_redo(),
                    "Cancelled and empty drags preserve the earlier Redo"
                );
            }
            invoke(&mut app, CommandId::Redo);
            assert_eq!(app.state.layer_properties.controls[index].value, preview);
            app.dispatch(gesture(ContactPhase::Down, 0.7, app.state.layer_properties.epoch)).unwrap();
            app.dispatch(gesture(ContactPhase::Move, 0.6, app.state.layer_properties.epoch)).unwrap();
            app.suspend_renderer().unwrap();
            app.dispatch(gesture(ContactPhase::Cancel, 0.6, app.state.layer_properties.epoch)).unwrap();
            assert_eq!(app.state.layer_properties.controls[index].value, preview);
            app.require_document_snapshot_idle().unwrap();
        }
    }

    #[test]
    fn effect_creation_properties_and_navigation_are_shared() {
        use layer_core::EffectValue;
        let mut app = session(Platform::Gtk);
        let base = app.engine.document().working.occurrence.unwrap();
        let send = |app: &mut UiSession<Recorder>, action| {
            app.dispatch(UiAction::Effect { action }).unwrap()
        };
        send(
            &mut app,
            EffectAction::Insert {
                effect: "curves".into(),
            },
        );
        let id = app.engine.document().working.occurrence.unwrap();
        assert_eq!(app.engine.document().scene().order()[0], id);
        assert_eq!(app.engine.document().scene().order()[1], base);
        assert_eq!(
            app.state.workspace.layout.active_panel(Panel::Properties),
            Some(Panel::Properties)
        );
        send(
            &mut app,
            EffectAction::CurvePoint {
                layer: occurrence_token(id),
                key: "rgb".into(),
                index: None,
                point: [0.4, 0.7],
                remove: false,
            },
        );
        assert_eq!(
            app.state.layer_properties.controls[0].value,
            EffectValue::Curve(vec![[0., 0.], [0.4, 0.7], [1., 1.]])
        );
        send(
            &mut app,
            EffectAction::Reset {
                layer: occurrence_token(id),
                key: "rgb".into(),
            },
        );
        assert_eq!(
            app.state.layer_properties.controls[0].value,
            app.state.layer_properties.controls[0].default
        );
        app.layer_action(LayerAction::Clip {
            id: occurrence_token(id),
            value: true,
        })
        .unwrap();
        assert_eq!(app.engine.document().scene().effect_owner(id), Some(base));
        app.state
            .workspace
            .layout
            .move_panel(
                [1200., 900.],
                Panel::Properties,
                DockTarget::Float {
                    position: [450., 150.],
                },
            )
            .unwrap();
        let previous = app.state.workspace.layout.panel_group(Panel::Properties);
        send(
            &mut app,
            EffectAction::Insert {
                effect: "levels".into(),
            },
        );
        assert_eq!(
            app.state.workspace.layout.panel_group(Panel::Properties),
            previous,
            "visible Properties stays put"
        );
        app.state
            .workspace
            .layout
            .set_panel_visible(Panel::Properties, false)
            .unwrap();
        send(
            &mut app,
            EffectAction::Insert {
                effect: "brightness_contrast".into(),
            },
        );
        let panels = app.state.workspace.layout.group_panels(8).unwrap();
        let a = panels
            .iter()
            .position(|p| *p == Panel::Adjustments)
            .unwrap();
        assert_eq!(panels[a + 1], Panel::Properties);
        send(
            &mut app,
            EffectAction::Insert {
                effect: "color_balance".into(),
            },
        );
        let controls = &app.state.layer_properties.controls;
        assert_eq!(controls[0].page.as_deref(), Some("shadows"));
        assert_eq!(app.state.layer_properties.pages.iter().map(|page| page.label.as_str()).collect::<Vec<_>>(), ["Shadows", "Midtones", "Highlights"]);
        assert!(controls[3].page.is_none());
        assert_eq!(controls[0].label, "Cyan — Red");
        send(
            &mut app,
            EffectAction::Insert {
                effect: "gradient_map".into(),
            },
        );
        let layer = app.state.layer_properties.layer.unwrap();
        let gradient_epoch=app.state.layer_properties.epoch;
        send(
            &mut app,
            EffectAction::Gradient {target:crate::GradientDestination::Effect {layer,key:"gradient".into(),epoch:gradient_epoch},edit:crate::GradientEdit::Stop {
                index: None,
                position: 0.5,
                color: Some(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.7, 0.2, 0.1, 0.5]).unwrap()),
                remove: false,
            }},
        );
        let edited = app.state.layer_properties.controls[0].value.clone();
        assert!(
            matches!(&edited, EffectValue::Gradient(stops) if stops.stops.len()==3 && stops.stops[1].color.rgba[3]==0.5)
        );
        invoke(&mut app, CommandId::Undo);
        assert_eq!(
            app.state.layer_properties.controls[0].value,
            app.state.layer_properties.controls[0].default
        );
        invoke(&mut app, CommandId::Redo);
        assert_eq!(app.state.layer_properties.controls[0].value, edited);
    }
    #[test]
    fn shared_drop_preview_validates_the_exact_move() {
        let mut app = session(Platform::Gtk);
        let viewport = [1200.0, 900.0];
        let item = DockItem::Panel {
            panel: Panel::Toolbar,
        };
        let target = find_group(&app, viewport, |g| g.active == Panel::Layers).bounds;
        let hint = app
            .drop_hint(
                viewport,
                [
                    target.x + target.width * 0.5,
                    target.y + target.height * 0.5,
                ],
                &[],
                item,
                None,
            )
            .unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Tab {
                group: 8,
                index: Some(0)
            }
        );
        app.dispatch(item.move_action(hint.target, viewport))
            .unwrap();
        assert!(app.state.workspace.layout.validate().is_ok());
        assert!(
            app.drop_hint(viewport, [f32::NAN, 10.0], &[], item, None)
                .is_none()
        );
        assert!(
            app.drop_hint(viewport, [-1.0, 10.0], &[], item, None)
                .is_none()
        );
        assert!(
            app.drop_hint(
                viewport,
                [1000.0, 400.0],
                &[],
                DockItem::Group { group: u32::MAX },
                None
            )
            .is_none()
        );
    }
    #[test]
    fn wheel_pans_shift_pans_horizontally_and_control_zooms_without_rotation() {
        let mut s = session(Platform::Gtk);
        let before = s.state.camera.clone();
        s.scroll([500.0, 500.0], [0.0, 40.0], 2.0, false, false)
            .unwrap();
        assert_eq!(
            s.state.camera.translation,
            [before.translation[0], before.translation[1] - 80.0]
        );
        s.scroll([500.0, 500.0], [0.0, 40.0], 2.0, false, true)
            .unwrap();
        assert_eq!(
            s.state.camera.translation,
            [before.translation[0] - 80.0, before.translation[1] - 80.0]
        );
        assert_eq!(s.state.camera.zoom, before.zoom);
        s.scroll([500.0, 500.0], [0.0, -40.0], 2.0, true, false)
            .unwrap();
        assert!(s.state.camera.zoom > before.zoom);
        assert_eq!(s.state.camera.rotation, before.rotation);
    }
    #[test]
    fn wheel_navigates_during_mouse_pan_and_preserves_contact_lifecycle() {
        for platform in Platform::ALL {
            for end in [ContactPhase::Up, ContactPhase::Cancel] {
                let mut s = session(platform);
                let anchor = [430., 370.];
                let input = |phase, position| test_support::pointer_input(77, phase, PointerKind::Mouse, PointerButton::Pan, position, 0);
                assert!(s.input(input(ContactPhase::Down, anchor)).unwrap().handled);
                let before = s.state.camera.clone();
                assert!(s.scroll(anchor, [2.5, 7.5], 2., false, false).unwrap().canvas_wake);
                assert_eq!(s.state.camera.translation, [before.translation[0] - 5., before.translation[1] - 15.]);
                s.scroll(anchor, [2.5, 7.5], 2., false, true).unwrap();
                assert_eq!(s.state.camera.translation, [before.translation[0] - 25., before.translation[1] - 15.]);
                let before = s.state.camera.clone();
                s.scroll(anchor, [20., -40.], 2., true, true).unwrap();
                let after = &s.state.camera;
                assert!(after.zoom > before.zoom);
                for (axis,&coordinate) in anchor.iter().enumerate() {
                    let old = (coordinate - before.translation[axis]) / before.zoom;
                    let new = (coordinate - after.translation[axis]) / after.zoom;
                    assert!((old - new).abs() < 0.001, "{platform:?}: wheel zoom retains its anchor");
                }
                assert_eq!(after.rotation, before.rotation);
                s.scroll(anchor, [0., 40.], 2., true, false).unwrap();
                assert!((s.state.camera.zoom - before.zoom).abs() < 0.00001);
                let before = s.state.camera.translation;
                s.input(input(ContactPhase::Move, [anchor[0] + 8., anchor[1] + 6.])).unwrap();
                assert_eq!(s.state.camera.translation, [before[0] + 8., before[1] + 6.]);
                s.input(input(end, [anchor[0] + 8., anchor[1] + 6.])).unwrap();
                assert!(s.interaction.pointer.is_none());
                let before = s.state.camera.clone();
                s.input(input(ContactPhase::Move, [0., 0.])).unwrap();
                assert_eq!(s.state.camera, before);
                s.input(input(ContactPhase::Down, anchor)).unwrap();
                s.input(UiInput::Blur).unwrap();
                assert!(s.interaction.pointer.is_none());
                assert!(s.scroll(anchor, [0., -40.], 2., true, false).unwrap().canvas_wake);
                assert!(!s.engine.has_active_stroke());
            }
        }
    }
    #[test]
    fn wheel_preserves_paint_touch_and_held_input_contacts() {
        for (kind, button) in [(PointerKind::Mouse, PointerButton::Primary), (PointerKind::Pen, PointerButton::Primary), (PointerKind::Touch, PointerButton::Primary)] {
            let mut s = session(Platform::Gtk);
            s.input(test_support::pointer_input(1, ContactPhase::Down, kind, button, [400., 400.], 0)).unwrap();
            let before = s.state.camera.clone();
            for zoom in [false, true] {
                assert!(!s.scroll([400., 400.], [0., -40.], 1., zoom, false).unwrap().canvas_wake);
                assert_eq!(s.state.camera, before);
            }
        }
        let mut s = session(Platform::Web);
        s.renderer_mut().painting_unready = true;
        s.pen(event(&s, 1, PenPhase::Down, 1.0));
        let before = s.state.camera.clone();
        assert!(!s.scroll([400., 400.], [0., -40.], 1., true, false).unwrap().canvas_wake);
        assert_eq!(s.state.camera, before);
        s.pen(event(&s, 2, PenPhase::Cancel, 1.0));
        assert!(!s.scroll([400., 400.], [0., -40.], 1., true, false).unwrap().canvas_wake);
        s.renderer_mut().painting_unready=false;
        for frame in 2..40 {s.frame(frame*10_000_000,frame*10_000_000).unwrap();}
        assert_eq!(s.engine.metrics().committed_strokes,1);
        assert!(s.scroll([400., 400.], [0., -40.], 1., true, false).unwrap().canvas_wake);
    }
    #[test]
    fn wheel_validates_units_and_handles_empty_locked_and_extreme_deltas() {
        let mut s = session(Platform::Web);
        let anchor = [430., 370.];
        let before = s.state.camera.clone();
        for (point, delta, dpi) in [(anchor, [f32::NAN, 0.], 1.), (anchor, [0., f32::INFINITY], 1.),
            ([f32::INFINITY, 0.], [0., 1.], 1.), (anchor, [0., 1.], 0.), (anchor, [0., 1.], -1.), (anchor, [0., 1.], f32::NAN)] {
            assert!(s.scroll(point, delta, dpi, false, false).is_err());
            assert_eq!(s.state.camera, before);
        }
        for (delta, zoom) in [([0., 0.], false), ([0., 0.], true), ([40., 0.], true)] {
            assert!(!s.scroll(anchor, delta, 2., zoom, false).unwrap().canvas_wake);
            assert_eq!(s.state.camera, before);
        }
        s.state.camera.zoom_locked = true;
        let before = s.state.camera.clone();
        assert!(!s.scroll(anchor, [0., -40.], 2., true, false).unwrap().canvas_wake);
        assert_eq!(s.state.camera, before);
        assert!(s.scroll(anchor, [0., 0.25], 2., false, false).unwrap().canvas_wake);
        assert_eq!(s.state.camera.translation[1], before.translation[1] - 0.5);
        s.state.camera.zoom_locked = false;
        for (delta, expected) in [(-f32::MAX, camera::MAX_ZOOM), (f32::MAX, camera::MIN_ZOOM)] {
            s.scroll(anchor, [0., delta], 2., true, false).unwrap();
            assert!((s.state.camera.zoom - expected).abs() < 0.00001);
            assert!(s.state.camera.translation.into_iter().all(f32::is_finite));
        }
    }
    #[test]
    fn camera_gestures_wait_for_paint_to_finish_without_reporting_an_error() {
        let mut s = session(Platform::Gtk);
        let before = s.state.camera.clone();
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        let change = s.gesture([500., 500.], [500., 500.], 1.25, 0.2).unwrap();
        assert!(!change.canvas_wake);
        assert_eq!(s.state.camera, before);
        s.pen(event(&s, 2, PenPhase::Up, 0.));
        s.frame(1, 1).unwrap();
        let change = s.gesture([500., 500.], [500., 500.], 1.25, 0.2).unwrap();
        assert!(change.canvas_wake);
        assert!((s.state.camera.zoom - before.zoom * 1.25).abs() < 0.0001);
        assert!((s.state.camera.rotation - before.rotation - 0.2).abs() < 0.0001);
        assert!(s.state.host_error.is_none());
    }
    #[test]
    fn initial_state_and_every_preset_are_valid() {
        let mut app = session(Platform::Gtk);
        assert_eq!(app.state.tabs.len(), 1);
        assert!(!app.command(CommandId::Undo).enabled);
        assert!(app.command(CommandId::DeleteLayer).enabled);
        for choice in brush_catalog() {
            let change = app
                .dispatch(UiAction::SelectBrush { id: choice.id })
                .unwrap();
            assert_ne!(change.regions & regions::BRUSH, 0);
            assert_eq!(app.state.brush.preset, choice.id);
        }
        let previous = app.state.brush.clone();
        for action in [
            UiAction::SelectBrush { id: 999 },
            UiAction::SetBrushSize { value: f32::NAN },
            UiAction::SetColor { rgba: [1.1; 4] },
            UiAction::SetBrushOpacity { value: -1.0 },
        ] {
            assert!(app.dispatch(action).is_err());
            assert_eq!(app.state.brush, previous);
        }
    }

    #[test]
    fn cursor_is_display_only_and_obeys_zoom_dpi_settings_and_pan() {
        let mut s = session(Platform::Gtk);
        s.set_viewport([500.0, 500.0], [1000, 1000]).unwrap();
        let before = s.state.revision;
        let document = s.engine.document().clone();
        s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.0)));
        let initial = s.canvas_cursor().unwrap();
        assert_eq!(initial.center, [112.5, 150.0]);
        assert!(!initial.segments.is_empty());
        assert_eq!(initial.segments, s.canvas_cursor().unwrap().segments);
        let mut native = CanvasCursor::default();
        assert!(s.update_canvas_cursor(&mut native));
        assert_eq!(native.segments, initial.segments);
        let capacity = native.segments.capacity();
        let pointer = native.segments.as_ptr();
        for _ in 0..100 {
            assert!(s.update_canvas_cursor(&mut native));
            assert_eq!(native.segments, initial.segments);
            assert_eq!(native.segments.capacity(), capacity);
            assert_eq!(native.segments.as_ptr(), pointer);
        }
        assert_eq!(s.state.revision, before);
        assert_eq!(s.engine.document(), &document);
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.backend().dabs, 0);
        s.set_viewport([500.0, 500.0], [500, 500]).unwrap();
        assert_eq!(
            s.canvas_cursor().unwrap().center,
            initial.center,
            "DPI changes preserve the logical pointer location"
        );
        key(&mut s, " ", true, false, false);
        assert!(s.canvas_cursor().is_none());
        assert!(!s.update_canvas_cursor(&mut native));
        assert!(native.segments.is_empty());
        key(&mut s, " ", false, false, false);
        assert!(s.canvas_cursor().is_some());
        invoke(&mut s, CommandId::Settings);
        assert!(s.canvas_cursor().is_none());
        let settings = Settings {
            cursor_shape: CursorShape::Cross,
            brush_outline: BrushOutline::Never,
            ..Settings::default()
        };
        s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        s.dispatch(UiAction::CloseSettings).unwrap();
        let cross = s.canvas_cursor().unwrap();
        assert_eq!(cross.segments.len(), 1);
        assert_eq!(cross.segments[0].marker, 4.0);
        s.cursor_input(None);
        assert!(s.canvas_cursor().is_none());
        let old: Settings = serde_json::from_str(r#"{"theme":null,"pan_speed":1.0}"#).unwrap();
        assert_eq!((old.cursor_shape, old.brush_outline), (CursorShape::Automatic, BrushOutline::HideWhilePainting));
    }

    #[test]
    fn cursor_visibility_follows_contact_before_rendering_and_after_cancel() {
        let mut s = session(Platform::Gtk);
        let mut view = CanvasCursor::default();
        s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.0)));
        s.state.settings.brush_outline = BrushOutline::HideWhilePainting;
        s.layer_interaction.tool = LayerCanvasTool::Select;
        pointer(
            &mut s,
            1,
            ContactPhase::Down,
            [225.0, 300.0],
            PointerButton::Primary,
        );
        assert!(s.update_canvas_cursor(&mut view));
        assert_eq!(view.mode, CursorShape::Cross);
        s.input(UiInput::Blur).unwrap();
        assert!(!s.update_canvas_cursor(&mut view));
        assert!(view.segments.is_empty());
        s.layer_interaction.tool = LayerCanvasTool::Paint;
        s.cursor_input(Some(event(&s, 2, PenPhase::Hover, 0.0)));
        assert!(s.update_canvas_cursor(&mut view));
    }

    #[test]
    fn cursor_marker_and_brush_outline_follow_input_tool_and_contact() {
        use CursorShape as Shape;
        let inputs = [
            ("mouse", Platform::Gtk, DeviceClass::Desktop, ToolKind::Mouse, SampleFlags::PRIMARY, PointerKind::Mouse, false),
            ("GTK pen", Platform::Gtk, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, true),
            ("GTK screenless pen", Platform::Gtk, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::INDIRECT_POINTER, PointerKind::Pen, false),
            ("Windows pen", Platform::Windows, DeviceClass::Desktop, ToolKind::Unknown, SampleFlags::NONE, PointerKind::Pen, true),
            ("Windows mouse", Platform::Windows, DeviceClass::Desktop, ToolKind::Mouse, SampleFlags::PRIMARY, PointerKind::Mouse, false),
            ("Windows display pen", Platform::Windows, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::NONE, PointerKind::Pen, true),
            ("Windows external pen", Platform::Windows, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::INDIRECT_POINTER, PointerKind::Pen, false),
            ("Mac pen", Platform::Mac, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, false),
            ("Web desktop pen", Platform::Web, DeviceClass::Desktop, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, false),
            ("Web tablet pen", Platform::Web, DeviceClass::Tablet, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, true),
            ("Android pen", Platform::Android, DeviceClass::Tablet, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, true),
            ("iPad pen", Platform::Ios, DeviceClass::Tablet, ToolKind::Pen, SampleFlags::PRIMARY, PointerKind::Pen, true),
        ];
        let tools = [
            ("Pen", CommandId::Pen, ColorSlot::Foreground, false, true, false),
            ("Eraser", CommandId::Eraser, ColorSlot::Foreground, false, true, true),
            ("transparent color", CommandId::Pen, ColorSlot::Transparent, false, true, true),
            ("eraser end", CommandId::Pen, ColorSlot::Foreground, true, true, true),
            ("Blend", CommandId::Blend, ColorSlot::Foreground, false, true, true),
            ("Liquify", CommandId::Liquify, ColorSlot::Foreground, false, true, true),
            ("Clone", CommandId::Clone, ColorSlot::Foreground, false, true, true),
            ("Heal", CommandId::Heal, ColorSlot::Foreground, false, true, true),
            ("Spot Heal", CommandId::SpotHeal, ColorSlot::Foreground, false, true, true),
            ("Rectangle selection", CommandId::Pen, ColorSlot::Foreground, false, false, false),
        ];
        for (input, platform, device, kind, flags, pointer_kind, screen) in inputs {
            let mut s = session(platform);
            s.set_device_class(device);
            let mut view = CanvasCursor::default();
            for (tool, command, slot, eraser_end, painting, keeps_outline) in tools {
                if eraser_end && !kind.is_pen() { continue; }
                invoke(&mut s, command);
                s.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
                if !painting {
                    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: SelectionTool::Rectangle.canvas_tool(RegionSource::Visible) } }).unwrap();
                }
                let kind = if eraser_end { ToolKind::Eraser } else { kind };
                for end in [ContactPhase::Up, ContactPhase::Cancel] {
                    s.cursor_input(Some(PenEvent { tool: kind, flags, ..event(&s, 1, PenPhase::Hover, 0.0) }));
                    for phase in [None, Some(ContactPhase::Down), Some(ContactPhase::Move), Some(end)] {
                        if let Some(phase) = phase {
                            s.input(pointer_input(1, phase, pointer_kind, PointerButton::Primary, [225.0, 300.0], 0)).unwrap();
                        }
                        let contact = phase.is_some_and(|phase| phase != end);
                        for shape in CursorShape::CHOICES {
                            for outline in BrushOutline::CHOICES {
                                s.state.settings.cursor_shape = shape;
                                s.state.settings.brush_outline = outline;
                                let resolved = match shape {
                                    Shape::Automatic if screen => Shape::None,
                                    Shape::Automatic => Shape::Tool,
                                    shape => shape,
                                };
                                let drawn = painting && match outline {
                                    BrushOutline::Always => true,
                                    BrushOutline::HideWhilePainting => !contact || keeps_outline,
                                    BrushOutline::Never => false,
                                };
                                let marker = match resolved {
                                    Shape::Tool if !painting => Shape::Tool,
                                    _ if !painting => Shape::Cross,
                                    Shape::None if !drawn && !screen => Shape::Sight,
                                    marker => marker,
                                };
                                let context = format!("{input} {tool} {phase:?} {shape:?} {outline:?}");
                                assert!(s.update_canvas_cursor(&mut view), "{context}");
                                assert_eq!(s.canvas_system_cursor(), crate::CanvasSystemCursor::Hidden, "{context}");
                                assert_eq!(view.mode, marker, "{context}");
                                assert_eq!(view.segments.iter().any(|segment| segment.marker == 0.0), drawn, "{context}");
                                assert_eq!(view.segments.iter().any(|segment| segment.marker != 0.0), marker != Shape::None, "{context}");
                            }
                        }
                    }
                }
            }
            s.frame(2, 2).unwrap();
            assert_eq!(s.engine.backend().dabs, 0, "{input}: cursor updates never deposit ink");
            s.input(UiInput::Blur).unwrap();
            s.cursor_input(None);
            assert!(s.canvas_cursor().is_none());
        }
    }

    #[test]
    fn canvas_system_cursor_follows_only_navigation_and_the_fill_threshold_drag() {
        use crate::{CanvasSystemCursor as C, NavigationMode as N};
        for (navigation, fill, expected) in [(None, false, C::Hidden), (None, true, C::EwResize), (Some(N::Pan), false, C::Grab),
            (Some(N::Pan), true, C::Grab), (Some(N::Zoom), false, C::ZoomIn), (Some(N::ZoomOut), false, C::ZoomOut),
            (Some(N::Rotate), true, C::Crosshair)] {
            assert_eq!(C::new(navigation, fill), expected, "{navigation:?} {fill}");
        }
        let mut s = session(Platform::Gtk);
        for (command, expected) in [(CommandId::Hand, C::Grab), (CommandId::Zoom, C::ZoomIn), (CommandId::RotateView, C::Crosshair),
            (CommandId::Pen, C::Hidden), (CommandId::Eraser, C::Hidden)] {
            invoke(&mut s, command);
            assert_eq!(s.canvas_system_cursor(), expected, "{command:?}");
        }
        for (kind, flags) in [(ToolKind::Mouse, SampleFlags::PRIMARY), (ToolKind::Pen, SampleFlags::PRIMARY),
            (ToolKind::Pen, SampleFlags::INDIRECT_POINTER), (ToolKind::Eraser, SampleFlags::PRIMARY)] {
            s.cursor_input(Some(PenEvent { tool: kind, flags, ..event(&s, 1, PenPhase::Hover, 0.0) }));
            for outline in BrushOutline::CHOICES {
                s.state.settings.brush_outline = outline;
                s.state.settings.cursor_shape = CursorShape::None;
                assert_eq!(s.canvas_system_cursor(), C::Hidden, "{kind:?} {flags:?} {outline:?}");
            }
        }
        s.cursor_input(None);
        assert_eq!(s.canvas_system_cursor(), C::Hidden, "proximity out keeps the canvas cursor");
    }

    #[test]
    fn automatic_cursor_and_sight_fallback_match_the_pointer() {
        let mut s = session(Platform::Gtk);
        let hover = |s: &mut UiSession<Recorder>, tool, flags| {
            s.cursor_input(Some(PenEvent { tool, flags, ..event(s, 1, PenPhase::Hover, 0.0) }));
            s.canvas_cursor().unwrap()
        };
        assert_eq!(hover(&mut s, ToolKind::Mouse, SampleFlags::PRIMARY).mode, CursorShape::Tool);
        assert_eq!(hover(&mut s, ToolKind::Pen, SampleFlags::PRIMARY).mode, CursorShape::None);
        assert_eq!(hover(&mut s, ToolKind::Pen, SampleFlags::INDIRECT_POINTER).mode, CursorShape::Tool);
        s.state.settings.cursor_shape = CursorShape::None;
        let outlined = hover(&mut s, ToolKind::Mouse, SampleFlags::PRIMARY);
        assert_eq!(outlined.mode, CursorShape::None);
        assert!(!outlined.segments.is_empty() && outlined.segments.iter().all(|segment| segment.marker == 0.0));
        s.state.settings.brush_outline = BrushOutline::Never;
        let sight = hover(&mut s, ToolKind::Mouse, SampleFlags::PRIMARY);
        assert_eq!((sight.mode, sight.segments.len()), (CursorShape::Sight, 1));
        let pen = hover(&mut s, ToolKind::Pen, SampleFlags::PRIMARY);
        assert_eq!((pen.mode, pen.segments.len()), (CursorShape::None, 0));
        for platform in [Platform::Mac, Platform::Web] {
            let mut s = session(platform);
            s.state.settings.brush_outline = BrushOutline::Never;
            assert_eq!(hover(&mut s, ToolKind::Pen, SampleFlags::PRIMARY).mode, CursorShape::Tool, "{platform:?}");
            s.set_device_class(DeviceClass::Tablet);
            assert_eq!(hover(&mut s, ToolKind::Pen, SampleFlags::PRIMARY).mode, CursorShape::None, "{platform:?}");
        }
    }

    #[test]
    fn tool_cursors_follow_medium_selection_shape_and_eraser_changes() {
        use sha2::{Digest, Sha256};
        for (name, hash) in layer_render::TOOL_CURSOR_ICONS {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../apps/layer-web/icons/layer-{name}-symbolic.svg"));
            assert_eq!(format!("{:x}", Sha256::digest(std::fs::read(path).unwrap())), *hash,
                "Regenerate the tool cursor bank after changing {name}");
        }
        for platform in Platform::ALL {
            let mut s = session(platform);
            let shape = |s: &mut UiSession<Recorder>, cursor_shape, brush_outline| {
                s.state.settings.cursor_shape = cursor_shape;
                s.state.settings.brush_outline = brush_outline;
                s.canvas_cursor().unwrap()
            };
            s.state.settings.cursor_shape = CursorShape::Tool;
            s.state.settings.brush_outline = BrushOutline::Never;
            for group in ToolGroup::ALL {
                invoke(&mut s, group.tool().command());
                s.dispatch(UiAction::SelectToolGroup { group }).unwrap();
                s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
                let cursor = s.canvas_cursor().unwrap();
                assert_eq!(cursor.segments.len(), 1);
                assert_eq!(cursor.segments[0].marker, layer_render::tool_cursor_marker(tools::icon(s.state.brush.preset)).unwrap());
                let outline = shape(&mut s, CursorShape::None, BrushOutline::Always).segments;
                let combined = shape(&mut s, CursorShape::Tool, BrushOutline::Always);
                assert_eq!(&combined.segments[..combined.segments.len() - 1], outline);
                assert_eq!(&combined.segments[combined.segments.len() - 1..], cursor.segments);
                shape(&mut s, CursorShape::Tool, BrushOutline::Never);
            }
            invoke(&mut s, CommandId::Eraser);
            for kind in SelectionTool::ALL {
                s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: kind.canvas_tool(RegionSource::Visible) } }).unwrap();
                s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
                let cursor = s.canvas_cursor().unwrap();
                assert_eq!(cursor.segments[0].marker, layer_render::tool_cursor_marker(kind.command().icon().unwrap()).unwrap());
                let combined = shape(&mut s, CursorShape::Tool, BrushOutline::Always);
                assert_eq!(combined.segments.iter().any(|segment| segment.marker == 0.), kind == SelectionTool::Brush);
                shape(&mut s, CursorShape::Tool, BrushOutline::Never);
            }
            for shape in [FigureShape::Line, FigureShape::Rectangle, FigureShape::Ellipse, FigureShape::Path] {
                s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint: FigurePaint::Outline } } }).unwrap();
                let icon = ToolVariant::Figure { shape }.icon();
                assert_eq!(s.canvas_cursor().unwrap().segments[0].marker, layer_render::tool_cursor_marker(icon).unwrap());
            }
            for command in [CommandId::Move, CommandId::Fill, CommandId::LassoFill, CommandId::Gradient] {
                invoke(&mut s, command);
                let cursor = s.canvas_cursor().unwrap_or_else(|| panic!("{command:?} needs a tool cursor"));
                assert_eq!(cursor.segments.len(), 1, "{command:?}");
                let marker = layer_render::tool_cursor_marker(command.icon().unwrap()).unwrap();
                assert_eq!(cursor.segments[0].marker, marker, "{command:?}");
            }
            invoke(&mut s, CommandId::Pen);
            let restored_icon = s.canvas_cursor().unwrap().segments[0].marker;
            s.cursor_input(Some(PenEvent { tool: ToolKind::Eraser, ..event(&s, 2, PenPhase::Hover, 0.) }));
            assert_eq!(s.canvas_cursor().unwrap().segments[0].marker, layer_render::tool_cursor_marker("eraser").unwrap());
            s.cursor_input(Some(event(&s, 3, PenPhase::Hover, 0.)));
            assert_eq!(s.canvas_cursor().unwrap().segments[0].marker, restored_icon);
            s.frame(4, 4).unwrap();
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn cursor_markers_keep_their_size_and_outline_at_fractional_dpi() {
        let mut s = session(Platform::Gtk);
        for pixels in [500, 750, 1000, 1500] {
            s.set_viewport([500.0, 500.0], [pixels, pixels]).unwrap();
            s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.0)));
            let scale = pixels as f32 / 500.0;
            s.state.settings.cursor_shape = CursorShape::None;
            s.state.settings.brush_outline = BrushOutline::Always;
            let outline = s.canvas_cursor().unwrap().segments;
            for (shape, brush_outline) in CursorShape::CHOICES.into_iter().flat_map(|shape| BrushOutline::CHOICES.map(|outline| (shape, outline))) {
                s.state.settings.cursor_shape = shape;
                s.state.settings.brush_outline = brush_outline;
                let cursor = s.canvas_cursor().unwrap();
                let markers: Vec<_> = cursor.segments.iter().filter(|s| s.marker != 0.0).collect();
                match shape {
                    CursorShape::SinglePixelDot => {
                        assert_eq!(markers.len(), 1);
                        for axis in 0..2 {
                            let start = markers[0].from[axis] * scale;
                            let end = markers[0].to[axis] * scale;
                            assert!((start - start.round()).abs() < 0.001);
                            assert!((end - start - 1.0).abs() < 0.001);
                        }
                    }
                    CursorShape::Triangle => {
                        assert_eq!(markers.len(), 1);
                        assert_eq!(markers[0].from, cursor.center);
                        assert_eq!(markers[0].marker, 3.0);
                    }
                    CursorShape::Sight => {
                        assert_eq!(markers.len(), 1);
                        assert_eq!(markers[0].marker, 5.0);
                        assert_eq!(markers[0].to[0] - markers[0].from[0], 14.0);
                    }
                    CursorShape::Cross => {
                        assert_eq!(markers.len(), 1);
                        assert_eq!(markers[0].marker, 4.0);
                        assert_eq!(markers[0].to[0] - markers[0].from[0], 10.0);
                    }
                    CursorShape::Dot => {
                        assert_eq!(markers.len(), 1);
                        assert_eq!(markers[0].marker, 4.0);
                        assert_eq!(markers[0].to[0] - markers[0].from[0], 3.0);
                    }
                    CursorShape::Tool => {
                        assert_eq!(markers.len(), 1);
                        assert_eq!(markers[0].marker, layer_render::tool_cursor_marker("pen").unwrap());
                        for axis in 0..2 {
                            assert!((markers[0].from[axis] + 2. + layer_render::TOOL_CURSOR_HOTSPOTS[0][axis] - cursor.center[axis]).abs() < 0.001);
                            assert!((markers[0].to[axis] - markers[0].from[axis] - 20.).abs() < 0.001);
                        }
                    }
                    CursorShape::Automatic | CursorShape::None => assert!(markers.is_empty()),
                }
                let actual: Vec<_> = cursor
                    .segments
                    .into_iter()
                    .filter(|s| s.marker == 0.0)
                    .collect();
                if brush_outline == BrushOutline::Never {
                    assert!(actual.is_empty());
                } else {
                    assert_eq!(actual, outline);
                }
            }
        }
    }

    #[test]
    fn mask_cursor_composes_tip_flip_rotation_aspect_camera_and_dpi() {
        let mut s = session(Platform::Gtk);
        s.set_viewport([500.0, 500.0], [1000, 1000]).unwrap();
        s.state.camera.zoom = 2.0;
        s.state.camera.rotation = std::f32::consts::FRAC_PI_2;
        s.state.camera.revision += 1;
        s.sync_camera();
        let mut brush = layer_core::BrushSnapshot {
            diameter: 40.0,
            aspect: 2.0,
            angle_radians: std::f32::consts::FRAC_PI_2,
            tip: layer_core::BrushTip::Mask(AssetId::from("cursor-test")),
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        brush.shape.flip_x_probability = 1.0;
        s.engine.set_brush(brush).unwrap();
        s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.0)));
        let cursor = s.canvas_cursor().unwrap();
        let expected = [
            [92.5, 155.0],
            [122.5, 155.0],
            [92.5, 145.0],
            [92.5, 155.0],
        ];
        assert_eq!(cursor.segments.len(), expected.len());
        for (index, segment) in cursor.segments.iter().enumerate() {
            for (actual, expected) in [
                (segment.from, expected[index]),
                (segment.to, expected[(index + 1) % expected.len()]),
            ] {
                assert!((actual[0] - expected[0]).abs() < 0.001);
                assert!((actual[1] - expected[1]).abs() < 0.001);
            }
            assert_eq!(segment.marker, 0.0);
        }
    }

    #[test]
    fn hovering_a_bristle_brush_outlines_its_fan() {
        let mut s = session(Platform::Gtk);
        let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
        brush.diameter = 200.0;
        s.engine.set_brush(brush).unwrap();
        s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.0)));
        let cursor = s.canvas_cursor().unwrap();
        let reach = cursor.segments.iter()
            .filter(|segment| segment.marker == 0.0)
            .map(|segment| (segment.from[0] - cursor.center[0]).hypot(segment.from[1] - cursor.center[1]))
            .fold(0.0_f32, f32::max);
        assert!(reach > 20.0, "the hover outline spans the fan: {reach}");
    }

    #[test]
    fn contact_cursor_uses_live_pressure_without_depositing_another_dab() {
        let mut s = session(Platform::Gtk);
        let mut settings=s.state.settings.clone();settings.pressure_curve=layer_core::PressureResponse::linear();
        s.dispatch(UiAction::RestoreSettings{settings: Box::new(settings)}).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 200.0 }).unwrap();
        let low = event(&s, 1, PenPhase::Down, 0.2);
        s.pen(low);
        s.frame(low.timestamp_ns, low.timestamp_ns).unwrap();
        let dabs = s.engine.backend().dabs;
        s.cursor_input(Some(low));
        let radius = |c: CanvasCursor| {
            c.segments.iter()
                .map(|s| (s.from[0] - c.center[0]).hypot(s.from[1] - c.center[1]))
                .fold(0.0_f32, f32::max)
        };
        let low_radius = radius(s.canvas_cursor().unwrap());
        s.cursor_input(Some(PenEvent {
            pressure: 0.8,
            ..low
        }));
        let high_radius = radius(s.canvas_cursor().unwrap());
        assert!(high_radius > low_radius * 1.9);
        assert_eq!(s.engine.backend().dabs, dabs);
    }
    #[test]
    fn menu_sections_are_nonempty_unique_and_keep_related_commands_together() {
        for sections in [FILE_MENU, VIEW_MENU].map(|m| m.sections) {
            assert!(!sections.is_empty());
            let mut seen = Vec::new();
            for &section in sections {
                assert!(!section.is_empty());
                for &command in section {
                    assert!(!seen.contains(&command));
                    seen.push(command);
                }
            }
        }
        assert_eq!(
            serde_json::to_value(VIEW_MENU.sections).unwrap(),
            serde_json::json!([
                ["soft_proof_setup", "soft_proof", "gamut_warning", "sdr_rendition", "preview_sdr"],
                ["zoom_in", "zoom_out", "fit_canvas", "actual_pixels"],
                ["fit_width", "fill_view", "zoom_selection"],
                ["rotate_left", "rotate_right", "reset_rotation"],
                ["reset_view", "previous_view"],
                ["flip_horizontal", "flip_vertical"],
                ["show_rulers", "snap_rulers"],
                ["show_canvas_action_bar", "zen_mode", "fullscreen"],
                ["reset_layout", "put_back_bubbles"]
            ])
        );
    }
    #[test]
    fn fullscreen_follows_host_notifications_and_leaves_browser_f11_unbound() {
        let mut s = session(Platform::Gtk);
        let workspace = s.state.workspace.clone();
        assert_eq!(s.command(CommandId::Fullscreen).shortcut, "F11");
        invoke(&mut s, CommandId::Fullscreen);
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::SetFullscreen { fullscreen: true }
        ));
        assert!(
            !s.command(CommandId::Fullscreen).selected,
            "Wait for the compositor acknowledgement"
        );
        s.dispatch(UiAction::WindowFullscreen { fullscreen: true })
            .unwrap();
        assert!(s.command(CommandId::Fullscreen).selected);
        assert_eq!(
            s.command(CommandId::Fullscreen).icon,
            Some("fullscreen-exit")
        );
        assert_eq!(
            s.state.workspace, workspace,
            "Fullscreen is transient host state"
        );
        s.set_platform(Platform::Mac);
        assert!(s.command(CommandId::Fullscreen).enabled);
        invoke(&mut s, CommandId::Fullscreen);
        assert!(matches!(
            s.state.requests.last().unwrap().kind,
            HostRequestKind::SetFullscreen { fullscreen: false }
        ));
        assert!(s.command(CommandId::Fullscreen).selected);
        s.set_platform(Platform::Ios);
        assert!(!s.command(CommandId::Fullscreen).enabled);
        s.set_platform(Platform::Web);
        assert_eq!(s.command(CommandId::Fullscreen).shortcut, "");
        assert!(
            s.state
                .settings
                .shortcut_match(&KeyChord::new("F11", Default::default()), Platform::Web, None)
                .is_none()
        );
        s.dispatch(UiAction::WindowFullscreen { fullscreen: false })
            .unwrap();
        assert!(!s.command(CommandId::Fullscreen).selected);
    }

    #[test]
    fn catalog_covers_each_brush_and_declared_command() {
        let catalog = ui_catalog();
        let mut ids = catalog
            .brush_categories
            .iter()
            .flat_map(|c| c.brushes.iter().map(|b| b.id))
            .collect::<Vec<_>>();
        ids.sort_unstable();
        let mut expected = brush_catalog().map(|b| b.id).collect::<Vec<_>>();
        expected.sort_unstable();
        assert_eq!(ids, expected);
        let session = session(Platform::Gtk);
        for id in catalog.layer_commands.iter().chain(catalog.tool_commands) {
            assert!(session.state.commands.iter().any(|c| c.id == *id));
        }
        for control in [catalog.brush_size, catalog.opacity, catalog.layer_opacity] {
            assert!(control.validate(control.min as f32, "test").is_ok());
            assert!(control.validate(control.max as f32, "test").is_ok());
            assert!(control.validate(f32::NAN, "test").is_err());
            assert!(control.validate(control.max as f32 + 1.0, "test").is_err());
        }
    }
    #[test]
    fn opacity_without_id_uses_the_live_selected_layer() {
        let mut app = session(Platform::Gtk);
        invoke(&mut app, CommandId::AddLayer);
        let second = occurrence_token(app.engine.document().working.occurrence.unwrap());
        let action: UiAction =
            serde_json::from_str(r#"{"type":"set_layer_opacity","opacity":0.25}"#).unwrap();
        app.dispatch(action).unwrap();
        assert_eq!(
            app.engine
                .document()
                .scene().occurrence(occurrence_handle(second).unwrap())
                .unwrap()
                .opacity,
            0.25
        );
        app.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
        app.dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.75,
        })
        .unwrap();
        assert_eq!(
            app.engine.document().scene().occurrence(occurrence_handle(1).unwrap()).unwrap().opacity,
            0.75
        );
        assert_eq!(
            app.engine
                .document()
                .scene().occurrence(occurrence_handle(second).unwrap())
                .unwrap()
                .opacity,
            0.25
        );
    }
    #[test]
    fn panel_configuration_keeps_compact_preview_live_without_changing_docking() {
        let mut app = session(Platform::Gtk);
        let before = app.state.workspace.clone();
        assert_eq!(
            app.panel_view(Panel::Brushes)
                .unwrap()
                .controls
                .iter()
                .filter(|c| c.visible_in_panel)
                .count(),
            1
        );
        customize(&mut app, CustomizationAction::ShowAllControls { panel: Panel::Brushes });
        assert_eq!(app.state.workspace, before);
        assert_eq!(
            app.panel_view(Panel::Brushes)
                .unwrap()
                .controls
                .iter()
                .filter(|c| c.visible_in_panel)
                .count(),
            1
        );
        app.dispatch(UiAction::SetBrushOpacity { value: 0.4 })
            .unwrap();
        assert_eq!(app.state.brush.opacity, 0.4);
        customize(&mut app, CustomizationAction::SetControlVisible {
            panel: Panel::Brushes,
            control: PanelControl::BrushOpacity,
            visible: true,
        });
        customize(&mut app, CustomizationAction::CloseExpanded);
        assert_eq!(
            app.panel_view(Panel::Brushes)
                .unwrap()
                .controls
                .iter()
                .filter(|c| c.visible_in_panel)
                .map(|c| c.control)
                .collect::<Vec<_>>(),
            [PanelControl::Brushes, PanelControl::BrushOpacity]
        );
        assert_eq!(app.state.workspace.layout.bands, before.layout.bands);
        // Restoring a workspace closes transient inspectors/pickers atomically.
        customize(&mut app, CustomizationAction::NewToolbar { group: Some(8) });
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(before),
        })
        .unwrap();
        assert!(!app.state.customization.is_open());
    }

    #[test]
    fn expanded_panel_dismissal_is_core_policy_and_never_paints() {
        let mut app = session(Platform::Gtk);
        invoke(&mut app, CommandId::ZenMode);
        let open = |app: &mut UiSession<Recorder>| {
            customize(app, CustomizationAction::ShowAllControls { panel: Panel::Sizes });
        };
        open(&mut app);
        let facts = ChromeFacts {
            expanded_panel: Some(PanelExpansion {
                group: 6,
                concave_join: false,
                bounds: Bounds {
                    x: 10.0,
                    y: 100.0,
                    width: 600.0,
                    height: 400.0,
                },
                preview: Bounds {
                    x: 0.0,
                    y: 0.0,
                    width: 220.0,
                    height: 400.0,
                },
                configuration: Bounds {
                    x: 220.0,
                    y: TAB_BAR_HEIGHT,
                    width: 380.0,
                    height: 400.0 - TAB_BAR_HEIGHT,
                },
            }),
            ..ChromeFacts::default()
        };
        let inside = chrome(
            &mut app,
            ChromeEvent::Contact {
                position: [400.0, 200.0],
                canvas: false,
            },
            facts,
        );
        assert!(!inside.handled);
        assert_eq!(app.state.customization.expanded, Some(Panel::Sizes));
        let outside = chrome(
            &mut app,
            ChromeEvent::Contact {
                position: [800.0, 700.0],
                canvas: true,
            },
            facts,
        );
        assert!(outside.handled && !outside.paint);
        assert!(
            !outside.chrome_hidden,
            "closing a drawer must not also hide the workspace"
        );
        assert_ne!(outside.change.regions & regions::CUSTOMIZATION, 0);
        assert!(app.state.customization.expanded.is_none());
        assert!(
            !chrome(
                &mut app,
                ChromeEvent::Motion,
                ChromeFacts::default()
            )
            .chrome_hidden
        );
        assert!(
            !chrome(
                &mut app,
                ChromeEvent::Refresh,
                ChromeFacts::default()
            )
            .chrome_hidden
        );
        let second = chrome(
            &mut app,
            ChromeEvent::Contact {
                position: [600.0, 600.0],
                canvas: true,
            },
            ChromeFacts::default(),
        );
        assert!(second.handled && second.chrome_hidden && !second.paint);
        open(&mut app);
        let header = chrome(
            &mut app,
            ChromeEvent::Contact {
                position: [80.0, 115.0],
                canvas: false,
            },
            facts,
        );
        assert!(header.handled);
        assert!(app.state.customization.expanded.is_none());
        open(&mut app);
        let reply = app
            .input(UiInput::Key {
                latin: None,
                key: "escape".into(),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
                editing: true,
                divider: None,
            })
            .unwrap();
        assert!(!reply.handled && !reply.dismiss_popups);
        assert!(app.state.customization.expanded.is_some());
        key(&mut app, "Escape", false, false, true);
        assert!(key(&mut app, "Escape", true, false, false).handled);
        assert!(app.state.customization.expanded.is_none());
    }
    #[test]
    fn panel_tab_selection_is_idempotent_and_preserves_open_configuration() {
        for platform in Platform::ALL {
            let mut app = session(platform);
            let group = app.state.workspace.layout.panel_group(Panel::Layers).unwrap();
            app.dispatch(UiAction::MovePanel {
                panel: Panel::Sizes,
                target: DockTarget::Tab {
                    group,
                    index: None,
                },
                viewport: [1200.0, 900.0],
            })
            .unwrap();
            let activate = |app: &mut UiSession<Recorder>, panel| {
                app.dispatch(UiAction::SelectPanelTab { group, panel })
                    .unwrap();
            };
            app.dispatch(UiAction::SelectPanelTab {
                group,
                panel: Panel::Sizes,
            })
            .unwrap();
            assert!(app.state.customization.expanded.is_none());
            let revision = app.state.revision;
            activate(&mut app, Panel::Sizes);
            assert_eq!(app.state.revision, revision);
            customize(&mut app, CustomizationAction::ShowAllControls { panel: Panel::Sizes });
            assert_eq!(app.state.customization.expanded, Some(Panel::Sizes));
            let expanded = app
                .state
                .workspace
                .layout
                .expanded_panel([1200.0, 900.0], Panel::Sizes, [400.0; 2], 1.0)
                .unwrap();
            let event = ChromeEvent::Contact {
                position: [
                    expanded.bounds.x + expanded.preview.x + 10.0,
                    expanded.bounds.y + 10.0,
                ],
                canvas: false,
            };
            let facts = ChromeFacts {
                expanded_panel: Some(expanded),
                contact_tab: Some(Panel::Layers),
                ..ChromeFacts::default()
            };
            assert!(!chrome(&mut app, event, facts).handled);
            assert_eq!(app.state.customization.expanded, Some(Panel::Sizes));
            activate(&mut app, Panel::Layers);
            assert_eq!(app.state.customization.expanded, Some(Panel::Layers));
            assert!(!chrome(&mut app, event, facts).handled);
            assert_eq!(app.state.customization.expanded, Some(Panel::Layers));
            activate(&mut app, Panel::Layers);
            assert_eq!(app.state.customization.expanded, Some(Panel::Layers));
            activate(&mut app, Panel::Sizes);
            activate(&mut app, Panel::Sizes);
            assert_eq!(app.state.customization.expanded, Some(Panel::Sizes));
            assert!(
                chrome(
                    &mut app,
                    event,
                    ChromeFacts {
                        contact_tab: None,
                        ..facts
                    }
                )
                .handled
            );
            assert!(app.state.customization.expanded.is_none());
            let saved = app.state.workspace.clone();
            assert!(
                app.dispatch(UiAction::SelectPanelTab {
                    group,
                    panel: Panel::Brushes,
                })
                .is_err()
            );
            assert_eq!(app.state.workspace, saved);
            assert!(app.state.customization.expanded.is_none());
        }
    }

    #[test]
    fn expanded_configuration_tracks_the_selected_tab_after_docking() {
        let mut app = session(Platform::Gtk);
        customize(&mut app, CustomizationAction::ShowAllControls { panel: Panel::Sizes });
        assert_eq!(app.state.customization.expanded, Some(Panel::Sizes));
        app.dispatch(UiAction::MovePanel {
            panel: Panel::Layers,
            target: DockTarget::Tab {
                group: 6,
                index: None,
            },
            viewport: [1200.0, 900.0],
        })
        .unwrap();
        assert_eq!(app.state.customization.expanded, Some(Panel::Layers));
        customize(&mut app, CustomizationAction::SetPanelVisible {
            panel: Panel::Layers,
            visible: false,
        });
        assert!(app.state.customization.expanded.is_none());
    }
    #[test]
    fn gtk_android_and_web_switch_eligible_toolbar_drawers_on_the_first_click() {
        for platform in [Platform::Gtk, Platform::Android, Platform::Web] {
            for zen in [false, true] {
                let mut s = session(platform);
                s.state.workspace.zen_mode = zen;
                let viewport = [1200., 900.];
                let tiles = s
                    .state
                    .workspace
                    .layout
                    .panel(Panel::Toolbar)
                    .unwrap()
                    .tiles()
                    .to_vec();
                let brush = tiles
                    .iter()
                    .find(|t| {
                        t.control
                            == ToolbarControl::Command {
                                command: CommandId::Brush,
                            }
                    })
                    .unwrap()
                    .id;
                let eraser = tiles
                    .iter()
                    .find(|t| {
                        t.control
                            == ToolbarControl::Command {
                                command: CommandId::Eraser,
                            }
                    })
                    .unwrap()
                    .id;
                let color = tiles
                    .iter()
                    .find(|t| t.control == ToolbarControl::Color)
                    .unwrap()
                    .id;
                let activate = |s: &mut UiSession<Recorder>, tile| {
                    s.dispatch(UiAction::ActivateTile {
                        panel: Panel::Toolbar,
                        tile,
                    })
                    .unwrap()
                };
                activate(&mut s, brush);
                assert!(
                    s.state.customization.drawer.is_none(),
                    "A closed drawer still requires selecting first"
                );
                activate(&mut s, brush);
                for tile in [eraser, color, brush] {
                    let previous = s.state.customization.drawer.as_ref().unwrap().clone();
                    let old = previous
                        .placement(
                            &s.state.workspace.layout,
                            viewport,
                            &vec![400.; previous.columns.len()],
                        )
                        .unwrap();
                    let mut next = ContentDrawer::for_tile(
                        &s.state.workspace.layout,
                        TileAnchor {
                            panel: Panel::Toolbar,
                            tile,
                        },
                    )
                    .unwrap();
                    if tile == eraser { next.columns = vec![vec![Panel::ToolSettings]]; }
                    let target = next
                        .placement(
                            &s.state.workspace.layout,
                            viewport,
                            &vec![400.; next.columns.len()],
                        )
                        .unwrap();
                    let reply = chrome(
                        &mut s,
                        ChromeEvent::Contact {
                            position: [target.anchor.x + 4., target.anchor.y + 4.],
                            canvas: false,
                        },
                        ChromeFacts {
                            content_drawer: Some(old.bounds),
                            drawer_connection: old.connection().map(|c| c.bounds),
                            ..Default::default()
                        },
                    );
                    assert!(!reply.handled);
                    assert_eq!(
                        s.state.customization.drawer.as_ref().unwrap(),
                        &previous,
                        "Press retains the drawer until activation"
                    );
                    let change = activate(&mut s, tile);
                    assert_eq!(s.state.customization.drawer.as_ref().unwrap(), &next);
                    assert_ne!(change.regions & regions::CUSTOMIZATION, 0);
                    if tile != color {
                        assert_eq!(
                            s.state.brush.tool,
                            if tile == brush {
                                Tool::Brush
                            } else {
                                Tool::Eraser
                            }
                        );
                        assert_ne!(
                            change.regions & regions::BRUSH,
                            0,
                            "The same reply publishes the selected tool"
                        );
                        assert!(
                            s.panel_view(Panel::Toolbar)
                                .unwrap()
                                .tiles
                                .iter()
                                .find(|t| t.id == Some(tile))
                                .unwrap()
                                .choice
                                .selected
                        );
                    }
                    assert!(
                        !s.switches_toolbar_drawer(TileAnchor {
                            panel: Panel::Commands,
                            tile
                        }),
                        "A different toolbar cannot switch this drawer"
                    );
                }
                activate(&mut s, brush);
                assert!(
                    s.state.customization.drawer.is_none(),
                    "Clicking the current opener closes it"
                );
                activate(&mut s, color);
                invoke(&mut s, CommandId::Eraser);
                assert!(
                    s.state.customization.drawer.is_none(),
                    "Tool shortcuts still dismiss the drawer"
                );
            }
        }
    }

    #[test]
    fn sketch_color_and_layers_drawers_close_on_canvas_contact() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios] {
            let mut s = session(platform);
            s.state.workspace.layout = WorkspacePreset::Painter.layout(platform);
            for control in [ToolbarControl::Color, ToolbarControl::Panel { panel: Panel::Layers }] {
                let id = s.state.workspace.layout.header.zones.iter().flatten().find(|e|
                    e.item == HeaderItem::Tool { control }).unwrap().id;
                s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds { id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. } }] }).unwrap();
                s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
                assert_eq!(s.state.customization.drawer.as_ref().unwrap().dismissal, DrawerDismissal::OutsideContact);
                let reply = chrome(&mut s, ChromeEvent::Contact { position: [700., 500.], canvas: true }, ChromeFacts::default());
                assert!(s.state.customization.drawer.is_none());
                assert!(reply.handled && !reply.paint, "the dismissing contact does not paint");
            }
        }
    }

    #[test]
    fn drawer_dismissal_preserves_native_chrome_clicks_but_consumes_canvas_contact() {
        let mut s = session(Platform::Gtk);
        let brush = s
            .state
            .workspace
            .layout
            .panel(Panel::Toolbar)
            .unwrap()
            .tiles()
            .iter()
            .find(|t| t.control == ToolbarControl::Command { command: CommandId::Brush })
            .unwrap()
            .id;
        invoke(&mut s, CommandId::Brush);
        for (position, canvas) in [
            ([500., 15.], false),
            ([1000., 850.], false),
            ([1000., 850.], true),
        ] {
            s.dispatch(UiAction::ActivateTile {
                panel: Panel::Toolbar,
                tile: brush,
            })
            .unwrap();
            assert!(s.state.customization.drawer.is_some());
            assert!(
                s.panel_view(Panel::Toolbar)
                    .unwrap()
                    .tiles
                    .iter()
                    .find(|t| t.id == Some(brush))
                    .unwrap()
                    .choice
                    .selected
            );
            let reply = chrome(
                &mut s,
                ChromeEvent::Contact { position, canvas },
                ChromeFacts::default(),
            );
            assert!(s.state.customization.drawer.is_none());
            assert_eq!(
                reply.handled, canvas,
                "Native clicks/drags must reach their target"
            );
            assert!(!reply.paint);
        }
    }

    #[test]
    fn tool_drawer_selection_dismissal_and_configuration_are_core_policy() {
        let mut s = session(Platform::Gtk);
        let viewport = [1200.0, 900.0];
        chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default());
        let tiles = s
            .state
            .workspace
            .layout
            .panel(Panel::Toolbar)
            .unwrap()
            .tiles()
            .to_vec();
        let activate = |s: &mut UiSession<Recorder>, index: usize| {
            s.dispatch(UiAction::ActivateTile {
                panel: Panel::Toolbar,
                tile: tiles[index].id,
            })
            .unwrap();
        };
        // Brush is not the initial Pen tool. First selects, second opens.
        activate(&mut s, 0);
        assert!(s.state.customization.drawer.is_none());
        assert_eq!(s.state.brush.tool, Tool::Brush);
        activate(&mut s, 0);
        assert_eq!(
            s.state.customization.drawer.as_ref().unwrap().columns,
            [vec![Panel::Brushes], vec![Panel::ToolSettings]]
        );
        s.dispatch(UiAction::SetBrushSize { value: 123.0 }).unwrap();
        assert!(s.state.customization.drawer.is_some());
        let placement = s
            .state
            .customization
            .drawer
            .as_ref()
            .unwrap()
            .placement(&s.state.workspace.layout, viewport, &[400.0, 600.0])
            .unwrap();
        let facts = ChromeFacts {
            content_drawer: Some(placement.bounds),
            ..Default::default()
        };
        let point = |b: Bounds| [b.x + 10.0, b.y + 10.0];
        assert!(
            !chrome(
                &mut s,
                ChromeEvent::Contact {
                    position: point(placement.anchor),
                    canvas: false
                },
                facts
            )
            .handled
        );
        activate(&mut s, 0);
        assert!(s.state.customization.drawer.is_none());
        activate(&mut s, 0);
        // Another eligible tool in this toolbar selects and switches its drawer.
        let other = ContentDrawer::for_tile(
            &s.state.workspace.layout,
            TileAnchor {
                panel: Panel::Toolbar,
                tile: tiles[1].id,
            },
        )
        .unwrap()
        .placement(&s.state.workspace.layout, viewport, &[0.0, 0.0])
        .unwrap();
        assert!(
            !chrome(
                &mut s,
                ChromeEvent::Contact {
                    position: point(other.anchor),
                    canvas: false
                },
                facts
            )
            .handled
        );
        activate(&mut s, 1);
        assert_eq!(
            s.state.customization.drawer.as_ref().unwrap().anchor.tile(),
            Some(TileAnchor {
                panel: Panel::Toolbar,
                tile: tiles[1].id
            })
        );
        assert_eq!(s.state.brush.tool, Tool::Eraser);
        let tool = s.state.brush.tool;
        activate(&mut s, 6); // Color is a direct-open, non-selectable tile.
        assert_eq!(s.state.brush.tool, tool);
        assert_eq!(
            s.state.customization.drawer.as_ref().unwrap().columns,
            [vec![Panel::Color, Panel::Palettes]]
        );
        customize(&mut s, CustomizationAction::ShowAllControls { panel: Panel::Sizes });
        assert!(s.state.customization.drawer.is_none());
        activate(&mut s, 6);
        assert!(s.state.customization.expanded.is_none());
        let reply = chrome(
            &mut s,
            ChromeEvent::Contact {
                position: [900.0, 800.0],
                canvas: true,
            },
            ChromeFacts::default(),
        );
        assert!(reply.handled && !reply.paint);
        assert!(s.state.customization.drawer.is_none());
        // Explicit policy is for persistent column drawers: outside does not
        // dismiss, without a per-platform special case.
        activate(&mut s, 6);
        s.state.customization.drawer.as_mut().unwrap().dismissal = DrawerDismissal::Explicit;
        chrome(
            &mut s,
            ChromeEvent::Contact {
                position: [900.0, 800.0],
                canvas: true,
            },
            ChromeFacts::default(),
        );
        assert!(s.state.customization.drawer.is_some());
        activate(&mut s, 6);
        invoke(&mut s, CommandId::ZenMode);
        activate(&mut s, 6);
        chrome(
            &mut s,
            ChromeEvent::Contact {
                position: [900.0, 800.0],
                canvas: true,
            },
            ChromeFacts::default(),
        );
        assert!(!chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()).chrome_hidden);
        // Removing the originating tile also closes the transient drawer.
        activate(&mut s, 6);
        customize(&mut s, CustomizationAction::RemoveTool {
            panel: Panel::Toolbar,
            tile: tiles[6].id,
        });
        assert!(s.state.customization.drawer.is_none());
    }

    #[test]
    fn tool_drawer_shortcuts_select_tools_and_zen_entry_stays_hidden() {
        let mut s = session(Platform::Gtk);
        chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default());
        let tile = s
            .state
            .workspace
            .layout
            .panel(Panel::Toolbar)
            .unwrap()
            .tiles()[6]
            .id;
        let open = UiAction::ActivateTile {
            panel: Panel::Toolbar,
            tile,
        };
        let press = |s: &mut UiSession<Recorder>, key: &str| {
            s.input(UiInput::Key {
                latin: None,
                key: key.into(),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
                editing: false,
                divider: None,
            })
            .unwrap()
        };
        s.dispatch(open.clone()).unwrap();
        assert!(press(&mut s, "b").handled);
        assert_eq!(s.state.brush.tool, Tool::Brush);
        assert!(s.state.customization.drawer.is_none());
        s.dispatch(open).unwrap();
        assert!(press(&mut s, "tab").chrome_hidden);
        assert!(s.state.customization.drawer.is_none());
        assert!(chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()).chrome_hidden);
    }

    #[test]
    fn tile_activation_uses_live_core_commands_and_stale_drag_ids_are_rejected() {
        let mut app = session(Platform::Gtk);
        customize(&mut app, CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None });
        for control in [ToolbarControl::Size { tenths: 15 }, ToolbarControl::Command { command: CommandId::ToggleTheme }] {
            customize(&mut app, CustomizationAction::PickerSelect { control, selected: true });
        }
        customize(&mut app, CustomizationAction::ConfirmTools);
        let tiles = app.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles().to_vec();
        for (index,tile) in tiles.iter().enumerate().skip(TOOLBAR_CONTROLS.len()) {
            app.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: tile.id }).unwrap();
            assert!(app.panel_view(Panel::Toolbar).unwrap().tiles[index].choice.selected);
        }
        assert_eq!(app.state.brush.diameter, 1.5);
        let tile = tiles[TOOLBAR_CONTROLS.len()].id;
        customize(&mut app, CustomizationAction::RemoveTool { panel: Panel::Toolbar, tile });
        assert!(app.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile }).is_err());
    }
    #[test]
    fn tiles_toggle_drawers_and_explicit_color_open_is_idempotent() {
        let mut app = session(Platform::Gtk);
        let tile = |app: &UiSession<Recorder>, control| {
            app.state
                .workspace
                .layout
                .panel(Panel::Toolbar)
                .unwrap()
                .tiles()
                .iter()
                .find(|t| t.control == control)
                .unwrap()
                .id
        };
        app.state.workspace.layout.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Panel { panel: Panel::Sizes }]).unwrap();
        let color = tile(&app, ToolbarControl::Color);
        let sizes = tile(&app, ToolbarControl::Panel { panel: Panel::Sizes });
        for id in [color, sizes] {
            for open in [true, false] {
                app.dispatch(UiAction::ActivateTile {
                    panel: Panel::Toolbar,
                    tile: id,
                })
                .unwrap();
                assert_eq!(app.state.customization.drawer.is_some(), open);
                assert!(app.state.customization.control.is_none());
            }
        }
        for _ in 0..2 {
            customize(&mut app, CustomizationAction::OpenControl {
                control: PanelControl::BrushColor,
            });
            assert_eq!(
                app.state.customization.control,
                Some(PanelControl::BrushColor)
            );
        }
        app.dispatch(UiAction::ActivateTile {
            panel: Panel::Toolbar,
            tile: sizes,
        })
        .unwrap();
        assert!(app.state.customization.control.is_none());
        assert!(app.state.customization.drawer.is_some());
    }

    #[test]
    fn idle_appearance_changes_request_presentation_without_engine_work() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.frame(1, 1).unwrap();
            let frames = s.engine.metrics().frames;
            for action in [
                UiAction::SetTheme { theme: Some(Theme::Dark) },
                UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Theme, value: PreferenceValue::Choice(1) } },
                UiAction::Invoke { command: CommandId::ToggleTheme },
                UiAction::SetTheme { theme: None },
                UiAction::SystemThemeChanged { theme: Theme::Dark, accent: None },
            ] {
                let palette = s.state.palette;
                let change = s.dispatch(action).unwrap();
                assert_ne!(s.state.palette, palette);
                assert!(!change.canvas_wake, "{platform:?}");
                assert!(change.presentation_wake && change.needs_present(), "{platform:?}");
                assert_eq!(s.engine.metrics().frames, frames);
            }
            let change = s.dispatch(UiAction::SetTheme { theme: Some(s.state.theme) }).unwrap();
            assert!(!change.needs_present());
        }
    }

    #[test]
    fn palette_preference_edits_and_resets_do_not_request_engine_work() {
        for (id, value) in [
            (PreferenceId::Theme, PreferenceValue::Choice(2)),
            (PreferenceId::Transparency, PreferenceValue::Choice(0)),
            (PreferenceId::LightBase, PreferenceValue::Text("#123456".into())),
            (PreferenceId::DarkBase, PreferenceValue::Text("#123456".into())),
            (PreferenceId::Accent, PreferenceValue::Text("#123456".into())),
        ] {
            let mut s = session(Platform::Gtk);
            if id == PreferenceId::DarkBase { s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap(); }
            for action in [PreferenceAction::Edit { id, value }, PreferenceAction::Reset { id }] {
                let palette = s.state.palette;
                let change = s.dispatch(UiAction::Preferences { action }).unwrap();
                assert_ne!(s.state.palette, palette, "{id:?}");
                assert!(!change.canvas_wake, "{id:?}");
                assert!(change.presentation_wake, "{id:?}");
            }
        }
        let mut s = session(Platform::Gtk);
        let change = s.dispatch(UiAction::Preferences { action: PreferenceAction::Edit {
            id: PreferenceId::DarkBase, value: PreferenceValue::Text("#123456".into()),
        } }).unwrap();
        assert!(!change.needs_present());
        let change = s.dispatch(UiAction::Preferences { action: PreferenceAction::Edit {
            id: PreferenceId::Feedback, value: PreferenceValue::Bool(false),
        } }).unwrap();
        assert!(change.canvas_wake && !change.presentation_wake);
        let mut settings = s.state.settings.clone();
        settings.theme = Some(Theme::Dark);
        let change = s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        assert!(change.canvas_wake && change.presentation_wake);
    }

    #[test]
    fn palette_changes_preserve_navigation_and_pending_pen_work() {
        for presentation_first in [false, true] {
            let mut s = session(Platform::Gtk);
            s.frame(1, 1).unwrap();
            let frames = s.engine.metrics().frames;
            let navigation = s.dispatch(UiAction::SetZoom { zoom: s.state.camera.zoom * 1.5 }).unwrap();
            let matrix = s.state.camera.document_to_surface();
            let presentation = s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
            let change = if presentation_first { merge_change(presentation, navigation) } else { merge_change(navigation, presentation) };
            assert!(change.canvas_wake && change.presentation_wake);
            s.frame(20_000_000, 28_000_000).unwrap();
            assert_eq!(s.engine.metrics().frames, frames + 1);
            assert_eq!(s.engine.view().document_to_surface, matrix);
        }
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        let frames = s.engine.metrics().frames;
        pen_at(&mut s, 2, PenPhase::Down, [200., 200.]);
        pen_at(&mut s, 3, PenPhase::Move, [300., 200.]);
        let change = s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
        assert!(change.presentation_wake && s.engine.has_pending_input());
        s.frame(40_000_000, 48_000_000).unwrap();
        assert_eq!(s.engine.metrics().frames, frames + 1);
        assert!(s.engine.backend().dabs > 0);
    }

    #[test]
    fn appearance_follows_system_unless_overridden() {
        let mut app = session(Platform::Gtk);
        let check_menu = |state: &UiState| {
            let command = state
                .commands
                .iter()
                .find(|c| c.id == CommandId::ToggleTheme)
                .unwrap();
            assert_eq!(command.label.as_ref(), "Dark Mode");
            assert_eq!(command.selected, state.theme == Theme::Dark);
        };
        assert_eq!(app.state.settings.theme, None);
        check_menu(&app.state);
        for theme in [Theme::Dark, Theme::Light] {
            let change = app
                .dispatch(UiAction::SystemThemeChanged {
                    theme,
                    accent: None,
                })
                .unwrap();
            assert_eq!(app.state.theme, theme);
            assert!(!change.canvas_wake && change.presentation_wake);
            assert_eq!(app.state.settings.theme, None);
            check_menu(&app.state);
            assert_ne!(change.regions & regions::COMMANDS, 0);
        }
        app.dispatch(UiAction::SetTheme {
            theme: Some(Theme::Light),
        })
        .unwrap();
        let change = app
            .dispatch(UiAction::SystemThemeChanged {
                theme: Theme::Dark,
                accent: None,
            })
            .unwrap();
        assert_eq!(app.state.theme, Theme::Light);
        assert!(!change.canvas_wake);
        assert_eq!(change.regions, 0);
        check_menu(&app.state);
        // Return to auto using the latest system value, without a new OS event.
        app.dispatch(UiAction::SetTheme { theme: None }).unwrap();
        assert_eq!(app.state.theme, Theme::Dark);
        check_menu(&app.state);
        invoke(&mut app, CommandId::ToggleTheme);
        assert_eq!(app.state.settings.theme, Some(Theme::Light));
        check_menu(&app.state);
        invoke(&mut app, CommandId::Settings);
        app.dispatch(UiAction::RestoreSettings {
            settings: Box::new(Settings::default()),
        })
        .unwrap();
        assert_eq!(app.state.theme, Theme::Dark);
        check_menu(&app.state);
        app.dispatch(UiAction::CloseSettings).unwrap();
        assert_eq!(app.state.theme, Theme::Dark);
        assert_eq!(app.state.settings.theme, None);
        check_menu(&app.state);
    }
    #[test]
    fn system_accent_recolors_until_an_accent_is_saved() {
        let mut s = session(Platform::Gtk);
        let teal = crate::ACCENTS[1].1;
        let red = crate::ACCENTS[5].1;
        let change = s
            .dispatch(UiAction::SystemThemeChanged {
                theme: Theme::Light,
                accent: Some(teal),
            })
            .unwrap();
        assert_ne!(change.regions & regions::SETTINGS, 0);
        assert!(!change.canvas_wake);
        assert_eq!(s.state.palette.accent, teal);
        let unchanged = s
            .dispatch(UiAction::SystemThemeChanged {
                theme: Theme::Light,
                accent: Some(teal),
            })
            .unwrap();
        assert_eq!(unchanged.regions, 0);
        invoke(&mut s, CommandId::Settings);
        edit_preference(&mut s, PreferenceId::Accent, PreferenceValue::Text(red.to_string()));
        assert_eq!(s.state.palette.accent, red);
        assert!(s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })));
        s.dispatch(UiAction::SystemThemeChanged {
            theme: Theme::Light,
            accent: Some(crate::ACCENTS[2].1),
        })
        .unwrap();
        assert_eq!(s.state.palette.accent, red);
        preference(&mut s, PreferenceAction::Reset { id: PreferenceId::Accent });
        assert_eq!(s.state.palette.accent, crate::ACCENTS[2].1);
        let mut next = session(Platform::Gtk);
        next.inherit_window_state(&s).unwrap();
        next.dispatch(UiAction::RestoreSettings {
            settings: Box::new(s.state.settings.clone()),
        })
        .unwrap();
        assert_eq!(next.state.palette.accent, crate::ACCENTS[2].1);
    }
    #[test]
    fn base_colors_validate_save_and_follow_the_resolved_theme() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Settings);
            let before = s.state.palette;
            for invalid in ["red", "#12345g", "#123", "#12345678"] {
                edit_preference(
                    &mut s,
                    PreferenceId::DarkBase,
                    PreferenceValue::Text(invalid.into()),
                );
                assert!(s.preferences().unwrap().error.is_some());
                assert_eq!(s.state.palette, before);
                assert!(s.state.requests.is_empty());
            }
            edit_preference(
                &mut s,
                PreferenceId::DarkBase,
                PreferenceValue::Text("#1C2c3C".into()),
            );
            assert_eq!(s.state.settings.dark_base.to_string(), "#1c2c3c");
            assert_eq!(
                s.state.palette, before,
                "editing the inactive mode does not recolor the current one"
            );
            assert!(
                s.state
                    .requests
                    .iter()
                    .any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }))
            );
            s.dispatch(UiAction::SetTheme {
                theme: Some(Theme::Dark),
            })
            .unwrap();
            assert_eq!(s.state.palette.bg, s.state.settings.dark_base);
            assert_eq!(s.state.palette.text, HexColor([250, 250, 251]));
            edit_preference(
                &mut s,
                PreferenceId::LightBase,
                PreferenceValue::Text("#c0b49c".into()),
            );
            s.dispatch(UiAction::SetTheme { theme: None }).unwrap();
            s.dispatch(UiAction::SystemThemeChanged {
                theme: Theme::Light,
                accent: None,
            })
            .unwrap();
            assert_eq!(s.state.palette.bg, s.state.settings.light_base);
            let json = serde_json::to_string(&s.state.settings).unwrap();
            let restored: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(restored, s.state.settings);
            assert_eq!(restored.palette(s.state.theme, platform, None), s.state.palette);
            assert!(serde_json::from_str::<Settings>(&json.replace("#1c2c3c", "bad")).is_err());
        }
    }
    #[test]
    fn settings_openers_distinguish_the_page_list_from_explicit_destinations() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let saved = serde_json::to_value(&s.state.settings).unwrap();
            let openers = [
                (UiAction::Invoke { command: CommandId::KeyboardShortcuts }, SettingsPage::Shortcuts),
                (UiAction::Invoke { command: CommandId::About }, SettingsPage::About),
            ].into_iter().chain(SettingsPage::ALL.map(|page| (UiAction::OpenSettings { page }, page)));
            invoke(&mut s, CommandId::Settings);
            assert_eq!(s.preferences().unwrap().page, SettingsPage::Appearance);
            assert!(!s.preferences().unwrap().page_requested);
            for (action, page) in openers {
                s.dispatch(UiAction::CloseSettings).unwrap();
                s.dispatch(action).unwrap();
                let view = s.preferences().unwrap();
                assert_eq!(view.page, page, "{platform:?}");
                assert!(view.page_requested, "{platform:?}/{page:?}");
                s.dispatch(UiAction::CloseSettings).unwrap();
                invoke(&mut s, CommandId::Settings);
                let view = s.preferences().unwrap();
                assert_eq!(view.page, SettingsPage::Appearance, "{platform:?}");
                assert!(!view.page_requested, "{platform:?}");
            }
            preference(&mut s, PreferenceAction::Page { page: SettingsPage::Touch });
            assert_eq!(s.preferences().unwrap().page, SettingsPage::Touch);
            assert!(s.preferences().unwrap().page_requested);
            invoke(&mut s, CommandId::Settings);
            preference(&mut s, PreferenceAction::Search { query: "pinch".into() });
            assert!(!s.preferences().unwrap().page_requested);
            let action = s.preferences().unwrap().search_results.into_iter().find(|result|
                result.action == PreferenceAction::Page { page: SettingsPage::Touch }).unwrap().action;
            preference(&mut s, action);
            assert_eq!(s.preferences().unwrap().page, SettingsPage::Touch);
            assert!(s.preferences().unwrap().page_requested);
            invoke(&mut s, CommandId::Settings);
            preference(&mut s, PreferenceAction::Search { query: "keyboard shortcuts".into() });
            assert!(!s.preferences().unwrap().page_requested);
            let id = CommandId::Brush.shortcut_id();
            let action = s.preferences().unwrap().search_results.into_iter().find(|result|
                result.action == PreferenceAction::EditShortcut { id: id.clone() }).unwrap().action;
            preference(&mut s, action);
            let view = s.preferences().unwrap();
            assert_eq!(view.page, SettingsPage::Shortcuts);
            assert!(view.page_requested);
            assert_eq!(view.shortcut_editor.unwrap().id, id);
            invoke(&mut s, CommandId::Settings);
            preference(&mut s, PreferenceAction::EditShortcut { id });
            assert!(s.preferences().unwrap().page_requested);
            s.dispatch(UiAction::CloseSettings).unwrap();
            preference(&mut s, PreferenceAction::Reveal { id: PreferenceId::Theme });
            let view = s.preferences().unwrap();
            assert_eq!(view.page, SettingsPage::Appearance);
            assert!(view.page_requested);
            assert_eq!(view.reveal, Some(PreferenceId::Theme));
            assert_eq!(serde_json::to_value(&s.state.settings).unwrap(), saved);
            assert!(saved.get("page_requested").is_none());
            assert!(s.state.requests.is_empty());
        }
        for platform in [Platform::Gtk, Platform::Web] {
            use crate::PreferencesRoute as Route;
            let mut s = session(platform);
            s.state.workspace.layout.phone = Some(Vec::new());
            let close = crate::DialogIntent::editor(Some(crate::DialogPrimary::Close));
            invoke(&mut s, CommandId::Settings);
            let root = s.preferences().unwrap();
            assert_eq!(root.dialog, close);
            assert_eq!(root.keymap.dialog, close);
            assert_eq!(root.keymap.import_dialog, crate::DialogIntent::alert());
            assert_eq!(root.navigation.back, None);
            assert!(!root.navigation.subpage);
            assert_eq!(root.navigation.shortcuts, [Route::Root]);
            for (viewport, single) in [([412.,891.],true),([891.,412.],true),([600.,900.],false)] {
                let layout = s.state.preferences_layout(viewport,viewport[0],[126.,265.]);
                assert_eq!(layout.single_pane,single,"root {platform:?}/{viewport:?}");
                assert!(!layout.subpage,"root {platform:?}/{viewport:?}");
            }
            s.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
            let direct = s.preferences().unwrap();
            assert_eq!(direct.navigation.back,Some(PreferenceAction::PageList));
            assert!(!direct.navigation.subpage);
            for (viewport, single) in [([412.,891.],true),([891.,412.],true),([600.,900.],false)] {
                let layout = s.state.preferences_layout(viewport,viewport[0],[126.,265.]);
                assert_eq!(layout.single_pane,single,"direct {platform:?}/{viewport:?}");
                assert_eq!(layout.subpage,single,"direct {platform:?}/{viewport:?}");
            }
            preference(&mut s, direct.navigation.back.unwrap());
            assert!(!s.preferences().unwrap().page_requested);
            assert!(!s.state.preferences_layout([412.,891.],412.,[126.,265.]).subpage);
            let id = CommandId::Brush.shortcut_id();
            preference(&mut s, PreferenceAction::EditShortcut { id });
            assert_eq!(s.preferences().unwrap().shortcut_editor.unwrap().dialog,close);
            preference(&mut s, PreferenceAction::CloseShortcutEditor);
            let category = s.preferences().unwrap().shortcut_page.categories[0].id.clone();
            preference(&mut s, PreferenceAction::ShortcutCategory { id: Some(category) });
            let view = s.preferences().unwrap();
            assert_eq!(view.navigation.shortcuts,[Route::Root,Route::Category]);
            assert!(view.navigation.subpage);
            assert!(view.navigation.title.is_some());
            assert_eq!(view.navigation.back,Some(PreferenceAction::ShortcutCategory { id: None }));
            let key = s.state.settings.hold_keys(platform)[0].key.clone();
            preference(&mut s, PreferenceAction::EditModifierKey { key });
            let view = s.preferences().unwrap();
            assert_eq!(view.navigation.shortcuts,[Route::Root,Route::Category,Route::Modifier]);
            assert_eq!(view.navigation.back,Some(PreferenceAction::CloseModifierKey));
            assert_eq!(view.modifier_editor.unwrap().dialog,close);
            preference(&mut s, view.navigation.back.unwrap());
            assert_eq!(s.preferences().unwrap().navigation.shortcuts,[Route::Root,Route::Category]);
            preference(&mut s, PreferenceAction::Page { page: SettingsPage::Input });
            preference(&mut s, PreferenceAction::EditPenButton { trigger: "pen.button.primary".into() });
            let view = s.preferences().unwrap();
            assert_eq!(view.navigation.input,[Route::Root,Route::Pen]);
            assert!(view.navigation.subpage);
            assert_eq!(view.navigation.back,Some(PreferenceAction::ClosePenButton));
            assert_eq!(view.pen_button_editor.unwrap().dialog,close);
            preference(&mut s, view.navigation.back.unwrap());
            assert_eq!(s.preferences().unwrap().navigation.input,[Route::Root]);
            preference(&mut s, PreferenceAction::OpenPenButtonPicker { trigger: "pen.button.primary".into(), category: None });
            assert_eq!(s.preferences().unwrap().shortcut_page.picker.unwrap().dialog,close);
            assert!(s.state.requests.is_empty());
        }
    }
    #[test]
    fn settings_navigation_validation_and_autosave_are_shared() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Settings);
            preference(
                &mut s,
                PreferenceAction::Page {
                    page: SettingsPage::Input,
                },
            );
            assert!(s.state.requests.is_empty());
            for value in ["abc", "NaN", "65", "-1"] {
                edit_preference(
                    &mut s,
                    PreferenceId::PredictionHorizon,
                    PreferenceValue::Text(value.into()),
                );
                assert!(s.preferences().unwrap().error.is_some());
                assert_eq!(s.state.settings.prediction_ms, 16.0);
                assert!(
                    s.state.requests.is_empty(),
                    "invalid edits never reach storage"
                );
            }
            edit_preference(
                &mut s,
                PreferenceId::PredictionHorizon,
                PreferenceValue::Text("64".into()),
            );
            assert_eq!(
                s.state.settings.feedback_config().prediction_horizon_micros,
                64_000
            );
            assert!(s.preferences().unwrap().error.is_none());
            assert_eq!(s.state.requests.len(), 1);
            edit_preference(
                &mut s,
                PreferenceId::PredictionHorizon,
                PreferenceValue::Text("64".into()),
            );
            assert_eq!(
                s.state.requests.len(),
                1,
                "unchanged values do not write again"
            );
            assert_eq!(s.preferences().unwrap().page, SettingsPage::Input);
            preference(
                &mut s,
                PreferenceAction::EditShortcut {
                    id: CommandId::Brush.shortcut_id(),
                },
            );
            assert!(s.preferences().unwrap().shortcut_editor.is_some());
            preference(
                &mut s,
                PreferenceAction::Page {
                    page: SettingsPage::Touch,
                },
            );
            assert!(s.preferences().unwrap().shortcut_editor.is_none());
            assert_eq!(
                s.state.requests.len(),
                1,
                "navigation does not write settings"
            );
            s.dispatch(UiAction::CloseSettings).unwrap();
            assert_eq!(s.state.settings.prediction_ms, 64.0);
            assert_eq!(s.state.requests.len(), 1, "Done only dismisses");
            invoke(&mut s, CommandId::Settings);
            assert_eq!(s.state.settings.prediction_ms, 64.0);
        }
    }
    #[test]
    fn settings_sliders_use_core_ranges_steps_and_dependencies() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Settings);
            for row in s
                .preferences()
                .unwrap()
                .pages
                .into_iter()
                .flat_map(|p| p.groups)
                .flat_map(|g| g.rows)
            {
                let PreferenceKind::Number { control, .. } = row.kind else {
                    continue;
                };
                let resolved = control
                    .resolve(control.min, NumericOperation::Position { position: 0.37 })
                    .unwrap()
                    .value as f32;
                edit_preference(&mut s, row.id, PreferenceValue::Number(resolved));
                assert!(s.preferences().unwrap().error.is_none());
                let actual = s
                    .preferences()
                    .unwrap()
                    .pages
                    .into_iter()
                    .flat_map(|p| p.groups)
                    .flat_map(|g| g.rows)
                    .find(|r| r.id == row.id)
                    .unwrap();
                let PreferenceKind::Number { value, .. } = actual.kind else {
                    unreachable!()
                };
                assert_eq!(value, resolved);
                for value in [control.min as f32, control.max as f32] {
                    edit_preference(&mut s, row.id, PreferenceValue::Number(value));
                    assert!(s.preferences().unwrap().error.is_none());
                }
                let saved = s.state.settings.clone();
                let requests = s.state.requests.len();
                for value in [
                    (control.max + 1.0) as f32,
                    (control.min - 1.0) as f32,
                    f32::NAN,
                ] {
                    edit_preference(&mut s, row.id, PreferenceValue::Number(value));
                    assert!(s.preferences().unwrap().error.is_some());
                    assert_eq!(s.state.settings, saved);
                    assert_eq!(s.state.requests.len(), requests);
                }
            }
            edit_preference(&mut s, PreferenceId::Feedback, PreferenceValue::Bool(false));
            let saved = s.state.settings.clone();
            preference(
                &mut s,
                PreferenceAction::Edit {
                    id: PreferenceId::PredictionHorizon,
                    value: PreferenceValue::Number(20.0),
                },
            );
            assert!(s.preferences().unwrap().error.is_some());
            assert_eq!(s.state.settings, saved);
            preference(
                &mut s,
                PreferenceAction::Edit {
                    id: PreferenceId::Theme,
                    value: PreferenceValue::Number(1.5),
                },
            );
            assert!(s.preferences().unwrap().error.is_some());
        }
    }

    #[test]
    fn settings_type_to_search_is_shared_and_preserves_native_editing() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Settings);
            let settings = s.state.settings.clone();
            for character in ["P", "r", "é", "s", "s"] {
                assert!(key(&mut s, character, true, false, false).handled);
                key(&mut s, character, false, false, false);
            }
            let view = s.preferences().unwrap();
            assert_eq!(view.query, "Préss");
            assert_eq!(view.search_focus, 5);
            assert!(view.searching);
            for (name, command, editing) in [
                ("x", false, true),
                ("c", true, false),
                ("Dead", false, false),
                ("ArrowLeft", false, false),
                (" ", false, false),
            ] {
                assert!(!key(&mut s, name, true, command, editing).handled);
                key(&mut s, name, false, command, editing);
            }
            s.input(UiInput::Key {
                latin: None,
                key: "x".into(),
                pressed: true,
                repeat: false,
                modifiers: Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
                editing: false,
                divider: None,
            })
            .unwrap();
            assert_eq!(s.preferences().unwrap().query, "Préss");
            assert_eq!(s.preferences().unwrap().search_focus, 5);
            preference(
                &mut s,
                PreferenceAction::EditShortcut {
                    id: CommandId::Brush.shortcut_id(),
                },
            );
            key(&mut s, "b", true, false, false);
            assert!(s.preferences().unwrap().query.is_empty());
            preference(
                &mut s,
                PreferenceAction::BeginShortcut {
                    id: CommandId::Brush.shortcut_id(),
                },
            );
            key(&mut s, "w", true, false, false);
            assert!(s.preferences().unwrap().capture.unwrap().chord.is_some());
            assert!(s.preferences().unwrap().query.is_empty());
            assert_eq!(
                s.state.settings, settings,
                "search must not change saved settings"
            );
        }
    }

    #[test]
    fn android_persistent_search_returns_to_categories_when_empty() {
        let mut s = session(Platform::Android);
        invoke(&mut s, CommandId::Settings);
        for query in ["", "   ", "prediction", ""] {
            preference(
                &mut s,
                PreferenceAction::Search {
                    query: query.into(),
                },
            );
            assert_eq!(s.preferences().unwrap().searching, !query.trim().is_empty());
        }
        s.set_platform(Platform::Gtk);
        preference(&mut s, PreferenceAction::ToggleSearch { open: true });
        assert!(
            s.preferences().unwrap().searching,
            "Desktop keeps its explicit search view"
        );
    }

    #[test]
    fn about_links_are_shared_searchable_and_read_only() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Ios, Platform::Mac, Platform::Windows] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Settings);
            preference(&mut s, PreferenceAction::Page { page: SettingsPage::About });
            let view = s.preferences().unwrap();
            let about = view
                .pages
                .iter()
                .find(|p| p.id == SettingsPage::About)
                .unwrap();
            let links: Vec<_> = about
                .groups
                .iter()
                .flat_map(|g| &g.rows)
                .filter_map(|r| {
                    if let PreferenceKind::Link { label, url } = &r.kind {
                        Some((r.title.as_str(), label.as_str(), url.as_str()))
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                links,
                [
                    ("Website", "capycanvas.art", "https://capycanvas.art/"),
                    (
                        "Source code",
                        "github.com/capyatelier/capycanvas",
                        "https://github.com/capyatelier/capycanvas"
                    ),
                ]
            );
            for id in [PreferenceId::Website, PreferenceId::SourceCode] {
                edit_preference(&mut s, id, PreferenceValue::Choice(0));
                assert!(s.preferences().unwrap().error.is_some());
                assert_eq!(s.state.settings, Settings::default());
            }
            preference(
                &mut s,
                PreferenceAction::Search {
                    query: "github".into(),
                },
            );
            let view = s.preferences().unwrap();
            assert_eq!(view.page, SettingsPage::About);
            assert_eq!(
                view.search_results
                    .iter()
                    .map(|r| r.title.as_str())
                    .collect::<Vec<_>>(),
                ["Source code"]
            );
        }
    }
    #[test]
    fn preferences_metadata_search_dependencies_and_deep_links() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Settings);
        assert_eq!(s.preferences().unwrap().pages.len(), 6);
        let rows = |s: &UiSession<Recorder>| {
            s.preferences()
                .unwrap()
                .pages
                .into_iter()
                .flat_map(|p| p.groups)
                .flat_map(|g| g.rows)
                .collect::<Vec<_>>()
        };
        assert!(
            !rows(&s)
                .iter()
                .find(|r| r.id == PreferenceId::PlatformPrediction)
                .unwrap()
                .enabled
        );
        edit_preference(&mut s, PreferenceId::PanSpeed, PreferenceValue::Number(1.7));
        invoke(&mut s, CommandId::KeyboardShortcuts);
        assert_eq!(s.preferences().unwrap().page, SettingsPage::Shortcuts);
        assert_eq!(s.state.settings.pan_speed, 1.7);
        preference(
            &mut s,
            PreferenceAction::Search {
                query: "pan speed".into(),
            },
        );
        let view = s.preferences().unwrap();
        assert_eq!(
            view.page,
            SettingsPage::Shortcuts,
            "search does not replace the content page"
        );
        assert_eq!(view.search_results.len(), 1);
        assert_eq!(view.search_results[0].title, "Scroll pan speed");
        preference(&mut s, view.search_results[0].action.clone());
        assert_eq!(s.preferences().unwrap().page, SettingsPage::Input);
        preference(
            &mut s,
            PreferenceAction::Search {
                query: "no-such-preference".into(),
            },
        );
        assert!(s.preferences().unwrap().empty);
        preference(
            &mut s,
            PreferenceAction::Page {
                page: SettingsPage::Input,
            },
        );
        assert!(s.preferences().unwrap().query.is_empty());
        assert!(!s.preferences().unwrap().empty);
        edit_preference(&mut s, PreferenceId::Feedback, PreferenceValue::Bool(false));
        assert!(
            !rows(&s)
                .iter()
                .find(|r| r.id == PreferenceId::PredictionHorizon)
                .unwrap()
                .enabled
        );
        let before = s.state.settings.clone();
        edit_preference(
            &mut s,
            PreferenceId::PredictionHorizon,
            PreferenceValue::Number(20.0),
        );
        assert!(s.preferences().unwrap().error.is_some());
        assert_eq!(s.state.settings, before);
        edit_preference(
            &mut s,
            PreferenceId::PanSpeed,
            PreferenceValue::Number(f32::NAN),
        );
        assert_eq!(s.state.settings, before);
        edit_preference(&mut s, PreferenceId::Theme, PreferenceValue::Choice(99));
        assert_eq!(s.state.settings, before);
        s.set_platform(Platform::Web);
        assert!(
            rows(&s)
                .iter()
                .any(|r| r.id == PreferenceId::PlatformPrediction)
        );
    }
    #[test]
    fn stationary_lasso_contacts_preserve_selection_history_and_save_readiness() {
        for tool in [LayerCanvasTool::Select, LayerCanvasTool::LassoFill] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::SelectAll);
            layer(&mut s, LayerAction::New { group: false, clipped: false, });
            invoke(&mut s, CommandId::Undo);
            layer(&mut s, LayerAction::Tool { tool });
            let selection = s.engine.document().working.selection.clone();
            let checkpoint = s.engine.checkpoint();
            let mut sequence = 0;
            for moves in [0, 1, 20] {
                let phases = std::iter::once(PenPhase::Down)
                    .chain(std::iter::repeat_n(PenPhase::Move, moves))
                    .chain([PenPhase::Up, PenPhase::Up]);
                for phase in phases {
                    sequence += 1;
                    let mut sample = event(&s, sequence, phase, 1.);
                    sample.surface_position = Point { x: 300., y: 300. };
                    s.pen(sample);
                }
                assert!(
                    s.state.host_error.is_none(),
                    "A stationary lasso must not report a canvas error: {:?}",
                    s.state.host_error
                );
                s.frame(sequence * 10_000_000, (sequence + 1) * 10_000_000)
                    .unwrap();
                assert_eq!(s.engine.document().working.selection, selection);
                assert_eq!(s.engine.checkpoint(), checkpoint);
                assert!(
                    s.engine.can_redo(),
                    "An empty contact preserves the preceding Redo"
                );
                s.require_document_snapshot_idle().unwrap();
            }
            // An actual enclosed path must still commit normally.
            for (phase, x, y) in [
                (PenPhase::Down, 300., 300.),
                (PenPhase::Move, 400., 300.),
                (PenPhase::Move, 400., 400.),
                (PenPhase::Move, 300., 400.),
                (PenPhase::Up, 300., 300.),
            ] {
                sequence += 1;
                let mut sample = event(&s, sequence, phase, 1.);
                sample.surface_position = Point { x, y };
                s.pen(sample);
            }
            assert!(s.state.host_error.is_none());
            s.frame(sequence * 10_000_000, (sequence + 1) * 10_000_000)
                .unwrap();
            if tool == LayerCanvasTool::Select {
                assert_ne!(s.engine.document().working.selection, selection);
            } else {
                assert_ne!(s.engine.checkpoint(), checkpoint);
            }
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.document().working.selection, selection);
            s.require_document_snapshot_idle().unwrap();
        }
    }

    #[test]
    fn predicted_samples_never_enter_nonpainting_gestures() {
        for tool in [
            LayerCanvasTool::Move,
            LayerCanvasTool::Select,
            LayerCanvasTool::LassoFill,
        ] {
            let mut s = session(Platform::Gtk);
            s.layer_interaction.tool = tool;
            s.input_pending = false;
            let mut predicted = event(&s, 1, PenPhase::Move, 0.5);
            predicted.flags = SampleFlags::PREDICTED;
            s.pen(predicted);
            assert!(!s.input_pending);
            assert!(s.layer_interaction.path.is_empty());
            assert!(!s.eyedropper.busy());
        }
    }

    #[test]
    fn new_drawings_take_the_windows_prediction_policy() {
        for platform in [
            Platform::Ios,
            Platform::Mac,
            Platform::Android,
            Platform::Web,
            Platform::Windows,
        ] {
            for available in [false, true] {
                for native in [false, true] {
                    for milliseconds in [64., 0.] {
                        let mut window = session(platform);
                        window.set_platform_prediction_available(available);
                        window
                            .apply_settings(Settings {
                                platform_prediction: native,
                                prediction_ms: milliseconds,
                                ..Default::default()
                            })
                            .unwrap();
                        let mut s = UiSession::from_project(
                            Recorder::default(),
                            new_drawing(1024, 768, &Localizer::shared(UiLanguage::English)).unwrap(),
                            None,
                            window.state.camera.viewport,
                            Platform::Gtk,
                        )
                        .unwrap();
                        s.inherit_window_state(&window).unwrap();
                        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
                        let uses_native = native && available && platform != Platform::Mac;
                        let mut last = event(&s, 1, PenPhase::Down, 0.8);
                        for index in 0..101 {
                            last.timestamp_ns = 1_000_000_000 + index * 10_000_000;
                            last.sequence = index + 1;
                            last.surface_position = Point {
                                x: 300. + index as f32 * 4.,
                                y: 450.,
                            };
                            last.phase = if index == 0 {
                                PenPhase::Down
                            } else {
                                PenPhase::Move
                            };
                            s.pen(last);
                            // Native prediction bends upward, making source
                            // selection distinguishable from extrapolation.
                            let predicted = PenEvent {
                                timestamp_ns: last.timestamp_ns + 8_000_000,
                                surface_position: Point {
                                    x: last.surface_position.x + 3.2,
                                    y: 446.,
                                },
                                phase: PenPhase::Move,
                                flags: SampleFlags::PREDICTED,
                                ..last
                            };
                            s.pen(predicted);
                            s.renderer_mut().recorded_dabs.clear();
                            s.frame(last.timestamp_ns, predicted.timestamp_ns).unwrap();
                        }
                        let metrics = s.engine.metrics();
                        let tip = s.renderer_mut().recorded_dabs.last().unwrap().center;
                        let [a, b, c, d, x, y] = s.state.camera.document_to_surface();
                        let tip = Point {
                            x: a * tip.x + c * tip.y + x,
                            y: b * tip.x + d * tip.y + y,
                        };
                        let tracks_policy = if uses_native {
                            (700. ..=703.2).contains(&tip.x) && (445.7 ..=449.).contains(&tip.y)
                        } else if milliseconds == 0. {
                            (tip.x - 700.).abs() < 0.3 && (tip.y - 450.).abs() < 0.3
                        } else {
                            // Adaptive lookahead may shorten the requested
                            // 64 ms. It must still exceed the default 8 ms
                            // and stay inside the receiving window's limit.
                            (716. ..=725.9).contains(&tip.x) && (tip.y - 450.).abs() < 0.3
                        };
                        assert!(tracks_policy,
                            "{platform:?} available={available} native={native} saved={milliseconds}ms: tip={tip:?}");
                        assert_eq!(metrics.platform_prediction_frames > 0, uses_native);
                        assert_eq!(
                            metrics.engine_prediction_frames > 0,
                            !uses_native && milliseconds > 0.
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn native_prediction_order_dependencies_and_runtime_follow_capability_on_every_host() {
        for (platform, title, supported) in [
            (Platform::Gtk, "Use Linux stroke prediction", false),
            (Platform::Windows, "Use Windows stroke prediction", true),
            (Platform::Mac, "Use macOS stroke prediction", false),
            (Platform::Ios, "Use iPadOS stroke prediction", true),
            (Platform::Android, "Use Android stroke prediction", true),
            (Platform::Web, "Use browser stroke prediction", true),
        ] {
            let mut s = session(platform);
            let settings = Settings {
                prediction_ms: 23.0,
                ..Settings::default()
            };
            s.dispatch(UiAction::RestoreSettings {
                settings: Box::new(settings.clone()),
            })
            .unwrap();
            invoke(&mut s, CommandId::Settings);
            s.set_platform_prediction_available(true);
            let rows = s
                .preferences()
                .unwrap()
                .pages
                .into_iter()
                .find(|p| p.id == SettingsPage::Input)
                .unwrap()
                .groups
                .into_iter()
                .flat_map(|g| g.rows)
                .collect::<Vec<_>>();
            let index = rows
                .iter()
                .position(|r| r.id == PreferenceId::Feedback)
                .unwrap();
            assert_eq!(rows[index + 1].id, PreferenceId::PlatformPrediction);
            assert_eq!(rows[index + 1].title, title);
            assert_eq!(rows[index + 1].enabled, supported);
            {
                let id = PreferenceId::PredictionHorizon;
                let row = &rows[index + 2];
                assert_eq!(row.id, id);
                let PreferenceKind::Number { control, value } = &row.kind else {
                    panic!("Prediction amount must be numeric");
                };
                assert_eq!(control.kind, NumericKind::Slider);
                assert_eq!(control.unit, "ms");
                assert_eq!((control.min, control.max, control.step), (0.0, 64.0, 1.0));
                assert_eq!(*value, 23.0);
                assert_eq!(row.enabled, !supported);
                assert_eq!(row.reset.as_ref().unwrap().enabled, !supported);
                if supported {
                    for action in [
                        PreferenceAction::Edit {
                            id,
                            value: PreferenceValue::Number(0.0),
                        },
                        PreferenceAction::Reset { id },
                    ] {
                        preference(&mut s, action);
                        assert!(s.preferences().unwrap().error.is_some());
                        assert_eq!(s.state.settings, settings);
                    }
                }
            }
            let config = s
                .state
                .settings
                .feedback_config_for(s.state.platform, s.platform_prediction_available());
            assert_eq!(config.use_platform_prediction, supported);
            assert_eq!(
                config.prediction_horizon_micros,
                if supported { 8_000 } else { 23_000 }
            );
            if supported {
                edit_preference(
                    &mut s,
                    PreferenceId::PlatformPrediction,
                    PreferenceValue::Bool(false),
                );
                let config = s
                    .state
                    .settings
                    .feedback_config_for(s.state.platform, s.platform_prediction_available());
                assert!(!config.use_platform_prediction);
                assert_eq!(config.prediction_horizon_micros, 23_000);
                edit_preference(
                    &mut s,
                    PreferenceId::PredictionHorizon,
                    PreferenceValue::Number(12.0),
                );
                assert_eq!(s.state.settings.prediction_ms, 12.0);
            }
        }
    }

    #[test]
    fn native_prediction_capability_disables_controls_without_changing_saved_choice() {
        let mut s = session(Platform::Android);
        invoke(&mut s, CommandId::Settings);
        let row = |s: &UiSession<Recorder>| {
            s.preferences()
                .unwrap()
                .pages
                .into_iter()
                .flat_map(|p| p.groups)
                .flat_map(|g| g.rows)
                .find(|r| r.id == PreferenceId::PlatformPrediction)
                .unwrap()
        };
        assert!(
            !row(&s).enabled,
            "Android waits for a host capability report"
        );
        assert!(s.state.settings.platform_prediction);
        s.state.requests.clear();
        s.set_platform_prediction_available(true);
        assert!(row(&s).enabled);
        assert_eq!(row(&s).title, "Use Android stroke prediction");
        assert!(
            s.state.requests.is_empty(),
            "Capability is not a saved setting"
        );

        edit_preference(
            &mut s,
            PreferenceId::PlatformPrediction,
            PreferenceValue::Bool(false),
        );
        assert!(!s.state.settings.feedback_config().use_platform_prediction);
        let saved = s.state.settings.clone();
        s.state.requests.clear();
        s.set_platform_prediction_available(false);
        assert!(!row(&s).enabled);
        assert!(!row(&s).reset.unwrap().enabled);
        assert_eq!(s.state.settings, saved);
        assert!(s.state.requests.is_empty());
        for action in [
            PreferenceAction::Edit {
                id: PreferenceId::PlatformPrediction,
                value: PreferenceValue::Bool(true),
            },
            PreferenceAction::Reset {
                id: PreferenceId::PlatformPrediction,
            },
        ] {
            preference(&mut s, action);
            assert!(s.preferences().unwrap().error.is_some());
            assert_eq!(s.state.settings, saved);
            assert!(s.state.requests.is_empty());
        }
        s.dispatch(UiAction::CloseSettings).unwrap();
        invoke(&mut s, CommandId::Settings);
        assert!(
            !row(&s).enabled,
            "Reopening settings retains device capability"
        );
        s.set_platform_prediction_available(true);
        assert!(row(&s).enabled);
        assert_eq!(s.state.settings, saved);
        edit_preference(
            &mut s,
            PreferenceId::PlatformPrediction,
            PreferenceValue::Bool(true),
        );
        assert!(s.state.settings.feedback_config().use_platform_prediction);
        edit_preference(&mut s, PreferenceId::Feedback, PreferenceValue::Bool(false));
        assert!(!row(&s).enabled, "Live preview remains the parent switch");
    }

    #[test]
    fn settings_json_is_versioned_validated_and_backwards_compatible() {
        let old: Settings =
            serde_json::from_str(r#"{"theme":null,"pan_speed":1.5,"cursor":"brush_size"}"#)
                .unwrap();
        assert_eq!(old.pan_speed, 1.5);
        let mut s = session(Platform::Gtk);
        let saved = serde_json::json!({"type": "restore_settings", "settings": &old});
        let restore: UiAction = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(serde_json::to_value(&restore).unwrap(), saved);
        s.dispatch(restore).unwrap();
        assert_eq!(s.state.settings, old);
        assert!(s.state.requests.is_empty(), "restore must not echo a save");
        for invalid in [
            Settings {
                zoom_speed: -1.0,
                ..old.clone()
            },
            Settings {
                pan_speed: -1.0,
                ..old.clone()
            },
        ] {
            let restore = serde_json::from_value(serde_json::json!({"type": "restore_settings", "settings": invalid})).unwrap();
            assert!(s.dispatch(restore).is_err());
            assert_eq!(s.state.settings, old);
        }
        assert_eq!(serde_json::from_str::<Settings>(r#"{"unknown_setting":true}"#).unwrap(), Settings::default());
        let action: UiAction = serde_json::from_str(
            r#"{"type":"preferences","action":{"type":"edit","id":"theme","value":2}}"#,
        )
        .unwrap();
        invoke(&mut s, CommandId::Settings);
        s.dispatch(action).unwrap();
        assert_eq!(s.state.settings.theme, Some(Theme::Dark));
        s.dispatch(UiAction::CloseSettings).unwrap();
        assert_eq!(s.state.requests.len(), 1);
    }
    #[test]
    fn shortcut_conflicts_require_explicit_replacement_and_update_menu_hints_immediately() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::KeyboardShortcuts);
        let target = CommandId::Brush.shortcut_id();
        record_shortcut(&mut s, &target, "y", true);
        assert_eq!(
            s.preferences()
                .unwrap()
                .capture
                .unwrap()
                .conflict
                .as_deref(),
            Some("Redo")
        );
        let before = s.state.settings.clone();
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
        assert_eq!(s.state.settings, before);
        assert!(s.preferences().unwrap().error.is_some());
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
        assert_eq!(
            s.command(CommandId::Brush).shortcut,
            "Ctrl+Y / B",
            "confirmed bindings must take effect immediately"
        );
        assert_eq!(
            s.state.settings.keys(&CommandId::Redo.shortcut_id()).len(),
            1,
            "preserve Redo's other accelerator"
        );
        s.dispatch(UiAction::CloseSettings).unwrap();
        assert_eq!(s.command(CommandId::Brush).shortcut, "Ctrl+Y / B");
        for command in &s.state.commands {
            let current = s.command(command.id);
            assert_eq!(command.bindings, current.bindings);
            assert_eq!(command.shortcut, current.shortcut);
        }
        invoke(&mut s, CommandId::Eraser);
        assert!(key(&mut s, "y", true, true, false).handled);
        assert_eq!(s.state.brush.tool, Tool::Brush);
        let saved = serde_json::to_string(&s.state.settings).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, s.state.settings);
        restored.validate().unwrap();
        invoke(&mut s, CommandId::Settings);
        preference(
            &mut s,
            PreferenceAction::ResetShortcut {
                id: CommandId::Redo.shortcut_id(),
            },
        );
        assert!(
            s.preferences().unwrap().error.is_some(),
            "reset cannot steal another shortcut"
        );
        preference(&mut s, PreferenceAction::ResetAllShortcuts);
        assert!(s.state.settings.shortcuts.is_empty());
    }
    #[test]
    fn shortcut_recording_cancel_clear_and_platform_reservations() {
        let mut s = session(Platform::Web);
        assert!(!s.command(CommandId::NewWindow).enabled);
        invoke(&mut s, CommandId::KeyboardShortcuts);
        assert!(
            !s.preferences()
                .unwrap()
                .shortcuts
                .iter()
                .any(|r| r.id == CommandId::NewWindow.shortcut_id())
        );
        let target = ToolFamily::Paint.shortcut_id().to_string();
        record_shortcut(&mut s, &target, "control", false);
        assert!(s.preferences().unwrap().capture.unwrap().chord.is_none());
        record_shortcut(&mut s, &target, "w", true);
        assert!(s.preferences().unwrap().capture.unwrap().error.is_some());
        key(&mut s, "escape", true, false, true);
        assert!(s.preferences().unwrap().capture.is_none());
        assert!(
            s.state.settings_open,
            "Escape only closes the recording sheet"
        );
        record_shortcut(&mut s, &target, "tab", false);
        let capture = s.preferences().unwrap().capture.unwrap();
        assert!(capture.error.is_none());
        assert_eq!(capture.conflict.as_deref(), Some("Zen mode"));
        preference(
            &mut s,
            PreferenceAction::EditShortcut { id: target.clone() },
        );
        preference(
            &mut s,
            PreferenceAction::RemoveShortcut {
                id: target.clone(),
                index: 0,
            },
        );
        assert!(s.state.settings.keys(&target).is_empty());
        preference(
            &mut s,
            PreferenceAction::ResetShortcut { id: target.clone() },
        );
        assert_eq!(s.state.settings.keys(&target).len(), 1);
    }
    #[test]
    fn size_shortcuts_and_momentary_pan_use_the_same_keymap() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::KeyboardShortcuts);
        record_shortcut(&mut s, "size.1.5", "k", false);
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
        let shift = KeyChord::new("shift", Modifiers::default());
        preference(&mut s, PreferenceAction::AddModifierKey);
        key(&mut s, "shift_l", true, false, false);
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
        key(&mut s, "shift_l", false, false, false);
        preference(&mut s, PreferenceAction::OpenModifierPicker { key: shift, category: None });
        preference(&mut s, PreferenceAction::ChooseAction { id: "command.Hand".into() });
        s.dispatch(UiAction::CloseSettings).unwrap();
        assert!(
            !key(&mut s, "k", true, false, true).handled,
            "native text editing wins"
        );
        key(&mut s, "k", false, false, true);
        assert!(key(&mut s, "k", true, false, false).handled);
        assert_eq!(s.state.brush.diameter, 1.5);
        assert!(key(&mut s, " ", true, false, false).pan_cursor);
        key(&mut s, " ", false, false, false);
        assert!(key(&mut s, "shift_l", true, false, false).pan_cursor);
        assert!(
            !key(&mut s, "shift_l", false, true, true).pan_cursor,
            "release clears pan even if modifiers/focus changed"
        );
    }
    #[test]
    fn typography_is_fixed() {
        assert_eq!(ui_catalog().text_size_pt, UI_TEXT_PT);
        assert_eq!(UI_TEXT_PT, 11);
    }
    #[test]
    fn saved_settings_from_any_build_restore_without_an_error_on_every_platform() {
        let saved = serde_json::to_string(&Settings {
            pan_speed: 2.0,
            ..Default::default()
        })
        .unwrap();
        for saved in [
            saved.clone(),
            saved.replacen('{', r#"{"tip_lock":true,"#, 1),
            "{".into(),
        ] {
            for platform in Platform::ALL {
                let mut s = session(platform);
                s.dispatch(UiAction::RestoreSavedSettings { saved: saved.clone() })
                    .unwrap();
                let expected = if saved == "{" { 1.0 } else { 2.0 };
                assert_eq!(s.state.settings.pan_speed, expected, "{saved}");
                assert!(
                    !s.state
                        .requests
                        .iter()
                        .any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }))
                );
            }
        }
    }
    #[test]
    fn shortcut_search_includes_current_bindings_and_modifiers_on_every_platform() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::KeyboardShortcuts);
            for query in ["z", " Z "] {
                preference(
                    &mut s,
                    PreferenceAction::SearchShortcuts {
                        query: query.into(),
                    },
                );
                preference(
                    &mut s,
                    PreferenceAction::Search {
                        query: query.into(),
                    },
                );
                let view = s.preferences().unwrap();
                for command in [
                    CommandId::Undo,
                    CommandId::Redo,
                    CommandId::UndoWorkspace,
                    CommandId::RedoWorkspace,
                ] {
                    let id = command.shortcut_id();
                    assert!(
                        view.shortcuts.iter().any(|r| r.id == id && r.visible),
                        "{platform:?}: {query} must find {id}"
                    );
                    assert!(view.search_results.iter().any(|r| matches!(&r.action, PreferenceAction::EditShortcut { id: found } if *found == id)));
                }
            }
            let command_key = if platform.apple() { "⌘" } else { "ctrl" };
            preference(
                &mut s,
                PreferenceAction::SearchShortcuts {
                    query: format!("{command_key}+z"),
                },
            );
            let view = s.preferences().unwrap();
            assert!(
                view.shortcuts
                    .iter()
                    .any(|r| r.id == CommandId::Undo.shortcut_id() && r.visible)
            );
            assert!(
                !view
                    .shortcuts
                    .iter()
                    .find(|r| r.id == CommandId::ZenMode.shortcut_id())
                    .unwrap()
                    .visible
            );
            let id = CommandId::Brush.shortcut_id();
            preference(&mut s, PreferenceAction::EditShortcut { id: id.clone() });
            record_shortcut(&mut s, &id, "q", false);
            preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
            preference(
                &mut s,
                PreferenceAction::SearchShortcuts { query: "q".into() },
            );
            assert!(
                s.preferences()
                    .unwrap()
                    .shortcuts
                    .iter()
                    .find(|r| r.id == id)
                    .unwrap()
                    .visible
            );
            preference(&mut s, PreferenceAction::ResetShortcut { id: id.clone() });
            assert!(
                !s.preferences()
                    .unwrap()
                    .shortcuts
                    .iter()
                    .find(|r| r.id == id)
                    .unwrap()
                    .visible,
                "Search must not retain removed bindings"
            );
        }
    }

    #[test]
    fn shortcut_modified_tracks_binding_sets_not_saved_override_presence() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::KeyboardShortcuts);
        let id = ToolFamily::Paint.shortcut_id().to_string();
        preference(&mut s, PreferenceAction::EditShortcut { id: id.clone() });
        let modified = |s: &UiSession<Recorder>| {
            let view = s.preferences().unwrap();
            let modified = view.shortcuts.iter().find(|r| r.id == id).unwrap().modified;
            assert_eq!(view.shortcut_editor.unwrap().modified, modified);
            modified
        };
        assert!(!modified(&s));
        record_shortcut(&mut s, &id, "k", false);
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
        assert!(modified(&s));
        preference(
            &mut s,
            PreferenceAction::RemoveShortcut {
                id: id.clone(),
                index: 1,
            },
        );
        assert!(s.state.settings.shortcuts.contains_key(&id));
        assert!(
            !modified(&s),
            "Removing the extra binding restores the default"
        );
        preference(
            &mut s,
            PreferenceAction::RemoveShortcut {
                id: id.clone(),
                index: 0,
            },
        );
        assert!(modified(&s));
        assert_eq!(
            s.preferences()
                .unwrap()
                .shortcuts
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .shortcut,
            "Disabled"
        );
        record_shortcut(&mut s, &id, "b", false);
        preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
        assert!(
            !modified(&s),
            "Re-recording the default clears the indicator"
        );
        let redo = CommandId::Redo.shortcut_id();
        let mut reversed = s.state.settings.keys(&redo);
        reversed.reverse();
        s.state.settings.shortcuts.insert(redo.clone(), reversed);
        assert!(
            !s.preferences()
                .unwrap()
                .shortcuts
                .iter()
                .find(|r| r.id == redo)
                .unwrap()
                .modified,
            "Reordering alternatives doesn't customize the binding set"
        );
    }

    #[test]
    fn shortcut_editor_preserves_alternatives_and_owns_search_limits_and_defaults() {
        for platform in [Platform::Gtk, Platform::Web] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::KeyboardShortcuts);
            let id = ToolFamily::Paint.shortcut_id().to_string();
            preference(&mut s, PreferenceAction::EditShortcut { id: id.clone() });
            let editor = s.preferences().unwrap().shortcut_editor.unwrap();
            assert_eq!(editor.bindings, ["B"]);
            assert_eq!(editor.defaults, ["B"]);
            for name in ["j", "k", "l"] {
                record_shortcut(&mut s, &id, name, false);
                preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
                assert!(s.preferences().unwrap().error.is_none());
            }
            let view = s.preferences().unwrap();
            assert_eq!(
                view.shortcut_editor.as_ref().unwrap().bindings,
                ["B", "J", "K", "L"]
            );
            assert!(!view.shortcut_editor.unwrap().can_add);
            preference(&mut s, PreferenceAction::BeginShortcut { id: id.clone() });
            assert!(s.preferences().unwrap().capture.is_none());
            preference(
                &mut s,
                PreferenceAction::RemoveShortcut {
                    id: id.clone(),
                    index: 2,
                },
            );
            assert_eq!(
                s.preferences().unwrap().shortcut_editor.unwrap().bindings,
                ["B", "J", "L"]
            );
            record_shortcut(&mut s, &id, "j", false);
            let before = s.state.settings.clone();
            preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
            assert_eq!(s.state.settings, before, "duplicate addition is atomic");
            preference(&mut s, PreferenceAction::CancelShortcut);
            preference(&mut s, PreferenceAction::ResetShortcut { id });
            assert_eq!(
                s.preferences().unwrap().shortcut_editor.unwrap().bindings,
                ["B"]
            );
            preference(&mut s, PreferenceAction::CloseShortcutEditor);
            preference(
                &mut s,
                PreferenceAction::SearchShortcuts {
                    query: "eraser".into(),
                },
            );
            assert!(
                s.preferences()
                    .unwrap()
                    .shortcuts
                    .iter()
                    .filter(|r| r.visible)
                    .all(|r| r.label.to_lowercase().contains("eraser"))
            );
            preference(
                &mut s,
                PreferenceAction::Page {
                    page: SettingsPage::Input,
                },
            );
            edit_preference(
                &mut s,
                PreferenceId::PredictionHorizon,
                PreferenceValue::Number(64.0),
            );
            assert!(s.preferences().unwrap().error.is_none());
            s.state.settings.feedback_config().validate().unwrap();
            let before = s.state.settings.clone();
            edit_preference(
                &mut s,
                PreferenceId::PredictionHorizon,
                PreferenceValue::Number(65.0),
            );
            assert!(s.preferences().unwrap().error.is_some());
            assert_eq!(s.state.settings, before);
        }
    }
    #[test]
    fn applied_settings_emit_durable_host_requests_and_configure_input() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::NewWindow);
        let first = s.state.requests[0].id;
        invoke(&mut s, CommandId::Settings);
        edit_preference(&mut s, PreferenceId::PanSpeed, PreferenceValue::Number(2.0));
        edit_preference(
            &mut s,
            PreferenceId::PredictionHorizon,
            PreferenceValue::Number(4.0),
        );
        s.dispatch(UiAction::CloseSettings).unwrap();
        assert_eq!(
            s.state.settings.feedback_config().prediction_horizon_micros,
            4000
        );
        assert_eq!(s.state.requests.len(), 3);
        assert!(matches!(
            s.state.requests[0].kind,
            HostRequestKind::NewWindow
        ));
        assert!(matches!(
            s.state.requests[1].kind,
            HostRequestKind::SaveSettings { .. }
        ));
        let start = s.state.camera.translation;
        s.scroll([100.0; 2], [10.0, 20.0], 1.0, false, false)
            .unwrap();
        assert_eq!(
            s.state.camera.translation,
            [start[0] - 20.0, start[1] - 40.0]
        );
        s.dispatch(UiAction::CompleteRequest {
            id: first,
            error: Some("Window unavailable".into()),
        })
        .unwrap();
        assert_eq!(s.state.requests.len(), 2);
        assert_eq!(s.state.host_error.as_deref(), Some("Window unavailable"));
        assert!(
            s.dispatch(UiAction::CompleteRequest {
                id: first,
                error: None
            })
            .is_err()
        );
    }

    #[test]
    fn camera_and_viewport_changes_reuse_the_document_composite() {
        let mut app = session(Platform::Gtk);
        app.frame(0, 8_000_000).unwrap();
        assert_eq!(app.engine.backend().composites, 1);
        app.gesture([200.0, 200.0], [250.0, 300.0], 1.25, 0.4)
            .unwrap();
        app.frame(8_000_000, 16_000_000).unwrap();
        app.set_viewport([800.0, 700.0], [800, 700]).unwrap();
        app.frame(16_000_000, 24_000_000).unwrap();
        assert_eq!(app.engine.backend().composites, 1);
        assert_eq!(app.engine.backend().dabs, 0);
    }
    #[test]
    fn layers_commands_and_undo_have_one_source_of_truth() {
        let mut app = session(Platform::Gtk);
        invoke(&mut app, CommandId::AddLayer);
        let id = occurrence_token(app.engine.document().working.occurrence.unwrap());
        assert_eq!(app.state.layers.len(), 3);
        assert!(app.state.layers[0].selected);
        assert!(app.command(CommandId::DeleteLayer).enabled);
        invoke(&mut app, CommandId::Undo);
        assert_eq!(
            app.state.layers.len(),
            2,
            "New layer is one undo step, selection is navigation"
        );
        assert!(app.command(CommandId::Redo).enabled);
        invoke(&mut app, CommandId::Redo);
        app.dispatch(UiAction::SelectLayer { id }).unwrap();
        app.dispatch(UiAction::SetLayerVisibility { id, visible: false })
            .unwrap();
        assert!(!app.state.layers[0].visible);
        invoke(&mut app, CommandId::Undo);
        assert!(app.state.layers[0].visible);
        app.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
        assert!(
            app.command(CommandId::Redo).enabled,
            "Selecting a layer preserves redo"
        );
        app.dispatch(UiAction::SelectLayer { id }).unwrap();
        invoke(&mut app, CommandId::LowerLayer);
        assert_eq!(app.state.layers[1].id, id);
        assert!(!app.command(CommandId::LowerLayer).enabled);
        assert_eq!(app.state.layers.last().unwrap().id, 2);
        app.dispatch(UiAction::SetLayerOpacity {
            id: Some(id),
            opacity: 0.35,
        })
        .unwrap();
        assert_eq!(app.state.layers[1].opacity, 0.35);
        invoke(&mut app, CommandId::DeleteLayer);
        assert_eq!(app.state.layers.len(), 2);
        assert!(app.state.layers.iter().any(|l| l.selected && l.id == 2));
    }
    #[test]
    fn layer_footer_follows_retained_command_availability() {
        for platform in Platform::ALL {
            let mut app = session(platform);
            let enabled = |app: &UiSession<Recorder>| app.state.layer_tools.footer.iter()
                .find(|slot| slot.button == LayerFooterButton::NewLayer).unwrap().item.enabled;
            assert!(enabled(&app));
            app.set_workspace_read_only(true);
            assert!(!enabled(&app), "{platform:?}: a locked workspace disables the footer");
            app.set_workspace_read_only(false);
            assert!(enabled(&app), "{platform:?}: unlocking restores the footer");
            let command_buttons = |app: &UiSession<Recorder>| app.state.layer_tools.footer.iter()
                .filter(|slot| matches!(slot.button, LayerFooterButton::NewLayer | LayerFooterButton::NewVectorLayer
                    | LayerFooterButton::NewGroup | LayerFooterButton::NewSelectionLayer | LayerFooterButton::ImportImage))
                .map(|slot| (slot.button, slot.item.enabled)).collect::<Vec<_>>();
            let footer = command_buttons(&app);
            app.pen(event(&app, 1, PenPhase::Down, 0.5));
            assert!(!app.command(CommandId::AddLayer).enabled);
            app.refresh_layer_presentation();
            assert_eq!(command_buttons(&app), footer, "{platform:?}: canvas locks preserve retained command styling");
            app.pen(event(&app, 2, PenPhase::Cancel, 0.));
            app.frame(20_000_000, 28_000_000).unwrap();
            assert!(enabled(&app));
        }
    }
    #[test]
    fn pen_uses_camera_and_pressure_without_ui_updates_per_move() {
        let mut app = session(Platform::Gtk);
        customize(&mut app, CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None });
        customize(&mut app, CustomizationAction::PickerSelect { control: ToolbarControl::Command { command: CommandId::Hand }, selected: true });
        customize(&mut app, CustomizationAction::ConfirmTools);
        let commands = app.state.commands.clone();
        let tiles = serde_json::to_value(app.panel_view(Panel::Toolbar).unwrap()).unwrap();
        assert!(
            !commands
                .iter()
                .find(|c| c.id == CommandId::Undo)
                .unwrap()
                .enabled
        );
        assert!(
            !commands
                .iter()
                .find(|c| c.id == CommandId::FillSelection)
                .unwrap()
                .enabled
        );
        app.pen(event(&app, 1, PenPhase::Down, 0.2));
        assert!(!app.command(CommandId::AddLayer).enabled);
        assert!(app.dispatch(UiAction::SelectLayer { id: 1 }).is_ok());
        let change = app.frame(10_000_000, 18_000_000).unwrap();
        assert_eq!(change.regions & regions::COMMANDS, 0, "pen-down must not restyle commands");
        assert_eq!(app.state.commands, commands);
        assert_eq!(
            serde_json::to_value(app.panel_view(Panel::Toolbar).unwrap()).unwrap(),
            tiles
        );
        let hand = app
            .state
            .workspace
            .layout
            .panel(Panel::Toolbar)
            .unwrap()
            .tiles()
            .iter()
            .find(|t| {
                t.control
                    == ToolbarControl::Command {
                        command: CommandId::Hand,
                    }
            })
            .unwrap()
            .id;
        assert!(
            app.dispatch(UiAction::ActivateTile {
                panel: Panel::Toolbar,
                tile: hand
            })
            .is_err()
        );
        assert!(
            app.dispatch(UiAction::Invoke {
                command: CommandId::Undo
            })
            .is_err()
        );
        assert!(
            app.engine.has_active_stroke(),
            "blocked actions preserve the stroke"
        );
        app.pen(event(&app, 2, PenPhase::Move, 0.8));
        let change = app.frame(20_000_000, 28_000_000).unwrap();
        assert_eq!(change.regions, 0);
        assert!(change.canvas_wake);
        assert_eq!(app.state.commands, commands);
        app.pen(event(&app, 3, PenPhase::Up, 0.5));
        let change = app.frame(30_000_000, 38_000_000).unwrap();
        assert_eq!(change.regions & regions::DOCUMENT, 0);
        let change = app.frame(62_000_000, 70_000_000).unwrap();
        assert_ne!(change.regions & regions::DOCUMENT, 0);
        assert!(app.command(CommandId::Undo).enabled);
        for command in &app.state.commands {
            assert_eq!(
                *command,
                app.command(command.id),
                "availability refreshes after release"
            );
        }
        let expected = app
            .state
            .camera
            .input_transform()
            .map(Point { x: 225.0, y: 300.0 });
        let first = app.engine.backend().recorded_dabs.first().unwrap();
        assert!((first.center.x - expected.x).abs() < 0.001);
        assert_eq!(app.engine.metrics().committed_strokes, 1);
        assert!(app.engine.backend().dabs > 0);
        invoke(&mut app, CommandId::Undo);
        assert!(
            app.engine
                .document()
                .target_raster(app.engine.document().active_target().unwrap())
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn interruption_commits_provisional_stroke_and_binding_actions_roundtrip() {
        let mut app = session(Platform::Gtk);
        invoke(&mut app, CommandId::AddLayer);
        invoke(&mut app, CommandId::Undo);
        assert!(app.command(CommandId::Redo).enabled);
        let commands = app.state.commands.clone();
        app.pen(event(&app, 1, PenPhase::Down, 0.5));
        app.frame(10_000_000, 18_000_000).unwrap();
        assert_eq!(app.state.commands, commands);
        app.pen(event(&app, 2, PenPhase::Cancel, 0.0));
        app.frame(20_000_000, 28_000_000).unwrap();
        assert!(
            !app.engine
                .document()
                .target_raster(app.engine.document().active_target().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(app.command(CommandId::Undo).enabled);
        assert!(!app.command(CommandId::Redo).enabled);
        assert_eq!(app.engine.metrics().committed_strokes,1);
        let action: UiAction = serde_json::from_str(r#"{"type":"move_panel","panel":"sizes","target":{"kind":"edge","edge":"right","outer":false},"viewport":[1200,900]}"#).unwrap();
        let value = serde_json::to_string(&action).unwrap();
        app.dispatch(serde_json::from_str(&value).unwrap()).unwrap();
        assert_eq!(app.state.workspace.layout.bands.len(), 4);
        assert!(serde_json::to_value(&app.state).unwrap()["commands"].is_array());
    }

    #[test]
    fn ui_undo_defers_while_stamp_backing_sets_provisional_display_and_enables_redo() {
        let mut app = session(Platform::Gtk);
        app.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        let target = app.engine.document().active_target().unwrap();
        let before = app.engine.document().target_raster(target).unwrap().identity();
        app.engine.backend_mut().hold_captures = true;
        app.pen(event(&app, 1, PenPhase::Down, 0.8));
        app.pen(event(&app, 2, PenPhase::Up, 0.0));
        app.frame(16_000_000, 24_000_000).unwrap();
        assert_eq!(app.engine.metrics().committed_strokes, 1);
        assert_eq!(app.engine.document().target_raster(target).unwrap().identity(), before);
        let undo = UiAction::Invoke { command: CommandId::Undo };
        assert!(app.defers(&undo));
        app.dispatch(undo).unwrap();
        assert_eq!(app.deferred_edits.len(), 1);
        assert!(!app.engine.backend().stamp_display.is_empty());
        assert!(!app.command(CommandId::Undo).enabled);
        assert!(app.command(CommandId::Redo).enabled);
        assert!(!app.recovery_document().busy);
        assert!(app.capture_session().is_ok());

        app.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
        assert_eq!(app.deferred_edits.len(), 2);
        assert!(app.engine.backend().stamp_display.is_empty());
        assert!(app.command(CommandId::Undo).enabled);
        assert!(!app.command(CommandId::Redo).enabled);
    }
    mod filter_drawer_tests {
        use super::*;
        include!("filter_drawer_tests.rs");
    }
    mod column_stack_tests {
        use super::*;
        include!("column_stack_tests.rs");
    }
    mod layout_drop_tests {
        use super::*;
        include!("layout_drop_tests.rs");
    }
}

#[cfg(test)]
#[path="tilt_calibration_tests.rs"]
mod tilt_calibration_tests;
