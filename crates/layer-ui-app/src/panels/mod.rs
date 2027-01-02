pub mod adjustments; pub mod color; pub mod filter_types; pub mod histogram;
pub mod layers; pub mod navigator; pub mod palettes; pub mod proof; pub mod properties;
pub mod sizes; pub mod stats; pub mod tool_set; pub mod tool_settings; pub mod toolbar;
mod text_input;
mod gradient;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use accesskit::NodeId;
use ctk::{
    AsyncResult, AsyncResults, ImeCursorState, ImeEvent, TextField, KeyModifiers, KeyPress, LongPressEvent, MountId,
    MountRegistry, NumericControlAction, NumericControlsUpdate, PointerEvent,
    PointerPhase, ScrollAreaKey, ScrollHitOffset, ScrollView, SecondaryClickEvent,
    SliderGroup, SliderHit, Update, controls_revision, hash_key,
};
use ctk_scene::{Rect, TransformId};
use layer_core::color::hdr::SdrRendition;
use layer_ui::{
    CloseDecision, ColorShape, ContactPhase, EffectAction,
    LayerAction, NumericControl, NumericOperation, Panel,
    PanelMeasurementBatch,
    PanelScrollMeasurement, ToolbarControl, UiAction, UiSnapshot, proof_panel::ProofAction,
};
use layer_ui_kit::{CAPY_METRICS, CapyMetrics, components::controls::BrushSwatchTexture, metrics::panel};

use crate::{
    SliderId, header::resolve_header_geometry, hit::{ComponentKey, PanelSlot, SceneHits},
    panel_ctx::{PanelContentContext, resolve_slider_fill_and_text, scroll_keys},
    targets::{ScenePartTables, ScrollBindings},
};
use {
    adjustments::AdjustmentsPanel, color::ColorPanel,
    layers::LayersPanel,
    navigator::NavigatorPanel, palettes::PalettesPanel, proof::ProofPanel,
    properties::PropertiesPanel,
    tool_set::ToolSetPanel, tool_settings::ToolSettingsPanel, toolbar::ToolbarPanel,
};

pub type PanelSliderGroup = SliderGroup<SliderId, NumericControl>;

#[derive(Debug)]
pub enum SessionCommand {
    Ui { action: UiAction, surface: Option<layer_ui::SurfaceId> }, Proof(ProofAction),
    SelectDrawingTab(String), CloseDrawingTab(String),
    ReorderDrawingTab { id: String, before_id: Option<String> },
    DrawingTabOrderHistory { redo: bool },
    StrokeRecording, CrashReport, RestartCanvas,
    CloseConfirm(u32, CloseDecision), WindowAnswer(u64, bool), SessionRecovery(u64, layer_ui::RestoreChoice), CancelRequest(u64),
    Chrome { event: layer_ui::ChromeEvent, facts: layer_ui::ChromeFacts, viewport: [f32; 2] },
}

impl SessionCommand {
    pub fn ui(action: UiAction) -> Self { Self::Ui { action, surface: None } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CopyTarget { Preference(layer_ui::PreferenceId), CreditLicense, Diagnostics, HostError, ColorHex, ColorValues(usize) }

#[derive(Debug)]
pub(crate) enum AppIntent {
    Session(SessionCommand),
    Copy { text: String, target: CopyTarget },
    CopyEnded,
    BrushLoadingDue,
    JobNoticeDue,
    SaveNoticeDue,
    NoticeDue,
    OpenMenu { source: crate::popup::MenuSource, anchor: Rect, opener: Option<(MountId, Option<NodeId>)> },
    ShowTooltip { target: ctk::LocalHit, content: ctk::TooltipContent, anchor: Rect },
    RequestLayerContextMenu { request: u64, target: layer_ui::LayerContextTarget, anchor: Rect, mount: MountId, opener: Option<NodeId>, overflow: Vec<layer_ui::ContextMenuItem>, button: bool },
    OpenSetList { anchor: Rect, opener: Option<NodeId> },
    ToggleBarDrawer { slot: layer_ui::CanvasBarSlot },
    MenuSwipeBack,
}

impl From<UiAction> for AppIntent {
    fn from(action: UiAction) -> Self { Self::Session(SessionCommand::ui(action)) }
}
impl From<ProofAction> for AppIntent {
    fn from(action: ProofAction) -> Self { Self::Session(SessionCommand::Proof(action)) }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PanelPartKey {
    Action(u64), CircleAction(u64), Menu(u64), Local(u64), Slider(SliderId), NumericReadout(SliderId),
    NumericLabel(SliderId), NumericDial(SliderId), NumericRange(SliderId, SliderId),
    ScrollArea(ScrollAreaKey), Scrollbar(ScrollAreaKey), ToolbarTile(u32), LayerBlendButton { document_id: Option<Arc<str>>, layer: u64 },
    LayerRow { document: u64, layer: u64 }, LayerRenameInput(u64), ProofDial, CurvePlot(u64, String), LevelsPlot(u64), GradientBar(layer_ui::GradientDestination), ColorWheelStage(Option<layer_ui::ColorEditContext>),
    NavigatorOverview, TileGrip(u32, Panel), BarReorderGrip(u64), BarSettingReset(u64),
    PhoneSheetFilterAction(layer_ui_kit::components::header::PhoneFooterTarget),
}
impl PanelPartKey { pub fn token(&self) -> u64 { hash_key(self) } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SliderSurface { Track, Scrub, Bar }

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PanelPart {
    Action { key: u64, action: UiAction }, CircleAction { key: u64, action: UiAction },
    SplitAction { key: u64, action: UiAction, menu_key: crate::popup::PanelMenuKey, source: crate::popup::MenuSource },
    ToolChoice { key: u64, action: UiAction, grab: layer_ui::BubbleGrab, source: ComponentKey },
    PaletteSwatch { palette: u64, id: u64, geometry: layer_ui_kit::components::charts::PaletteSwatchGeometry },
    PaletteName { target: palettes::NameTarget }, PaletteChoice(u64),
    Menu { key: crate::popup::PanelMenuKey, source: crate::popup::MenuSource, node: NodeId }, Local { key: u64 }, LocalButton { key: u64 }, Splitter { key: u64, splitter: ctk::Splitter },
    ProofMode { mode: layer_ui::ProofMode, document_epoch: u64 },
    Slider {
        id: SliderId, tx: TransformId, track_offset: Rect, surface: SliderSurface,
        vertical: bool, numeric: NumericControl, value: f32,
    },
    NumericReadout { id: SliderId, numeric: NumericControl, value: f32, bar_track: Option<Rect> },
    NumericLabel { id: SliderId, numeric: NumericControl },
    NumericDial { id: SliderId, numeric: NumericControl, value: f32 },
    NumericRange { ids: [SliderId; 2], numerics: Arc<[NumericControl; 2]>, values: [f32; 2], vertical: bool },
    ScrollArea { key: ScrollAreaKey, max_scroll_y: f32 },
    Scrollbar { key: ScrollAreaKey, track: ctk::widget::ScrollbarTrack },
    ToolbarTile { tile_id: u32, control: ToolbarControl },
    LayerBlendButton { document_id: Option<Arc<str>>, layer_id: u64, node: NodeId },
    LayerFooterMore { document: u64, width: f32, scale: Option<layer_ui::DrawerScale>, target: Option<layer_ui::LayerContextTarget> },
    LayerRow {
        document: u64, id: u64, geometry: layer_ui_kit::components::layer_row::LayerRowHitGeometry,
        swipe: layer_ui::LayerSwipePolicy, right_swipe: Option<LayerAction>,
    },
    LayerSwipeAction { document: u64, id: u64, key: u64, swipe: layer_ui::LayerSwipePolicy, action: UiAction },
    LayerRenameInput { id: u64 }, ProofDial { size: f32, document_epoch: u64 }, NavigatorOverview,
    CurvePlot { layer_id: u64, key: String, label: String, epoch: u64, inset: f32, points: usize },
    LevelsPlot { model: Box<layer_ui::LevelsBarModel> },
    GradientBar {
        target: layer_ui::GradientDestination,
        positions: Vec<f32>,
        selected: usize,
        can_add: bool,
        node: NodeId,
        tap_color: Option<(u64, Option<u64>, Box<layer_core::GradientDefinition>)>,
    },
    ColorWheelStage {
        stage_size: f32, wheel: Rect,
        shape: ColorShape, hdr_range: Option<[f32; 2]>, hdr_sensitive: bool, context: Option<layer_ui::ColorEditContext>,
    },
    TileGrip { group: u32, panel: Panel, tx: TransformId },
    BarReorderGrip { id: u64, index: usize, list_top: f32, pitch: f32, count: usize, gap: Option<(usize, f32)>, node: accesskit::NodeId },
    BarSettingReset { entry_id: u64 },
    PhoneSheetFilterAction { context: layer_ui::CanvasBarContext, target: layer_ui_kit::components::header::PhoneFooterTarget, enabled: bool },
}
impl PanelPart {
    pub(crate) fn is_button(&self) -> bool { self.button_action().is_some() || matches!(self, Self::ToolbarTile { .. } | Self::LocalButton { .. } | Self::BarSettingReset { .. } | Self::PaletteSwatch { .. } | Self::PaletteName { .. } | Self::PaletteChoice(_) | Self::ProofMode { .. } | Self::LayerBlendButton { .. } | Self::LayerFooterMore { .. }) }

    pub(crate) fn button_action(&self) -> Option<&UiAction> {
        match self {
            Self::Action { action, .. } | Self::CircleAction { action, .. } | Self::SplitAction { action, .. } | Self::ToolChoice { action, .. } | Self::LayerSwipeAction { action, .. } => Some(action),
            _ => None,
        }
    }

    pub(crate) fn split_menu(&self) -> Option<(&crate::popup::PanelMenuKey, &crate::popup::MenuSource)> {
        match self {
            Self::SplitAction { menu_key, source, .. } => Some((menu_key, source)),
            _ => None,
        }
    }

    pub fn key(&self) -> PanelPartKey {
        use PanelPartKey as K;
        match self {
            Self::Action { key, .. } | Self::SplitAction { key, .. } | Self::ToolChoice { key, .. } | Self::LayerSwipeAction { key, .. } => K::Action(*key),
            Self::PaletteSwatch { id, .. } => K::Action(hash_key((2u8, *id))),
            Self::CircleAction { key, .. } => K::CircleAction(*key),
            Self::Menu { key, .. } => K::Menu(key.id),
            Self::Local { key } | Self::LocalButton { key } | Self::Splitter { key, .. } => K::Local(*key),
            Self::ProofMode { mode, .. } => K::Local(proof::mode_button_key(*mode)),
            Self::PaletteChoice(id) => K::Local(hash_key(("palette-choice", *id))),
            Self::PaletteName { .. } => K::Local(palettes::info_row_key()),
            Self::Slider { id, .. } => K::Slider(id.clone()),
            Self::NumericReadout { id, .. } => K::NumericReadout(id.clone()),
            Self::NumericLabel { id, .. } => K::NumericLabel(id.clone()),
            Self::NumericDial { id, .. } => K::NumericDial(id.clone()),
            Self::NumericRange { ids, .. } => K::NumericRange(ids[0].clone(), ids[1].clone()),
            Self::ScrollArea { key, .. } => K::ScrollArea(*key),
            Self::Scrollbar { key, .. } => K::Scrollbar(*key),
            Self::ToolbarTile { tile_id, .. } => K::ToolbarTile(*tile_id),
            Self::LayerBlendButton { document_id, layer_id, .. } => K::LayerBlendButton { document_id: document_id.clone(), layer: *layer_id },
            Self::LayerFooterMore { .. } => K::Local(layers::footer_more_key()),
            Self::LayerRow { document, id, .. } => K::LayerRow { document: *document, layer: *id },
            Self::LayerRenameInput { id } => K::LayerRenameInput(*id),
            Self::ProofDial { .. } => K::ProofDial,
            Self::CurvePlot { layer_id, key, .. } => K::CurvePlot(*layer_id, key.clone()),
            Self::LevelsPlot { model } => K::LevelsPlot(model.layer),
            Self::GradientBar { target, .. } => K::GradientBar(target.clone()),
            Self::ColorWheelStage { context, .. } => K::ColorWheelStage(*context),
            Self::NavigatorOverview => K::NavigatorOverview,
            Self::TileGrip { group, panel, .. } => K::TileGrip(*group, *panel),
            Self::BarReorderGrip { id, .. } => K::BarReorderGrip(*id),
            Self::BarSettingReset { entry_id } => K::BarSettingReset(*entry_id),
            Self::PhoneSheetFilterAction { target, .. } => K::PhoneSheetFilterAction(*target),
        }
    }
}

pub(crate) fn measure_panel(snap: &UiSnapshot, panel: Panel, width: f32, m: &CapyMetrics) -> (f32, Option<PanelScrollMeasurement>) {
    use layer_ui_kit::components::{
        charts::{AdjustmentsLayout, BrushSizeGrid, PalettePanelRects, ScopePanelRects, stats_content_height},
        controls::ToolSetLayout, panel_layout::ListPanel,
    };
    let padded = |height: f32| height + 2. * m.spacing.panel_inset;
    let natural = |height| (height, Some(PanelScrollMeasurement { fixed_height: 0., unit_height: 0. }));
    match panel {
        Panel::Layers => { let (height, scroll) = layers_height(snap, false, m); (height, Some(scroll)) }
        Panel::Properties => natural(properties_height(snap, width, m)),
        Panel::Adjustments => ListPanel::adjustments_height(&AdjustmentsLayout::compute(&snap.document.adjustments, true, width, m), m),
        Panel::FilterTypes => ListPanel::filter_types_height(snap.document.filter_categories.len(), m),
        Panel::Brushes | Panel::Tools | Panel::BrushSets | Panel::SculptSets => {
            let view = ToolSetPanel::view(panel, snap).presentation(panel, false, snap.layout.workspace.layout.tool_set_rows(panel));
            natural(padded(ToolSetLayout::measure_shared(&view, width, m).content_height()))
        }
        Panel::ToolSettings => natural(tool_settings::content_height(snap, width, m)),
        Panel::Color => (0., None),
        Panel::Palettes => {
            let grid = PalettePanelRects::grid(padded(width), m);
            let (height, scroll) = PalettePanelRects::measured_height(grid, snap.brush.color_library.active_palette().swatches.len() + 1, m);
            (height, Some(scroll))
        }
        Panel::Sizes => { let (slider, presets) = sizes::sizes_visibility(snap); natural(padded(BrushSizeGrid::new(width, slider, presets, m).height())) }
        Panel::Navigator => ListPanel::navigator_height(width, panel_document_size(snap), m),
        Panel::Stats => natural(padded(stats_content_height(snap.stats.as_ref().as_ref(), stats::offers_crash_report(snap), m))),
        Panel::Proof => natural(layer_ui_kit::components::panel_layout::ProofPanelLayout::natural_height(width, snap.proof_mode, snap.proof_print.busy || snap.proof_print.error.is_some(), m)),
        Panel::Histogram | Panel::Waveform => (ScopePanelRects::measured_height(m, panel == Panel::Waveform), None),
        Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) => (panel::DEFAULT_MEASURE_HEIGHT, None),
        Panel::QuickMenuToolbar(_) => (snap.layout.workspace.layout.quick_menu_toolbar_height(panel, padded(width)), None),
    }
}

fn layers_height(snap: &UiSnapshot, compact: bool, metrics: &CapyMetrics) -> (f32, PanelScrollMeasurement) {
    layer_ui_kit::components::panel_layout::LayerPanelLayout::measure(snap.document.layer_tools.presented_rows(&snap.document.layers), compact, metrics)
}

fn properties_height(snap: &UiSnapshot, width: f32, metrics: &CapyMetrics) -> f32 {
    layer_ui_kit::components::charts::PropertyPanelLayout::measured_height(&snap.document.layer_properties, width, metrics)
}

fn panel_document_size(snapshot: &UiSnapshot) -> [u32; 2] {
    layer_ui::DocumentTab::active_or_first(&snapshot.document.tabs).map_or([2048, 1536], |tab| [tab.width, tab.height])
}

pub(crate) fn measure_bubble_card(snapshot: &UiSnapshot, card: &layer_ui::BubbleCard, metrics: &CapyMetrics) -> (PanelScrollMeasurement, f32) {
    let width = (card.size[0] - metrics.spacing.panel_inset * 2.).max(1.);
    (layers_height(snapshot, !card.full, metrics).1, properties_height(snapshot, width, metrics))
}
pub(crate) struct PanelEventCtx<'a> {
    pub panel_mount: MountId, pub is_primary: bool, pub control_surface: Option<layer_ui::ControlSurface>, pub bar_slot: Option<layer_ui::CanvasBarSlot>,
    pub snapshot: Option<&'a UiSnapshot>, pub live_snapshot: Option<&'a UiSnapshot>, pub live_layout: Option<&'a crate::host::LayoutTree>,
    pub hits: &'a SceneHits, pub parts: &'a ScenePartTables,
    pub scroll_offsets: &'a [ScrollHitOffset], pub scroll_bindings: &'a ScrollBindings,
    pub outer_scroll: Option<&'a mut ScrollView>,
    pub scale: f32, pub next_action_seq: &'a mut u64,
    pub bubbles: &'a mut layer_ui_kit::components::bubble::BubbleInteraction,
    pub edits: &'a mut crate::host::RunningEdits,
}
impl PanelEventCtx<'_> {
    pub(crate) fn ref_is_live(&self, source: layer_ui::ControlRef) -> bool {
        self.live_snapshot.is_none_or(|live| live.controls.has_ref(source))
    }
    pub(crate) fn scoped_node(&self, base: NodeId) -> NodeId {
        crate::panel_ctx::scoped_panel_node((!self.is_primary).then_some(self.panel_mount), base)
    }
    pub fn alloc_action_seq(&mut self) -> u64 {
        let seq = *self.next_action_seq; *self.next_action_seq += 1; seq
    }
}

pub(crate) enum PanelEvent<'a, 'b> {
    Pointer {
        event: &'a PointerEvent, part: Option<&'a PanelPart>,
        hit_rect: Rect, ctx: &'a mut PanelEventCtx<'b>,
    },
    SecondaryClick {
        event: SecondaryClickEvent, part: Option<&'a PanelPart>,
        hit_rect: Rect, ctx: &'a mut PanelEventCtx<'b>,
    },
    LongPress {
        event: LongPressEvent, part: Option<&'a PanelPart>,
        hit_rect: Rect, ctx: &'a mut PanelEventCtx<'b>,
    },
    Scroll { delta: [f32; 2], modifiers: KeyModifiers, part: &'a PanelPart, ctx: &'a mut PanelEventCtx<'b> },
    Activate { part: &'a PanelPart, hit_rect: Rect, ctx: &'a mut PanelEventCtx<'b> },
    ContextMenu { part: &'a PanelPart, anchor: Rect, opener: NodeId, ctx: &'a mut PanelEventCtx<'b> },
    SetText { key: u64, text: &'a str },
    KeyEnd(ctk::KeyEnd),
    Key { key: &'a KeyPress, phase: ctk::KeyPhase, now_ns: u64, focused: Option<NodeId>, hit: Option<ctk::LocalHit>, ctx: &'a mut PanelEventCtx<'b> },
    Ime(&'a ImeEvent), FocusLost(NodeId, Option<&'a UiSnapshot>),
    Reconcile { snapshot: &'a UiSnapshot, scale: f32 },
}

pub(crate) trait PanelModule: Send {
    fn extra_revision(&self) -> u64 { 0 }
    fn has_extra_interaction(&self) -> bool { false }
    fn held_key(&self, _node: NodeId) -> Option<&ctk::HeldKey> { None }
    fn active_editor(&self, _node: NodeId) -> Option<&TextField> { None }
    fn is_editing_part(&self, _part: &PanelPart, _node: NodeId) -> bool { false }
    fn is_open_text_part(&self, _part: &PanelPart) -> bool { false }
    fn ime_state(&mut self) -> Option<ImeCursorState> { None }
    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect);
    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent>;
}

pub(crate) use ctk::text_edit::activation_key;

pub(crate) fn menu_choice(label: impl Into<String>, action: UiAction, selected: bool) -> layer_ui::ContextMenuItem {
    layer_ui::ContextMenuItem::command(label, action).radio(selected)
}

pub(crate) fn selected_choice_menu<V: PartialEq>(
    title: &str, current: V, enabled: bool, choices: impl IntoIterator<Item = (V, impl AsRef<str>)>,
    action: impl Fn(V) -> UiAction,
) -> (String, Option<layer_ui::ContextMenu>) {
    let mut selected = String::new();
    let mut items = Vec::new();
    for (value, label) in choices {
        let active = current == value;
        if active { selected = label.as_ref().to_owned(); }
        if enabled { items.push(menu_choice(label.as_ref(), action(value), active)); }
    }
    (selected, enabled.then(|| layer_ui::ContextMenu { title: title.to_owned(), sections: vec![items] }))
}

pub(crate) fn paint_tool_controls<'a>(
    ctx: &mut PanelContentContext<'_>, rect: Rect, style: layer_ui_kit::components::controls::ToolControlStyle,
    items: impl Iterator<Item = layer_ui_kit::components::controls::ToolChoiceItem<'a>>,
    key_for: impl Fn(usize) -> u64,
) {
    use layer_ui_kit::components::controls::{ToolControlItem, paint_tool_controls};
    let items: Vec<_> = items.enumerate().map(|(i, choice)| {
        let key = key_for(i);
        ToolControlItem { key, choice, transition_key: hash_key((ctx.panel_mount, key)), state: ctx.action_state(key, choice.enabled()) }
    }).collect();
    let painted = ctx.with_inventory(|paint, theme, record| paint_tool_controls(paint, theme, rect, style, &items, record));
    for (item, (rect, hit_shape)) in items.iter().zip(painted) {
        let choice = item.choice;
        let indicator = style.indicator(choice);
        let role = match indicator {
            Some(ctk::ChoiceIndicator::Radio(_)) => accesskit::Role::RadioButton,
            Some(ctk::ChoiceIndicator::Check(_)) => accesskit::Role::CheckBox,
            None => accesskit::Role::Button,
        };
        bind_panel_button(ctx, rect, item.key, tool_settings::choice_action(choice), choice.label(), PanelButtonOptions {
            enabled: choice.enabled(), role, toggled: indicator.map(ctk::ChoiceIndicator::active),
            hit_shape,
            icon_only: matches!(style, layer_ui_kit::components::controls::ToolControlStyle::Segmented { .. }) && choice.icon().is_some(),
            ..Default::default()
        });
    }
}

pub(crate) fn paint_tool_choice_menu<'a>(
    ctx: &mut PanelContentContext<'_>, rect: Rect, class: layer_ui_kit::CapyMenuButton, [label, unset]: [&str; 2], key: u64,
    items: impl Iterator<Item = layer_ui_kit::components::controls::ToolChoiceItem<'a>> + Clone,
) {
    use layer_ui_kit::components::controls::ToolChoiceItem;
    use tool_settings::tool_choice_menu;
    let selected = items.clone().find(|i| i.selected());
    paint_context_menu_button(ctx, rect, class, selected.and_then(ToolChoiceItem::icon),
        selected.map_or(unset, ToolChoiceItem::label), key, tool_choice_menu(label, items));
}

pub(crate) fn paint_context_menu_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, class: layer_ui_kit::CapyMenuButton, icon: Option<&'static str>, label: &str,
    key: u64, model: Option<layer_ui::ContextMenu>,
) {
    paint_labeled_context_menu_button(ctx, rect, class, icon, [label, label], key, model);
}

pub(crate) fn paint_labeled_context_menu_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, class: layer_ui_kit::CapyMenuButton, icon: Option<&'static str>, [label, accessible_label]: [&str; 2],
    key: u64, model: Option<layer_ui::ContextMenu>,
) {
    let state = ctx.interaction_for_part(&PanelPartKey::Menu(key), None)
        .with(ctk::Interaction::DISABLED, model.is_none());
    ctx.with_inventory(|paint, theme, record| layer_ui_kit::components::controls::paint_panel_menu(
        paint, theme, class, rect, icon, label, state, record,
    ));
    if let Some(model) = model { bind_context_menu(ctx, rect, key, accessible_label, class.popup(), model); }
}

pub(crate) struct PanelButtonOptions<'a> {
    pub role: accesskit::Role,
    pub author_id: Option<&'a str>,
    pub enabled: bool,
    pub circle: bool,
    pub hit_shape: Option<ctk::paint::MountedHitShape>,
    pub cursor: Option<ctk_scene::CursorIcon>,
    pub selected: Option<bool>,
    pub toggled: Option<bool>,
    pub has_popup: bool,
    pub context_menu: bool,
    pub icon_only: bool,
    pub no_tip: bool,
}
impl Default for PanelButtonOptions<'_> {
    fn default() -> Self {
        Self { role: accesskit::Role::Button, author_id: None, enabled: true, circle: false, hit_shape: None, cursor: None, selected: None, toggled: None, has_popup: false, context_menu: false, icon_only: false, no_tip: false }
    }
}

