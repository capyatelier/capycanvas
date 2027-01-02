use crate::{
    AdjustmentChoice, BrushState, BubblePlacement, BubblePresentation, Camera, CanvasBarView,
    ColorLibrary, ColorPickerState, ColorState, CommandSearchView, CommandState,
    CustomizationState, DocumentFileState, DocumentTab, FillGestureView, FilterCategoryChoice,
    FilterPickerState, HistogramView, HostRequest, LayerPropertiesView,
    LayerState, LayersView, Localizer, NewDrawingDialogView, Notice, PhoneState, Platform,
    PreferencesState, PreferencesView, PressureCalibrationView, ScreenState, Settings, Theme, ThemePalette,
    TiltCalibrationView, ToolOption, ToolPanels, ToolSetView, ToolSetting, ToolSettingAction,
    UiChange, UiSession, UiState, WorkspaceChoice, WorkspaceState, WorkspaceUpdate, regions,
};
use std::sync::Arc;
pub use layer_engine::recording::RecordingPhase;

type ToolbarTiles = std::collections::HashMap<(crate::Panel, u32), crate::TileView>;

#[derive(Clone, Debug)]
pub struct LayoutSnapshot {
    pub workspace: WorkspaceState,
    pub phone: PhoneState,
    pub workspace_ready: bool,
    pub fullscreen: bool,
    pub gallery_available: bool,
    pub workspace_id: Option<String>,
    pub workspace_switcher: Vec<WorkspaceChoice>,
}

#[derive(Clone, Debug)]
pub struct BrushSnapshot {
    pub brush: BrushState,
    pub shown_tool: crate::Tool,
    pub colors: ColorState,
    pub color_library: ColorLibrary,
    pub color_picker: ColorPickerState,
    pub tool_settings: Vec<ToolSetting>,
    key_settings: Option<Vec<&'static str>>,
    pub tool_extra: Vec<ToolOption>,
    pub toolbar_context_generation: u64,
    pub toolbar_context: crate::ToolbarContext,
    pub tool_actions: Vec<ToolSettingAction>,
    pub tool_set: ToolSetView,
    pub tool_panels: ToolPanels,
    pub tool_options: Vec<ToolOption>,
    pub library_destinations: Arc<crate::LibraryDestinations>,
    pub set_list: Option<Arc<crate::SetListView>>,
}

impl BrushSnapshot {
    pub fn setting(&self, id: &str) -> Option<&ToolSetting> {
        self.tool_settings.iter().find(|s| s.id == id).or_else(|| self.tool_settings.iter()
            .flat_map(|s| &s.details.dynamics).map(|d| &d.setting).find(|s| s.id == id))
    }

    pub fn tool_panel_settings(&self) -> impl Iterator<Item = &ToolSetting> {
        crate::toolbar_components::tool_panel_settings(&self.tool_settings, self.key_settings.as_deref())
    }
}

#[derive(Clone, Debug)]
pub struct DocumentSnapshot {
    pub layers: Arc<[LayerState]>,
    pub layer_tools: LayersView,
    pub layer_properties: LayerPropertiesView,
    pub tabs: Vec<DocumentTab>,
    pub opening_tab: Option<String>,
    pub document_file: DocumentFileState,
    pub new_drawing: Option<NewDrawingDialogView>,
    pub adjustments: Vec<AdjustmentChoice>,
    pub filter_picker: FilterPickerState,
    pub filter_categories: Vec<FilterCategoryChoice>,
    pub filter_catalog_revision: u64,
    pub fill_gesture: Option<FillGestureView>,
}

#[derive(Clone, Debug)]
pub struct SettingsSnapshot {
    pub settings: Settings,
    pub theme: Theme,
    pub palette: ThemePalette,
    pub settings_open: bool,
    pub preferences: PreferencesState,
    pub soft_proof: bool,
    pub preview_sdr: bool,
    pub hdr_display_available: bool,
    pub screen: ScreenState,
    pub gamut_warning: bool,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub platform: Platform,
    pub localization: Arc<Localizer>,
}

impl SettingsSnapshot {
    pub fn palette_for(&self, theme: Theme) -> ThemePalette {
        if theme == self.theme { self.palette } else { self.settings.palette(theme, self.platform, None) }
    }
}

#[derive(Clone, Debug)]
pub struct HostSnapshot {
    pub requests: Vec<HostRequest>,
    pub host_error: Option<String>,
    pub notice: Option<Notice>,
    pub screen: ScreenState,
}

#[derive(Clone, Debug)]
pub struct HistogramSnapshot {
    pub histogram: HistogramView,
    pub waveform: HistogramView,
    pub tonal_histogram: HistogramView,
}

#[derive(Clone, Debug)]
pub struct WaveformRequest {
    pub revision: u64,
    samples: Arc<HistogramSnapshot>,
    colors: [[u8; 3]; 4],
}

impl WaveformRequest {
    pub fn pixels(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.samples.waveform.waveform_premultiplied_rgba(self.colors)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrintProofInputs {
    projection: Option<crate::proof_panel::PrintProofRevision>,
    epoch: u64,
    space: layer_core::color::RgbSpace,
    mode: crate::ProofMode,
    enabled: bool,
    gamut: bool,
    suspended: bool,
    language: crate::UiLanguage,
}

pub const JOB_SHOW_DELAY_NS: u64 = 1_000_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct RequestProgress {
    pub job: u64,
    pub title: Arc<str>,
    pub cancellable: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CrashReportButton { #[default] Unavailable, Ready, Saving }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordingButton {
    pub phase: RecordingPhase,
    pub saving: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PhonePagesCacheKey {
    workspace_id: Option<String>,
    layout_revision: u64,
    language: crate::UiLanguage,
    switcher: Vec<(String, String, Option<crate::PhoneGridLayout>)>,
}

#[derive(Clone, Debug)]
pub struct PhoneWorkspacePage {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub tiles: Vec<crate::PhoneTileView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NavigatorHandoff {
    pub texture_id: u64,
    pub document_size: [u32; 2],
}

#[derive(Clone, Debug)]
pub struct UiSnapshot {
    pub revision: u64,
    pub geometry_epoch: u64,
    pub applied_quarter_turns: u8,
    pub document_id: [u8; 16],
    pub edge_workspace_revision: u64,
    pub phone_sheet_edge_revision: Option<u64>,
    pub canvas_object_hits: Option<layer_render::SharedHitTest>,
    pub filter_trial_active: bool,
    pub finger_object_held: bool,
    pub change: UiChange,
    pub acked_action_seq: u64,
    pub workspace_ready: bool,
    pub fullscreen: bool,
    pub settings_open: bool,
    pub soft_proof: bool,
    pub preview_sdr: bool,
    pub hdr_display_available: bool,
    pub gamut_warning: bool,
    pub toolbar_context_generation: u64,
    pub navigator_generation: u64,
    pub navigator_handoff: Option<NavigatorHandoff>,
    pub filter_catalog_revision: u64,
    pub layout: Arc<LayoutSnapshot>,
    pub brush: Arc<BrushSnapshot>,
    pub document: Arc<DocumentSnapshot>,
    pub commands: Arc<[CommandState]>,
    pub tool_panel: Arc<crate::ToolPanelView>,
    pub settings: Arc<SettingsSnapshot>,
    pub camera: Arc<Camera>,
    pub host: Arc<HostSnapshot>,
    pub customization: Arc<CustomizationState>,
    pub command_search: Arc<Option<CommandSearchView>>,
    pub text_typing: Arc<Option<crate::TextTypingView>>,
    pub preferences: Arc<Option<PreferencesView>>,
    pub progress: Option<Arc<RequestProgress>>,
    pub save_progress: Option<Arc<RequestProgress>>,
    pub canvas_bar: Arc<Option<CanvasBarView>>,
    pub settings_bar: Arc<Option<CanvasBarView>>,
    pub settings_bar_fit: Arc<Option<crate::SettingsBarFit>>,
    pub brush_loading: Option<crate::BrushLoadingView>,
    pub histograms: Arc<HistogramSnapshot>,
    pub pressure_calibration: Arc<Option<PressureCalibrationView>>,
    pub tilt_calibration: Arc<Option<TiltCalibrationView>>,
    pub workspace_update: Arc<WorkspaceUpdate>,
    pub bubbles: Arc<[BubblePresentation]>,
    pub bubble_placements: Arc<[BubblePlacement]>,
    pub faded_bubbles: Arc<[u32]>,
    bubble_menus: Arc<[(crate::ContextTarget, crate::ContextMenu)]>,
    pub sdr_rendition: layer_core::color::hdr::SdrRendition,
    pub is_float_document: bool,
    pub display_headroom: f32,
    pub glass_prepared: bool,
    pub proof_mode: crate::ProofMode,
    pub proof_print: Arc<crate::proof_panel::PrintProofView>,
    proof_source: Option<(Arc<layer_core::Output>, PrintProofInputs)>,
    pub layer_drop_receipt: Option<Arc<crate::LayerDropReceipt>>,
    pub layer_context_receipt: Option<Arc<crate::LayerContextReceipt>>,
    pub layout_input: Arc<crate::LayoutResolveInput<'static>>,
    pub stats: Arc<Option<crate::StatsView>>,
    stats_observation: Option<StatsObservation>,
    stats_revision: u64,
    pub recording_button: RecordingButton,
    pub crash_report: CrashReportButton,
    pub launch: crate::LaunchView,
    pub startup_backdrop: bool,
    pub discards_kept: bool,
    pub application_menus: Arc<[(crate::ApplicationMenu, crate::ContextMenu)]>,
    pub zoom_menu: Option<Arc<crate::ZoomMenu>>,
    pub max_zoom: f32,
    pub header_items: Arc<[crate::HeaderItemView]>,
    pub phone_bar: Option<Arc<crate::PhoneBarView>>,
    pub phone_menu: Option<Arc<crate::PhoneMenuView>>,
    pub active_phone_sheet: Option<crate::PhoneSheetKind>,
    pub phone_turn_generation: u64,
    pub workspace_adoption_serial: u64,
    pub phone_editor_edge_back_enabled: bool,
    pub phone_exclusions_enabled: bool,
    pub system_bars: crate::SystemBars,
    pub phone_edge_mask: crate::PhoneEdgeMask,
    pub phone_android_exclusions: Vec<crate::Bounds>,
    pub stroke_active: bool,
    pub phone_workspace_pages: Arc<[PhoneWorkspacePage]>,
    phone_pages_key: Option<Arc<PhonePagesCacheKey>>,
    pub(crate) toolbar_tiles: Arc<ToolbarTiles>,
    pub workspace_switcher_menu: Option<Arc<crate::ContextMenu>>,
    pub workspace_switcher_options: Option<Arc<crate::ContextMenu>>,
    pub workspace_manager: Option<Arc<crate::WorkspaceView>>,
    pub drawing_selector_menu: Option<Arc<crate::ContextMenu>>,
    pub(crate) tool_menus: Arc<[(crate::DrawerAnchor, crate::ContextMenu)]>,
    pub tool_picker: Option<Arc<crate::ToolPickerView>>,
    pub export_dialog: Option<Arc<crate::ExportDialogPublished>>,
    pub document_properties: Option<Arc<crate::DocumentPropertiesPublished>>,
    pub import_report: Option<Arc<crate::ImportReportView>>,
    pub import_compare: Option<Arc<crate::ImportCompareBarView>>,
    pub color_editor: Option<Arc<crate::ColorEditorDialogView>>,
    pub import_prompt: Option<Arc<crate::ImportPromptView>>,
    pub saved_profiles: Arc<[crate::saved_profiles::SavedProfile]>,
    pub profile_manager: Option<Arc<crate::saved_profiles::ProfileManagerView>>,
    pub source_dialog: Option<Arc<crate::SourceDialogView>>,
    pub color_change_dialog: Option<Arc<crate::ColorChangeDialogView>>,
    pub palette_prompt: Option<Arc<crate::PalettePromptView>>,
    pub paper_picker: Option<Arc<crate::PaperPickerDialogView>>,
    pub toolbar_manager: Option<Arc<crate::ToolbarManagerView>>,
    pub toolbar_prompt: Option<Arc<crate::ToolbarPromptView>>,
    pub brush_settings: Option<Arc<crate::BrushSettingsView>>,
    pub open_surfaces: Arc<[crate::OpenSurface]>,
    pub controls: crate::ControlOffers,
    pub color_menu_context: Option<crate::ColorMenuContext>,
    pub color_hold: Option<(crate::ColorContactScope, crate::ColorHold)>,
    canvas_bar_menus: Arc<[(crate::CanvasBarMenuId, crate::ContextMenu)]>,
    settings_bar_menus: Arc<[(crate::CanvasBarMenuId, crate::ContextMenu)]>,
    swatch_color_space: layer_core::color::RgbSpace,
    swatch_blend_space: layer_core::BlendSpace,
    pub gallery: Arc<crate::gallery::GalleryView>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StatsObservation {
    language: crate::UiLanguage,
    cpu: u64,
    gpu: u64,
    rate: Option<layer_render::FrameRate>,
    measured_gpu: bool,
    memory: Option<web_time::Instant>,
    budget: Option<web_time::Instant>,
}

#[derive(Clone)]
pub struct RendererStatsUpdate {
    workspace: Option<String>,
    document: Option<String>,
    epoch: u64,
    locale: Arc<Localizer>,
    revision: u64,
    stats: Arc<Option<crate::StatsView>>,
}

impl RendererStatsUpdate {
    pub fn apply(&self, current: &mut Arc<UiSnapshot>) -> bool {
        if current.layout.workspace_id != self.workspace || current.document.document_file.epoch != self.epoch
            || DocumentTab::active_or_first(&current.document.tabs).map(|tab| tab.id.as_str()) != self.document.as_deref()
            || !Arc::ptr_eq(&current.settings.localization, &self.locale) || self.revision <= current.stats_revision {
            return false;
        }
        let current = Arc::make_mut(current);
        current.stats_revision = self.revision;
        current.stats = self.stats.clone();
        true
    }
}

impl UiSnapshot {
    pub fn waveform_request(&self, dark: bool) -> Option<WaveformRequest> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let view = &self.histograms.waveform;
        let data = view.data.as_ref()?;
        let waveform = data.waveform.as_ref()?;
        let document = crate::DocumentTab::active_or_first(&self.document.tabs);
        let theme = if dark { Theme::Dark } else { Theme::Light };
        let colors = self.settings.palette_for(theme).histogram_colors().map(|c| c.0);
        let mut hash = DefaultHasher::new();
        (document.map(|tab| tab.id.as_str()), self.document.document_file.epoch, Arc::as_ptr(data),
            data.pixels, data.transparent, waveform.counts.len(), view.captured_time.map(f32::to_bits),
            view.channel, view.logarithmic, dark, colors).hash(&mut hash);
        Some(WaveformRequest { revision: hash.finish(), samples: self.histograms.clone(), colors })
    }

    pub fn bar_view(&self, slot: crate::CanvasBarSlot) -> Option<&crate::CanvasBarView> {
        match slot {
            crate::CanvasBarSlot::Command => self.canvas_bar.as_ref().as_ref(),
            crate::CanvasBarSlot::Settings => self.settings_bar.as_ref().as_ref(),
        }
    }

    pub fn tool_setting(&self, id: &str) -> Option<&ToolSetting> {
        self.brush.setting(id).or_else(|| self.brush_settings.as_ref()?.setting(id))
            .or_else(|| self.bar_view(crate::CanvasBarSlot::Settings)?.items.iter().find_map(|item| match &item.option {
                ToolOption::Numeric(setting) if setting.id == id => Some(setting),
                _ => None,
            }))
    }

    pub fn bar_presentation(&self, slot: crate::CanvasBarSlot) -> Option<crate::CanvasBarPresentation> {
        match slot {
            crate::CanvasBarSlot::Command => self.workspace_update.canvas_bar,
            crate::CanvasBarSlot::Settings => self.workspace_update.settings_bar,
        }
    }

    pub fn presented_canvas_bar(&self, context: crate::CanvasBarContext) -> Option<(&crate::CanvasBarView, crate::CanvasBarLayout)> {
        let slot = context.kind.slot();
        let bar = self.bar_view(slot).filter(|bar| bar.context == context)?;
        let presentation = self.bar_presentation(slot).filter(|p| p.context == bar.context)?;
        Some((bar, presentation.layout?))
    }

    pub fn canvas_bar_action(&self, context: crate::CanvasBarContext, action: &crate::UiAction) -> Option<crate::CanvasBarActionState<'_>> {
        let (bar, layout) = self.presented_canvas_bar(context)?;
        bar.action(layout.items, action)
    }

    pub fn canvas_bar_menu(&self, context: crate::CanvasBarContext, id: crate::CanvasBarMenuId) -> Option<&crate::ContextMenu> {
        if context.kind.is_settings() {
            let _ = self.bar_view(crate::CanvasBarSlot::Settings).filter(|bar| bar.context == context)?;
            if self.bar_presentation(crate::CanvasBarSlot::Settings).is_some_and(|p| p.suppressed) {
                return None;
            }
            return self.settings_bar_menus.iter().find_map(|(key, menu)| (*key == id).then_some(menu));
        }
        let bar = self.bar_view(crate::CanvasBarSlot::Command).filter(|bar| bar.context == context)?;
        if bar.has_drawer() {
            if self.bar_presentation(crate::CanvasBarSlot::Command).is_some_and(|p| p.suppressed) {
                return None;
            }
        } else {
            self.presented_canvas_bar(context)?;
        }
        self.canvas_bar_menus.iter().find_map(|(key, menu)| (*key == id).then_some(menu))
    }

    pub fn brush_set_menu(&self, set: crate::SetKey) -> Option<crate::ContextMenu> {
        self.brush.library_destinations.set_menu(set, self.settings.platform.prefers_share(), &self.settings.localization)
    }

    pub fn tool_set_brush_menu(&self, item: &crate::ToolSetItem) -> Option<crate::ContextMenu> {
        self.brush.library_destinations.tool_set_brush_menu(item, self.settings.platform.prefers_share(), &self.settings.localization)
    }

    pub fn phone_workspace_index(&self) -> Option<usize> {
        self.phone_workspace_pages.iter().position(|page| page.active)
    }

    pub fn phone_neighbor_workspace(&self, delta: isize) -> Option<&PhoneWorkspacePage> {
        let index = self.phone_workspace_index()?;
        let target = index.checked_add_signed(delta)?;
        self.phone_workspace_pages.get(target)
    }

    pub fn dialog_presentation(
        &self,
        role: crate::DialogRole,
        viewport: [f32; 2],
        phone: Option<&crate::PhoneLayout>,
        visible: crate::Bounds,
    ) -> crate::DialogPresentation {
        crate::dialog_presentation_for_phone(role, viewport, phone, visible)
    }

    pub fn context_menu(&self, target: crate::ContextTarget) -> Option<crate::ContextMenu> {
        use crate::ContextTarget as T;
        let settings = &self.settings;
        let scope = crate::customization::MenuScope {
            header_editing: self.customization.header_editing, managed_workspace: self.layout.workspace_id.as_deref(),
            settings: &settings.settings, platform: settings.platform, localization: &settings.localization,
            phone_preset: self.layout.phone.preset, phone_adoption_serial: self.workspace_adoption_serial,
        };
        let unavailable = || Err(String::new());
        self.layout.workspace.context_menu(target, scope, |target| match target {
            T::ToolVariants { anchor } => Some(self.tool_menus.iter().find(|(key, _)| *key == anchor).map(|(_, menu)| menu.clone()).ok_or_else(String::new)),
            T::ColorSlot { .. } | T::ColorWheel => Some(self.color_menu_context.map_or_else(unavailable, |context| context.menu(target, &settings.localization))),
            T::Bubble { .. } | T::BubblePalettes { .. } =>
                Some(self.bubble_menus.iter().find(|(menu_target, _)| *menu_target == target).map(|(_, menu)| menu.clone()).ok_or_else(String::new)),
            T::WorkspaceRow { row } => Some(self.workspace_manager.as_ref().and_then(|view| view.row_menu(row as usize, &settings.localization)).ok_or_else(String::new)),
            T::Preference { id } => Some(self.preferences.as_ref().as_ref().and_then(|view| view.row_menu(id)).ok_or_else(String::new)),
            _ => None,
        }).ok()
    }

    pub fn context_menu_changed(&self, previous: &Self) -> bool {
        !Arc::ptr_eq(&self.layout, &previous.layout) || !Arc::ptr_eq(&self.customization, &previous.customization)
            || self.workspace_adoption_serial != previous.workspace_adoption_serial
            || !Arc::ptr_eq(&self.tool_menus, &previous.tool_menus) || !Arc::ptr_eq(&self.bubble_menus, &previous.bubble_menus)
            || self.color_menu_changed(previous) || self.workspace_manager != previous.workspace_manager
            || !Arc::ptr_eq(&self.preferences, &previous.preferences)
            || self.settings.settings.quick_menus != previous.settings.settings.quick_menus
    }

    pub(crate) fn color_menu_changed(&self, previous: &Self) -> bool {
        self.color_menu_context != previous.color_menu_context || !Arc::ptr_eq(&self.settings, &previous.settings) && {
            let (now, old) = (&self.settings, &previous.settings);
            now.platform != old.platform || !Arc::ptr_eq(&now.localization, &old.localization)
                || now.settings.keymap != old.settings.keymap || now.settings.shortcuts != old.settings.shortcuts
        }
    }

    pub fn application_menu(&self, menu: crate::ApplicationMenu) -> Option<&crate::ContextMenu> {
        self.application_menus
            .iter()
            .find_map(|(id, model)| (*id == menu).then_some(model))
    }

    fn resolve_toolbar_tiles(state: &UiState) -> Arc<ToolbarTiles> {
        let quick_menu_panel = state
            .customization
            .quick_menu
            .as_ref()
            .and_then(|d| d.columns.first().and_then(|c| c.first()).copied())
            .filter(|p| matches!(p, crate::Panel::QuickMenuToolbar(_)))
            .and_then(|p| state.workspace.layout.panel(p).ok());
        Arc::new(
            state
                .workspace
                .layout
                .panels
                .iter()
                .chain(quick_menu_panel)
                .flat_map(|panel| {
                    panel.tiles().iter().map(move |tile| {
                        let (choice, tooltip) = crate::customization::tile_copy(state, tile.control);
                        (
                            (panel.id, tile.id),
                            crate::customization::tile_view(
                                state,
                                crate::DrawerAnchor::Tile { panel: panel.id, tile: tile.id },
                                tile,
                                choice,
                                &tooltip,
                            ),
                        )
                    })
                })
                .collect(),
        )
    }

    pub fn toolbar_tile(&self, panel: crate::Panel, id: u32, control: crate::ToolbarControl) -> Option<&crate::TileView> {
        self.toolbar_tiles.get(&(panel, id)).filter(|tile| tile.choice.control == control)
    }

    pub fn brush_swatch_generation(&self, untinted: bool) -> u64 {
        let base = self.brush.toolbar_context_generation;
        if !untinted {
            return base;
        }
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        base.hash(&mut hasher);
        self.swatch_color_space.hash(&mut hasher);
        self.swatch_blend_space.hash(&mut hasher);
        for color in [self.brush.colors.definition(), self.brush.colors.foreground, self.brush.colors.background] {
            color.linear_in(self.swatch_color_space).unwrap_or(color.rgba).map(f32::to_bits).hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn renderer_stats_update(&self) -> RendererStatsUpdate {
        RendererStatsUpdate { workspace: self.layout.workspace_id.clone(),
            document: DocumentTab::active_or_first(&self.document.tabs).map(|tab| tab.id.clone()),
            epoch: self.document.document_file.epoch, locale: self.settings.localization.clone(), revision: self.stats_revision, stats: self.stats.clone() }
    }

    pub fn refresh_renderer_stats<R: layer_render::CanvasRenderer>(&mut self, session: &UiSession<R>) -> bool {
        if !session.renderer_stats_visible() {
            return false;
        }
        let sample = session.engine().backend().telemetry();
        let observation = StatsObservation { language: session.localization().language(),
            cpu: sample.cpu.count, gpu: sample.gpu.count, rate: sample.frame_rate, measured_gpu: sample.gpu_timestamps,
            memory: sample.memory.map(|m| m.sampled_at), budget: sample.memory_budget.as_ref().map(|b| b.sampled_at) };
        if self.stats_observation.replace(observation) == Some(observation) { return false; }
        let view = session.stats_from_telemetry(sample);
        if self.stats.as_ref().as_ref().is_some_and(|old| old.same_presentation(&view)) { return false; }
        self.stats_revision += 1;
        self.stats = Arc::new(Some(view));
        true
    }

    pub fn finger_drawing(&self) -> bool {
        matches!(
            self.settings.settings.finger_drawing.effective(self.layout.phone.device_class, self.settings.settings.pen_seen),
            crate::FingerDrawing::On | crate::FingerDrawing::Eraser | crate::FingerDrawing::Lasso | crate::FingerDrawing::Blend
        )
    }

    pub fn from_state(state: &UiState, change: UiChange, acked_action_seq: u64) -> Self {
        Self {
            revision: state.revision,
            geometry_epoch: 0,
            applied_quarter_turns: 0,
            document_id: [0; 16],
            edge_workspace_revision: crate::layout::edge_workspace_revision(None, 0),
            phone_sheet_edge_revision: None,
            canvas_object_hits: None,
            filter_trial_active: false,
            finger_object_held: false,
            change,
            acked_action_seq,
            workspace_ready: state.workspace_ready,
            fullscreen: state.fullscreen,
            settings_open: state.settings_open,
            soft_proof: state.soft_proof,
            preview_sdr: state.preview_sdr,
            hdr_display_available: state.hdr_display_available(),
            gamut_warning: state.gamut_warning,
            toolbar_context_generation: state.toolbar_context_generation,
            navigator_generation: 0,
            navigator_handoff: None,
            filter_catalog_revision: state.filter_catalog_revision,
            layout: Arc::new(LayoutSnapshot {
                workspace: state.workspace.snapshot(),
                phone: state.phone.clone(),
                workspace_ready: state.workspace_ready,
                fullscreen: state.fullscreen,
                gallery_available: state.gallery_available,
                workspace_id: None,
                workspace_switcher: Vec::new(),
            }),
            brush: Arc::new(BrushSnapshot {
                brush: state.brush.clone(),
                shown_tool: state.shown_tool(),
                colors: state.display_colors().clone(),
                color_library: state.color_library.clone(),
                color_picker: state.color_picker.clone(),
                tool_settings: state.tool_settings.clone(),
                key_settings: state.key_settings.clone(),
                tool_extra: state.tool_extra.clone(),
                toolbar_context_generation: state.toolbar_context_generation,
                toolbar_context: state.toolbar_context(),
                tool_actions: state.tool_actions.clone(),
                tool_set: state.tool_set.clone(),
                tool_panels: state.tool_panels.clone(),
                tool_options: state.tool_options(),
                library_destinations: Arc::clone(&state.library_faces.destinations),
                set_list: state.set_list.clone(),
            }),
            document: Arc::new(DocumentSnapshot {
                layers: Arc::from(state.layers.clone()),
                layer_tools: state.layer_tools.clone(),
                layer_properties: state.layer_properties.clone(),
                tabs: state.tabs.clone(),
                opening_tab: None,
                document_file: state.document_file.clone(),
                new_drawing: state.new_drawing.clone(),
                adjustments: state.adjustments.clone(),
                filter_picker: state.filter_picker.clone(),
                filter_categories: state.filter_categories.clone(),
                filter_catalog_revision: state.filter_catalog_revision,
                fill_gesture: state.fill_gesture.clone(),
            }),
            commands: Arc::from(state.commands.clone()),
            tool_panel: Arc::new(state.tool_settings_panel()),
            settings: Arc::new(SettingsSnapshot {
                settings: state.settings.clone(),
                theme: state.theme,
                palette: state.palette,
                settings_open: state.settings_open,
                preferences: state.preferences.clone(),
                soft_proof: state.soft_proof,
                preview_sdr: state.preview_sdr,
                hdr_display_available: state.hdr_display_available(),
                screen: state.screen.clone(),
                gamut_warning: state.gamut_warning,
                reduced_motion: state.reduced_motion,
                high_contrast: state.high_contrast,
                platform: state.platform,
                localization: state.localization.clone(),
            }),
            camera: Arc::new(state.camera.clone()),
            host: Arc::new(HostSnapshot {
                requests: state.requests.clone(),
                host_error: state.host_error.clone(),
                notice: state.notice.clone(),
                screen: state.screen.clone(),
            }),
            customization: Arc::new(state.customization.clone()),
            command_search: Arc::new(state.command_search.clone()),
            text_typing: Arc::new(state.text_typing.clone()),
            preferences: Arc::new(None),
            progress: None,
            save_progress: None,
            canvas_bar: Arc::new(state.canvas_bar.clone()),
            settings_bar: Arc::new(state.settings_bar.clone()),
            settings_bar_fit: Arc::new(None),
            brush_loading: None,
            histograms: Arc::new(HistogramSnapshot {
                histogram: state.histogram.clone(),
                waveform: state.waveform.clone(),
                tonal_histogram: state.tonal_histogram.clone(),
            }),
            pressure_calibration: Arc::new(state.pressure_calibration.clone()),
            tilt_calibration: Arc::new(state.tilt_calibration.as_deref().cloned()),
            workspace_update: Arc::new(WorkspaceUpdate::default()),
            bubbles: Arc::from([]),
            bubble_placements: Arc::from([]),
            faded_bubbles: Arc::from([]),
            bubble_menus: Arc::from([]),
            sdr_rendition: layer_core::color::hdr::SdrRendition::default(),
            is_float_document: false,
            display_headroom: 1.0,
            glass_prepared: false,
            proof_mode: if state.soft_proof {
                crate::ProofMode::Print
            } else if state.preview_sdr {
                crate::ProofMode::Sdr
            } else {
                crate::ProofMode::Off
            },
            proof_print: Default::default(),
            proof_source: None,
            layer_drop_receipt: None,
            layer_context_receipt: None,
            layout_input: Arc::new(
                crate::LayoutResolveInput::from(state.workspace.layout.clone())
                    .with_phone(state.phone.clone())
                    .with_zen(state.workspace.zen_mode),
            ),
            stats: Arc::new(None), stats_observation: None, stats_revision: 0,
            recording_button: RecordingButton::default(),
            crash_report: CrashReportButton::default(),
            launch: crate::LaunchView::SETTLED,
            startup_backdrop: false,
            discards_kept: false,
            application_menus: Arc::from([]),
            zoom_menu: None, max_zoom: 0.,
            header_items: Arc::from([]),
            phone_bar: None,
            phone_menu: None,
            active_phone_sheet: state.active_phone_sheet(),
            phone_turn_generation: state.phone.turn_generation,
            workspace_adoption_serial: 1,
            phone_editor_edge_back_enabled: state.platform.presents_editor_edge_back(),
            phone_exclusions_enabled: state.platform.reports_system_gesture_exclusions(),
            system_bars: crate::SystemBars::for_phone(
                state.platform,
                state.phone.device_class,
                None,
                false,
                state.theme,
            ),
            phone_edge_mask: crate::PhoneEdgeMask::default(),
            phone_android_exclusions: Vec::new(),
            stroke_active: false,
            phone_workspace_pages: Arc::from([]),
            phone_pages_key: None,
            toolbar_tiles: Self::resolve_toolbar_tiles(state),
            workspace_switcher_menu: None,
            workspace_switcher_options: None,
            workspace_manager: None,
            drawing_selector_menu: None,
            tool_menus: Arc::from([]),
            tool_picker: None, color_editor: None, toolbar_manager: None, toolbar_prompt: None, export_dialog: None, document_properties: None, import_report: None, import_compare: None, brush_settings: None, import_prompt: None, source_dialog: None, color_change_dialog: None, saved_profiles: Arc::from([]), profile_manager: None, palette_prompt: None, paper_picker: None,
            open_surfaces: Arc::default(),
            controls: crate::ControlOffers::default(),
            color_menu_context: None,
            color_hold: None,
            canvas_bar_menus: Arc::from([]),
            settings_bar_menus: Arc::from([]),
            swatch_color_space: state.colors.rgb_space(),
            swatch_blend_space: Default::default(),
            gallery: Arc::new(crate::gallery::GalleryView::default()),
        }
    }

    pub fn publish_delta(&self, state: &UiState, change: UiChange, acked_action_seq: u64) -> Self {
        let mask = change.regions;
        let has = |bit: u32| mask & bit != 0;
        let settings_dirty = has(
            regions::SETTINGS
                | regions::PRESSURE_CALIBRATION
                | regions::TILT_CALIBRATION,
        ) || self.settings_open != state.settings_open
            || self.soft_proof != state.soft_proof
            || self.preview_sdr != state.preview_sdr
            || self.hdr_display_available != state.hdr_display_available()
            || self.gamut_warning != state.gamut_warning
            || self.settings.reduced_motion != state.reduced_motion
            || self.settings.high_contrast != state.high_contrast
            || (has(regions::HOST) && self.host.screen != state.screen);
        debug_assert!(
            settings_dirty || self.settings.settings == state.settings,
            "state.settings changed without regions::SETTINGS"
        );
        let layout_dirty = has(regions::LAYOUT | regions::BUBBLES)
            || self.workspace_ready != state.workspace_ready
            || self.fullscreen != state.fullscreen
            || self.layout.gallery_available != state.gallery_available
            || self.layout.phone.bound_sliders != state.phone.bound_sliders;
        let toolbar_context_changed = self.toolbar_context_generation != state.toolbar_context_generation
            || self.brush.toolbar_context != state.toolbar_context();
        let brush_dirty = has(regions::BRUSH | regions::COLOR_PREVIEW)
            || toolbar_context_changed
            || self.brush.tool_actions != state.tool_actions
            || (has(regions::COMMANDS) && self.brush.tool_extra != state.tool_extra);
        let doc_dirty = has(regions::DOCUMENT) || self.filter_catalog_revision != state.filter_catalog_revision
            || (has(regions::HOST) && self.document.new_drawing != state.new_drawing)
            || (has(regions::COMMANDS) && self.document.layer_tools.footer != state.layer_tools.footer);
        debug_assert!(
            doc_dirty || self.document.layer_tools.dialogs() == state.layer_tools.dialogs(),
            "a dialog changed without regions::DOCUMENT"
        );
        let host_dirty = has(regions::HOST)
            || (has(regions::SETTINGS | regions::DOCUMENT | regions::LAYOUT)
                && self.host.screen != state.screen);
        Self {
            revision: state.revision,
            geometry_epoch: self.geometry_epoch,
            applied_quarter_turns: self.applied_quarter_turns,
            edge_workspace_revision: self.edge_workspace_revision,
            phone_sheet_edge_revision: self.phone_sheet_edge_revision,
            canvas_object_hits: self.canvas_object_hits.clone(),
            filter_trial_active: self.filter_trial_active,
            finger_object_held: self.finger_object_held,
            document_id: self.document_id,
            change,
            acked_action_seq,
            workspace_ready: state.workspace_ready,
            fullscreen: state.fullscreen,
            settings_open: state.settings_open,
            soft_proof: state.soft_proof,
            preview_sdr: state.preview_sdr,
            hdr_display_available: state.hdr_display_available(),
            gamut_warning: state.gamut_warning,
            toolbar_context_generation: state.toolbar_context_generation,
            navigator_generation: self.navigator_generation,
            navigator_handoff: self.navigator_handoff,
            filter_catalog_revision: state.filter_catalog_revision,
            layout: if layout_dirty {
                Arc::new(LayoutSnapshot {
                    workspace: state.workspace.snapshot(),
                    phone: state.phone.clone(),
                    workspace_ready: state.workspace_ready,
                    fullscreen: state.fullscreen,
                    gallery_available: state.gallery_available,
                    workspace_id: self.layout.workspace_id.clone(),
                    workspace_switcher: self.layout.workspace_switcher.clone(),
                })
            } else {
                Arc::clone(&self.layout)
            },
            brush: if brush_dirty {
                Arc::new(BrushSnapshot {
                    brush: state.brush.clone(),
                    shown_tool: state.shown_tool(),
                    colors: state.display_colors().clone(),
                    color_library: state.color_library.clone(),
                    color_picker: state.color_picker.clone(),
                    tool_settings: state.tool_settings.clone(),
                    key_settings: state.key_settings.clone(),
                    tool_extra: state.tool_extra.clone(),
                    toolbar_context_generation: state.toolbar_context_generation,
                    toolbar_context: state.toolbar_context(),
                    tool_actions: state.tool_actions.clone(),
                    tool_set: state.tool_set.clone(),
                    tool_panels: state.tool_panels.clone(),
                    tool_options: state.tool_options(),
                    library_destinations: Arc::clone(&state.library_faces.destinations),
                set_list: state.set_list.clone(),
                })
            } else {
                Arc::clone(&self.brush)
            },
            document: if doc_dirty {
                Arc::new(DocumentSnapshot {
                    layers: Arc::from(state.layers.clone()),
                    layer_tools: state.layer_tools.clone(),
                    layer_properties: state.layer_properties.clone(),
                    tabs: state.tabs.clone(),
                    opening_tab: None,
                    document_file: state.document_file.clone(),
                    new_drawing: state.new_drawing.clone(),
                    adjustments: state.adjustments.clone(),
                    filter_picker: state.filter_picker.clone(),
                    filter_categories: state.filter_categories.clone(),
                    filter_catalog_revision: state.filter_catalog_revision,
                    fill_gesture: state.fill_gesture.clone(),
                })
            } else {
                Arc::clone(&self.document)
            },
            commands: if has(regions::COMMANDS) {
                Arc::from(state.commands.clone())
            } else {
                Arc::clone(&self.commands)
            },
            tool_panel: (brush_dirty || doc_dirty || settings_dirty || has(regions::COMMANDS))
                .then(|| state.tool_settings_panel()).filter(|next| *next != *self.tool_panel)
                .map_or_else(|| Arc::clone(&self.tool_panel), Arc::new),
            settings: if settings_dirty {
                Arc::new(SettingsSnapshot {
                    settings: state.settings.clone(),
                    theme: state.theme,
                    palette: state.palette,
                    settings_open: state.settings_open,
                    preferences: state.preferences.clone(),
                    soft_proof: state.soft_proof,
                    preview_sdr: state.preview_sdr,
                    hdr_display_available: state.hdr_display_available(),
                    screen: state.screen.clone(),
                    gamut_warning: state.gamut_warning,
                    reduced_motion: state.reduced_motion,
                    high_contrast: state.high_contrast,
                    platform: state.platform,
                    localization: state.localization.clone(),
                })
            } else {
                Arc::clone(&self.settings)
            },
            camera: if has(regions::CAMERA) || self.camera.work_area != state.camera.work_area || self.camera.fit != state.camera.fit {
                Arc::new(state.camera.clone())
            } else {
                Arc::clone(&self.camera)
            },
            host: if host_dirty {
                Arc::new(HostSnapshot {
                    requests: state.requests.clone(),
                    host_error: state.host_error.clone(),
                    notice: state.notice.clone(),
                    screen: state.screen.clone(),
                })
            } else {
                Arc::clone(&self.host)
            },
            customization: if has(regions::CUSTOMIZATION) {
                Arc::new(state.customization.clone())
            } else {
                Arc::clone(&self.customization)
            },
            command_search: if has(regions::COMMAND_SEARCH) {
                Arc::new(state.command_search.clone())
            } else {
                Arc::clone(&self.command_search)
            },
            text_typing: if *self.text_typing == state.text_typing { Arc::clone(&self.text_typing) } else { Arc::new(state.text_typing.clone()) },
            preferences: Arc::clone(&self.preferences),
            progress: self.progress.clone(),
            save_progress: self.save_progress.clone(),
            canvas_bar: if has(regions::CANVAS_BAR) {
                Arc::new(state.canvas_bar.clone())
            } else {
                Arc::clone(&self.canvas_bar)
            },
            settings_bar: if has(regions::SETTINGS_BAR) {
                Arc::new(state.settings_bar.clone())
            } else {
                Arc::clone(&self.settings_bar)
            },
            settings_bar_fit: Arc::clone(&self.settings_bar_fit),
            brush_loading: self.brush_loading,
            histograms: if has(regions::HISTOGRAM) {
                Arc::new(HistogramSnapshot {
                    histogram: state.histogram.clone(),
                    waveform: state.waveform.clone(),
                    tonal_histogram: state.tonal_histogram.clone(),
                })
            } else {
                Arc::clone(&self.histograms)
            },
            pressure_calibration: if has(regions::PRESSURE_CALIBRATION) {
                Arc::new(state.pressure_calibration.clone())
            } else {
                Arc::clone(&self.pressure_calibration)
            },
            tilt_calibration: if has(regions::TILT_CALIBRATION) {
                Arc::new(state.tilt_calibration.as_deref().cloned())
            } else {
                Arc::clone(&self.tilt_calibration)
            },
            workspace_update: Arc::clone(&self.workspace_update),
            bubbles: Arc::clone(&self.bubbles),
            bubble_placements: Arc::clone(&self.bubble_placements),
            faded_bubbles: Arc::clone(&self.faded_bubbles),
            bubble_menus: Arc::clone(&self.bubble_menus),
            sdr_rendition: self.sdr_rendition,
            is_float_document: self.is_float_document,
            display_headroom: self.display_headroom,
            glass_prepared: self.glass_prepared,
            proof_mode: if state.soft_proof {
                crate::ProofMode::Print
            } else if state.preview_sdr {
                crate::ProofMode::Sdr
            } else {
                crate::ProofMode::Off
            },
            proof_print: self.proof_print.clone(),
            proof_source: self.proof_source.clone(),
            layer_drop_receipt: self.layer_drop_receipt.clone(),
            layer_context_receipt: self.layer_context_receipt.clone(),
            layout_input: if layout_dirty {
                Arc::new(
                    crate::LayoutResolveInput::from(state.workspace.layout.clone())
                        .with_phone(state.phone.clone())
                        .with_zen(state.workspace.zen_mode),
                )
            } else {
                Arc::clone(&self.layout_input)
            },
            stats: Arc::clone(&self.stats), stats_observation: self.stats_observation, stats_revision: self.stats_revision,
            recording_button: self.recording_button,
            crash_report: self.crash_report,
            launch: self.launch,
            startup_backdrop: self.startup_backdrop,
            discards_kept: self.discards_kept,
            application_menus: Arc::clone(&self.application_menus),
            zoom_menu: self.zoom_menu.clone(), max_zoom: self.max_zoom,
            header_items: self.header_items.clone(),
            phone_bar: self.phone_bar.clone(),
            phone_menu: self.phone_menu.clone(),
            active_phone_sheet: state.active_phone_sheet(),
            phone_turn_generation: state.phone.turn_generation,
            workspace_adoption_serial: self.workspace_adoption_serial,
            phone_editor_edge_back_enabled: state.platform.presents_editor_edge_back(),
            phone_exclusions_enabled: state.platform.reports_system_gesture_exclusions(),
            system_bars: crate::SystemBars {
                status_visible: self.system_bars.status_visible,
                light_icons: matches!(state.theme, crate::Theme::Dark),
            },
            phone_edge_mask: self.phone_edge_mask,
            phone_android_exclusions: self.phone_android_exclusions.clone(),
            stroke_active: self.stroke_active,
            phone_workspace_pages: self.phone_workspace_pages.clone(),
            phone_pages_key: self.phone_pages_key.clone(),
            toolbar_tiles: if toolbar_context_changed || has(regions::LAYOUT | regions::COMMANDS | regions::BRUSH | regions::SETTINGS | regions::CUSTOMIZATION) {
                Self::resolve_toolbar_tiles(state)
            } else { self.toolbar_tiles.clone() },
            workspace_switcher_menu: self.workspace_switcher_menu.clone(),
            workspace_switcher_options: self.workspace_switcher_options.clone(),
            workspace_manager: self.workspace_manager.clone(),
            drawing_selector_menu: self.drawing_selector_menu.clone(),
            tool_menus: self.tool_menus.clone(),
            tool_picker: self.tool_picker.clone(), color_editor: self.color_editor.clone(), palette_prompt: self.palette_prompt.clone(), paper_picker: self.paper_picker.clone(), toolbar_manager: self.toolbar_manager.clone(), toolbar_prompt: self.toolbar_prompt.clone(),
            export_dialog: self.export_dialog.clone(), document_properties: self.document_properties.clone(), import_report: self.import_report.clone(), import_compare: self.import_compare.clone(),
            brush_settings: self.brush_settings.clone(),
            import_prompt: self.import_prompt.clone(), source_dialog: self.source_dialog.clone(), color_change_dialog: self.color_change_dialog.clone(),
            saved_profiles: self.saved_profiles.clone(), profile_manager: self.profile_manager.clone(),
            open_surfaces: Arc::clone(&self.open_surfaces),
            controls: self.controls.clone(),
            color_menu_context: self.color_menu_context,
            color_hold: self.color_hold,
            canvas_bar_menus: self.canvas_bar_menus.clone(),
            settings_bar_menus: self.settings_bar_menus.clone(),
            swatch_color_space: self.swatch_color_space,
            swatch_blend_space: self.swatch_blend_space,
            gallery: self.gallery.clone(),
        }
    }

    pub fn publish_session<R: layer_render::CanvasRenderer>(
        &self,
        session: &mut UiSession<R>,
        change: UiChange,
        acked_action_seq: u64,
    ) -> Self {
        self.publish_session_with_proof(session, change, acked_action_seq, None, |session| {
            crate::proof_panel::PrintProofView::from_recipe(session.engine().document().output().proof.as_ref())
        })
    }

    pub fn publish_session_with_proof<R: layer_render::CanvasRenderer>(
        &self,
        session: &mut UiSession<R>,
        change: UiChange,
        acked_action_seq: u64,
        projection: Option<crate::proof_panel::PrintProofRevision>,
        project: impl FnOnce(&UiSession<R>) -> crate::proof_panel::PrintProofView,
    ) -> Self {
        if !session.finger_tool_held() { session.sync_phone_bound_sliders(); }
        session.swap_held_finger_brush();
        let mut next = self.publish_delta(session.state(), change, acked_action_seq);
        session.swap_held_finger_brush();
        next.document_id = session.engine().document().artwork.id.bytes();
        next.edge_workspace_revision = session.edge_workspace_revision();
        next.phone_sheet_edge_revision = session.phone_sheet_edge_revision();
        next.filter_trial_active = session.has_filter_trial();
        next.finger_object_held = session.finger_object_held();
        next.canvas_object_hits = if next.phone_sheet_edge_revision.is_some() {
            session.canvas_object_hits()
        } else {
            None
        };
        next.workspace_adoption_serial = session.controls.adoption_serial;
        next.launch = session.launch_state(crate::LaunchReadiness::default());
        let mask = change.regions;
        let next_ws_id = session.managed_workspace.as_ref().map(|w| w.id.as_str());
        let next_ws_switcher = session
            .managed_workspace
            .as_ref()
            .map(|w| w.switcher.as_slice())
            .unwrap_or(&[]);
        let ws_changed = next.layout.workspace_id.as_deref() != next_ws_id
            || next.layout.workspace_switcher.as_slice() != next_ws_switcher;
        if ws_changed
        {
            let layout = Arc::make_mut(&mut next.layout);
            layout.workspace_id = next_ws_id.map(str::to_owned);
            layout.workspace_switcher = next_ws_switcher.to_vec();
        }
        let drag_active = self.workspace_update.drag.is_some();
        if (mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::CANVAS_BAR | regions::SETTINGS_BAR | regions::CANVAS_BAR_GEOMETRY)) != 0
            || drag_active
        {
            next.workspace_update = Arc::new(session.workspace_update());
        }
        if (mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::SETTINGS | regions::BUBBLES)) != 0
            || self.revision == 0
            || self.layout_input.phone_state().bound_sliders() != session.state().phone.bound_sliders()
        {
            next.layout_input = Arc::new(session.layout_resolve_input().into_owned());
        }
        let has_bubbles = !session.state().workspace.layout.bubbles.bubbles.is_empty();
        if (mask & (regions::BUBBLES | regions::LAYOUT | regions::BRUSH | regions::SETTINGS)) != 0
            || (has_bubbles && (mask & regions::CAMERA) != 0)
            || (!has_bubbles && !self.bubbles.is_empty())
        {
            next.bubbles = Arc::from(session.bubble_presentations());
            next.bubble_placements = Arc::from(session.bubble_placements());
            let (stroke, faded) = session.bubble_fade();
            if stroke || !self.faded_bubbles.is_empty() { next.faded_bubbles = Arc::from(if stroke { faded } else { Vec::new() }); }
        }
        if (mask & (regions::BUBBLES | regions::LAYOUT | regions::BRUSH | regions::DOCUMENT | regions::SETTINGS)) != 0 && (has_bubbles || !self.bubble_menus.is_empty()) {
            let pill = |id: u32| next.bubbles.iter().any(|b| b.view.id == id && b.view.pill.is_some());
            let menus: Vec<_> = session.state().workspace.layout.bubbles.bubbles.iter().flat_map(|bubble| {
                let id = bubble.id;
                [(crate::ContextTarget::Bubble { id }, session.bubble_menu(id).ok()),
                    (crate::ContextTarget::BubblePalettes { id }, pill(id).then(|| session.bubble_palette_menu(id).ok()).flatten())]
            }).filter_map(|(target, menu)| Some((target, menu?))).collect();
            if *self.bubble_menus != *menus { next.bubble_menus = menus.into(); }
        }
        next.proof_mode = session.proof_panel_mode();
        next.brush_loading = session.brush_loading();
        let document = session.engine().document();
        let output = document.shared_output();
        let inputs = PrintProofInputs {
            projection,
            epoch: session.state().document_file.epoch, space: document.composition().color.space,
            mode: next.proof_mode, enabled: next.soft_proof, gamut: next.gamut_warning,
            suspended: session.rendering_suspended(), language: session.localization().language(),
        };
        if self.proof_source.as_ref().is_none_or(|(previous, prior)| {
            *prior != inputs || (!Arc::ptr_eq(previous, output) && previous.proof != output.proof)
        }) {
            next.proof_print = Arc::new(project(session));
        }
        next.proof_source = Some((output.clone(), inputs));
        next.swatch_color_space = document.composition().color.space;
        next.swatch_blend_space = document.composition().blend;
        if next.color_menu_context.is_none() || mask & (regions::BRUSH | regions::DOCUMENT) != 0 {
            next.color_menu_context = Some(session.color_menu_context());
        }
        next.color_hold = session.scoped_color_hold();
        next.layer_drop_receipt = session.layer_drop_receipt.clone();
        next.layer_context_receipt = session.layer_context_receipt.clone();
        if mask & regions::SETTINGS != 0 || self.settings_open != next.settings_open {
            next.preferences = Arc::new(session.preferences());
        }
        if (mask & (regions::DOCUMENT | regions::SETTINGS | regions::COMMANDS)) != 0 || self.revision == 0 {
            next.sdr_rendition = session.effective_sdr_rendition();
            next.is_float_document = session.engine().document().composition().color.depth.is_float();
            next.display_headroom = session.interface_headroom();
        }
        next.stroke_active = session.engine().has_active_stroke() || session.engine().has_pending_input();
        if mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::SETTINGS) != 0
            && !session.engine().has_active_stroke() && !session.engine().has_pending_input() {
            next.refresh_renderer_stats(session);
        }
        if self.application_menus.is_empty()
            || (mask & (regions::COMMANDS | regions::SETTINGS)) != 0
            || self.document.document_file.epoch != next.document.document_file.epoch
            || self.document.layer_tools.working_generation != next.document.layer_tools.working_generation
            || self.document.layer_tools.quick_mask != next.document.layer_tools.quick_mask
        {
            let mut menus = Vec::with_capacity(crate::ApplicationMenu::ALL.len() + 1);
            for menu in crate::ApplicationMenu::ALL {
                menus.push((menu, session.application_menu(menu)));
            }
            menus.push((
                crate::ApplicationMenu::Primary,
                session.application_menu(crate::ApplicationMenu::Primary),
            ));
            next.application_menus = Arc::from(menus);
        } else if ws_changed || (mask & (regions::LAYOUT | regions::CUSTOMIZATION)) != 0 {
            let mut menus = self.application_menus.to_vec();
            for (kind, menu) in &mut menus {
                if matches!(kind, crate::ApplicationMenu::Window | crate::ApplicationMenu::Primary) {
                    *menu = session.application_menu(*kind);
                }
            }
            next.application_menus = Arc::from(menus);
        }
        let locks = |camera: &crate::Camera| (camera.zoom_locked, camera.rotation_locked);
        if next.zoom_menu.is_none() || (mask & (regions::COMMANDS | regions::SETTINGS)) != 0 || locks(&self.camera) != locks(&next.camera) {
            next.zoom_menu = Some(Arc::new(session.zoom_menu()));
        }
        next.max_zoom = session.view_bounds().max_zoom;
        if self.header_items.is_empty() || ws_changed || (mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | regions::BRUSH | regions::SETTINGS)) != 0 {
            next.header_items = session.header_view_with(None).items.into();
            let phone_active = session.phone_layout().is_some();
            next.phone_bar = if phone_active { session.state().phone_bar().map(Arc::new) } else { None };
            if phone_active {
                if let Some(bar) = next.phone_bar.as_ref() {
                    let saved_grids = session
                        .managed_workspace
                        .as_ref()
                        .map(|w| &w.switcher_phone_grids);
                    let key = PhonePagesCacheKey {
                        workspace_id: next.layout.workspace_id.clone(),
                        layout_revision: next.edge_workspace_revision,
                        language: next.settings.localization.language(),
                        switcher: next
                            .layout
                            .workspace_switcher
                            .iter()
                            .map(|choice| {
                                (
                                    choice.id.clone(),
                                    choice.name.clone(),
                                    saved_grids.and_then(|grids| grids.get(&choice.id)).cloned(),
                                )
                            })
                            .collect(),
                    };
                    let needs_rebuild = ws_changed
                        || self.phone_pages_key.as_deref() != Some(&key)
                        || (mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::SETTINGS)) != 0;
                    if needs_rebuild {
                        next.phone_workspace_pages = next
                            .layout
                            .workspace_switcher
                            .iter()
                            .map(|choice| {
                                let active = next.layout.workspace_id.as_deref() == Some(choice.id.as_str());
                                let tiles = if active {
                                    bar.tiles.clone()
                                } else {
                                    session.state().phone_tiles_for_workspace(
                                        &choice.id,
                                        saved_grids.and_then(|grids| grids.get(&choice.id)),
                                    )
                                };
                                PhoneWorkspacePage {
                                    id: choice.id.clone(),
                                    name: choice.name.clone(),
                                    active,
                                    tiles,
                                }
                            })
                            .collect::<Vec<_>>()
                            .into();
                        next.phone_pages_key = Some(Arc::new(key));
                    }
                } else if !next.phone_workspace_pages.is_empty() || next.phone_pages_key.is_some() {
                    next.phone_workspace_pages = Arc::from([]);
                    next.phone_pages_key = None;
                }
            } else if !next.phone_workspace_pages.is_empty() || next.phone_pages_key.is_some() {
                next.phone_workspace_pages = Arc::from([]);
                next.phone_pages_key = None;
            }
            let state = session.state();
            let layout = &state.workspace.layout;
            let phone_anchors: Vec<crate::DrawerAnchor> = if phone_active {
                state
                    .effective_phone_grid()
                    .tiles
                    .iter()
                    .filter(|tile| tile.kind.control().is_some())
                    .map(|tile| crate::DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(tile.id) })
                    .collect()
            } else {
                Vec::new()
            };
            let anchors = layout.header.entries().map(|entry| crate::DrawerAnchor::Header { id: entry.id })
                .chain(layout.panels.iter().flat_map(|panel| panel.tiles().iter().map(|tile| crate::DrawerAnchor::Tile { panel: panel.id, tile: tile.id })))
                .chain(phone_anchors);
            next.tool_menus = anchors.filter(|anchor| state.anchor_control(*anchor).is_some_and(|control| control.opens_menu() || control.has_variants()))
                .filter_map(|anchor| session.tool_variants_menu(anchor).ok().map(|menu| (anchor, menu))).collect::<Vec<_>>().into();
        }
        if mask & (regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | regions::SETTINGS) != 0 {
            next.tool_picker = session.tool_picker().map(Arc::new);
            next.toolbar_manager = session.toolbar_manager().map(Arc::new);
            next.toolbar_prompt = session.toolbar_prompt().map(Arc::new);
        }
        if mask & (regions::HOST | regions::DOCUMENT | regions::SETTINGS) != 0 {
            next.export_dialog = session.export_dialog().map(Arc::new);
            next.document_properties = session.document_properties().map(Arc::new);
            next.import_report = session.import_report_view().map(Arc::new);
            next.import_compare = session.import_compare_bar().map(Arc::new);
            next.import_prompt = session.import_prompt().map(Arc::new);
            next.saved_profiles = session.saved_profiles().clone();
            next.profile_manager = session.profile_manager().map(Arc::new);
            next.source_dialog = session.source_dialog().map(Arc::new);
            next.color_change_dialog = session.color_change_dialog().map(Arc::new);
        }
        if mask & (regions::HOST | regions::BRUSH | regions::SETTINGS | regions::COLOR_PREVIEW) != 0 {
            next.color_editor = session.color_editor_view().map(Arc::new);
            next.palette_prompt = session.palette_prompt_view().map(Arc::new);
        }
        if mask & (regions::BRUSH | regions::COMMANDS | regions::LAYOUT | regions::SETTINGS | regions::CUSTOMIZATION) != 0
            && self.brush_settings.as_deref() != session.state().brush_settings.as_ref() {
            next.brush_settings = session.state().brush_settings.clone().map(Arc::new);
        }
        if mask & (regions::HOST | regions::DOCUMENT | regions::SETTINGS_BAR) != 0 {
            next.paper_picker = session.paper_picker_view().map(Arc::new);
        }
        let next_fit = session.settings_bar_fit();
        if self.settings_bar_fit.as_ref().as_ref() != next_fit {
            next.settings_bar_fit = Arc::new(next_fit.cloned());
        }
        if next.open_surfaces.as_ref() != session.open_surfaces() {
            next.open_surfaces = if session.open_surfaces().is_empty() {
                Arc::default()
            } else {
                Arc::from(session.open_surfaces())
            };
        }
        session.publish_controls(&mut next, acked_action_seq);
        if next.layout.phone.bound_sliders != session.state().phone.bound_sliders {
            Arc::make_mut(&mut next.layout).phone.bound_sliders = session.state().phone.bound_sliders;
        }
        if next.layout_input.phone_state().bound_sliders() != session.state().phone.bound_sliders() {
            next.layout_input = Arc::new(session.layout_resolve_input().into_owned());
        }
        let shown = |snap: &Self| snap.workspace_update.canvas_bar.and_then(|p| p.layout).map(|l| l.items);
        fn drawer_choices(b: &crate::CanvasBarView) -> impl Iterator<Item = &crate::CanvasBarItem> {
            b.items.iter()
                .chain(b.entries.iter().filter(|e| !e.visible).filter_map(|e| e.item.as_ref()))
                .chain(&b.completion)
                .filter(|item| item.dropdown_in(true).is_some())
        }
        let collect_menus = |bar: &crate::CanvasBarView, items: Vec<&crate::CanvasBarItem>, include_seg: bool| {
            let mut menus: Vec<(crate::CanvasBarMenuId, crate::ContextMenu)> = Vec::new();
            for item in items {
                if let Some(d) = item.dropdown_in(include_seg).filter(|d| d.enabled)
                    && !menus.iter().any(|(id, _)| *id == d.menu)
                    && let Some(menu) = session.canvas_bar_item_menu(bar.context, item)
                {
                    menus.push((d.menu, menu));
                }
            }
            menus
        };
        if !Arc::ptr_eq(&self.canvas_bar, &next.canvas_bar)
            || shown(self) != shown(&next)
            || (mask & (regions::DOCUMENT | regions::CANVAS_BAR | regions::COMMANDS | regions::SETTINGS)) != 0
        {
            if let Some(bar) = next.canvas_bar.as_ref().as_ref() {
                let menus = if bar.has_drawer() {
                    collect_menus(bar, drawer_choices(bar).collect(), true)
                } else if let Some((_, layout)) = next.presented_canvas_bar(bar.context) {
                    let mut m = collect_menus(bar, bar.items.iter().take(layout.items).chain(&bar.completion).collect(), false);
                    m.extend(session.canvas_bar_menu(bar.context, layout.items).map(|menu| (crate::CanvasBarMenuId::More, menu)));
                    m
                } else {
                    Vec::new()
                };
                next.canvas_bar_menus = menus.into();
            } else if !next.canvas_bar_menus.is_empty() {
                next.canvas_bar_menus = Arc::from([]);
            }
        }
        if !Arc::ptr_eq(&self.settings_bar, &next.settings_bar)
            || (mask & (regions::DOCUMENT | regions::SETTINGS_BAR | regions::COMMANDS | regions::SETTINGS)) != 0
        {
            if let Some(bar) = next.settings_bar.as_ref().as_ref() {
                let has_guides = bar.items.iter().any(|item| item.menu == Some(crate::CanvasBarMenu::Guides));
                let unchanged = !has_guides && (mask & regions::SETTINGS) == 0
                    && self.settings_bar.as_ref().as_ref().is_some_and(|prev| prev.context == bar.context && drawer_choices(prev).eq(drawer_choices(bar)));
                if !unchanged {
                    next.settings_bar_menus = collect_menus(bar, drawer_choices(bar).collect(), true).into();
                }
            } else if !next.settings_bar_menus.is_empty() {
                next.settings_bar_menus = Arc::from([]);
            }
        }
        let phone = session.phone_layout();
        next.system_bars = crate::SystemBars::for_phone(
            next.settings.platform,
            session.device_class(),
            phone.as_ref(),
            session.gallery_shown() || next.gallery.screen == crate::gallery::ScreenMode::Gallery,
            next.settings.theme,
        );
        if let Some(phone) = phone {
            let sliders_visible = next.phone_sliders_visible(&phone);
            let fills = next.phone_slider_fills();
            next.phone_edge_mask = phone.edge_mask_for_fills(sliders_visible, fills);
            if next.phone_exclusions_enabled {
                next.phone_android_exclusions = phone.android_exclusion_rects_for_fills(
                    next.phone_exclusions_blocked(),
                    sliders_visible,
                    fills,
                    session.surface_scale().max(0.5),
                );
            } else if !next.phone_android_exclusions.is_empty() {
                next.phone_android_exclusions = Vec::new();
            }
        } else {
            next.phone_edge_mask = crate::PhoneEdgeMask::default();
            if !next.phone_android_exclusions.is_empty() {
                next.phone_android_exclusions = Vec::new();
            }
        }
        next
    }