pub(crate) fn bind_panel_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, action: impl Into<Option<UiAction>>, label: &str,
    options: PanelButtonOptions<'_>,
) {
    let part = match action.into().map(|a| ctx.scope_action(a, options.enabled)) {
        Some(action) if options.circle => PanelPart::CircleAction { key, action },
        Some(action) => PanelPart::Action { key, action },
        None => PanelPart::LocalButton { key },
    };
    let node = ctx.button_node(&part.key()).unwrap();
    bind_button_target(ctx, rect, part, node, label, options);
}

pub(crate) fn bind_painted_panel_button(
    ctx: &mut PanelContentContext<'_>, painted: ctk::PaintedButton, key: u64,
    action: impl Into<Option<UiAction>>, label: &str, mut options: PanelButtonOptions<'_>,
) {
    options.hit_shape = Some(painted.hit_shape());
    bind_panel_button(ctx, painted.rect, key, action, label, options);
}

pub(crate) use layer_ui_kit::components::controls::PanelIcon;
pub(crate) fn paint_panel_icon_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, action: UiAction,
    label: &str, mut options: PanelButtonOptions<'_>, visual: PanelIcon,
) {
    options.icon_only = true;
    let state = ctx.action_state(key, options.enabled);
    ctx.with_inventory(|paint, theme, record| visual.paint(paint, theme, rect, state, record));
    bind_panel_button(ctx, rect, key, action, label, options);
}

pub(crate) fn bind_button_target(
    ctx: &mut PanelContentContext<'_>, rect: Rect, part: PanelPart, node: NodeId, label: &str, options: PanelButtonOptions<'_>,
) {
    let key = part.key();
    let (snapshot, panel) = (ctx.snapshot, ctx.panel);
    let semantics = |world| {
        let author = options.author_id.map(str::to_owned).unwrap_or_else(|| match key {
            PanelPartKey::ToolbarTile(id) => format!("tile-{}-{id}", crate::a11y::panel_slug(panel)),
            PanelPartKey::Action(key) | PanelPartKey::CircleAction(key) | PanelPartKey::Local(key) => format!("panel-action-{key}"),
            PanelPartKey::Menu(key) => format!("panel-menu-{key}"),
            _ => format!("panel-action-{}", node.0),
        });
        let mut node = ctk::a11y::labeled_node(options.role, author, label, Some(world));
        ctk::a11y::set_click_enabled(&mut node, options.enabled);
        if options.selected == Some(true) {
            node.set_state_description(snapshot.settings.localization.text(layer_ui::MessageId::NATIVE_SEARCH_SELECTED).as_ref());
        }
        if let Some(toggled) = options.toggled { node.set_toggled(ctk::a11y::toggled(toggled)); }
        if options.has_popup { node.set_has_popup(accesskit::HasPopup::Menu); }
        if options.context_menu { node.add_action(accesskit::Action::ShowContextMenu); }
        node
    };
    if options.enabled || options.context_menu {
        let fonts = part.button_action().is_some_and(|a| matches!(match a { UiAction::Control { input } => input.inner_action().unwrap_or(a), a => a.unscoped() }, UiAction::Text { action: layer_ui::TextAction::Fonts { .. } }));
        let prev = fonts.then(|| ctx.paint.begin_steer(Some(ctk_scene::SteerTarget::yield_to_popup(layer_ui::steer_fonts()))));
        let spec = if options.enabled {
            crate::panel_ctx::MountedFocus::Button.control(node, options.cursor.unwrap_or_else(|| ctk::CursorRole::Widget(options.role).icon()))
        } else {
            crate::panel_ctx::MountedFocus::None.control(node, ctk_scene::CursorIcon::Default)
        };
        ctx.bind_control(rect, part, spec, options.hit_shape,
            |hit, world| (crate::targets::A11yBinding::PanelButton(hit), semantics(world)));
        if let Some(prev) = prev { ctx.paint.end_steer(prev); }
        if !options.no_tip { ctx.parts.declare_tip(&key, label); }
        if options.icon_only { ctx.parts.mark_icon_tip(&key); }
    } else if ctx.paint.scrolled_out(rect) {
        ctx.declare_scrolled(None, node, rect, || semantics(Rect::ZERO));
    } else if let Some((world, _)) = ctx.paint.resolve_hit_rect(rect) {
        let world = world.intersect(ctx.visible_clip());
        if !world.is_empty() { ctx.declare_scrolled(None, node, rect, || semantics(world)); }
    }
}

pub(crate) fn bind_context_menu(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, label: &str, popup: layer_ui_kit::CapyMenu, model: layer_ui::ContextMenu,
) {
    let model = ctx.scope_menu(model);
    let node = ctx.button_node(&PanelPartKey::Menu(key)).unwrap();
    let mut key = crate::popup::PanelMenuKey::new(key, ctx.panel, ctx.snapshot);
    key.popup = popup;
    let part = PanelPart::Menu {
        key,
        source: crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), Arc::new(model)),
        node,
    };
    bind_button_target(ctx, rect, part, node, label, PanelButtonOptions { has_popup: true, ..Default::default() });
}

pub(crate) fn handle_menu_pointer(
    event: &PointerEvent, part: Option<&PanelPart>, anchor: Rect, ctx: &PanelEventCtx<'_>,
) -> Option<Update<AppIntent>> {
    if event.phase != PointerPhase::Down { return None; }
    menu_part_update(part?, anchor, ctx.panel_mount, ctx.snapshot?)
}

pub(crate) fn menu_part_update(part: &PanelPart, anchor: Rect, mount: MountId, snapshot: &UiSnapshot) -> Option<Update<AppIntent>> {
    let PanelPart::Menu { key, source, node } = part else { return None };
    if !key.is_live(snapshot) { return Some(Update::ignored()); }
    Some(Update::intent(source.clone().open(anchor, Some((mount, Some(*node))))).with_focus(*node))
}

fn split_menu_update(
    part: Option<&PanelPart>, anchor: Rect, opener: Option<NodeId>, ctx: &PanelEventCtx<'_>, release: bool,
) -> Option<Update<AppIntent>> {
    let (key, source) = part?.split_menu()?;
    if !key.is_live(ctx.snapshot?) { return Some(Update::ignored()); }
    let upd = Update::intent(source.clone().open(anchor, Some((ctx.panel_mount, opener))));
    Some(if release { upd.with_release() } else { upd })
}

pub fn dispatch_standard_panel_event(
    scroll: Option<&mut ScrollView>, sliders: Option<&mut PanelSliderGroup>,
    event: PanelEvent<'_, '_>,
) -> Update<AppIntent> {
    match event {
        PanelEvent::Pointer { event, part, hit_rect, ctx } => {
            if let Some(upd) = handle_menu_pointer(event, part, hit_rect, ctx) { return upd; }
            if let Some(sg) = sliders
                && let Some(u) = handle_slider_group_pointer(sg, event, part, hit_rect, ctx)
            { return u; }
            match scroll {
                Some(sv) => handle_scrollbar_pointer(sv, event, part).unwrap_or_else(Update::ignored),
                None => Update::ignored(),
            }
        }
        PanelEvent::SecondaryClick { part, hit_rect, ctx, .. } => {
            split_menu_update(part, hit_rect, None, ctx, false).unwrap_or_else(Update::ignored)
        }
        PanelEvent::LongPress { part, hit_rect, ctx, .. } => {
            split_menu_update(part, hit_rect, None, ctx, true).unwrap_or_else(Update::ignored)
        }
        PanelEvent::ContextMenu { part, anchor, opener, ctx } => {
            split_menu_update(Some(part), anchor, Some(opener), ctx, false).unwrap_or_else(Update::ignored)
        }
        PanelEvent::Reconcile { snapshot, .. } => {
            if let Some(sg) = sliders { let _ = sg.reconcile(snapshot.acked_action_seq); }
            Update::ignored()
        }
        _ => Update::ignored(),
    }
}

pub fn handle_scrollbar_pointer(
    scroll: &mut ScrollView, event: &PointerEvent, part: Option<&PanelPart>,
) -> Option<Update<AppIntent>> {
    let track = match part { Some(PanelPart::Scrollbar { track, .. }) => Some(*track), _ => None };
    scroll.handle_scrollbar_pointer(event, track)
}


#[derive(Clone, Copy, PartialEq, Eq)]
struct BrushSwatchImage { revision: u64, texture: u64, width: u32, height: u32, untinted: bool }

#[derive(Default)]
pub struct PanelSharedData {
    pub layer_thumbnails: AsyncResults<(u64, u64, bool), (u64, u64)>,
    brush_swatches: AsyncResults<u32, BrushSwatchImage>,
    brush_request_generations: HashMap<u32, u64>,
    pub toolbar_stamp: AsyncResult<(u64, u32, u32, f32, f32, bool)>,
    pub filter_preview_textures: AsyncResults<u64, u64>,
    pub font_pictures: AsyncResults<u64, crate::FontPictureTexture>,
    pub waveform_texture: AsyncResult<(u64, u64, u32, u32)>,
    pub desired_waveform_key: Option<u64>,
    pub proof_texture: AsyncResult<()>,
}

impl PanelSharedData {
    fn resident_brush_swatch(&self, id: u32) -> Option<BrushSwatchImage> { self.brush_swatches.get(&id).copied() }
    pub(crate) fn brush_swatch(&self, id: u32) -> Option<BrushSwatchTexture> {
        let image = self.resident_brush_swatch(id)?;
        Some(if id < layer_ui::OWN_BRUSH_FIRST {
            BrushSwatchTexture::Bundled(image.texture)
        } else if image.untinted {
            BrushSwatchTexture::Color(image.texture)
        } else {
            BrushSwatchTexture::Mask(image.texture)
        })
    }
    pub(crate) fn brush_swatch_revision(&self, id: u32) -> Option<u64> { self.brush_swatches.peek(&id).map(|i| i.revision) }
    pub(crate) fn brush_swatch_needs_request(&self, id: u32, generation: impl FnOnce(bool) -> u64) -> bool {
        let Some(image) = self.brush_swatches.peek(&id) else { return true };
        id >= layer_ui::OWN_BRUSH_FIRST && self.brush_request_generations.get(&id) != Some(&generation(image.untinted))
    }
    pub fn font_picture(&self, preview: &layer_ui::fonts::FontPreview, sample: u64) -> Option<crate::FontPictureTexture> {
        self.font_pictures.get(&ctk::hash_key(preview)).copied().filter(|picture| picture.sample == 0 || picture.sample == sample)
    }
    pub fn filter_preview_texture(&self, id: &str) -> Option<u64> {
        self.filter_preview_textures.get(&ctk::hash_key(id)).copied()
    }
}

struct StandardPanel {
    panel: Panel,
    scroll: Option<ScrollView>,
    sliders: Option<PanelSliderGroup>,
}
impl StandardPanel {
    fn new(panel: Panel, key: ScrollAreaKey) -> Self {
        Self { panel,
            scroll: matches!(panel, Panel::Sizes | Panel::FilterTypes | Panel::Stats | Panel::Histogram | Panel::Waveform).then(|| ScrollView::new(key)),
            sliders: (panel == Panel::Sizes).then(|| SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_)))),
        }
    }
}
impl PanelModule for StandardPanel {
    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        match self.panel {
            Panel::Sizes => sizes::paint(ctx, body),
            Panel::FilterTypes => filter_types::paint(ctx, body),
            Panel::Stats => stats::paint(ctx, body),
            Panel::Histogram | Panel::Waveform => histogram::paint(ctx, body, self.panel == Panel::Waveform),
            _ => unreachable!(),
        }
    }
    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        if self.panel == Panel::Stats && matches!(event, PanelEvent::Activate { part: PanelPart::LocalButton { key }, .. } if *key == stats::recording_key()) {
            return Update::intent(AppIntent::Session(SessionCommand::StrokeRecording));
        }
        if self.panel == Panel::Stats && matches!(event, PanelEvent::Activate { part: PanelPart::LocalButton { key }, .. } if *key == stats::crash_report_key()) {
            return Update::intent(AppIntent::Session(SessionCommand::CrashReport));
        }
        if self.panel == Panel::Stats && let PanelEvent::Activate { part: PanelPart::LocalButton { key }, ctx, .. } = &event && *key == stats::copy_key() {
            return ctx.snapshot.and_then(|snapshot| snapshot.stats.as_ref().as_ref())
                .map_or_else(Update::consumed, |stats| Update::intent(AppIntent::Copy { text: stats.report.clone(), target: CopyTarget::Diagnostics }));
        }
        dispatch_standard_panel_event(self.scroll.as_mut(), self.sliders.as_mut(), event)
    }
}

enum PanelBody {
    Layers(Box<LayersPanel>), ToolSet(Box<ToolSetPanel>),
    ToolSettings(Box<ToolSettingsPanel>), Standard(StandardPanel), Color(ColorPanel),
    Palettes(Box<PalettesPanel>), Properties(Box<PropertiesPanel>), Adjustments(AdjustmentsPanel),
    Navigator(NavigatorPanel), Proof(ProofPanel), Toolbar(Box<ToolbarPanel>),
}
macro_rules! panel_module {
    ($body:expr, $access:ident) => {
        match $body {
            Self::Layers(p) => p.$access(), Self::ToolSettings(p) => p.$access(),
            Self::Properties(p) => p.$access(), Self::Toolbar(p) => p.$access(), Self::Palettes(p) => p.$access(),
            Self::ToolSet(p) => p.$access(), Self::Standard(p) => p, Self::Color(p) => p,
            Self::Adjustments(p) => p, Self::Navigator(p) => p, Self::Proof(p) => p,
        }
    };
}
macro_rules! panel_control {
    ($field:ident, $field_mut:ident, $control:ty, $($variant:ident),+) => {
        fn $field(&self) -> Option<&$control> {
            match self { Self::Standard(p) => p.$field.as_ref(), $(Self::$variant(p) => Some(&p.$field),)+ _ => None }
        }
        fn $field_mut(&mut self) -> Option<&mut $control> {
            match self { Self::Standard(p) => p.$field.as_mut(), $(Self::$variant(p) => Some(&mut p.$field),)+ _ => None }
        }
    };
}

impl PanelBody {
    fn new(panel: Panel, sk: ScrollAreaKey, secondary: Option<MountId>, slot: PanelSlot) -> Self {
        match panel {
            Panel::Layers => Self::Layers(Box::new(LayersPanel::new(sk, secondary))),
            Panel::Brushes | Panel::Tools | Panel::BrushSets | Panel::SculptSets => {
                Self::ToolSet(Box::new(ToolSetPanel::new(panel, sk, slot == PanelSlot::Drawer(crate::hit::DrawerId::QuickMenu))))
            }
            Panel::ToolSettings => Self::ToolSettings(Box::new(ToolSettingsPanel::new(sk, secondary, slot))),
            Panel::Sizes | Panel::FilterTypes | Panel::Stats | Panel::Histogram | Panel::Waveform => Self::Standard(StandardPanel::new(panel, sk)),
            Panel::Color => Self::Color(ColorPanel::new()),
            Panel::Palettes => Self::Palettes(Box::new(PalettesPanel::new(sk))),
            Panel::Properties => Self::Properties(Box::new(PropertiesPanel::new(sk, secondary))),
            Panel::Adjustments => Self::Adjustments(AdjustmentsPanel::new(sk)),
            Panel::Navigator => Self::Navigator(NavigatorPanel::new()),
            Panel::Proof => Self::Proof(ProofPanel::new(sk)),
            Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) => Self::Toolbar(Box::new(ToolbarPanel::new(panel, secondary))),
        }
    }
    fn as_module(&self) -> &dyn PanelModule { panel_module!(self, as_ref) }
    fn as_module_mut(&mut self) -> &mut dyn PanelModule { panel_module!(self, as_mut) }
    panel_control!(scroll, scroll_mut, ScrollView, Layers, ToolSet, ToolSettings, Palettes, Properties, Adjustments, Proof);
    panel_control!(sliders, sliders_mut, PanelSliderGroup, Layers, ToolSettings, Properties, Proof, Toolbar);
    fn scrolls(&self) -> impl Iterator<Item = &ScrollView> {
        let popup = match self { Self::ToolSettings(p) => p.dynamics_scroll.as_ref(), _ => None };
        self.scroll().into_iter().chain(popup)
    }
    fn scrolls_mut(&mut self) -> impl Iterator<Item = &mut ScrollView> {
        match self {
            Self::ToolSettings(p) => [Some(&mut p.scroll), p.dynamics_scroll.as_mut()],
            other => [other.scroll_mut(), None],
        }.into_iter().flatten()
    }
    fn revision(&self) -> u64 {
        controls_revision(self.as_module().extra_revision(), self.sliders(), self.scroll())
    }
    fn reconcile(&mut self, snapshot: &UiSnapshot, scale: f32, allow_rename: bool) {
        match self {
            Self::Layers(layers) => { layers.reconcile_layers(snapshot, scale, allow_rename); }
            body => { let _ = body.as_module_mut().event(PanelEvent::Reconcile { snapshot, scale }); }
        }
    }
}