    pub fn phone_slider_fills(&self) -> [f32; 2] {
        [0, 1].map(|i| {
            self.controls.phone_sliders[i].as_ref().map_or(f32::NAN, |bound| {
                match bound.field.numeric.resolve(f64::from(bound.field.value), crate::NumericOperation::Format) {
                    Ok(resolved) => resolved.fill as f32,
                    Err(_) => {
                        let span = (bound.field.numeric.soft_max - bound.field.numeric.soft_min).max(1e-6);
                        ((f64::from(bound.field.value) - bound.field.numeric.soft_min) / span).clamp(0.0, 1.0) as f32
                    }
                }
            })
        })
    }

    pub fn phone_sliders_visible(&self, _phone: &crate::PhoneLayout) -> bool {
        self.controls.phone_sliders.iter().any(Option::is_some)
    }

    pub fn phone_exclusions_blocked(&self) -> bool {
        self.active_phone_sheet.is_some()
            || self.settings_open
            || self.gallery.screen == crate::gallery::ScreenMode::Gallery
            || self.document.new_drawing.is_some()
            || self.tool_picker.is_some()
            || self.toolbar_manager.is_some()
            || self.toolbar_prompt.is_some()
            || self.export_dialog.is_some()
            || self.document_properties.is_some()
            || self.import_report.is_some()
            || self.import_prompt.is_some()
            || self.profile_manager.is_some()
            || self.source_dialog.is_some()
            || self.color_change_dialog.is_some()
            || self.color_editor.is_some()
            || self.palette_prompt.is_some()
            || self.paper_picker.is_some()
            || self.workspace_manager.as_ref().is_some_and(|w| w.page.is_some() || w.prompt.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::Recorder;
    use crate::{Localizer, Platform, UiLanguage, UiSession};

    #[test]
    fn delta_publish_reuses_unchanged_arcs_and_updates_changed_region() {
        let session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let initial = UiSnapshot::from_state(
            session.state(),
            UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() },
            0,
        );
        let camera_only = initial.publish_delta(
            session.state(),
            UiChange { revision: session.state().revision + 1, regions: regions::CAMERA, ..Default::default() },
            1,
        );
        assert!(!Arc::ptr_eq(&initial.camera, &camera_only.camera));
        assert!(Arc::ptr_eq(&initial.layout, &camera_only.layout));
        assert!(Arc::ptr_eq(&initial.brush, &camera_only.brush));
        assert!(Arc::ptr_eq(&initial.document, &camera_only.document));
        assert!(Arc::ptr_eq(&initial.commands, &camera_only.commands));
        assert!(Arc::ptr_eq(&initial.toolbar_tiles, &camera_only.toolbar_tiles));
        let sample = camera_only.publish_delta(session.state(), UiChange { regions: regions::COLOR_PREVIEW, ..Default::default() }, 2);
        assert!(Arc::ptr_eq(&initial.toolbar_tiles, &sample.toolbar_tiles));
        assert!(Arc::ptr_eq(&initial.settings, &camera_only.settings));
        assert!(Arc::ptr_eq(&initial.host, &camera_only.host));
        assert!(Arc::ptr_eq(&initial.customization, &camera_only.customization));
        assert!(Arc::ptr_eq(&initial.command_search, &camera_only.command_search));
        assert!(Arc::ptr_eq(&initial.canvas_bar, &camera_only.canvas_bar));
        assert!(Arc::ptr_eq(&initial.histograms, &camera_only.histograms));
        assert!(Arc::ptr_eq(&initial.pressure_calibration, &camera_only.pressure_calibration));
        assert!(Arc::ptr_eq(&initial.tilt_calibration, &camera_only.tilt_calibration));
        assert_eq!(camera_only.acked_action_seq, 1);

        let moved = camera_only.publish_delta(session.state(), UiChange { regions: regions::CANVAS_BAR_GEOMETRY, ..Default::default() }, 2);
        assert!(Arc::ptr_eq(&camera_only.canvas_bar, &moved.canvas_bar));

        let unchanged = camera_only.publish_delta(
            session.state(),
            UiChange { revision: session.state().revision + 1, regions: 0, ..Default::default() },
            2,
        );
        assert!(Arc::ptr_eq(&camera_only.camera, &unchanged.camera));
        assert!(Arc::ptr_eq(&camera_only.document, &unchanged.document));
    }

    #[test]
    fn delta_publish_camera_and_noop_latency() {
        let session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let mut snap = UiSnapshot::from_state(
            session.state(),
            UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() },
            0,
        );
        let iterations = 10_000u64;
        let t0 = std::time::Instant::now();
        for i in 1..=iterations {
            snap = snap.publish_delta(
                session.state(),
                UiChange { revision: i, regions: 0, ..Default::default() },
                i,
            );
        }
        let noop_ns = t0.elapsed().as_nanos() as f64 / iterations as f64;
        let t1 = std::time::Instant::now();
        for i in 1..=iterations {
            snap = snap.publish_delta(
                session.state(),
                UiChange { revision: i, regions: regions::CAMERA, ..Default::default() },
                i,
            );
        }
        let camera_ns = t1.elapsed().as_nanos() as f64 / iterations as f64;
        eprintln!("UiSnapshot publish_delta: noop={noop_ns:.1}ns camera={camera_ns:.1}ns");
        assert!(snap.acked_action_seq == iterations);
    }

    fn assert_snapshot_matches(step: &str, delta: &UiSnapshot, fresh: &UiSnapshot) {
        assert_eq!(delta.revision, fresh.revision, "{step}: revision");
        assert_eq!(delta.acked_action_seq, fresh.acked_action_seq, "{step}: acked_action_seq");
        assert_eq!(format!("{:?}", delta.layout), format!("{:?}", fresh.layout), "{step}: layout");
        assert_eq!(format!("{:?}", delta.brush), format!("{:?}", fresh.brush), "{step}: brush");
        assert_eq!(format!("{:?}", delta.document), format!("{:?}", fresh.document), "{step}: document");
        assert_eq!(format!("{:?}", delta.commands), format!("{:?}", fresh.commands), "{step}: commands");
        assert_eq!(format!("{:?}", delta.settings), format!("{:?}", fresh.settings), "{step}: settings");
        assert_eq!(format!("{:?}", delta.camera), format!("{:?}", fresh.camera), "{step}: camera");
        assert_eq!(format!("{:?}", delta.host), format!("{:?}", fresh.host), "{step}: host");
        assert_eq!(
            format!("{:?}", delta.customization),
            format!("{:?}", fresh.customization),
            "{step}: customization"
        );
        assert_eq!(
            format!("{:?}", delta.command_search),
            format!("{:?}", fresh.command_search),
            "{step}: command_search"
        );
        assert_eq!(
            format!("{:?}", delta.canvas_bar),
            format!("{:?}", fresh.canvas_bar),
            "{step}: canvas_bar"
        );
        assert_eq!(
            format!("{:?}", delta.histograms),
            format!("{:?}", fresh.histograms),
            "{step}: histograms"
        );
        assert_eq!(
            format!("{:?}", delta.pressure_calibration),
            format!("{:?}", fresh.pressure_calibration),
            "{step}: pressure_calibration"
        );
        assert_eq!(
            format!("{:?}", delta.tilt_calibration),
            format!("{:?}", fresh.tilt_calibration),
            "{step}: tilt_calibration"
        );
    }