struct PanelInstance { slot: PanelSlot, panel: Panel, is_primary: bool, body: PanelBody, order: u64 }

fn instance_scroll_key(panel: Panel, mount: MountId, primary: bool) -> ScrollAreaKey {
    if primary { scroll_keys::for_panel(panel) } else { ScrollAreaKey(hash_key((mount, panel))) }
}

#[derive(Clone, Copy)]
struct BubbleScrollAnchor {
    target: (u32, u64, Option<u64>),
    row: u64,
    within: f32,
}

#[derive(Default)]
pub(crate) struct PanelRegistry {
    instances: HashMap<MountId, PanelInstance>,
    rename_owner: Option<MountId>,
    pending_rename_mount: Option<MountId>,
    palette_name_owner: Option<MountId>,
    pub(crate) shared: PanelSharedData,
    released_layer_thumbnails: Vec<(u64, u64, u64, bool)>,
    bubble_scroll_anchor: Option<BubbleScrollAnchor>,
    mounted: u64,
}

impl PanelRegistry {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn tearing_choice_mounts(&self) -> impl Iterator<Item = ComponentKey> + '_ {
        self.instances.values().filter_map(|instance| {
            let active = match &instance.body { PanelBody::ToolSet(panel) => panel.is_tearing(), _ => false };
            active.then_some(ComponentKey::Panel(instance.slot, instance.panel))
        })
    }
    pub(crate) fn show_under_rect(&self) -> Option<Rect> {
        self.instances.values().find_map(|i| match &i.body { PanelBody::ToolSet(panel) => panel.show_under_rect(), _ => None })
    }
    pub(crate) fn has_toolbar_contact(&self, mount: MountId) -> bool {
        self.toolbar(mount).is_some_and(toolbar::ToolbarPanel::has_toolbar_contact)
    }
    pub(crate) fn toolbar(&self, mount: MountId) -> Option<&toolbar::ToolbarPanel> {
        match &self.instances.get(&mount)?.body { PanelBody::Toolbar(t) => Some(t), _ => None }
    }
    pub(crate) fn toolbar_mut(&mut self, mount: MountId) -> Option<&mut toolbar::ToolbarPanel> {
        match &mut self.instances.get_mut(&mount)?.body { PanelBody::Toolbar(t) => Some(t), _ => None }
    }
    pub(crate) fn has_toolbar_preview(&self) -> bool {
        self.instances.values().any(|i| matches!(&i.body, PanelBody::Toolbar(t) if t.has_preview()))
    }
    pub(crate) fn dismiss_all_toolbar_previews(&mut self) -> bool {
        self.instances.values_mut().fold(false, |changed, instance| changed | match &mut instance.body {
            PanelBody::Toolbar(t) => t.dismiss_preview(),
            _ => false,
        })
    }
    pub(crate) fn palettes_history_expanded(&self, slot: PanelSlot) -> bool {
        self.instances.values().any(|i| i.slot == slot && matches!(&i.body, PanelBody::Palettes(p) if p.history_expanded()))
    }

    pub(crate) fn invalidate_brush_context(&mut self) -> bool {
        self.instances.iter_mut().fold(false, |changed, (_, instance)| changed | match &mut instance.body {
            PanelBody::Toolbar(toolbar) => toolbar.invalidate_brush_context(),
            PanelBody::ToolSettings(settings) => settings.dismiss_popovers(None).0
                | settings.sliders.discard_optimistic_where(|id| matches!(id, SliderId::ToolSetting(_))),
            PanelBody::Standard(standard) => standard.sliders.as_mut()
                .is_some_and(|s| s.discard_optimistic_where(|id| matches!(id, SliderId::ToolSetting(_)))),
            _ => false,
        })
    }
    pub(crate) fn transient_opener(&self, snapshot: Option<&UiSnapshot>) -> Option<NodeId> {
        self.instances.iter().find_map(|(&mount, i)| match &i.body {
            PanelBody::ToolSettings(settings) => settings.popover_opener(mount, i.is_primary, snapshot),
            PanelBody::Layers(_) => {
                let doc = &snapshot?.document;
                (doc.layer_tools.opacity_surface == ctk::hash_key(mount)).then_some(())?;
                Some(crate::a11y::layer_row_node_id(mount, doc.document_file.epoch, doc.layer_tools.opacity_popup?))
            }
            _ => None,
        })
    }
    pub(crate) fn live_popups(&self, snap: &UiSnapshot, out: &mut Vec<ctk_scene::SurfaceEntry>) {
        for (&mount, instance) in &self.instances {
            let parent = crate::scene::panel_slot_surface(snap, instance.slot);
            match &instance.body {
                PanelBody::ToolSettings(settings) => {
                    if let Some(entry) = settings.dynamics_surface_entry(mount, snap, parent) {
                        out.push(entry);
                    }
                    if instance.slot == PanelSlot::SettingsBar
                        && let Some(entry) = settings.bar_editor_surface_entry(snap)
                    {
                        out.push(entry);
                    }
                }
                PanelBody::Toolbar(toolbar) => {
                    if let Some(entry) = toolbar.preview_surface_entry(mount, instance.panel, snap, parent) {
                        out.push(entry);
                    }
                }
                PanelBody::Layers(_) => {
                    if let Some(entry) = layers::opacity_surface_entry(snap, mount, parent) {
                        out.push(entry);
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn dismiss_transient(&mut self, generation: Option<u64>) -> (bool, bool) {
        let mut bar_closed = false;
        let changed = self.instances.iter_mut().fold(false, |changed, (_, instance)| changed | match &mut instance.body {
            PanelBody::Toolbar(toolbar) if generation.is_none_or(|g| g == toolbar.preview_generation()) => toolbar.dismiss_preview(),
            PanelBody::ToolSettings(settings) => {
                let (closed, bar) = settings.dismiss_popovers(generation);
                bar_closed |= bar && instance.slot == PanelSlot::SettingsBar;
                closed
            }
            _ => false,
        });
        (changed, bar_closed)
    }
    pub(crate) fn cancel_settings_bar_popover(&mut self, mount: MountId) -> Update<AppIntent> {
        match self.instances.get_mut(&mount).map(|i| &mut i.body) {
            Some(PanelBody::ToolSettings(settings)) => settings.cancel_bar_interaction(),
            _ => Update::ignored(),
        }
    }
    pub(crate) fn bar_editor_target(&self, snap: &layer_ui::UiSnapshot) -> Option<(u64, tool_settings::BarPopoverTarget)> {
        self.instances.values().find_map(|i| match &i.body {
            PanelBody::ToolSettings(settings) if i.slot == PanelSlot::SettingsBar => settings.bar_editor_target(snap),
            _ => None,
        })
    }
    pub(crate) fn bar_editor_x(&self) -> Option<&tool_settings::BarEditorPin> {
        self.instances.values().find_map(|i| match &i.body {
            PanelBody::ToolSettings(settings) if i.slot == PanelSlot::SettingsBar => Some(settings.bar_editor_x()),
            _ => None,
        })
    }
    pub(crate) fn toggle_bar_drawer(&mut self, slot: layer_ui::CanvasBarSlot, snap: &layer_ui::UiSnapshot) -> bool {
        self.instances.values_mut().find_map(|i| match &mut i.body {
            PanelBody::ToolSettings(settings) if i.slot == PanelSlot::SettingsBar => Some(settings.toggle_bar_drawer(slot, snap)),
            _ => None,
        }).unwrap_or(false)
    }
    pub(crate) fn active_bar_drawer_slot(&self, snap: &UiSnapshot) -> layer_ui::CanvasBarSlot {
        self.bar_editor_target(snap)
            .map(|(_, target)| target.slot())
            .or_else(|| snap.active_phone_sheet.and_then(|k| k.bar_slot()))
            .unwrap_or(layer_ui::CanvasBarSlot::Settings)
    }
    pub(crate) fn bar_slot_for(&self, mount: MountId, snap: Option<&UiSnapshot>) -> Option<layer_ui::CanvasBarSlot> {
        match self.instances.get(&mount)?.slot {
            PanelSlot::SettingsBar => Some(layer_ui::CanvasBarSlot::Settings),
            PanelSlot::SettingsBarPopover => snap.map(|s| self.active_bar_drawer_slot(s)),
            _ => None,
        }
    }
    pub(crate) fn step_back_phone_bar_menu(&mut self) -> bool {
        self.instances.values_mut().any(|i| match &mut i.body {
            PanelBody::ToolSettings(settings) if i.slot == PanelSlot::SettingsBarPopover => settings.step_back_phone_menu(),
            _ => false,
        })
    }
    pub(crate) fn open_command_bar_editor(&mut self, context: layer_ui::CanvasBarContext, group: layer_ui::CanvasBarEditorGroup) -> bool {
        self.instances.values_mut().find_map(|i| match &mut i.body {
            PanelBody::ToolSettings(settings) if i.slot == PanelSlot::SettingsBar => Some(settings.open_command_bar_editor(context, group)),
            _ => None,
        }).unwrap_or(false)
    }

    fn layers(&self, mount: MountId) -> Option<&LayersPanel> {
        match &self.instances.get(&mount)?.body { PanelBody::Layers(l) => Some(l), _ => None }
    }
    pub(super) fn layers_mut(&mut self, mount: MountId) -> Option<&mut LayersPanel> {
        match &mut self.instances.get_mut(&mount)?.body { PanelBody::Layers(l) => Some(l), _ => None }
    }
    pub(crate) fn prefer_rename_mount(&mut self, mount: MountId) {
        if self.layers(mount).is_some() { self.pending_rename_mount = Some(mount); }
    }
    pub(crate) fn mount_has_inline_rename(&self, mount: MountId) -> bool {
        self.layers(mount).is_some_and(|l| l.inline_rename_editor().is_some())
    }
    pub(crate) fn claim_rename_owner(&mut self, mount: MountId) {
        if self.layers(mount).is_none() { return; }
        if let Some(prev) = self.rename_owner && prev != mount && let Some(l) = self.layers_mut(prev) {
            l.clear_rename_state();
        }
        self.rename_owner = Some(mount);
        self.pending_rename_mount = None;
    }

    pub(crate) fn release_rename_owner(&mut self, mount: MountId) {
        if self.rename_owner == Some(mount) && !self.layers(mount).is_some_and(LayersPanel::has_pending_rename) {
            self.rename_owner = None;
        }
    }

    pub(crate) fn arm_layer_rename(&mut self, target: Option<u64>, ack_floor: u64) -> bool {
        if let Some(mount) = self.rename_owner && let Some(layers) = self.layers_mut(mount)
            && layers.arm_rename_ack(target, ack_floor)
        {
            return true;
        }
        self.instances.values_mut().any(|i| match &mut i.body {
            PanelBody::Layers(layers) => layers.arm_rename_ack(target, ack_floor),
            _ => false,
        })
    }

    fn select_rename_owner(&mut self, preferred: Option<MountId>) -> Option<MountId> {
        self.rename_owner.filter(|&m| self.layers(m).is_some())
            .or_else(|| self.pending_rename_mount.take().filter(|&m| self.layers(m).is_some()))
            .or_else(|| preferred.filter(|&m| self.layers(m).is_some()))
            .or_else(|| self.instances.iter().filter(|(_, i)| i.panel == Panel::Layers)
                .min_by_key(|(m, i)| (!i.is_primary, m.widget, m.generation)).map(|(&m, _)| m))
    }

    pub(crate) fn sync_mounts(
        &mut self, mounts: &MountRegistry<ComponentKey>, keys: &[ComponentKey],
        snapshot: Option<&UiSnapshot>, scale: f32, preferred_rename_mount: Option<MountId>,
    ) {
        let rename_requested = snapshot.is_some_and(|s| s.document.layer_tools.rename_layer.is_some());
        let had_layers = rename_requested && self.instances.values().any(|i| i.panel == Panel::Layers);
        let prev_owner = self.rename_owner;
        let active_card = snapshot.and_then(|snap| snap.bubbles.iter().find_map(|bubble| bubble.view.card.as_ref().map(|card| {
            let target = (bubble.view.id, snap.document.document_file.epoch, snap.document.layer_tools.editing_layer.as_ref().map(|l| l.id));
            (snap, target, card)
        })));
        let target = active_card.map(|(_, target, _)| target);
        if self.bubble_scroll_anchor.is_some_and(|anchor| Some(anchor.target) != target) { self.bubble_scroll_anchor = None; }
        if let Some((snap, target, card)) = active_card && card.properties
            && let Some(instance) = self.instances.values().find(|i| i.slot == PanelSlot::Bubble(target.0) && i.panel == Panel::Layers)
            && let Some(scroll) = instance.body.scroll()
        {
            let stride = CAPY_METRICS.layer_row_height;
            let offset = scroll.presented_offset_y();
            let index = (offset / stride).floor() as usize;
            self.bubble_scroll_anchor = snap.document.layers.get(index).map(|layer| BubbleScrollAnchor {
                target, row: layer.id, within: offset - index as f32 * stride,
            });
        }
        self.instances.retain(|&m, _| mounts.is_live(m));
        self.palette_name_owner = self.palette_name_owner.filter(|m| mounts.is_live(*m));
        self.rename_owner = self.rename_owner.filter(|m| self.instances.contains_key(m));
        self.pending_rename_mount = self.pending_rename_mount.filter(|m| self.instances.contains_key(m));
        let owner_unmounted = prev_owner != self.rename_owner;
        let mut new_mounts = Vec::new();
        let mut created = Vec::new();
        for &key in keys {
            let ComponentKey::Panel(slot, panel) = key else { continue };
            let Some(mount) = mounts.get(&key) else { continue };
            if self.instances.contains_key(&mount) { continue; }
            let docked = !matches!(slot, PanelSlot::Bubble(_)) && !slot.is_settings_bar();
            let current = self.primary_mount(panel);
            let handed = current.filter(|old| docked && !created.contains(old));
            let inherited = handed.and_then(|old| self.rescope(old, false));
            new_mounts.extend(handed);
            let is_primary = docked && (current.is_none() || handed.is_some());
            let mut body = PanelBody::new(panel, instance_scroll_key(panel, mount, is_primary), (!is_primary).then_some(mount), slot);
            if let (Some(offset), Some(scroll)) = (inherited, body.scroll_mut()) { scroll.sync_offset(offset, None); }
            if let PanelSlot::Bubble(id) = slot && panel == Panel::Layers
                && let Some(anchor) = self.bubble_scroll_anchor.take().filter(|a| a.target.0 == id)
                && let Some(snap) = snapshot
                && let Some(index) = snap.document.layers.iter().position(|layer| layer.id == anchor.row)
                && let Some(scroll) = body.scroll_mut()
            {
                scroll.sync_offset(index as f32 * CAPY_METRICS.layer_row_height + anchor.within, None);
                if let PanelBody::Layers(layers) = &mut body { layers.revealed = Some((anchor.target.1, anchor.target.2)); }
            }
            new_mounts.push(mount);
            self.mounted += 1;
            self.instances.insert(mount, PanelInstance { slot, panel, is_primary, body, order: self.mounted });
            created.push(mount);
        }
        let orphaned: Vec<_> = self.instances.values().map(|i| i.panel).filter(|&panel| self.primary_mount(panel).is_none()).collect();
        for panel in orphaned {
            if self.primary_mount(panel).is_none() && let Some(mount) = self.newest_docked(panel) {
                self.rescope(mount, true);
                new_mounts.push(mount);
            }
        }
        if let Some(snap) = snapshot {
            if rename_requested && (owner_unmounted || !had_layers) {
                self.rename_owner = self.select_rename_owner(preferred_rename_mount);
            }
            let owner = self.rename_owner;
            if owner_unmounted && let Some(mount) = owner && !new_mounts.contains(&mount) {
                new_mounts.push(mount);
            }
            for mount in new_mounts {
                self.instances.get_mut(&mount).unwrap().body.reconcile(snap, scale, Some(mount) == owner);
            }
            for instance in self.instances.values_mut() {
                let PanelBody::Layers(layers) = &mut instance.body else { continue };
                layers.reveal_editing_row(snap, crate::drawers::open_reveal_align(instance.slot == PanelSlot::Drawer(crate::hit::DrawerId::Phone)));
            }
        }
    }

    pub(crate) fn contains(&self, panel: Panel) -> bool { self.instances.values().any(|i| i.panel == panel) }

    fn primary_mount(&self, panel: Panel) -> Option<MountId> {
        self.instances.iter().find_map(|(&m, i)| (i.panel == panel && i.is_primary).then_some(m))
    }

    fn newest_docked(&self, panel: Panel) -> Option<MountId> {
        self.instances.iter().filter(|(_, i)| i.panel == panel && !matches!(i.slot, PanelSlot::Bubble(_)) && !i.slot.is_settings_bar())
            .max_by_key(|(_, i)| i.order).map(|(&m, _)| m)
    }

    fn rescope(&mut self, mount: MountId, primary: bool) -> Option<f32> {
        let instance = self.instances.get_mut(&mount)?;
        let offset = instance.body.scroll().map(ScrollView::offset_y);
        instance.is_primary = primary;
        instance.body = PanelBody::new(instance.panel, instance_scroll_key(instance.panel, mount, primary), (!primary).then_some(mount), instance.slot);
        if let (Some(offset), Some(scroll)) = (offset, instance.body.scroll_mut()) { scroll.sync_offset(offset, None); }
        offset
    }

    fn owner_key(i: &PanelInstance) -> ComponentKey {
        match i.slot {
            PanelSlot::Group(id) => ComponentKey::Group(id), PanelSlot::Drawer(id) => ComponentKey::Drawer(id),
            PanelSlot::Bubble(id) => ComponentKey::Bubble(id),
            PanelSlot::SettingsBar => ComponentKey::Panel(PanelSlot::SettingsBar, i.panel),
            PanelSlot::SettingsBarPopover => ComponentKey::Panel(PanelSlot::SettingsBarPopover, i.panel),
        }
    }
    pub(crate) fn paint_owners(&self, panel: Panel) -> Vec<ComponentKey> {
        self.instances.values().filter(|i| i.panel == panel).map(Self::owner_key).collect()
    }
    pub(crate) fn slider_repaint_owner(&self, captured: ComponentKey) -> Option<ComponentKey> {
        let ComponentKey::Panel(slot, panel) = captured else { return None };
        self.instances.values().find(|i| {
            i.slot == slot && i.panel == panel
                && (i.body.sliders().is_some_and(|s| s.has_active())
                    || matches!(&i.body, PanelBody::Layers(p) if p.numbers.state.has_active_drag())
                    || matches!(&i.body, PanelBody::Properties(p) if p.numbers.state.has_active_drag())
                    || matches!(&i.body, PanelBody::ToolSettings(p) if p.controls.state.has_active_drag())
                    || matches!(&i.body, PanelBody::Toolbar(p) if p.has_active_slider_drag()))
        }).map(Self::owner_key)
    }
    pub(crate) fn mount_for(&self, slot: PanelSlot, panel: Panel) -> Option<MountId> {
        self.instances.iter().find_map(|(&m, i)| (i.slot == slot && i.panel == panel).then_some(m))
    }
    pub(crate) fn get_mut_by_mount(&mut self, mount: MountId) -> Option<&mut dyn PanelModule> {
        self.instances.get_mut(&mount).map(|i| i.body.as_module_mut())
    }
    pub(crate) fn scroll_key_for(&self, mount: MountId) -> Option<ScrollAreaKey> {
        self.instances.get(&mount)?.body.scroll().map(ScrollView::key)
    }
    pub(crate) fn slot_for(&self, mount: MountId) -> Option<PanelSlot> {
        self.instances.get(&mount).map(|i| i.slot)
    }
    pub(crate) fn control_surface_for(&self, mount: MountId, snap: Option<&UiSnapshot>) -> Option<layer_ui::ControlSurface> {
        let inst = self.instances.get(&mount)?;
        let popover_slot = snap.map_or(layer_ui::CanvasBarSlot::Settings, |s| self.active_bar_drawer_slot(s));
        crate::panel_ctx::panel_control_surface(inst.slot, inst.panel, popover_slot)
    }
    pub(crate) fn is_primary(&self, mount: MountId) -> bool {
        self.instances.get(&mount).is_none_or(|i| i.is_primary)
    }

    pub fn paint_panel<'a>(&'a self, mount: MountId, ctx: &mut PanelContentContext<'a>, body: Rect) {
        let Some(inst) = self.instances.get(&mount) else { return };
        ctx.scroll_state = inst.body.scroll();
        ctx.slider_overrides = inst.body.sliders();
        if let PanelBody::Proof(p) = &inst.body && let Some(s) = p.optimistic_sdr() {
            ctx.optimistic_sdr = Some(s);
        }
        inst.body.as_module().paint(ctx, body);
    }
    pub fn state_revision(&self, mount: MountId) -> u64 {
        self.instances.get(&mount).map_or(0, |i| i.body.revision())
    }
    pub fn has_any_active_interaction(&self) -> bool {
        self.instances.values().any(|i| {
            i.body.as_module().has_extra_interaction()
                || i.body.sliders().is_some_and(|s| s.has_active())
                || i.body.scrolls().any(ScrollView::has_active_drag)
        })
    }
    #[cfg(test)]
    pub(crate) fn has_open_swipe(&self) -> bool {
        self.instances.values().any(|i| matches!(&i.body, PanelBody::Layers(panel) if panel.has_open_swipe()))
    }
    pub(crate) fn sync_pending_reveals(&mut self, motion: impl Fn(ComponentKey) -> layer_ui_kit::components::list_reveal::SheetMotion) {
        for instance in self.instances.values_mut() {
            let motion = motion(ComponentKey::Panel(instance.slot, instance.panel));
            match &mut instance.body {
                PanelBody::ToolSet(panel) => panel.sync_pending_reveal(motion),
                PanelBody::Layers(panel) => panel.sync_pending_reveal(motion),
                _ => {}
            }
        }
    }
    pub fn scroll_views(&self) -> impl Iterator<Item = &ScrollView> { self.instances.values().flat_map(|i| i.body.scrolls()) }
    pub fn scroll_views_mut(&mut self) -> impl Iterator<Item = &mut ScrollView> { self.instances.values_mut().flat_map(|i| i.body.scrolls_mut()) }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.instances.values().filter_map(|i| i.body.sliders())
            .filter(|sg| sg.accepts(id)).find_map(|sg| sg.optimistic_value(id))
    }
    pub fn set_slider_value(&mut self, id: &SliderId, value: f32, phase: ContactPhase, release_seq: Option<u64>) -> Update<AppIntent> {
        self.update_slider_value(id, value, release_seq, slider_msg(id, phase, value))
    }
    pub(crate) fn set_direct_slider_value_for(&mut self, mount: MountId, snap: Option<&UiSnapshot>, id: &SliderId, value: f32, seq: u64) -> Update<AppIntent> {
        let surface = self.control_surface_for(mount, snap);
        let message = if let Some(surface) = surface && matches!(id, SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_)) {
            let binding = if matches!(id, SliderId::ToolbarSize(_)) { layer_ui::ToolbarNumericBinding::BrushSize } else { layer_ui::ToolbarNumericBinding::BrushStrength };
            let resolved = snap.and_then(|s| s.controls.resolve_toolbar_slider(binding));
            let ui = UiAction::SetToolSetting { id: resolved.map_or("size", |b| b.field.id).into(), value };
            let source = resolved.map(|b| b.edit).unwrap_or_else(|| {
                debug_assert!(false, "enabled a11y toolbar slider {id:?} on {surface:?} has no live binding");
                layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 }
            });
            AppIntent::from(layer_ui::ControlInput::activate(source, ui))
        } else if let (Some(surface), Some(s), AppIntent::Session(SessionCommand::Ui { action: ui, .. })) = (slider_surface(surface, id), snap, slider_direct_msg(id, value)) {
            AppIntent::from(crate::panel_ctx::scope_control_action(&s.controls, surface, ui, true))
        } else {
            slider_direct_msg(id, value)
        };
        self.update_slider_value(id, value, Some(seq), message)
    }
    fn update_slider_value(&mut self, id: &SliderId, value: f32, seq: Option<u64>, message: AppIntent) -> Update<AppIntent> {
        let mut update = Update::intent(message);
        for group in self.instances.values_mut().filter_map(|i| i.body.sliders_mut()).filter(|s| s.accepts(id)) {
            group.set_optimistic_value(id.clone(), value, seq);
            update.rebuild = true;
        }
        update
    }
    pub fn reconcile_all(
        &mut self, snapshot: &UiSnapshot, previous: Option<&UiSnapshot>, scale: f32, preferred_rename_mount: Option<MountId>,
    ) -> bool {
        if snapshot.document.layer_tools.rename_layer.is_some() {
            self.rename_owner = self.select_rename_owner(preferred_rename_mount);
        } else {
            self.pending_rename_mount = None;
        }
        let opacity_target = |snap: &UiSnapshot| {
            let tools = &snap.document.layer_tools;
            tools.editing_layer.as_ref().filter(|_| tools.controls.opacity)
                .map(|layer| (snap.document.document_file.epoch, layer.id))
        };
        let opacity_target_changed = previous.and_then(opacity_target) != opacity_target(snapshot);
        let doc_changed = previous.is_some_and(|prev| prev.document.document_file.epoch != snapshot.document.document_file.epoch);
        let owner = self.rename_owner;
        let mut changed = false;
        for (&mount, inst) in &mut self.instances {
            let before = inst.body.revision();
            if doc_changed && let Some(sliders) = inst.body.sliders_mut() {
                let _ = sliders.discard_optimistic_where(|id| matches!(
                    id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. } | SliderId::GradientPosition { .. }
                ));
            }
            if opacity_target_changed {
                if let Some(sliders) = inst.body.sliders_mut() {
                    let _ = sliders.discard_optimistic_where(|id| matches!(id, SliderId::LayerOpacity(_)));
                }
                let controls = match &mut inst.body {
                    PanelBody::Layers(panel) => Some(&mut panel.numbers),
                    PanelBody::Properties(panel) => Some(&mut panel.numbers),
                    _ => None,
                };
                if let Some(controls) = controls
                    && matches!(controls.state.focused_control(), Some(SliderId::LayerOpacity(_))) {
                    controls.state = ctk::NumericControlsState::new();
                    controls.revision = controls.revision.wrapping_add(1);
                }
            }
            inst.body.reconcile(snapshot, scale, Some(mount) == owner);
            changed |= inst.body.revision() != before;
        }
        if snapshot.document.layer_tools.rename_layer.is_none()
            && self.rename_owner_layers().is_none()
            && !self.rename_owner.is_some_and(|m| self.layers(m).is_some_and(LayersPanel::has_pending_rename))
        {
            self.rename_owner = None;
        }
        changed
    }
    pub fn optimistic_sdr(&self) -> Option<SdrRendition> {
        self.instances.values().find_map(|i| match &i.body { PanelBody::Proof(p) => p.optimistic_sdr(), _ => None })
    }
    fn rename_owner_layers(&self) -> Option<&LayersPanel> {
        self.layers(self.rename_owner?).filter(|l| l.inline_rename_editor().is_some())
    }
    fn rename_owner_layers_mut(&mut self) -> Option<&mut LayersPanel> {
        self.layers_mut(self.rename_owner?).filter(|l| l.inline_rename_editor().is_some())
    }
    pub(crate) fn sync_rename_box(&mut self) {
        if let Some(l) = self.rename_owner_layers_mut() { l.sync_rename_box(); }
    }
    pub fn rename_mount_for_node(&self, node: NodeId) -> Option<MountId> {
        (self.rename_owner_layers()?.rename_focus_node() == node).then_some(self.rename_owner?)
    }
    pub fn held_key(&self, mount: MountId, node: NodeId) -> Option<&ctk::HeldKey> {
        self.instances.get(&mount)?.body.as_module().held_key(node)
    }
    pub fn active_editor(&self, mount: MountId, node: NodeId) -> Option<&TextField> {
        let body = &self.instances.get(&mount)?.body;
        if let PanelBody::Layers(layers) = body && node == layers.rename_focus_node() && self.rename_owner != Some(mount) { return None; }
        body.as_module().active_editor(node)
    }
    pub fn is_editing_part(&self, mount: MountId, part: &PanelPart, focused: Option<NodeId>) -> bool {
        let Some(node) = focused else { return false };
        let Some(body) = self.instances.get(&mount).map(|i| &i.body) else { return false };
        if let PanelBody::Layers(layers) = body && node == layers.rename_focus_node() && self.rename_owner != Some(mount) { return false; }
        body.as_module().is_editing_part(part, node)
    }
    pub fn is_open_text_part(&self, mount: MountId, part: &PanelPart) -> bool {
        self.instances.get(&mount).is_some_and(|i| i.body.as_module().is_open_text_part(part))
    }
    pub fn ime_state(&mut self, mount: MountId, node: NodeId) -> ImeCursorState {
        if self.active_editor(mount, node).is_none() { return ImeCursorState::default(); }
        self.instances.get_mut(&mount).and_then(|i| i.body.as_module_mut().ime_state()).unwrap_or_default()
    }
    pub fn inline_rename_editor(&self) -> Option<(u64, &TextField)> {
        self.rename_owner_layers().and_then(LayersPanel::inline_rename_editor)
    }
    pub(crate) fn inline_rename_focus_node(&self) -> Option<NodeId> {
        self.rename_owner_layers().map(LayersPanel::rename_focus_node).or_else(|| {
            let instance = self.instances.get(&self.palette_name_owner?)?;
            match &instance.body { PanelBody::Palettes(p) => p.rename_focus_node(), _ => None }
        })
    }
    pub(crate) fn arm_palette_name(&mut self, request: u64, id: u64, ack_floor: u64) -> bool {
        let owner = self.instances.iter_mut().find_map(|(&mount, i)| match &mut i.body {
            PanelBody::Palettes(p) => p.arm_context_name(request, id, ack_floor).then_some(mount),
            _ => None,
        });
        if owner.is_some() { self.palette_name_owner = owner; }
        owner.is_some()
    }
    pub fn set_inline_rename_text(&mut self, text: &str) {
        if let Some(l) = self.rename_owner_layers_mut() { l.set_inline_rename_text(text); }
    }
    pub(crate) fn set_inline_rename_text_for(&mut self, mount: MountId, text: &str) {
        if self.rename_owner == Some(mount) { self.set_inline_rename_text(text); }
    }
    pub fn set_layer_thumbnail(&mut self, drawing: u64, id: u64, mask: bool, rev: u64, tex: u64) {
        self.shared.layer_thumbnails.insert((drawing, id, mask), (rev, tex));
    }
    pub fn release_layer_thumbnail(&mut self, texture: u64) {
        let released = &mut self.released_layer_thumbnails;
        self.shared.layer_thumbnails.retain(|&(drawing, id, mask), &(rev, tex)| {
            if tex == texture { released.push((drawing, id, rev, mask)); }
            tex != texture
        });
    }
    pub fn take_released_layer_thumbnails(&mut self, drawing: u64) -> Vec<(u64, u64, bool)> {
        std::mem::take(&mut self.released_layer_thumbnails).into_iter()
            .filter(|&(of, ..)| of == drawing)
            .map(|(_, id, rev, mask)| (id, rev, mask))
            .collect()
    }
    pub fn set_proof_texture_ready(&mut self) {
        self.shared.proof_texture.set(Some(()));
    }
    pub fn set_toolbar_stamp(&mut self, stamp: Option<(u64, u32, u32, f32, f32, bool)>) {
        self.shared.toolbar_stamp.set(stamp);
    }
    pub fn set_brush_swatch(&mut self, id: u32, rev: u64, tex: u64, width: u32, height: u32, untinted: bool) {
        let (swatches, claimed) = (&mut self.shared.brush_swatches, &mut self.shared.brush_request_generations);
        swatches.retain(|&other, image| {
            let kept = other == id || image.texture != tex;
            if !kept { claimed.remove(&other); }
            kept
        });
        swatches.insert(id, BrushSwatchImage { revision: rev, texture: tex, width, height, untinted });
    }
    pub fn claim_brush_swatch_requests(&mut self, requests: &mut Vec<u32>, generation: impl Fn(bool) -> u64) {
        let demanded: HashSet<u32> = requests.iter().copied().collect();
        let (claimed, resident) = (&mut self.shared.brush_request_generations, &self.shared.brush_swatches);
        claimed.retain(|id, _| demanded.contains(id) || resident.peek(id).is_some());
        let gen_for = |id: &u32| generation(resident.peek(id).is_some_and(|image| image.untinted));
        requests.retain(|id| claimed.get(id) != Some(&gen_for(id)));
        for &id in requests.iter() { claimed.insert(id, gen_for(&id)); }
    }
    pub fn release_brush_swatch_claim(&mut self, id: u32) {
        self.shared.brush_request_generations.remove(&id);
    }
    pub fn set_waveform_texture(&mut self, rev: u64, tex: u64, width: u32, height: u32) {
        if self.shared.desired_waveform_key == Some(rev) { self.shared.waveform_texture.set(Some((rev, tex, width, height))); }
    }
}