    #[test]
    fn delta_publish_matches_from_state_across_scripted_session() {
        use crate::{ColorAction, CommandId, LayerAction, UiAction};
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let mut snap = UiSnapshot::from_state(
            session.state(),
            UiChange {
                revision: session.state().revision,
                regions: regions::ALL,
                ..Default::default()
            },
            0,
        );
        let mut seq = 0u64;
        let mut apply = |label: &str, session: &mut UiSession<Recorder>, action: UiAction| {
            let change = session.dispatch(action).unwrap();
            seq += 1;
            let delta = snap.publish_delta(session.state(), change, seq);
            let fresh = UiSnapshot::from_state(session.state(), change, seq);
            assert_snapshot_matches(label, &delta, &fresh);
            snap = delta;
        };

        apply(
            "layer_new_1",
            &mut session,
            UiAction::Layer {
                action: LayerAction::New {
                    group: false,
                    clipped: false,
                },
            },
        );
        let layer_id = session.state().layers[0].id;
        apply(
            "layer_opacity",
            &mut session,
            UiAction::SetLayerOpacity {
                id: Some(layer_id),
                opacity: 0.65,
            },
        );
        apply(
            "layer_visibility_off",
            &mut session,
            UiAction::SetLayerVisibility {
                id: layer_id,
                visible: false,
            },
        );
        apply(
            "layer_visibility_on",
            &mut session,
            UiAction::SetLayerVisibility {
                id: layer_id,
                visible: true,
            },
        );
        apply(
            "layer_rename_begin",
            &mut session,
            UiAction::Layer {
                action: LayerAction::BeginRename { id: layer_id },
            },
        );
        apply(
            "layer_rename_cancel",
            &mut session,
            UiAction::Layer {
                action: LayerAction::CancelRename,
            },
        );
        apply(
            "layer_duplicate",
            &mut session,
            UiAction::Layer {
                action: LayerAction::DuplicateSelected,
            },
        );
        apply("brush_size", &mut session, UiAction::SetBrushSize { value: 42.0 });
        apply(
            "brush_opacity",
            &mut session,
            UiAction::SetBrushOpacity { value: 0.8 },
        );
        apply(
            "color_set",
            &mut session,
            UiAction::SetColor {
                rgba: [0.2, 0.5, 0.9, 1.0],
            },
        );
        apply(
            "color_swap",
            &mut session,
            UiAction::Color {
                action: ColorAction::Swap,
            },
        );
        apply("camera_zoom", &mut session, UiAction::SetZoom { zoom: 1.5 });
        apply(
            "camera_rotation",
            &mut session,
            UiAction::SetRotation { rotation: 0.25 },
        );
        apply(
            "camera_zoom_lock",
            &mut session,
            UiAction::SetZoomLocked { locked: true },
        );
        apply(
            "camera_zoom_unlock",
            &mut session,
            UiAction::SetZoomLocked { locked: false },
        );
        apply(
            "settings_dark",
            &mut session,
            UiAction::SetTheme {
                theme: Some(Theme::Dark),
            },
        );
        apply(
            "settings_light",
            &mut session,
            UiAction::SetTheme {
                theme: Some(Theme::Light),
            },
        );
        apply(
            "settings_clipped",
            &mut session,
            UiAction::ShowClippedColors { visible: true },
        );
        apply(
            "workspace_zen_on",
            &mut session,
            UiAction::Invoke {
                command: CommandId::ZenMode,
            },
        );
        apply(
            "workspace_zen_off",
            &mut session,
            UiAction::Invoke {
                command: CommandId::ZenMode,
            },
        );
        apply(
            "workspace_fullscreen",
            &mut session,
            UiAction::WindowFullscreen { fullscreen: true },
        );
        apply(
            "workspace_unfullscreen",
            &mut session,
            UiAction::WindowFullscreen { fullscreen: false },
        );
        apply(
            "notice_flatten",
            &mut session,
            UiAction::Invoke {
                command: CommandId::FlattenImage,
            },
        );
        if let Some(notice) = session.state().notice.as_ref() {
            let notice_id = notice.id;
            apply(
                "notice_decline",
                &mut session,
                UiAction::Notice {
                    id: notice_id,
                    accept: false,
                    action: None,
                },
            );
        }
    }