pub(crate) const STREAM_PHONE_SLIDER: u64 = 1;
pub(crate) const STREAM_TOOLBAR_SLIDER: u64 = 2;
pub(crate) const STREAM_PANEL_SLIDER: u64 = 3;
pub(crate) const STREAM_NUMERIC_CONTROL: u64 = 4;
pub(crate) const STREAM_BRUSH_SLIDER: u64 = 5;
pub(crate) const STREAM_BRUSH_CURVE: u64 = 6;
pub(crate) const STREAM_GRADIENT: u64 = 7;
pub(crate) const STREAM_CURVE: u64 = 8;
pub(crate) const STREAM_LEVELS: u64 = 9;
pub(crate) const STREAM_PANEL_COLOR: u64 = 10;
pub(crate) const STREAM_BUBBLE_RING: u64 = 11;
pub(crate) const STREAM_BUBBLE_WHEEL: u64 = 12;
pub(crate) const STREAM_BUBBLE_INTENSITY: u64 = 13;
pub(crate) const STREAM_PROOF_DIAL: u64 = 14;
pub(crate) const STREAM_PROOF_NUMBER: u64 = 15;
pub(crate) const STREAM_CALIBRATION: u64 = 16;

pub(crate) fn alloc_contact_id(stream: u64) -> layer_ui::ContactId {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).max(1);
    layer_ui::ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap())
}

pub(crate) fn match_contact_down(surface: layer_ui::ControlSurface, captured: Option<&layer_ui::ControlOffers>, live: Option<&layer_ui::ControlOffers>, group: Option<u64>, action: &UiAction) -> Option<layer_ui::ControlRef> {
    match captured {
        Some(cap) => live.unwrap_or(cap).refresh_action_ref(cap, surface, group, action),
        None => Some(layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 }),
    }
}

pub(crate) fn wrap_contact_action(down: Option<layer_ui::ControlRef>, turn: u64, phase: ContactPhase, cid: layer_ui::ContactId, action: UiAction) -> Option<UiAction> {
    Some(match phase {
        ContactPhase::Down => layer_ui::ControlInput::down(down?, cid, turn, action),
        ContactPhase::Move => layer_ui::ControlInput::moved(cid, action),
        ContactPhase::Up => layer_ui::ControlInput::up(cid, action),
        ContactPhase::Cancel => layer_ui::ControlInput::cancel(cid),
    })
}

pub(crate) fn wrap_contact_tail(contact: Option<layer_ui::ContactId>, phase: ContactPhase, action: UiAction) -> AppIntent {
    AppIntent::from(match contact {
        Some(cid) if phase == ContactPhase::Cancel => layer_ui::ControlInput::cancel(cid),
        Some(cid) if phase == ContactPhase::Up => layer_ui::ControlInput::up(cid, action),
        Some(cid) => layer_ui::ControlInput::moved(cid, action),
        None => action,
    })
}

pub(crate) type BrushRailTarget = (&'static str, Option<layer_ui::ControlRef>);

pub(crate) fn brush_rail_tap(
    snap: &UiSnapshot, bound: &layer_ui::SliderBinding, rail: impl std::hash::Hash, vertical: bool, density: ctk::DisplayDensity,
) -> Option<ctk::TapBinding> {
    bound.reset.map(|_| layer_ui_kit::components::brush_slider::brush_slider_tap(
        (rail, snap.brush.toolbar_context, snap.phone_turn_generation, bound.field.id), vertical, density,
    ))
}

pub(crate) fn brush_rail_reset(contact: layer_ui::ContactId, (setting, reset): BrushRailTarget, value: Option<f32>) -> AppIntent {
    let up = layer_ui::ControlInput::Up {
        id: contact,
        action: Box::new(UiAction::ToolSettingContact { id: setting.into(), phase: ContactPhase::Up, value, gesture_id: 0 }),
    };
    AppIntent::from(match reset {
        Some(reset) => layer_ui::ControlInput::double_tap(reset, UiAction::ResetToolSetting { id: setting.into() }, Some(up)),
        None => UiAction::Control { input: up },
    })
}

pub(crate) fn begin_press_contact(ctx: &mut PanelEventCtx<'_>, stream: u64, press: ctk::PressId, group: Option<u64>, action: UiAction) -> Option<AppIntent> {
    let Some(surface) = ctx.control_surface.or_else(|| action.is_contact_action().then_some(layer_ui::ControlSurface::LayerProperties)) else { return Some(AppIntent::from(action)); };
    let source = match_contact_down(surface, ctx.snapshot.map(|s| &s.controls), ctx.live_snapshot.map(|s| &s.controls), group, &action)?;
    let cid = ctx.edits.begin(stream, press);
    let turn = ctx.snapshot.map_or(0, |s| s.phone_turn_generation);
    Some(AppIntent::from(layer_ui::ControlInput::down(source, cid, turn, action)))
}

pub(crate) fn begin_panel_contact(ctx: &PanelEventCtx<'_>, stream: u64, group: Option<u64>, action: UiAction) -> Option<(Option<layer_ui::ContactId>, AppIntent)> {
    let Some(surface) = ctx.control_surface.or_else(|| action.is_contact_action().then_some(layer_ui::ControlSurface::LayerProperties)) else { return Some((None, AppIntent::from(action))); };
    let source = match_contact_down(surface, ctx.snapshot.map(|s| &s.controls), ctx.live_snapshot.map(|s| &s.controls), group, &action)?;
    let cid = alloc_contact_id(stream);
    let turn = ctx.snapshot.map_or(0, |s| s.phone_turn_generation);
    Some((Some(cid), AppIntent::from(layer_ui::ControlInput::down(source, cid, turn, action))))
}

pub(crate) fn scope_panel_intent(ctx: &PanelEventCtx<'_>, action: UiAction) -> AppIntent {
    let Some(surface) = ctx.control_surface else { return AppIntent::from(action); };
    let wrapped = match ctx.snapshot {
        Some(s) => crate::panel_ctx::scope_control_action(&s.controls, surface, action, true),
        None => layer_ui::ControlInput::activate(layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 }, action),
    };
    AppIntent::from(wrapped)
}

fn slider_surface(ctx_surface: Option<layer_ui::ControlSurface>, id: &SliderId) -> Option<layer_ui::ControlSurface> {
    match id {
        SliderId::ToolSetting(_) => ctx_surface.or(Some(layer_ui::ControlSurface::Toolbar)),
        SliderId::LayerProperty { .. } => ctx_surface.or(Some(layer_ui::ControlSurface::LayerProperties)),
        SliderId::LayerOpacity(_) => Some(layer_ui::ControlSurface::LayerProperties),
        SliderId::GradientPosition { target, .. } => ctx_surface.or(matches!(target, layer_ui::GradientDestination::Effect { .. }).then_some(layer_ui::ControlSurface::LayerProperties)),
        _ => None,
    }
}