    #[test]
    fn delta_publish_1000_layers_document_clone_cost() {
        use crate::{LayerAction, UiAction};
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        for _ in 0..999 {
            session
                .dispatch(UiAction::Layer {
                    action: LayerAction::New {
                        group: false,
                        clipped: false,
                    },
                })
                .unwrap();
        }
        assert!(session.state().layers.len() >= 1000);
        let mut snap = UiSnapshot::from_state(
            session.state(),
            UiChange {
                revision: session.state().revision,
                regions: regions::ALL,
                ..Default::default()
            },
            0,
        );
        let layer_id = session.state().layers[0].id;
        let iterations = 100u64;
        let mut total_publish_ns = 0u128;
        let mut total_action_and_publish_ns = 0u128;
        for i in 1..=iterations {
            let opacity = 0.2 + ((i % 80) as f32) * 0.01;
            let t0 = std::time::Instant::now();
            let change = session
                .dispatch(UiAction::SetLayerOpacity {
                    id: Some(layer_id),
                    opacity,
                })
                .unwrap();
            let t1 = std::time::Instant::now();
            snap = snap.publish_delta(session.state(), change, i);
            let t2 = std::time::Instant::now();
            total_publish_ns += t2.duration_since(t1).as_nanos();
            total_action_and_publish_ns += t2.duration_since(t0).as_nanos();
        }
        let publish_us = total_publish_ns as f64 / iterations as f64 / 1000.0;
        let total_us = total_action_and_publish_ns as f64 / iterations as f64 / 1000.0;
        eprintln!(
            "UiSnapshot 1000-layer document change: publish_delta={publish_us:.1}us action+publish={total_us:.1}us layers={}",
            snap.document.layers.len()
        );
        assert_eq!(snap.document.layers.len(), session.state().layers.len());
        #[cfg(not(debug_assertions))]
        assert!(
            total_us < 2000.0,
            "1000-layer SetLayerOpacity + publish_delta took {total_us:.1} us (>= 2000 us budget)"
        );
    }

    #[test]
    fn publishing_an_unchanged_state_keeps_the_tool_panel_view() {
        let mut session = UiSession::blank_localized(Recorder::default(), [1600, 1000], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let initial = UiSnapshot::from_state(session.state(), UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() }, 0);
        assert_eq!(*initial.tool_panel, session.state().tool_settings_panel());
        assert_eq!(session.state().tool_settings_panel(), session.state().tool_settings_panel());
        let revision = session.state().revision;
        let all = initial.publish_session(&mut session, UiChange { revision, regions: regions::ALL, ..Default::default() }, 1);
        assert!(Arc::ptr_eq(&initial.tool_panel, &all.tool_panel), "an unchanged declaration keeps its Arc");
        let quiet = all.publish_session(&mut session, UiChange { revision, regions: 0, ..Default::default() }, 2);
        assert!(Arc::ptr_eq(&all.tool_panel, &quiet.tool_panel));
        let change = session.dispatch(crate::UiAction::SetToolSetting { id: "size".into(), value: 40. }).unwrap();
        let edited = quiet.publish_session(&mut session, change, 3);
        assert!(!Arc::ptr_eq(&quiet.tool_panel, &edited.tool_panel));
        assert_eq!(*edited.tool_panel, session.state().tool_settings_panel());
    }