pub fn handle_slider_group_pointer(
    sliders: &mut PanelSliderGroup, event: &PointerEvent,
    part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>,
) -> Option<Update<AppIntent>> {
    let (ctx_surface, controls, turn) = (ctx.control_surface, ctx.snapshot.map(|s| &s.controls), ctx.snapshot.map_or(0, |s| s.phone_turn_generation));
    let (parts, panel_mount, live_controls) = (ctx.parts, ctx.panel_mount, ctx.live_snapshot.map(|s| &s.controls));
    let slider_hit = match part {
        Some(PanelPart::Slider { id, track_offset, vertical, numeric, value, .. }) => Some(SliderHit {
            id, track: track_offset.translate(hit_rect.x, hit_rect.y),
            vertical: *vertical, value: match id {
                SliderId::ToolSetting(name) => ctx.snapshot.and_then(|s| s.tool_setting(name)).map_or(*value, |field| field.value),
                _ => *value,
            }, meta: numeric,
        }),
        _ => None,
    };
    let matched_down = if pointer_to_contact(event.phase) == ContactPhase::Down && let Some(hit) = &slider_hit && let Some(s) = slider_surface(ctx_surface, hit.id)
        && let AppIntent::Session(SessionCommand::Ui { action, .. }) = slider_msg_with_gesture(hit.id, ContactPhase::Down, hit.value, 0) {
        Some(match match_contact_down(s, controls, live_controls, parts.bar_reset_for_key(panel_mount, &PanelPartKey::Slider(hit.id.clone())).map(|r| r.entry_id), &action) { Some(r) => r, None => return Some(Update::consumed().with_rebuild()) })
    } else { None };
    let mut reset_id = None;
    let next_action_seq = &mut *ctx.next_action_seq;
    let edits = &mut *ctx.edits;
    let upd = sliders.handle_pointer(event, slider_hit, || { let seq = *next_action_seq; *next_action_seq += 1; seq }, |n, value, pos| n.resolve_position(f64::from(value), pos) as f32,
        |id, phase, val, press| {
            let contact = pointer_to_contact(phase);
            let bar_reset = parts.bar_reset_for_key(panel_mount, &PanelPartKey::Slider(id.clone()));
            if slider_surface(ctx_surface, id).is_some()
                && let AppIntent::Session(SessionCommand::Ui { action, .. }) = slider_msg_with_gesture(id, contact, val, 0)
            {
                let cid = edits.step(STREAM_PANEL_SLIDER, contact, press)?;
                if contact == ContactPhase::Up && event.is_double_click()
                    && let Some(reset) = bar_reset.filter(|r| live_controls.is_none_or(|c| c.has_ref(r.control)))
                {
                    reset_id = Some(id.clone());
                    let fb = Some(layer_ui::ControlInput::Up { id: cid, action: Box::new(action) });
                    return Some(AppIntent::from(layer_ui::ControlInput::double_tap_reset(reset.control, fb)));
                }
                return wrap_contact_action(matched_down, turn, contact, cid, action).map(AppIntent::from);
            }
            if matches!(id, SliderId::ProofNumber { .. }) {
                let cid = edits.step(STREAM_PROOF_NUMBER, contact, press)?;
                return Some(slider_msg_with_contact(id, contact, val, press.serial.get(), Some(cid)));
            }
            Some(slider_msg_with_gesture(id, contact, val, press.serial.get()))
        });
    if let Some(id) = reset_id { let _ = sliders.discard_optimistic_where(|sid| sid == &id); }
    upd
}
pub fn cancel_slider_group(sliders: &mut PanelSliderGroup, edits: Option<&crate::host::RunningEdits>) -> Update<AppIntent> {
    sliders.cancel(|id, _, val, press| {
        let cid = edits.and_then(|edits| edits.get(press));
        if matches!(id, SliderId::ProofNumber { .. }) {
            return cid.map(|cid| slider_msg_with_contact(id, ContactPhase::Cancel, val, press.serial.get(), Some(cid)));
        }
        if slider_surface(None, id).is_some() {
            return cid.map(|cid| AppIntent::from(layer_ui::ControlInput::cancel(cid)));
        }
        Some(slider_msg_with_gesture(id, ContactPhase::Cancel, val, press.serial.get()))
    })
}
#[derive(Clone)]
pub(crate) struct FocusedNumberTarget<K> {
    pub(crate) id: K,
    pub(crate) offers: Arc<layer_ui::Offers>,
    pub(crate) surface: layer_ui::ControlSurface,
    pub(crate) group: Option<u64>,
}

impl<K: Clone + PartialEq> FocusedNumberTarget<K> {
    pub(crate) fn take_stale_wheel(slot: &mut Option<Self>, editing: Option<&K>, live: Option<&UiSnapshot>, action: impl FnOnce(&K) -> Option<UiAction>) -> Option<K> {
        let active = editing?;
        let stale = slot.as_ref().is_some_and(|t| &t.id == active
            && action(active).is_some_and(|ui| live.is_some_and(|l| l.controls.refresh_surface_action_ref(&t.offers, t.surface, t.group, &ui).is_none())));
        stale.then(|| { *slot = None; active.clone() })
    }
}

pub(crate) struct NumericPanelControls {
    panel: Panel, secondary: Option<MountId>, surface: Option<layer_ui::ControlSurface>,
    pub state: ctk::NumericControlsState<SliderId, layer_ui_kit::components::number_row::NumericControlPolicy>,
    pub revision: u64,
    bar_resets: ctk::PressMap<layer_ui::SettingResetBinding>,
    edit_target: Option<FocusedNumberTarget<SliderId>>,
}
impl NumericPanelControls {
    pub fn new(panel: Panel, secondary: Option<MountId>) -> Self {
        Self { panel, secondary, surface: None, state: ctk::NumericControlsState::new(), revision: 0, bar_resets: ctk::PressMap::new(), edit_target: None }
    }
    pub(crate) fn clear_bar_resets(&mut self) {
        self.bar_resets.clear();
    }
    pub(crate) fn cancel(&mut self) -> NumericControlsUpdate<SliderId> {
        self.edit_target = None;
        self.state.cancel()
    }
    pub fn with_surface(mut self, surface: layer_ui::ControlSurface) -> Self { self.surface = Some(surface); self }

    fn scoped(panel: Panel, secondary: Option<MountId>, id: &SliderId, input: bool) -> NodeId {
        let node = if input { crate::a11y::slider_input_node_id(panel, id) } else { crate::a11y::slider_node_id(panel, id) };
        crate::panel_ctx::scoped_panel_node(secondary, node)
    }

    pub fn active_editor(&self, node: NodeId) -> Option<&TextField> {
        let id = self.state.editing_id()?;
        if Self::scoped(self.panel, self.secondary, id, true) != node { return None; }
        self.state.editor()
    }
    pub fn is_editing_part(&self, id: &SliderId, node: NodeId) -> bool {
        self.state.editing_id() == Some(id) && self.active_editor(node).is_some()
    }

    pub fn slider_node(&self, id: &SliderId) -> NodeId { Self::scoped(self.panel, self.secondary, id, false) }

    pub(super) fn apply(
        &mut self,
        sliders: &mut PanelSliderGroup,
        snap: Option<&UiSnapshot>,
        live_snap: Option<&UiSnapshot>,
        edits: Option<&mut crate::host::RunningEdits>,
        upd: NumericControlsUpdate<SliderId>,
        mut alloc_seq: impl FnMut() -> u64,
    ) -> Update<AppIntent> {
        self.apply_with_reset(sliders, snap, live_snap, edits, None, upd, &mut alloc_seq)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_with_reset(
        &mut self,
        sliders: &mut PanelSliderGroup,
        snap: Option<&UiSnapshot>,
        live_snap: Option<&UiSnapshot>,
        mut edits: Option<&mut crate::host::RunningEdits>,
        press_reset: Option<layer_ui::SettingResetBinding>,
        upd: NumericControlsUpdate<SliderId>,
        alloc_seq: &mut impl FnMut() -> u64,
    ) -> Update<AppIntent> {
        let (panel, secondary) = (self.panel, self.secondary);
        self.revision = self.revision.wrapping_add(u64::from(upd.rebuild) + u64::from(upd.ime_changed));
        let (controls, live_controls, turn) = (snap.map(|s| &s.controls), live_snap.or(snap).map(|s| &s.controls), snap.map_or(0, |s| s.phone_turn_generation));
        let refresh = |surface, group, action: &UiAction| controls.map_or(Some(None), |_| match_contact_down(surface, controls, live_controls, group, action).map(Some));
        let mut editor_target = self.edit_target.take_if(|t| self.state.editing_id() != Some(&t.id));
        upd.flat_map(|action| match action {
            NumericControlAction::FocusEdit(id) => {
                if let Some(surface) = slider_surface(self.surface, &id)
                    && let AppIntent::Session(SessionCommand::Ui { action: ui, .. }) = slider_direct_msg(&id, 0.0)
                {
                    if let Some(existing) = self.edit_target.as_ref().filter(|t| t.id == id) {
                        if live_controls.is_some_and(|live| live.refresh_surface_action_ref(&existing.offers, existing.surface, existing.group, &ui).is_none()) {
                            self.state.cancel_editing();
                            self.edit_target = None;
                            return Update::consumed().with_rebuild().with_focus(crate::a11y::DRAWING_CANVAS_NODE_ID);
                        }
                    } else {
                        let group = press_reset.map(|r| r.entry_id);
                        if refresh(surface, group, &ui).is_none() {
                            self.state.cancel_editing();
                            self.edit_target = None;
                            return Update::consumed().with_rebuild();
                        }
                        if self.state.editing_id() == Some(&id)
                            && let Some(offers) = controls.and_then(|c| c.surface_offers(surface))
                        {
                            self.edit_target = Some(FocusedNumberTarget { id: id.clone(), offers, surface, group });
                        }
                    }
                }
                let node = Self::scoped(panel, secondary, &id, true);
                self.state.attach_editor(node);
                Update::ignored().with_focus(node)
            }
            NumericControlAction::ClearFocus => Update::ignored().with_focus(crate::a11y::DRAWING_CANVAS_NODE_ID),
            NumericControlAction::SetValue { id, value, phase, commit, press } => {
                let contact = pointer_to_contact(phase);
                let reset = self.bar_resets.get(press).copied().or(press_reset);
                if contact == ContactPhase::Cancel { let _ = sliders.discard_optimistic_where(|s| s == &id); }
                let msg = if let Some(surface) = slider_surface(self.surface, &id)
                    && let AppIntent::Session(SessionCommand::Ui { action: ui, .. }) = slider_msg_with_gesture(&id, contact, value, 0)
                {
                    let (cid, matched) = match contact {
                        ContactPhase::Down => {
                            let Some(matched) = match_contact_down(surface, controls, live_controls, reset.map(|r| r.entry_id), &ui) else { return Update::consumed().with_rebuild(); };
                            (edits.as_deref_mut().map(|e| e.begin(STREAM_NUMERIC_CONTROL, press)), Some(matched))
                        }
                        _ => (edits.as_deref().and_then(|e| e.get(press)), None),
                    };
                    let Some(cid) = cid else { return Update::consumed().with_rebuild(); };
                    AppIntent::from(match wrap_contact_action(matched, turn, contact, cid, ui) { Some(ui) => ui, None => return Update::consumed().with_rebuild() })
                } else {
                    slider_msg_with_gesture(&id, contact, value, press.serial.get())
                };
                if contact == ContactPhase::Cancel { Update::intent(msg).with_rebuild() }
                else { sliders.set_value(id, value, commit.then(&mut *alloc_seq), msg) }
            }
            NumericControlAction::DirectValue { id, value } => {
                let target = editor_target.take_if(|t| t.id == id);
                let msg = match (target, slider_surface(self.surface, &id), slider_direct_msg(&id, value)) {
                    (Some(target), _, AppIntent::Session(SessionCommand::Ui { action: ui, .. })) => {
                        let Some(source) = live_controls.and_then(|live| live.refresh_surface_action_ref(&target.offers, target.surface, target.group, &ui)) else {
                            return Update::consumed().with_rebuild();
                        };
                        AppIntent::from(layer_ui::ControlInput::activate(source, ui))
                    }
                    (None, Some(s), AppIntent::Session(SessionCommand::Ui { action: ui, .. })) if controls.is_some() => {
                        let Some(Some(source)) = refresh(s, press_reset.map(|r| r.entry_id), &ui) else { return Update::consumed().with_rebuild(); };
                        AppIntent::from(layer_ui::ControlInput::activate(source, ui))
                    }
                    (_, _, msg) => msg,
                };
                sliders.set_value(id, value, Some(alloc_seq()), msg)
            }
            NumericControlAction::Reset(id) => {
                let raw = match &id {
                    SliderId::ToolSetting(name) => UiAction::ResetToolSetting { id: (*name).into() },
                    SliderId::LayerProperty { layer, key } => UiAction::Effect { action: EffectAction::Reset { layer: *layer, key: key.clone() } },
                    _ => { sliders.discard_optimistic_where(|s| s == &id); return Update::ignored(); }
                };
                let ui = if let Some(surface) = slider_surface(self.surface, &id) && controls.is_some() {
                    let Some(Some(source)) = refresh(surface, press_reset.map(|r| r.entry_id), &raw) else { return Update::consumed().with_rebuild(); };
                    layer_ui::ControlInput::activate(source, raw)
                } else { raw };
                sliders.discard_optimistic_where(|s| s == &id);
                Update::intent(AppIntent::from(ui)).with_rebuild()
            }
            NumericControlAction::LabelTap(id) => {
                let Some(surface) = slider_surface(self.surface, &id) else { return Update::ignored(); };
                let AppIntent::Session(SessionCommand::Ui { action: raw, .. }) = slider_direct_msg(&id, 0.0) else { return Update::ignored(); };
                match refresh(surface, press_reset.map(|r| r.entry_id), &raw) {
                    Some(Some(source)) => Update::intent(AppIntent::from(layer_ui::ControlInput::tap(source))),
                    _ => Update::consumed().with_rebuild(),
                }
            }
            NumericControlAction::DoubleTapReset { id, default, fallback, press } => {
                let Some(surface) = slider_surface(self.surface, &id) else {
                    sliders.discard_optimistic_where(|s| s == &id);
                    return default.map_or_else(Update::ignored, |v| sliders.set_value(id.clone(), v, Some(alloc_seq()), slider_direct_msg(&id, v)));
                };
                let active_fb = |edits: Option<&crate::host::RunningEdits>| {
                    let (cid, v) = (press.and_then(|p| edits?.get(p))?, fallback?);
                    let AppIntent::Session(SessionCommand::Ui { action: ui, .. }) = slider_msg_with_gesture(&id, ContactPhase::Up, v, 0) else { return None };
                    Some(Update::intent(AppIntent::from(layer_ui::ControlInput::up(cid, ui))).with_rebuild())
                };
                let cap_reset = default.is_none().then(|| press.and_then(|p| self.bar_resets.get(p).copied()).or(press_reset)).flatten();
                let bound_reset = match (cap_reset, controls, live_controls) {
                    (Some(r), Some(cap), Some(live)) => match live.refresh_reset(cap, surface, r) {
                        Some(r) => Some(r),
                        None => return active_fb(edits.as_deref()).unwrap_or_else(|| Update::consumed().with_rebuild()),
                    },
                    (r, _, _) => r,
                };
                let raw = if bound_reset.is_some() {
                    None
                } else {
                    Some(match (&id, default) {
                        (_, Some(v)) => match slider_direct_msg(&id, v) { AppIntent::Session(SessionCommand::Ui { action: ui, .. }) => ui, _ => return Update::ignored() },
                        (SliderId::ToolSetting(name), None) => UiAction::ResetToolSetting { id: (*name).into() },
                        (SliderId::LayerProperty { layer, key }, None) => UiAction::Effect { action: EffectAction::Reset { layer: *layer, key: key.clone() } },
                        _ => return Update::ignored(),
                    })
                };
                let source = match (bound_reset, raw.as_ref()) {
                    (Some(r), _) => r.control,
                    (None, Some(raw)) => match refresh(surface, None, raw) {
                        Some(Some(s)) => s,
                        Some(None) => layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 },
                        None => return active_fb(edits.as_deref()).unwrap_or_else(|| Update::consumed().with_rebuild()),
                    },
                    _ => return Update::ignored(),
                };
                let fb = match fallback {
                    Some(fb_val) => match press {
                        Some(press) => {
                            let Some(cid) = edits.as_deref().and_then(|e| e.get(press)) else { return Update::consumed().with_rebuild(); };
                            match slider_msg_with_gesture(&id, ContactPhase::Up, fb_val, 0) {
                                AppIntent::Session(SessionCommand::Ui { action: ui, .. }) => Some(layer_ui::ControlInput::Up { id: cid, action: Box::new(ui) }),
                                _ => None,
                            }
                        }
                        None => match slider_direct_msg(&id, fb_val) {
                            AppIntent::Session(SessionCommand::Ui { action: ui, .. }) => {
                                let fb_source = match refresh(surface, bound_reset.map(|r| r.entry_id), &ui) {
                                    Some(Some(s)) => s, Some(None) => source, None => return Update::consumed().with_rebuild(),
                                };
                                Some(layer_ui::ControlInput::Activate { source: fb_source, action: Box::new(ui) })
                            }
                            _ => None,
                        },
                    },
                    None => Some(layer_ui::ControlInput::Tap { source }),
                };
                sliders.discard_optimistic_where(|s| s == &id);
                let action = match (bound_reset, raw) {
                    (Some(reset), _) => layer_ui::ControlInput::double_tap_reset(reset.control, fb),
                    (None, Some(raw)) => layer_ui::ControlInput::double_tap(source, raw, fb),
                    _ => return Update::ignored(),
                };
                Update::intent(AppIntent::from(action)).with_rebuild()
            }
        })
    }