    #[test]
    fn publish_session_reuses_layout_arc_when_managed_workspace_is_unchanged() {
        use crate::{ManagedWorkspace, WorkspaceChoice};
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Windows,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let switcher = vec![
            WorkspaceChoice {
                id: "builtin:workspace:default".into(),
                name: "Default".into(),
            },
            WorkspaceChoice {
                id: "builtin:workspace:photographer".into(),
                name: "Photo".into(),
            },
        ];
        session.managed_workspace = Some(ManagedWorkspace {
            id: "builtin:workspace:default".into(),
            name: "Default".into(),
            baseline: session.state().workspace.layout.clone(),
            choices: switcher.clone(),
            switcher: switcher.clone(),
            switcher_phone_grids: Default::default(),
        });
        let initial = UiSnapshot::from_state(
            session.state(),
            UiChange {
                revision: session.state().revision,
                regions: regions::ALL,
                ..Default::default()
            },
            0,
        );
        let revision = session.state().revision;
        let published = initial.publish_session(
            &mut session,
            UiChange {
                revision,
                regions: 0,
                ..Default::default()
            },
            1,
        );
        assert_eq!(published.layout.workspace_id.as_deref(), Some("builtin:workspace:default"));
        assert_eq!(published.layout.workspace_switcher, switcher);

        let unchanged = published.publish_session(
            &mut session,
            UiChange {
                revision,
                regions: 0,
                ..Default::default()
            },
            2,
        );
        assert!(Arc::ptr_eq(&published.layout, &unchanged.layout));

        session.managed_workspace.as_mut().unwrap().id = "builtin:workspace:photographer".into();
        let switched = unchanged.publish_session(
            &mut session,
            UiChange {
                revision,
                regions: 0,
                ..Default::default()
            },
            3,
        );
        assert!(!Arc::ptr_eq(&unchanged.layout, &switched.layout));
        assert_eq!(
            switched.layout.workspace_id.as_deref(),
            Some("builtin:workspace:photographer")
        );
    }

    #[test]
    fn publish_session_projects_proof_panel_mode_and_profile_name() {
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let ch0 = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap0 = UiSnapshot::from_state(session.state(), ch0, 0).publish_session(&mut session, ch0, 0);
        assert_eq!(snap0.proof_mode, crate::ProofMode::Off);
        assert_eq!(snap0.proof_print.profile_name, None);

        let ch1 = session.select_proof_mode(crate::ProofMode::Print).unwrap();
        let snap1 = snap0.publish_session(&mut session, ch1, 1);
        assert_eq!(snap1.proof_mode, crate::ProofMode::Print);
        assert!(!snap1.soft_proof);

        let ch2 = session.select_proof_mode(crate::ProofMode::Off).unwrap();
        let snap2 = snap1.publish_session(&mut session, ch2, 2);
        assert_eq!(snap2.proof_mode, crate::ProofMode::Off);

        use crate::proof_panel::{PrintProofRevision, PrintProofView};
        let profile = layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb);
        let ch3 = session.set_proof_recipe(Some(layer_core::color::ProofRecipe::new("First print".into(), profile.clone()))).unwrap();
        let snap3 = snap2.publish_session(&mut session, ch3, 3);
        assert_eq!(snap3.proof_print.profile_name.as_deref(), Some("First print"));
        let revision = PrintProofRevision { renderer: 10, edits: 1 };
        let draft = snap3.publish_session_with_proof(&mut session, UiChange::default(), 3, Some(revision),
            |_| PrintProofView { busy: true, ..(*snap3.proof_print).clone() });
        let settled = draft.publish_session_with_proof(&mut session, UiChange::default(), 3,
            Some(PrintProofRevision { edits: 2, ..revision }), |_| (*snap3.proof_print).clone());
        assert!(draft.proof_print.busy && !settled.proof_print.busy);
        let ch4 = session.set_proof_recipe(Some(layer_core::color::ProofRecipe::new("Replacement".into(), profile))).unwrap();
        let snap4 = settled.publish_session(&mut session, ch4, 4);
        assert_eq!(snap4.proof_print.profile_name.as_deref(), Some("Replacement"));
    }

    #[test]
    fn published_menus_match_freshly_built_ones_after_every_command_and_panel_change() {
        use crate::{ApplicationMenu, CommandId, CustomizationAction, Panel, UiAction};
        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let mut snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
        let panels = [true, false].into_iter().flat_map(|visible| Panel::ALL.iter().map(move |&panel| UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel, visible },
        }));
        let commands = CommandId::ALL.iter().map(|&command| UiAction::Invoke { command });
        let mut stale = Vec::new();
        for (seq, action) in panels.chain(commands).enumerate() {
            let step = format!("{action:?}");
            let Ok(change) = session.dispatch(action) else { continue };
            snap = snap.publish_session(&mut session, change, seq as u64 + 1);
            for menu in ApplicationMenu::ALL.into_iter().chain([ApplicationMenu::Primary]) {
                let fresh = session.application_menu(menu);
                if format!("{:?}", snap.application_menu(menu)) != format!("{:?}", Some(&fresh)) {
                    stale.push(format!("{menu:?} after {step} (regions {:#x})", change.regions));
                }
            }
        }
        assert!(stale.is_empty(), "{} stale menus:\n{}", stale.len(), stale.join("\n"));
    }

    #[test]
    fn publish_session_refreshes_window_and_primary_menu_panel_checkmarks_on_layout_change() {
        use crate::{ApplicationMenu, ContextMenuItem, CustomizationAction, Panel, UiAction};
        fn find_panel_item(sections: &[Vec<ContextMenuItem>], target: Panel) -> Option<(Option<bool>, Option<UiAction>)> {
            for item in sections.iter().flatten() {
                if matches!(
                    item.action,
                    Some(UiAction::Customize {
                        action: CustomizationAction::SetPanelVisible { panel, .. }
                    }) if panel == target
                ) {
                    return Some((item.selected, item.action.clone()));
                }
                if let Some(found) = find_panel_item(&item.sections, target) {
                    return Some(found);
                }
            }
            None
        }
        let lookup = |snap: &UiSnapshot, menu: ApplicationMenu, panel: Panel| {
            let sections = &snap.application_menu(menu).expect("published menu").sections;
            find_panel_item(sections, panel).expect("panel menu item")
        };

        let mut session = UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let ch0 = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap0 = UiSnapshot::from_state(session.state(), ch0, 0).publish_session(&mut session, ch0, 0);

        // Open another panel first so UndoWorkspace is already enabled and subsequent
        // SetPanelVisible changes emit regions::LAYOUT without regions::COMMANDS.
        let ch1 = session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetPanelVisible { panel: Panel::Histogram, visible: true },
            })
            .unwrap();
        let snap1 = snap0.publish_session(&mut session, ch1, 1);

        let expect_show = Some(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel: Panel::Waveform, visible: true },
        });
        let expect_hide = Some(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel: Panel::Waveform, visible: false },
        });
        assert_eq!(lookup(&snap1, ApplicationMenu::Window, Panel::Waveform), (Some(false), expect_show.clone()));
        assert_eq!(lookup(&snap1, ApplicationMenu::Primary, Panel::Waveform), (Some(false), expect_show.clone()));

        let show_action = lookup(&snap1, ApplicationMenu::Window, Panel::Waveform).1.unwrap();
        let ch2 = session.dispatch(show_action).unwrap();
        assert_ne!(ch2.regions & regions::LAYOUT, 0, "SetPanelVisible must mark LAYOUT");
        assert_eq!(ch2.regions & regions::COMMANDS, 0, "subsequent panel toggle should not require COMMANDS");
        let snap2 = snap1.publish_session(&mut session, ch2, 2);
        assert!(session.state().workspace.layout.panel_group(Panel::Waveform).is_some());
        assert_eq!(lookup(&snap2, ApplicationMenu::Window, Panel::Waveform), (Some(true), expect_hide.clone()));
        assert_eq!(lookup(&snap2, ApplicationMenu::Primary, Panel::Waveform), (Some(true), expect_hide.clone()));

        let hide_action = lookup(&snap2, ApplicationMenu::Window, Panel::Waveform).1.unwrap();
        let ch3 = session.dispatch(hide_action).unwrap();
        let snap3 = snap2.publish_session(&mut session, ch3, 3);
        assert!(session.state().workspace.layout.panel_group(Panel::Waveform).is_none());
        assert_eq!(lookup(&snap3, ApplicationMenu::Window, Panel::Waveform), (Some(false), expect_show.clone()));
        assert_eq!(lookup(&snap3, ApplicationMenu::Primary, Panel::Waveform), (Some(false), expect_show));
    }
}