    pub fn paint_range(&self, ctx: &mut PanelContentContext<'_>, label: &str, bounds: [&layer_ui::ToolSetting; 2], rect: Rect, vertical: bool) {
        use layer_ui_kit::components::number_row::RangeSliderRow;
        let ids = bounds.map(|field| SliderId::ToolSetting(field.id));
        let values = [ctx.slider_value(&ids[0], bounds[0].value), ctx.slider_value(&ids[1], bounds[1].value)];
        let numerics = bounds.map(|field| field.numeric.clone());
        let (lo, lo_text) = resolve_slider_fill_and_text(&numerics[0], values[0]);
        let (hi, hi_text) = resolve_slider_fill_and_text(&numerics[1], values[1]);
        let readout = format!("{lo_text} – {hi_text}");
        let part = PanelPart::NumericRange { ids: ids.clone(), numerics: Arc::new(numerics), values, vertical };
        let (active_handle, focused_handle) = self.state.active_range_handles(&ids);
        let focused = focused_handle.map(|i| ctx.scoped_node(crate::a11y::slider_input_node_id(ctx.panel, &ids[i as usize])));
        let state = ctx.interaction_for(&part, focused);
        let row = RangeSliderRow { rect, label, readout: &readout, low: lo, high: hi, active_handle, focused_handle, state };
        let layout = ctx.with_inventory(|paint, theme, record| row.paint_oriented(paint, theme, vertical, record));
        ctx.bind_range_handles(part, layout);
    }

    fn input(&mut self, sliders: &mut PanelSliderGroup, event: &mut PanelEvent<'_, '_>) -> Option<Update<AppIntent>> {
        let (panel, secondary) = (self.panel, self.secondary);
        let (press_reset, clear_press) = match &*event {
            PanelEvent::Pointer { event, part, ctx, .. } => {
                let hit_reset = (*part).and_then(|p| ctx.parts.bar_reset_for_key(ctx.panel_mount, &p.key()));
                match pointer_to_contact(event.phase) {
                    ContactPhase::Down => {
                        let press = event.press_or_alloc();
                        if let Some(r) = hit_reset { self.bar_resets.insert(press, r); } else { self.bar_resets.take(press); }
                        (hit_reset, None)
                    }
                    contact => {
                        let resolved = self.bar_resets.resolve(event);
                        let stored = resolved.and_then(|p| self.bar_resets.get(p).copied()).or(hit_reset);
                        (stored, (contact != ContactPhase::Move).then_some(resolved).flatten())
                    }
                }
            }
            PanelEvent::Key { hit, ctx, .. } => (
                (*hit).and_then(|h| ctx.parts.with_panel(h, |_, p| ctx.parts.bar_reset_for_key(ctx.panel_mount, &p.key())).flatten()),
                None,
            ),
            _ => (None, None),
        };
        let (snap, live_snap) = match &*event {
            PanelEvent::Pointer { ctx, .. } | PanelEvent::Key { ctx, .. } | PanelEvent::Scroll { ctx, .. } => {
                if ctx.control_surface.is_some() { self.surface = ctx.control_surface; }
                (ctx.snapshot, ctx.live_snapshot)
            }
            PanelEvent::FocusLost(_, snap) => (*snap, *snap),
            _ => (None, None),
        };
        let update = match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.state.pointer(event, ctx.scale,
                || (*part)?.numeric_target(sliders, *hit_rect, ctx.scale)),
            PanelEvent::Key { key, focused, hit, ctx, .. } => self.state.mounted_key(key, |edit| {
                let hit = (*hit)?;
                let rect = ctx.hits.visible_rect(ctx.scroll_offsets, |h| *h == hit)?;
                ctx.parts.with_panel(hit, |_, part| {
                    if !edit && let PanelPart::NumericReadout { id, .. } = part {
                        let dial = ctx.parts.panel_hit(hit.mount, &PanelPartKey::NumericDial(id.clone()))?;
                        return ctx.parts.with_panel(dial, |_, p| p.numeric_target(sliders, rect, ctx.scale)).flatten();
                    }
                    part.numeric_target(sliders, rect, ctx.scale)
                }).flatten()
            }, |id| Some(Self::scoped(panel, secondary, id, true)) == *focused),
            PanelEvent::Ime(ime) => self.state.handle_ime(ime),
            PanelEvent::FocusLost(node, _) => self.state.blur_control(|id| Self::scoped(panel, secondary, id, true) == *node),
            PanelEvent::Scroll { delta, modifiers, part: PanelPart::NumericReadout { id, numeric, value, .. }, .. } => {
                let stale = FocusedNumberTarget::take_stale_wheel(&mut self.edit_target, self.state.editing_id(), live_snap.or(snap), |k| {
                    match slider_direct_msg(k, 0.0) { AppIntent::Session(SessionCommand::Ui { action, .. }) => Some(action), _ => None }
                });
                if let Some(ref s) = stale { sliders.discard_optimistic_where(|x| x == s); }
                let base = sliders.optimistic_value(id).unwrap_or(*value);
                self.state.handle_wheel(id.clone(), delta[1], *modifiers, base, &NumericControlPolicy(numeric.clone()), stale.is_some())
            }

            _ => None,
        };
        let out = update.map(|update| match event {
            PanelEvent::Pointer { ctx, .. } | PanelEvent::Key { ctx, .. } | PanelEvent::Scroll { ctx, .. } => {
                let next_action_seq = &mut *ctx.next_action_seq;
                self.apply_with_reset(sliders, snap, live_snap, Some(&mut *ctx.edits), press_reset, update, &mut || {
                    let seq = *next_action_seq; *next_action_seq += 1; seq
                })
            }
            _ => self.apply_with_reset(sliders, snap, live_snap, None, press_reset, update, &mut || 0),
        });
        if let Some(press) = clear_press { self.bar_resets.take(press); }
        out
    }
}

use ctk::widget::number_field::NumericTarget;
use layer_ui_kit::components::number_row::NumericControlPolicy;

impl PanelPart {
    pub(crate) fn numeric_value_at(&self, index: u8) -> Option<(&SliderId, &NumericControl, f32)> {
        match self {
            Self::Slider { id, numeric, value, .. } | Self::NumericReadout { id, numeric, value, .. }
                | Self::NumericDial { id, numeric, value } if index == 0 => Some((id, numeric, *value)),
            Self::NumericRange { ids, numerics, values, .. } => {
                let i = usize::from(index);
                Some((ids.get(i)?, numerics.get(i)?, *values.get(i)?))
            }
            _ => None,
        }
    }

    fn numeric_target(&self, sliders: &PanelSliderGroup, rect: Rect, scale: f32) -> Option<NumericTarget<SliderId, NumericControlPolicy>> {
        use ctk::{NumericBarGesture, NumericDialBegin, NumericFieldBegin, NumericRangeBegin};
        let cur = |id: &SliderId, value| sliders.optimistic_value(id).unwrap_or(value);
        Some(match self {
            Self::NumericRange { ids, numerics, values, vertical } => NumericTarget::Range(NumericRangeBegin {
                ids: ids.clone(), rect, values: [cur(&ids[0], values[0]), cur(&ids[1], values[1])],
                policies: numerics.each_ref().map(|n| NumericControlPolicy(n.clone())), vertical: *vertical,
            }),
            Self::NumericLabel { id, numeric } => NumericTarget::Label(id.clone(), rect, NumericControlPolicy(numeric.clone())),
            part => {
                let (id, numeric, base) = part.numeric_value_at(0)?;
                let (value, policy, id) = (cur(id, base), NumericControlPolicy(numeric.clone()), id.clone());
                match part {
                    Self::NumericReadout { bar_track, .. } => NumericTarget::Readout(NumericFieldBegin {
                        id, rect, value, scale, font_size: layer_ui::UI_TEXT_PX, policy,
                        bar: bar_track.map(|offset| NumericBarGesture { track: offset.translate(rect.x, rect.y), on_number: true }),
                    }),
                    Self::Slider { surface: SliderSurface::Bar, track_offset, .. } => NumericTarget::Readout(NumericFieldBegin {
                        id, rect, value, scale, font_size: layer_ui::UI_TEXT_PX, policy,
                        bar: Some(NumericBarGesture { track: track_offset.translate(rect.x, rect.y), on_number: false }),
                    }),
                    Self::NumericDial { .. } => NumericTarget::Dial(NumericDialBegin { id, rect, value, policy }),
                    _ => NumericTarget::Slider { id, value, policy },
                }
            }
        })
    }
}

pub(crate) fn pointer_to_contact(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down, PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up, _ => ContactPhase::Cancel,
    }
}
fn slider_direct_msg(id: &SliderId, value: f32) -> AppIntent {
    match id {
        SliderId::ToolSetting(name) => AppIntent::from(UiAction::SetToolSetting { id: (*name).into(), value }),
        SliderId::LayerOpacity(id) => AppIntent::from(UiAction::Effect { action: EffectAction::LayerOpacity { layer: *id, opacity: value } }),
        SliderId::LayerProperty { layer, key } => AppIntent::from(UiAction::Effect {
            action: EffectAction::Number {
                layer: *layer,
                key: key.clone(),
                operation: NumericOperation::Value { value: f64::from(value) },
            },
        }),
        SliderId::GradientPosition { target, index } => gradient::position_action(target, *index, NumericOperation::Value { value: f64::from(value) }, None),
        _ => slider_msg(id, ContactPhase::Up, value),
    }
}
pub fn slider_msg(id: &SliderId, phase: ContactPhase, value: f32) -> AppIntent {
    slider_msg_with_gesture(id, phase, value, 0)
}
pub fn slider_msg_with_gesture(id: &SliderId, phase: ContactPhase, value: f32, gesture_id: u64) -> AppIntent {
    slider_msg_with_contact(id, phase, value, gesture_id, None)
}
pub(crate) fn slider_msg_with_contact(id: &SliderId, phase: ContactPhase, value: f32, gesture_id: u64, contact: Option<layer_ui::ContactId>) -> AppIntent {
    let gesture = |a| AppIntent::from(UiAction::Effect {
        action: EffectAction::Gesture { phase, action: Box::new(a) },
    });
    match id {
        SliderId::ToolbarSize(_) => AppIntent::from(UiAction::ToolSettingContact {
            id: "size".into(), phase, value: Some(value), gesture_id,
        }),
        SliderId::ToolbarStrength(_) => AppIntent::from(UiAction::SetBrushStrength { value }),
        SliderId::ToolSetting(id) => AppIntent::from(UiAction::ToolSettingContact {
            id: (*id).into(), phase, value: Some(value), gesture_id,
        }),
        SliderId::LayerOpacity(l) => gesture(EffectAction::LayerOpacity { layer: *l, opacity: value }),
        SliderId::LayerProperty { layer, key } => gesture(EffectAction::Number {
            layer: *layer, key: key.clone(), operation: NumericOperation::Value { value: f64::from(value) },
        }),
        SliderId::GradientPosition { target, index } => gradient::position_action(target, *index, NumericOperation::Value { value: f64::from(value) }, Some(phase)),
        SliderId::ProofNumber { key, document_epoch } => AppIntent::from(ProofAction::Number {
            key: (*key).into(), value: f64::from(value), phase: Some(phase), document_epoch: Some(*document_epoch), contact,
        }),
    }
}
pub fn measure_header_action(snapshot: &UiSnapshot, viewport_width: f32) -> UiAction {
    let g = resolve_header_geometry(snapshot, viewport_width);
    let model = &snapshot.layout.workspace.layout.header;
    let items = g.measured_items(model).collect();
    let menu = Some(g.menu_presentation(model, layer_ui_kit::CAPY_METRICS.header_compact_menu_threshold));
    UiAction::MeasureHeader { height: g.size.height(), items, menu }
}

pub fn measure_panel_batch(
    snapshot: &UiSnapshot, viewport: [f32; 2], scale: f32, dark: bool, generation: u64,
) -> PanelMeasurementBatch {
    use layer_ui_kit::components::panel_layout::PanelMeasurementStyle;
    PanelMeasurementStyle::new(snapshot.settings.platform, scale, dark, generation).measure(&snapshot.layout_input, viewport,
        |panel, width, metrics| measure_panel(snapshot, panel, width, metrics),
        |panel| snapshot.layout.workspace.layout.panel_label_icon(panel, &snapshot.settings.localization).0,
    )
}
