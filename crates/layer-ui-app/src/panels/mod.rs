pub mod adjustments; pub mod brushes; pub mod color; pub mod filter_types; pub mod histogram;
pub mod layers; pub mod navigator; pub mod palettes; pub mod proof; pub mod properties;
pub mod sizes; pub mod stats; pub mod tool_set; pub mod tool_settings; pub mod toolbar;
mod text_input;
mod gradient;

use std::collections::HashMap;
use std::sync::Arc;

use accesskit::NodeId;
use ctk::{
    ImeCursorState, ImeEvent, InlineTextEditor, KeyModifiers, KeyPress, LongPressEvent, MountId,
    MountRegistry, NumberFieldState, NumericControlAction, NumericControlsUpdate, PointerEvent,
    PointerPhase, ScrollAreaKey, ScrollBinding, ScrollHitOffset, ScrollView, SecondaryClickEvent,
    SliderGroup, SliderHit, Update, WindowCommand, controls_revision, hash_key,
    with_shared_measurer,
};
use ctk_scene::{Rect, TextMeasureRequest, TextStyle, TransformId};
use layer_core::color::{RgbColor, RgbSpace, hdr::SdrRendition};
use layer_ui::{
    ApplicationMenu, CloseDecision, ColorShape, ContactPhase, EffectAction,
    HeaderItemBounds, LayerAction, NumericControl, NumericOperation, Panel,
    PanelBodyMeasurement, PanelMeasurementBatch, PanelMeasurementReport, PanelMetricContext,
    PanelScrollMeasurement, ToolbarControl, UiAction, UiSnapshot, proof_panel::ProofAction,
};
use layer_ui_kit::{CAPY_METRICS, CapyMetrics, metric_style_tag, metrics::panel};

use crate::{
    SliderId, header::resolve_header_geometry, hit::{ComponentKey, PanelSlot, SceneHits},
    host::DirectGestureBinding,
    panel_ctx::{PanelContentContext, resolve_slider_fill_and_text, resolve_slider_position, scroll_keys},
    property_nodes::ScenePropertyNodes, targets::{ScenePartTables, hit_test_scroll},
};
use {
    adjustments::AdjustmentsPanel, brushes::BrushesPanel, color::ColorPanel,
    filter_types::FilterTypesPanel, histogram::HistogramPanel, layers::LayersPanel,
    navigator::NavigatorPanel, palettes::PalettesPanel, proof::ProofPanel,
    properties::PropertiesPanel, sizes::SizesPanel, stats::StatsPanel,
    tool_set::ToolSetPanel, tool_settings::ToolSettingsPanel, toolbar::ToolbarPanel,
};

pub type AppSliderGroup = SliderGroup<SliderId, NumericControl>;

pub(crate) const BUILTIN_PANELS: [Panel; 19] = [
    Panel::Layers, Panel::Brushes, Panel::Tools, Panel::BrushSets, Panel::SculptSets,
    Panel::ToolSettings, Panel::Sizes, Panel::Color, Panel::Palettes, Panel::Properties,
    Panel::Adjustments, Panel::FilterTypes, Panel::Navigator, Panel::Histogram, Panel::Waveform,
    Panel::Stats, Panel::Proof, Panel::Toolbar, Panel::Commands,
];

#[derive(Debug)]
pub enum AppIntent {
    Ui(UiAction), Proof(ProofAction), Window(WindowCommand),
    SelectDrawingTab(String), CloseDrawingTab(String),
    ReorderDrawingTab { id: String, before_id: Option<String> },
    RestartCanvas,
    CloseConfirm(u32, CloseDecision), WorkspaceCloseRecovery(bool),
    OpenAppMenu { menu: ApplicationMenu, anchor: Rect, opener: Option<(MountId, Option<NodeId>)> },
    OpenLayerBlendMenu {
        document_id: Option<Arc<str>>,
        layer_id: u64,
        anchor: Rect,
        opener: Option<(MountId, Option<NodeId>)>,
    },
    OpenContextMenu { key: crate::AppPopupKey, model: layer_ui::ContextMenu, anchor: Rect, opener: Option<(MountId, Option<NodeId>)> },
    RequestLayerContextMenu { request: u64, target: layer_ui::LayerContextTarget, anchor: Rect, mount: MountId, opener: Option<NodeId>, overflow: Vec<layer_ui::ContextMenuItem> },
    CloseActivePopup,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PanelPartKey {
    Action(u64), CircleAction(u64), Menu(u64), Local(u64), Slider(SliderId), NumericReadout(SliderId),
    NumericLabel(SliderId), NumericDial(SliderId), NumericRange(SliderId, SliderId),
    ScrollArea(ScrollAreaKey), Scrollbar(ScrollAreaKey), ToolbarTile(u32), LayerBlendButton { document_id: Option<Arc<str>>, layer: u64 },
    LayerRow { document: u64, layer: u64 }, LayerRenameInput(u64), ProofDial, CurvePlot(u64, String), GradientBar(layer_ui::GradientDestination), ColorWheelStage,
    NavigatorOverview, TileGrip(u32, Panel),
}
impl PanelPartKey { pub fn token(&self) -> u64 { hash_key(self) } }

#[derive(Clone, Debug, PartialEq)]
pub enum PanelPart {
    Action { key: u64, action: UiAction }, CircleAction { key: u64, action: UiAction },
    ToolChoice { key: u64, action: UiAction, grab: layer_ui::BubbleGrab, source: ComponentKey },
    Menu { key: u64, model: layer_ui::ContextMenu, node: NodeId }, Local { key: u64 }, LocalButton { key: u64 },
    ProofMode { mode: layer_ui::ProofMode },
    Slider {
        id: SliderId, tx: TransformId, track_offset: Rect,
        vertical: bool, numeric: NumericControl, value: f32,
    },
    NumericReadout { id: SliderId, numeric: NumericControl, value: f32 },
    NumericLabel { id: SliderId, numeric: NumericControl },
    NumericDial { id: SliderId, numeric: NumericControl, value: f32 },
    NumericRange { ids: [SliderId; 2], numerics: [NumericControl; 2], values: [f32; 2], vertical: bool },
    ScrollArea { key: ScrollAreaKey, tx: TransformId, max_scroll_y: f32 },
    Scrollbar { key: ScrollAreaKey, track: Rect, content_height: f32, max_scroll_y: f32, tx: TransformId },
    ToolbarTile { tile_id: u32, control: ToolbarControl },
    LayerBlendButton { document_id: Option<Arc<str>>, layer_id: u64, node: NodeId },
    LayerRow {
        document: u64, id: u64, tx: TransformId, geometry: layer_ui_kit::components::layer_row::LayerRowHitGeometry,
        can_swipe_left: bool, right_swipe: Option<LayerAction>,
    },
    LayerRenameInput { id: u64 }, ProofDial { size: f32 }, NavigatorOverview,
    CurvePlot { layer_id: u64, key: String, label: String, epoch: u64 },
    GradientBar { target: layer_ui::GradientDestination, positions: Vec<f32>, selected: usize, can_add: bool, node: NodeId },
    ColorWheelStage {
        stage_size: f32, wheel_offset: [f32; 2], wheel_size: f32,
        shape: ColorShape, hdr_range: Option<[f32; 2]>, hdr_sensitive: bool,
    },
    TileGrip { group: u32, panel: Panel, tx: TransformId },
}
impl PanelPart {
    pub(crate) fn is_button(&self) -> bool { self.button_action().is_some() || matches!(self, Self::LocalButton { .. } | Self::ProofMode { .. } | Self::LayerBlendButton { .. }) }

    pub(crate) fn button_action(&self) -> Option<&UiAction> {
        match self {
            Self::Action { action, .. } | Self::CircleAction { action, .. } | Self::ToolChoice { action, .. } => Some(action),
            _ => None,
        }
    }

    pub fn key(&self) -> PanelPartKey {
        use PanelPartKey as K;
        match self {
            Self::Action { key, .. } | Self::ToolChoice { key, .. } => K::Action(*key),
            Self::CircleAction { key, .. } => K::CircleAction(*key),
            Self::Menu { key, .. } => K::Menu(*key),
            Self::Local { key } | Self::LocalButton { key } => K::Local(*key),
            Self::ProofMode { mode } => K::Local(proof::mode_button_key(*mode)),
            Self::Slider { id, .. } => K::Slider(id.clone()),
            Self::NumericReadout { id, .. } => K::NumericReadout(id.clone()),
            Self::NumericLabel { id, .. } => K::NumericLabel(id.clone()),
            Self::NumericDial { id, .. } => K::NumericDial(id.clone()),
            Self::NumericRange { ids, .. } => K::NumericRange(ids[0].clone(), ids[1].clone()),
            Self::ScrollArea { key, .. } => K::ScrollArea(*key),
            Self::Scrollbar { key, .. } => K::Scrollbar(*key),
            Self::ToolbarTile { tile_id, .. } => K::ToolbarTile(*tile_id),
            Self::LayerBlendButton { document_id, layer_id, .. } => K::LayerBlendButton { document_id: document_id.clone(), layer: *layer_id },
            Self::LayerRow { document, id, .. } => K::LayerRow { document: *document, layer: *id },
            Self::LayerRenameInput { id } => K::LayerRenameInput(*id),
            Self::ProofDial { .. } => K::ProofDial,
            Self::CurvePlot { layer_id, key, .. } => K::CurvePlot(*layer_id, key.clone()),
            Self::GradientBar { target, .. } => K::GradientBar(target.clone()),
            Self::ColorWheelStage { .. } => K::ColorWheelStage,
            Self::NavigatorOverview => K::NavigatorOverview,
            Self::TileGrip { group, panel, .. } => K::TileGrip(*group, *panel),
        }
    }
    pub fn part_key(&self) -> u64 { self.key().token() }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PanelDeps(u32);
impl PanelDeps {
    pub const NONE: Self = Self(0); pub const COUNT: usize = 18;
    pub const DOCUMENT_LAYERS: Self = Self(1 << 0); pub const DOCUMENT_PROPERTIES: Self = Self(1 << 1);
    pub const DOCUMENT_ADJUSTMENTS: Self = Self(1 << 2); pub const DOCUMENT_FILTERS: Self = Self(1 << 3);
    pub const DOCUMENT_TABS: Self = Self(1 << 4); pub const BRUSH_STATE: Self = Self(1 << 5);
    pub const BRUSH_COLORS: Self = Self(1 << 6); pub const BRUSH_LIBRARY: Self = Self(1 << 7);
    pub const BRUSH_TOOL_SETTINGS: Self = Self(1 << 8); pub const BRUSH_TOOL_SET: Self = Self(1 << 9);
    pub const BRUSH_TOOL_OPTIONS: Self = Self(1 << 10); pub const COMMANDS: Self = Self(1 << 11);
    pub const CAMERA: Self = Self(1 << 12); pub const HISTOGRAMS: Self = Self(1 << 13);
    pub const STATS: Self = Self(1 << 14); pub const PROOF: Self = Self(1 << 15);
    pub const HDR: Self = Self(1 << 16);
    pub const NAVIGATOR_COMMANDS: Self = Self(1 << 17);
    pub const fn union(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub const fn intersects(self, other: Self) -> bool { (self.0 & other.0) != 0 }
    pub const fn bits(self) -> u32 { self.0 }
}

pub fn panel_deps(panel: Panel) -> PanelDeps {
    match panel {
        Panel::Layers => PanelDeps::DOCUMENT_LAYERS,
        Panel::Brushes | Panel::Tools | Panel::BrushSets | Panel::SculptSets => PanelDeps::BRUSH_TOOL_SET,
        Panel::ToolSettings => PanelDeps::BRUSH_TOOL_SETTINGS,
        Panel::Sizes => PanelDeps::BRUSH_STATE,
        Panel::Color => PanelDeps::BRUSH_COLORS.union(PanelDeps::HDR).union(PanelDeps::PROOF),
        Panel::Palettes => PanelDeps::BRUSH_LIBRARY.union(PanelDeps::BRUSH_COLORS).union(PanelDeps::HDR),
        Panel::Properties => PanelDeps::DOCUMENT_PROPERTIES.union(PanelDeps::HDR),
        Panel::Adjustments => PanelDeps::DOCUMENT_ADJUSTMENTS.union(PanelDeps::DOCUMENT_FILTERS),
        Panel::FilterTypes => PanelDeps::DOCUMENT_FILTERS,
        Panel::Navigator => PanelDeps::CAMERA.union(PanelDeps::DOCUMENT_TABS).union(PanelDeps::NAVIGATOR_COMMANDS),
        Panel::Histogram | Panel::Waveform => PanelDeps::HISTOGRAMS,
        Panel::Stats => PanelDeps::STATS,
        Panel::Proof => PanelDeps::PROOF.union(PanelDeps::HDR),
        Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) => PanelDeps::COMMANDS
            .union(PanelDeps::BRUSH_STATE).union(PanelDeps::BRUSH_COLORS)
            .union(PanelDeps::BRUSH_TOOL_SETTINGS).union(PanelDeps::BRUSH_TOOL_OPTIONS),
    }
}

pub struct PanelMeasureContext<'a> {
    pub snapshot: &'a UiSnapshot, pub metrics: &'a CapyMetrics,
    pub width: f32, pub inner_width: f32, pub doc_size: [u32; 2],
}

pub(crate) fn measure_bubble_card(snapshot: &UiSnapshot, card: &layer_ui::BubbleCard, metrics: &CapyMetrics) -> (PanelScrollMeasurement, f32) {
    let width = card.size[0];
    let doc_size = snapshot.document.tabs.iter().find(|t| t.active).map_or([2048, 1536], |t| [t.width, t.height]);
    let ctx = PanelMeasureContext { snapshot, metrics, width, inner_width: (width - metrics.spacing.panel_inset * 2.).max(1.), doc_size };
    (layers::measure_layers(&ctx, !card.full).1, properties::measure_properties(&ctx))
}
pub struct PanelEventCtx<'a> {
    pub panel_mount: MountId, pub is_primary: bool,
    pub snapshot: Option<&'a UiSnapshot>, pub hits: &'a SceneHits, pub parts: &'a ScenePartTables,
    pub scroll_offsets: &'a [ScrollHitOffset], pub property_nodes: &'a ScenePropertyNodes,
    pub scale: f32, pub next_action_seq: &'a mut u64,
}
impl PanelEventCtx<'_> {
    pub(crate) fn scoped_node(&self, base: NodeId) -> NodeId {
        crate::panel_ctx::scoped_panel_node(self.is_primary, self.panel_mount, base)
    }
    pub fn alloc_action_seq(&mut self) -> u64 {
        let seq = *self.next_action_seq; *self.next_action_seq += 1; seq
    }
}

pub enum PanelEvent<'a, 'b> {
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
    Scroll { delta: [f32; 2], modifiers: KeyModifiers, part: &'a PanelPart },
    Activate { key: u64, hit_rect: Rect, ctx: &'a mut PanelEventCtx<'b> },
    ContextMenu { part: &'a PanelPart, anchor: Rect, opener: NodeId, ctx: &'a mut PanelEventCtx<'b> },
    SetText { key: u64, text: &'a str },
    Key { key: &'a KeyPress, focused: Option<NodeId>, ctx: &'a mut PanelEventCtx<'b> },
    Ime(&'a ImeEvent), FocusLost(NodeId), Cancel,
    Reconcile { snapshot: &'a UiSnapshot, scale: f32 },
}

pub trait PanelModule: Send {
    fn active_editor(&self, _node: NodeId) -> Option<&InlineTextEditor> { None }
    fn ime_state(&mut self) -> Option<ImeCursorState> { None }
    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>);
    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect);
    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent>;
}

pub(crate) fn activation_key(key: &KeyPress) -> bool {
    !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
        && matches!(key.keysym, ctk::text_edit::KEYSYM_RETURN | ctk::text_edit::KEYSYM_KP_ENTER | ctk::text_edit::KEYSYM_SPACE)
}

pub(crate) fn menu_choice(label: impl Into<String>, action: UiAction, selected: bool) -> layer_ui::ContextMenuItem {
    let mut item = layer_ui::ContextMenuItem::command(label, action);
    item.selected = Some(selected);
    item
}

pub(crate) fn paint_tool_controls<'a>(
    ctx: &mut PanelContentContext<'_>, rect: Rect, style: layer_ui_kit::components::controls::ToolControlStyle,
    items: impl Iterator<Item = layer_ui_kit::components::controls::ToolChoiceItem<'a>>,
    key_for: impl Fn(usize) -> u64,
) {
    use crate::inventory::ElementKind;
    use layer_ui_kit::components::controls::{ToolControlItem, ToolControlStyle};
    let toggled = matches!(style, ToolControlStyle::Check { .. });
    let selectable = matches!(style, ToolControlStyle::Segmented { .. } | ToolControlStyle::Grid { .. });
    if matches!(style, ToolControlStyle::Segmented { .. }) { ctx.record(ElementKind::Segmented, rect, None); }
    let items: Vec<_> = items.enumerate().map(|(i, choice)| {
        let key = key_for(i);
        ToolControlItem { key, choice, transition_key: hash_key((ctx.panel_mount, key)), state: ctx.action_state(key, choice.enabled()) }
    }).collect();
    for painted in layer_ui_kit::components::controls::paint_tool_controls(&mut ctx.paint, ctx.theme, rect, style, &items) {
        let item = &items[painted.index];
        let choice = item.choice;
        ctx.record(if toggled || selectable { ElementKind::Toggle } else { ElementKind::Button }, painted.rect, Some(choice.label()));
        if let Some(ir) = painted.icon_rect { ctx.record(ElementKind::Icon, ir, choice.icon()); }
        if let Some(tr) = painted.text_rect { ctx.record(ElementKind::TextRun, tr, Some(choice.label())); }
        bind_panel_button(ctx, painted.rect, item.key, choice.action(), choice.label(), PanelButtonOptions {
            enabled: choice.enabled(), selected: selectable.then_some(choice.selected()), toggled: toggled.then_some(choice.selected()), ..Default::default()
        });
    }
}

pub(crate) fn paint_tool_choice_menu<'a>(
    ctx: &mut PanelContentContext<'_>, rect: Rect, label: &str, key: u64,
    items: impl Iterator<Item = layer_ui_kit::components::controls::ToolChoiceItem<'a>> + Clone,
) {
    use layer_ui_kit::components::controls::{ToolChoiceItem, tool_choice_menu};
    let selected = items.clone().find(|i| i.selected()).or_else(|| items.clone().next());
    paint_context_menu_button(ctx, rect, selected.and_then(ToolChoiceItem::icon),
        selected.map_or("", ToolChoiceItem::label), key, tool_choice_menu(label, items));
}

pub(crate) fn paint_context_menu_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, icon: Option<&'static str>, label: &str,
    key: u64, model: Option<layer_ui::ContextMenu>,
) {
    let state = ctx.interaction_for_part(&PanelPartKey::Menu(key), None)
        .with(ctk::Interaction::DISABLED, model.is_none());
    let layout = ctk::MenuButton { class: layer_ui_kit::CapyMenuButton::Standard, rect, icon, label, state }
        .paint(&mut ctx.paint, ctx.theme);
    if let (Some(n), Some(ir)) = (icon, layout.icon_rect) {
        ctx.record(crate::inventory::ElementKind::Icon, ir, Some(n));
    }
    ctx.record(crate::inventory::ElementKind::MenuButton, rect, Some(label));
    ctx.record(crate::inventory::ElementKind::TextRun, layout.text_rect, Some(label));
    ctx.record(crate::inventory::ElementKind::Icon, layout.chevron_rect, Some(ctx.theme.metrics.icons.dropdown_arrow));
    if let Some(model) = model { bind_context_menu(ctx, rect, key, label, model); }
}

pub(crate) struct PanelButtonOptions<'a> {
    pub author_id: Option<&'a str>,
    pub enabled: bool,
    pub circle: bool,
    pub hit_mask: Option<ctk_scene::HitMask>,
    pub cursor: ctk_scene::CursorIcon,
    pub selected: Option<bool>,
    pub toggled: Option<bool>,
    pub has_popup: bool,
    pub context_menu: bool,
}
impl Default for PanelButtonOptions<'_> {
    fn default() -> Self {
        Self { author_id: None, enabled: true, circle: false, hit_mask: None, cursor: ctk_scene::CursorIcon::Pointer, selected: None, toggled: None, has_popup: false, context_menu: false }
    }
}

pub(crate) fn bind_panel_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, action: impl Into<Option<UiAction>>, label: &str,
    options: PanelButtonOptions<'_>,
) {
    let part = match action.into() {
        Some(action) if options.circle => PanelPart::CircleAction { key, action },
        Some(action) => PanelPart::Action { key, action },
        None => PanelPart::LocalButton { key },
    };
    let node = ctx.button_node(&part.key()).unwrap();
    bind_button_target(ctx, rect, part, node, label, options);
}

pub(crate) fn bind_button_target(
    ctx: &mut PanelContentContext<'_>, rect: Rect, part: PanelPart, node: NodeId, label: &str, options: PanelButtonOptions<'_>,
) {
    let key = part.key();
    let semantics = |world| {
        let author = options.author_id.map(str::to_owned).unwrap_or_else(|| match key {
            PanelPartKey::Action(key) | PanelPartKey::CircleAction(key) | PanelPartKey::Local(key) => format!("panel-action-{key}"),
            _ => format!("panel-action-{}", node.0),
        });
        let mut node = ctk::a11y::labeled_node(accesskit::Role::Button, author, label, Some(world));
        ctk::a11y::set_click_enabled(&mut node, options.enabled);
        if let Some(selected) = options.selected { node.set_selected(selected); }
        if let Some(toggled) = options.toggled { node.set_toggled(ctk::a11y::toggled(toggled)); }
        if options.has_popup { node.set_has_popup(accesskit::HasPopup::Menu); }
        if options.enabled && options.context_menu { node.add_action(accesskit::Action::ShowContextMenu); }
        node
    };
    if options.enabled {
        ctx.bind_control(rect, part, node, options.cursor, crate::panel_ctx::MountedFocus::Button, options.hit_mask,
            |hit, world| (crate::targets::A11yBinding::PanelButton(hit), semantics(world)));
    } else if let Some((world, _)) = ctx.paint.resolve_hit_rect(rect) {
        let world = world.intersect(ctx.visible_clip());
        if !world.is_empty() { ctx.declare(None, node, || semantics(world)); }
    }
}

pub(crate) fn bind_context_menu(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, label: &str, model: layer_ui::ContextMenu,
) {
    let node = ctx.button_node(&PanelPartKey::Menu(key)).unwrap();
    let part = PanelPart::Menu { key, model, node };
    ctx.bind_control(rect, part, node, ctk_scene::CursorIcon::Pointer, crate::panel_ctx::MountedFocus::Button, None, |hit, anchor| {
        let mut button = ctk::a11y::labeled_button(format!("panel-menu-{key}"), label, anchor);
        button.set_has_popup(accesskit::HasPopup::Menu);
        (crate::targets::A11yBinding::ContextMenu(hit), button)
    });
}

pub(crate) fn handle_menu_pointer(
    event: &PointerEvent, part: Option<&PanelPart>, anchor: Rect, ctx: &PanelEventCtx<'_>,
) -> Option<Update<AppIntent>> {
    if event.phase != PointerPhase::Down { return None; }
    menu_part_update(part?, anchor, ctx.panel_mount)
}

pub(crate) fn menu_part_update(part: &PanelPart, anchor: Rect, mount: MountId) -> Option<Update<AppIntent>> {
    let PanelPart::Menu { key, model, node } = part else { return None };
    Some(Update::intent(AppIntent::OpenContextMenu {
        key: crate::AppPopupKey::ContextMenu(*key), model: model.clone(), anchor,
        opener: Some((mount, Some(*node))),
    }).with_focus(*node))
}

pub fn dispatch_standard_panel_event(
    scroll: Option<&mut ScrollView>, sliders: Option<&mut AppSliderGroup>,
    event: PanelEvent<'_, '_>,
) -> Update<AppIntent> {
    match event {
        PanelEvent::Pointer { event, part, hit_rect, ctx } => {
            if let Some(upd) = handle_menu_pointer(event, part, hit_rect, ctx) { return upd; }
            if let Some(sg) = sliders
                && let Some(u) = handle_slider_group_pointer(sg, event, part, hit_rect, ctx)
            { return u; }
            match scroll {
                Some(sv) => handle_scrollbar_pointer(sv, event, part)
                    .unwrap_or_else(|| handle_scroll_view_pointer(sv, event, part, ctx)),
                None => Update::ignored(),
            }
        }
        PanelEvent::Scroll { delta, part: PanelPart::ScrollArea { tx, max_scroll_y, .. }, .. } =>
            scroll.map_or_else(Update::ignored, |sv| sv.handle_wheel(delta[1], *max_scroll_y, Some(*tx))),
        PanelEvent::Scroll { delta, modifiers, part: PanelPart::Slider { id, numeric, value, .. } } =>
            sliders.map_or_else(Update::ignored, |sg| handle_slider_wheel(sg, id, numeric, *value, delta[1], modifiers)),
        PanelEvent::Cancel => {
            let mut upd = sliders.map_or_else(Update::ignored, cancel_slider_group);
            if let Some(sv) = scroll { upd.merge(sv.cancel_drag()); }
            upd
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
    let (track, ch, tx) = match part {
        Some(PanelPart::Scrollbar { track, content_height: ch, tx, .. }) => (*track, *ch, Some(*tx)),
        _ => (Rect::ZERO, 0.0, None),
    };
    scroll.handle_scrollbar_pointer(event, track, ch, tx)
}

pub const BRUSH_SWATCH_TEXTURE_BASE: u64 = 0x5100_0000;
pub const WAVEFORM_TEXTURE_ID: u64 = 20_001;

#[derive(Default)]
pub struct PanelSharedData {
    pub layer_thumbnails: HashMap<(u64, bool), (u64, u64)>,
    pub brush_swatches: HashMap<u32, (u64, u32, u32)>,
    pub toolbar_stamp: Option<(u64, u32, u32, f32, f32)>,
    pub filter_preview_textures: HashMap<(u64, bool), (u64, u64)>,
    pub filter_preview_rev: u64,
    pub brush_swatch_revs: HashMap<u32, u64>,
    pub brush_swatch_gen: HashMap<u32, u64>,
    pub waveform_texture: Option<(u64, u64, u32, u32)>,
    pub desired_waveform_key: Option<u64>,
    pub proof_texture_ready: bool,
    pub layers_rev: u64, pub proof_rev: u64, pub brush_swatch_rev: u64, pub waveform_rev: u64,
}

impl PanelSharedData {
    pub fn filter_preview_texture(&self, id: &str, bundled: bool) -> Option<u64> {
        self.filter_preview_textures.get(&(ctk::hash_key(id), bundled)).map(|(_, texture)| *texture)
    }
}

enum PanelBody {
    Layers(Box<LayersPanel>), Brushes(BrushesPanel), ToolSet(ToolSetPanel),
    ToolSettings(Box<ToolSettingsPanel>), Sizes(SizesPanel), Color(ColorPanel),
    Palettes(PalettesPanel), Properties(PropertiesPanel), Adjustments(AdjustmentsPanel),
    FilterTypes(FilterTypesPanel), Navigator(NavigatorPanel), Histogram(HistogramPanel),
    Stats(StatsPanel), Proof(ProofPanel), Toolbar(ToolbarPanel),
}
macro_rules! match_body {
    ($self:expr, $p:ident => $expr:expr) => {
        match $self {
            Self::Layers($p) => { let $p = &**$p; $expr }
            Self::ToolSettings($p) => { let $p = &**$p; $expr }
            Self::Brushes($p) => $expr, Self::ToolSet($p) => $expr,
            Self::Sizes($p) => $expr, Self::Color($p) => $expr,
            Self::Palettes($p) => $expr, Self::Properties($p) => $expr, Self::Adjustments($p) => $expr,
            Self::FilterTypes($p) => $expr, Self::Navigator($p) => $expr, Self::Histogram($p) => $expr,
            Self::Stats($p) => $expr, Self::Proof($p) => $expr, Self::Toolbar($p) => $expr,
        }
    };
    (mut $self:expr, $p:ident => $expr:expr) => {
        match $self {
            Self::Layers($p) => { let $p = &mut **$p; $expr }
            Self::ToolSettings($p) => { let $p = &mut **$p; $expr }
            Self::Brushes($p) => $expr, Self::ToolSet($p) => $expr,
            Self::Sizes($p) => $expr, Self::Color($p) => $expr,
            Self::Palettes($p) => $expr, Self::Properties($p) => $expr, Self::Adjustments($p) => $expr,
            Self::FilterTypes($p) => $expr, Self::Navigator($p) => $expr, Self::Histogram($p) => $expr,
            Self::Stats($p) => $expr, Self::Proof($p) => $expr, Self::Toolbar($p) => $expr,
        }
    };
}
macro_rules! match_scroll {
    ($self:expr, $p:ident => $expr:expr) => {
        match $self {
            Self::Layers($p) => $expr, Self::Brushes($p) => $expr, Self::ToolSet($p) => $expr,
            Self::ToolSettings($p) => $expr, Self::Sizes($p) => $expr, Self::Palettes($p) => $expr,
            Self::Properties($p) => $expr, Self::Adjustments($p) => $expr,
            Self::FilterTypes($p) => $expr, Self::Stats($p) => $expr, _ => None,
        }
    };
}
macro_rules! match_sliders {
    ($self:expr, $p:ident => $expr:expr) => {
        match $self {
            Self::Layers($p) => $expr, Self::ToolSettings($p) => $expr, Self::Sizes($p) => $expr,
            Self::Properties($p) => $expr, Self::Proof($p) => $expr, Self::Toolbar($p) => $expr, _ => None,
        }
    };
}

impl PanelBody {
    fn new(panel: Panel, sk: ScrollAreaKey, rename_node: NodeId) -> Self {
        match panel {
            Panel::Layers => Self::Layers(Box::new(LayersPanel::new(sk, rename_node))),
            Panel::Brushes => Self::Brushes(BrushesPanel::new(sk)),
            Panel::Tools | Panel::BrushSets | Panel::SculptSets => Self::ToolSet(ToolSetPanel::new(panel, sk)),
            Panel::ToolSettings => Self::ToolSettings(Box::new(ToolSettingsPanel::new(sk))),
            Panel::Sizes => Self::Sizes(SizesPanel::new(sk)),
            Panel::Color => Self::Color(ColorPanel::new()),
            Panel::Palettes => Self::Palettes(PalettesPanel::new(sk)),
            Panel::Properties => Self::Properties(PropertiesPanel::new(sk)),
            Panel::Adjustments => Self::Adjustments(AdjustmentsPanel::new(sk)),
            Panel::FilterTypes => Self::FilterTypes(FilterTypesPanel::new(sk)),
            Panel::Navigator => Self::Navigator(NavigatorPanel::new()),
            Panel::Histogram => Self::Histogram(HistogramPanel::new(false)),
            Panel::Waveform => Self::Histogram(HistogramPanel::new(true)),
            Panel::Stats => Self::Stats(StatsPanel::new(sk)),
            Panel::Proof => Self::Proof(ProofPanel::new()),
            Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) => Self::Toolbar(ToolbarPanel::new(panel)),
        }
    }
    fn as_module(&self) -> &dyn PanelModule { match_body!(self, p => p) }
    fn as_module_mut(&mut self) -> &mut dyn PanelModule { match_body!(mut self, p => p) }
    fn scroll(&self) -> Option<&ScrollView> { match_scroll!(self, p => Some(&p.scroll)) }
    fn scroll_mut(&mut self) -> Option<&mut ScrollView> { match_scroll!(self, p => Some(&mut p.scroll)) }
    fn sliders(&self) -> Option<&AppSliderGroup> { match_sliders!(self, p => Some(&p.sliders)) }
    fn sliders_mut(&mut self) -> Option<&mut AppSliderGroup> { match_sliders!(self, p => Some(&mut p.sliders)) }
    fn extra_revision(&self) -> u64 {
        match self {
            Self::Layers(p) => p.extra_revision(),
            Self::Proof(p) => p.extra_revision(),
            Self::ToolSettings(p) => p.extra_revision(),
            Self::Toolbar(p) => p.extra_revision(),
            Self::Properties(p) => p.extra_revision(),
            Self::Adjustments(p) => p.extra_revision(),
            Self::Palettes(p) => p.extra_revision(),
            _ => 0,
        }
    }
    fn has_extra_interaction(&self) -> bool {
        match self {
            Self::Brushes(p) => p.has_extra_interaction(), Self::ToolSet(p) => p.has_extra_interaction(),
            Self::Layers(p) => p.has_extra_interaction(), Self::Color(p) => p.has_extra_interaction(),
            Self::Palettes(p) => p.has_extra_interaction(),
            Self::Properties(p) => p.has_extra_interaction(),
            Self::Navigator(p) => p.has_extra_interaction(), Self::Proof(p) => p.has_extra_interaction(),
            Self::ToolSettings(p) => p.has_extra_interaction(), Self::Toolbar(p) => p.has_extra_interaction(),
            _ => false,
        }
    }
    fn revision(&self, shared: u64) -> u64 {
        controls_revision(self.extra_revision().wrapping_add(shared), self.sliders(), self.scroll())
    }
}

struct PanelInstance { slot: PanelSlot, panel: Panel, is_primary: bool, body: PanelBody }

#[derive(Clone, Copy)]
struct BubbleScrollAnchor {
    target: (u32, u64, Option<u64>),
    row: u64,
    within: f32,
}

#[derive(Default)]
pub struct PanelRegistry {
    instances: HashMap<MountId, PanelInstance>,
    rename_owner: Option<MountId>,
    pending_rename_mount: Option<MountId>,
    palette_name_owner: Option<MountId>,
    pub(crate) shared: PanelSharedData,
    bubble_scroll_anchor: Option<BubbleScrollAnchor>,
}

impl PanelRegistry {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn tearing_choice_mounts(&self) -> impl Iterator<Item = ComponentKey> + '_ {
        self.instances.values().filter_map(|instance| {
            let active = match &instance.body { PanelBody::Brushes(panel) => panel.is_tearing(), PanelBody::ToolSet(panel) => panel.is_tearing(), _ => false };
            active.then_some(ComponentKey::Panel(instance.slot, instance.panel))
        })
    }
    pub(crate) fn has_toolbar_brush_contact(&self) -> bool {
        self.instances.values().any(|instance| matches!(&instance.body, PanelBody::Toolbar(toolbar) if toolbar.has_brush_contact()))
    }

    pub(crate) fn invalidate_toolbar_brush_context(&mut self) -> (bool, Vec<TransformId>) {
        let (mut changed, mut transforms) = (false, Vec::new());
        for instance in self.instances.values_mut() {
            if let PanelBody::Toolbar(toolbar) = &mut instance.body {
                let (local, tx) = toolbar.invalidate_brush_context();
                changed |= local;
                transforms.extend(tx);
            }
        }
        (changed, transforms)
    }
    pub(crate) fn dismiss_toolbar_preview(&mut self, generation: u64) -> bool {
        self.instances.iter_mut().any(|(&mount, instance)| match &mut instance.body {
            PanelBody::Toolbar(toolbar) if toolbar.preview_generation(mount) == generation => toolbar.dismiss_preview(),
            _ => false,
        })
    }
    pub(crate) fn dismiss_toolbar_previews(&mut self) -> bool {
        let mut changed = false;
        for instance in self.instances.values_mut() {
            if let PanelBody::Toolbar(toolbar) = &mut instance.body {
                changed |= toolbar.dismiss_preview();
            }
        }
        changed
    }

    fn is_live_layers_mount(&self, mount: MountId) -> bool {
        self.instances.get(&mount).is_some_and(|i| i.panel == Panel::Layers)
    }

    pub(crate) fn prefer_rename_mount(&mut self, mount: MountId) {
        if self.is_live_layers_mount(mount) {
            self.pending_rename_mount = Some(mount);
        }
    }

    pub(crate) fn mount_has_inline_rename(&self, mount: MountId) -> bool {
        matches!(
            self.instances.get(&mount).map(|i| &i.body),
            Some(PanelBody::Layers(l)) if l.inline_rename_editor().is_some()
        )
    }

    pub(crate) fn claim_rename_owner(&mut self, mount: MountId) {
        if !self.is_live_layers_mount(mount) { return; }
        if let Some(prev) = self.rename_owner && prev != mount
            && let Some(PanelBody::Layers(l)) = self.instances.get_mut(&prev).map(|i| &mut i.body)
        {
            let _ = l.clear_rename_state();
        }
        self.rename_owner = Some(mount);
        self.pending_rename_mount = None;
    }

    pub(crate) fn release_rename_owner(&mut self, mount: MountId) {
        if self.rename_owner == Some(mount) {
            self.rename_owner = None;
        }
    }

    fn select_rename_owner(&mut self, preferred: Option<MountId>) -> Option<MountId> {
        if let Some(m) = self.rename_owner && self.is_live_layers_mount(m) {
            return Some(m);
        }
        if let Some(m) = self.pending_rename_mount.take() && self.is_live_layers_mount(m) {
            return Some(m);
        }
        if let Some(m) = preferred && self.is_live_layers_mount(m) {
            return Some(m);
        }
        self.instances.iter()
            .find_map(|(&m, i)| (i.panel == Panel::Layers && i.is_primary).then_some(m))
            .or_else(|| {
                self.instances.iter()
                    .filter_map(|(&m, i)| (i.panel == Panel::Layers).then_some(m))
                    .min_by_key(|m| (m.widget, m.generation))
            })
    }

    pub(crate) fn sync_mounts(
        &mut self, mounts: &MountRegistry<ComponentKey>, keys: &[ComponentKey],
        snapshot: Option<&UiSnapshot>, scale: f32, preferred_rename_mount: Option<MountId>,
    ) {
        let had_layers = self.instances.values().any(|i| i.panel == Panel::Layers);
        let prev_owner = self.rename_owner;
        let active_card = snapshot.and_then(|snap| snap.bubbles.iter().find_map(|bubble| bubble.view.card.as_ref().map(|card| (snap, bubble.view.id, card))));
        let target = active_card.map(|(snap, id, _)| (id, snap.document.document_file.epoch, snap.document.layer_tools.editing_layer.as_ref().map(|l| l.id)));
        if self.bubble_scroll_anchor.is_some_and(|anchor| Some(anchor.target) != target) { self.bubble_scroll_anchor = None; }
        if let Some((snap, id, card)) = active_card && card.properties
            && let Some(instance) = self.instances.values().find(|i| i.slot == PanelSlot::Bubble(id) && i.panel == Panel::Layers)
            && let Some(scroll) = instance.body.scroll()
        {
            let stride = CAPY_METRICS.layer_row_stride();
            let offset = scroll.offset_y();
            let index = (offset / stride).floor() as usize;
            self.bubble_scroll_anchor = snap.document.layers.get(index).map(|layer| BubbleScrollAnchor {
                target: target.unwrap(), row: layer.id, within: offset - index as f32 * stride,
            });
        }
        self.instances.retain(|&m, _| mounts.is_live(m));
        self.palette_name_owner = self.palette_name_owner.filter(|m| mounts.is_live(*m));
        let owner_unmounted = prev_owner.is_some_and(|m| !self.instances.contains_key(&m));
        if owner_unmounted {
            self.rename_owner = None;
        }
        if self.pending_rename_mount.is_some_and(|m| !self.instances.contains_key(&m)) {
            self.pending_rename_mount = None;
        }
        let mut new_layers = Vec::new();
        for &key in keys {
            let ComponentKey::Panel(slot, panel) = key else { continue };
            let Some(mount) = mounts.get(&key) else { continue };
            if self.instances.contains_key(&mount) { continue; }
            let is_primary = !matches!(slot, PanelSlot::Bubble(_)) && !self.instances.values().any(|i| i.panel == panel && i.is_primary);
            let scroll_key = if is_primary { scroll_keys::for_panel(panel) }
                else { ScrollAreaKey(hash_key((mount, panel))) };
            let rename_node = if is_primary {
                crate::a11y::LAYER_RENAME_NODE_ID
            } else {
                ctk::a11y::keyed_node(crate::a11y::LAYER_RENAME_NODE_ID.0, mount)
            };
            let mut body = PanelBody::new(panel, scroll_key, rename_node);
            if let PanelSlot::Bubble(id) = slot && panel == Panel::Layers
                && let Some(anchor) = self.bubble_scroll_anchor.take().filter(|a| a.target.0 == id)
                && let Some(snap) = snapshot
                && let Some(index) = snap.document.layers.iter().position(|layer| layer.id == anchor.row)
                && let Some(scroll) = body.scroll_mut()
            {
                scroll.sync_offset(index as f32 * CAPY_METRICS.layer_row_stride() + anchor.within, None);
            }
            if panel == Panel::Layers {
                new_layers.push(mount);
            } else if let Some(snap) = snapshot {
                let _ = body.as_module_mut().event(PanelEvent::Reconcile { snapshot: snap, scale });
            }
            self.instances.insert(mount, PanelInstance { slot, panel, is_primary, body });
        }
        if let Some(snap) = snapshot {
            let can_assign_rename = snap.document.layer_tools.rename_layer.is_some()
                && (owner_unmounted || (!had_layers && !new_layers.is_empty()));
            if can_assign_rename {
                self.rename_owner = self.select_rename_owner(preferred_rename_mount);
            }
            let owner = self.rename_owner;
            for mount in new_layers {
                if let Some(PanelBody::Layers(l)) = self.instances.get_mut(&mount).map(|i| &mut i.body) {
                    l.reconcile_layers(snap, scale, Some(mount) == owner);
                }
            }
            if owner_unmounted && let Some(mount) = owner
                && let Some(PanelBody::Layers(l)) = self.instances.get_mut(&mount).map(|i| &mut i.body)
            {
                l.reconcile_layers(snap, scale, true);
            }
        }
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
        let Some(inst) = self.instances.get(&mount) else { return 0 };
        let shared = match inst.panel {
            Panel::Layers => self.shared.layers_rev,
            Panel::Proof => self.shared.proof_rev,
            Panel::Brushes | Panel::Tools | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) => {
                self.shared.brush_swatch_rev
            }
            Panel::Waveform => self.shared.waveform_rev,
            Panel::Adjustments => self.shared.filter_preview_rev,
            _ => 0,
        };
        inst.body.revision(shared)
    }
    pub fn state_revision_for(&self, slot: PanelSlot, panel: Panel) -> u64 {
        self.mount_for(slot, panel).map_or(0, |m| self.state_revision(m))
    }
    pub fn has_any_active_interaction(&self) -> bool {
        self.instances.values().any(|i| {
            i.body.has_extra_interaction()
                || i.body.sliders().is_some_and(SliderGroup::has_active)
                || i.body.scroll().is_some_and(ScrollView::has_active_drag)
        })
    }
    fn scroll_view_by_key(&self, key: ScrollAreaKey) -> Option<&ScrollView> {
        self.instances.values().filter_map(|i| i.body.scroll()).find(|sv| sv.key() == key)
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.scroll_view_by_key(key).map_or(0.0, ScrollView::offset_y)
    }
    pub fn built_scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.scroll_view_by_key(key).map_or(0.0, ScrollView::built_offset_y)
    }
    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.instances.values().find_map(|inst| {
            let layers = match &inst.body { PanelBody::Layers(l) => l.active_direct_gesture(), _ => None };
            layers.or_else(|| inst.body.sliders().and_then(SliderGroup::direct_gesture))
                .or_else(|| inst.body.scroll().and_then(ScrollView::direct_gesture))
        })
    }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32, max_y: Option<f32>) -> bool {
        self.instances.values_mut().filter_map(|i| i.body.scroll_mut())
            .fold(false, |c, sv| c | (sv.key() == key && sv.sync_offset(offset_y, max_y)))
    }
    pub fn on_scroll_built(&mut self, key: ScrollAreaKey, binding: ScrollBinding) {
        for inst in self.instances.values_mut() {
            if let PanelBody::Layers(l) = &mut inst.body && l.scroll.key() == key {
                l.on_scroll_built(binding);
            } else if let Some(sv) = inst.body.scroll_mut() && sv.key() == key {
                sv.on_binding(binding);
            }
        }
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.instances.values().filter_map(|i| i.body.sliders())
            .find_map(|sg| sg.accepts(id).then(|| sg.optimistic_value(id)).flatten())
    }
    pub fn set_slider_value(
        &mut self, id: &SliderId, value: f32, phase: ContactPhase, release_seq: Option<u64>,
    ) -> Update<AppIntent> {
        let (mut combined, mut emitted) = (Update::ignored(), false);
        for sg in self.instances.values_mut().filter_map(|i| i.body.sliders_mut()).filter(|s| s.accepts(id)) {
            let mut upd = sg.set_value(id.clone(), value, release_seq, slider_msg(id, phase, value));
            if emitted { upd.retain_intents(|_| false); } else { emitted = upd.has_intents(); }
            combined.merge(upd);
        }
        if !emitted { combined.push_intent(slider_msg(id, phase, value)); }
        combined
    }
    pub fn reconcile_all(
        &mut self, snapshot: &UiSnapshot, scale: f32, preferred_rename_mount: Option<MountId>,
    ) -> bool {
        if snapshot.document.layer_tools.rename_layer.is_some() {
            self.rename_owner = self.select_rename_owner(preferred_rename_mount);
        } else {
            self.pending_rename_mount = None;
        }
        let owner = self.rename_owner;
        let mut changed = false;
        for (&mount, inst) in &mut self.instances {
            let before = inst.body.revision(0);
            match &mut inst.body {
                PanelBody::Layers(layers) => {
                    let _ = layers.reconcile_layers(snapshot, scale, Some(mount) == owner);
                }
                body => {
                    let _ = body.as_module_mut().event(PanelEvent::Reconcile { snapshot, scale });
                }
            }
            changed |= inst.body.revision(0) != before;
        }
        if snapshot.document.layer_tools.rename_layer.is_none() && self.rename_owner_layers().is_none() {
            self.rename_owner = None;
        }
        changed
    }
    pub fn optimistic_sdr(&self) -> Option<SdrRendition> {
        self.instances.values().find_map(|i| match &i.body { PanelBody::Proof(p) => p.optimistic_sdr(), _ => None })
    }
    fn rename_owner_layers(&self) -> Option<&LayersPanel> {
        let mount = self.rename_owner?;
        match &self.instances.get(&mount)?.body {
            PanelBody::Layers(l) if l.inline_rename_editor().is_some() => Some(l),
            _ => None,
        }
    }
    fn rename_owner_layers_mut(&mut self) -> Option<&mut LayersPanel> {
        let mount = self.rename_owner?;
        match &mut self.instances.get_mut(&mount)?.body {
            PanelBody::Layers(l) if l.inline_rename_editor().is_some() => Some(l),
            _ => None,
        }
    }
    pub(crate) fn sync_rename_box(&mut self) {
        if let Some(l) = self.rename_owner_layers_mut() {
            l.sync_rename_box();
        }
    }
    pub fn rename_mount_for_node(&self, node: NodeId) -> Option<MountId> {
        (self.rename_owner_layers()?.rename_focus_node() == node).then_some(self.rename_owner?)
    }
    pub fn active_editor(&self, mount: MountId, node: NodeId) -> Option<&InlineTextEditor> {
        let body = &self.instances.get(&mount)?.body;
        if matches!(body, PanelBody::Layers(_)) && self.rename_owner != Some(mount) { return None; }
        body.as_module().active_editor(node)
    }
    pub fn ime_state(&mut self, mount: MountId, node: NodeId) -> ImeCursorState {
        if self.active_editor(mount, node).is_none() { return ImeCursorState::default(); }
        self.instances.get_mut(&mount).and_then(|i| i.body.as_module_mut().ime_state()).unwrap_or_default()
    }
    pub fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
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
        if self.rename_owner != Some(mount) { return; }
        if let Some(PanelBody::Layers(l)) = self.instances.get_mut(&mount).map(|i| &mut i.body) {
            l.set_inline_rename_text(text);
        }
    }
    pub fn set_layer_thumbnail(&mut self, id: u64, mask: bool, rev: u64, tex: u64) -> bool {
        let changed = self.shared.layer_thumbnails.insert((id, mask), (rev, tex)) != Some((rev, tex));
        if changed { self.shared.layers_rev = self.shared.layers_rev.wrapping_add(1); }
        changed
    }
    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        let changed = std::mem::replace(&mut self.shared.proof_texture_ready, ready) != ready;
        if changed { self.shared.proof_rev = self.shared.proof_rev.wrapping_add(1); }
        changed
    }
    pub fn set_toolbar_stamp(&mut self, stamp: Option<(u64, u32, u32, f32, f32)>) -> bool {
        if self.shared.toolbar_stamp == stamp { return false; }
        self.shared.toolbar_stamp = stamp;
        self.shared.brush_swatch_rev = self.shared.brush_swatch_rev.wrapping_add(1);
        true
    }
    pub fn set_brush_swatch(&mut self, id: u32, rev: u64, tex: u64, width: u32, height: u32) -> bool {
        self.shared.brush_swatches.retain(|&other, &mut (other_tex, _, _)| other == id || other_tex != tex);
        self.shared.brush_swatch_revs.retain(|other, _| *other == id || self.shared.brush_swatches.contains_key(other));
        self.shared.brush_swatch_gen.retain(|other, _| *other == id || self.shared.brush_swatches.contains_key(other));
        let rev_changed = self.shared.brush_swatch_revs.insert(id, rev) != Some(rev);
        let tex_changed = self.shared.brush_swatches.insert(id, (tex, width, height)) != Some((tex, width, height));
        if rev_changed || tex_changed {
            self.shared.brush_swatch_rev = self.shared.brush_swatch_rev.wrapping_add(1);
        }
        let has_consumer = self.instances.values().any(|i| matches!(
            i.panel,
            Panel::Brushes | Panel::Tools | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)
        ));
        (rev_changed || tex_changed) && has_consumer
    }
    pub fn mark_brush_swatches_requested(&mut self, ids: &[u32], generation: u64) {
        for &id in ids {
            self.shared.brush_swatch_gen.insert(id, generation);
        }
    }
    pub fn set_waveform_texture(&mut self, rev: u64, tex: u64, width: u32, height: u32) -> bool {
        if self.shared.desired_waveform_key != Some(rev) {
            return false;
        }
        let next = Some((rev, tex, width, height));
        let changed = std::mem::replace(&mut self.shared.waveform_texture, next) != next;
        if changed { self.shared.waveform_rev = self.shared.waveform_rev.wrapping_add(1); }
        let has_consumer = self.instances.values().any(|i| i.panel == Panel::Waveform);
        changed && has_consumer
    }
}

pub fn handle_slider_group_pointer(
    sliders: &mut AppSliderGroup, event: &PointerEvent,
    part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>,
) -> Option<Update<AppIntent>> {
    let slider_hit = match part {
        Some(PanelPart::Slider { id, tx, track_offset, vertical, numeric, value }) => Some(SliderHit {
            id, transform_id: *tx, track: track_offset.translate(hit_rect.x, hit_rect.y),
            vertical: *vertical, value: match id {
                SliderId::ToolSetting(name) => ctx.snapshot
                    .and_then(|s| s.brush.tool_settings.iter().find(|field| field.id == *name))
                    .map_or(*value, |field| field.value),
                _ => *value,
            }, meta: numeric,
        }),
        _ => None,
    };
    sliders.handle_pointer(event, slider_hit, || ctx.alloc_action_seq(), |n, cur, f| {
        let v = resolve_slider_position(n, cur, f); (v, resolve_slider_fill_and_text(n, v).0)
    }, |id, phase, val| slider_msg(id, pointer_to_contact(phase), val))
}
pub fn cancel_slider_group(sliders: &mut AppSliderGroup) -> Update<AppIntent> {
    sliders.cancel(|id, val| slider_msg(id, ContactPhase::Cancel, val))
}
pub(crate) fn handle_slider_wheel(
    sliders: &mut AppSliderGroup, id: &SliderId, numeric: &NumericControl, value: f32, delta_y: f32, modifiers: KeyModifiers,
) -> Update<AppIntent> {
    let cur = sliders.optimistic_value(id).unwrap_or(value);
    let policy = layer_ui_kit::components::number_row::NumericControlPolicy(numeric.clone());
    let Some(next) = NumberFieldState::handle_wheel(delta_y, modifiers, f64::from(cur), &policy) else {
        return Update::ignored();
    };
    let next = next as f32;
    sliders.set_value(id.clone(), next, Some(0), slider_msg(id, ContactPhase::Up, next))
}
pub(crate) struct NumericPanelControls {
    panel: Panel,
    secondary: std::cell::Cell<Option<MountId>>,
    pub state: ctk::NumericControlsState<SliderId, layer_ui_kit::components::number_row::NumericControlPolicy>,
    pub revision: u64,
}
impl NumericPanelControls {
    pub fn new(panel: Panel) -> Self {
        Self { panel, secondary: std::cell::Cell::new(None), state: ctk::NumericControlsState::new(), revision: 0 }
    }

    pub fn scope(&self, ctx: &PanelContentContext<'_>) {
        self.secondary.set((!ctx.is_primary).then_some(ctx.panel_mount));
    }

    fn scoped(panel: Panel, secondary: Option<MountId>, id: &SliderId, input: bool) -> NodeId {
        let node = if input { crate::a11y::slider_input_node_id(panel, id) } else { crate::a11y::slider_node_id(panel, id) };
        secondary.map_or(node, |m| ctk::a11y::keyed_node(node.0, m))
    }

    pub fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> {
        let id = self.state.editing_id()?;
        if Self::scoped(self.panel, self.secondary.get(), id, true) != node { return None; }
        self.state.editor()
    }

    pub fn slider_node(&self, id: &SliderId) -> NodeId { Self::scoped(self.panel, self.secondary.get(), id, false) }

    fn apply(&mut self, sliders: &mut AppSliderGroup, upd: NumericControlsUpdate<SliderId>, mut alloc_seq: impl FnMut() -> u64) -> Update<AppIntent> {
        let (panel, secondary) = (self.panel, self.secondary.get());
        self.revision = self.revision.wrapping_add(u64::from(upd.rebuild) + u64::from(upd.ime_changed));
        upd.flat_map(|action| match action {
            NumericControlAction::FocusEdit(id) => Update::ignored().with_focus(Self::scoped(panel, secondary, &id, true)),
            NumericControlAction::ClearFocus => Update::ignored().with_focus(crate::a11y::DRAWING_CANVAS_NODE_ID),
            NumericControlAction::SetValue { id, value, phase, commit } => {
                let msg = slider_msg(&id, pointer_to_contact(phase), value);
                self.revision = self.revision.wrapping_add(1);
                sliders.set_value(id, value, commit.then(&mut alloc_seq), msg)
            }
            NumericControlAction::DirectValue { id, value } => {
                let msg = match &id {
                    SliderId::ToolSetting(name) => AppIntent::Ui(UiAction::SetToolSetting { id: (*name).into(), value }),
                    SliderId::GradientPosition { target, index } => gradient::position_action(target, *index, NumericOperation::Value { value: f64::from(value) }, None),
                    _ => slider_msg(&id, ContactPhase::Up, value),
                };
                self.revision = self.revision.wrapping_add(1);
                sliders.set_value(id, value, Some(alloc_seq()), msg)
            }
            NumericControlAction::Reset(SliderId::ToolSetting(id)) =>
                Update::intent(AppIntent::Ui(UiAction::ResetToolSetting { id: id.into() })),
            NumericControlAction::Reset(_) => Update::ignored(),
        })
    }

    pub fn paint_range(&self, ctx: &mut PanelContentContext<'_>, label: &str, bounds: [&layer_ui::ToolSetting; 2], rect: Rect, vertical: bool) {
        use layer_ui_kit::components::number_row::RangeSliderRow;
        use crate::inventory::ElementKind;
        let ids = bounds.map(|field| SliderId::ToolSetting(field.id));
        let values = [ctx.slider_value(&ids[0], bounds[0].value), ctx.slider_value(&ids[1], bounds[1].value)];
        let numerics = bounds.map(|field| field.numeric.clone());
        let (lo, lo_text) = resolve_slider_fill_and_text(&numerics[0], values[0]);
        let (hi, hi_text) = resolve_slider_fill_and_text(&numerics[1], values[1]);
        let readout = format!("{lo_text} – {hi_text}");
        let part = PanelPart::NumericRange { ids: ids.clone(), numerics: numerics.clone(), values, vertical };
        let (active_handle, focused_handle) = self.state.active_range_handles(&ids);
        let focused = focused_handle.map(|i| ctx.scoped_node(crate::a11y::slider_input_node_id(ctx.panel, &ids[i as usize])));
        let state = ctx.interaction_for(&part, focused);
        let row = RangeSliderRow { rect, label, readout: &readout, low: lo, high: hi, active_handle, focused_handle, state };
        let layout = if vertical { row.paint_vertical(&mut ctx.paint, ctx.theme) } else { row.paint(&mut ctx.paint, ctx.theme) };
        ctx.record(ElementKind::Slider, layout.slider_rect, Some(label));
        if !layout.label_rect.is_empty() { ctx.record(ElementKind::TextRun, layout.label_rect, Some(label)); }
        ctx.record(ElementKind::TextRun, layout.readout_rect, Some(&readout));
        ctx.bind_range_handles(&part, &ids, &numerics, values, layout.slider);
        let cursor = if vertical { ctk_scene::CursorIcon::NsResize } else { ctk_scene::CursorIcon::EwResize };
        ctx.push_part_cursor(layout.slider_rect, cursor, part);
    }

    pub fn pointer(&mut self, sliders: &mut AppSliderGroup, event: &PointerEvent, part: Option<&PanelPart>,
        rect: Rect, ctx: &mut PanelEventCtx<'_>) -> Option<Update<AppIntent>>
    {
        use ctk::{NumericFieldBegin, NumericDialBegin, NumericRangeBegin};
        use layer_ui_kit::{components::number_row::NumericControlPolicy, UI_FONT_PX};
        let upd = if let Some(upd) = self.state.continue_pointer(event, ctx.scale) { upd }
        else if event.phase == PointerPhase::Down {
            let cur = |id, value| sliders.optimistic_value(id).unwrap_or(value);
            match part? {
                PanelPart::NumericRange { ids, numerics, values, vertical } => self.state.begin_range(NumericRangeBegin {
                    ids: ids.clone(), rect, values: [cur(&ids[0], values[0]), cur(&ids[1], values[1])],
                    policies: numerics.each_ref().map(|n| NumericControlPolicy(n.clone())), vertical: *vertical,
                }, event),
                PanelPart::NumericLabel { id, numeric } => self.state.label_click(id.clone(), event.pos, event.now_ns, &NumericControlPolicy(numeric.clone())),
                PanelPart::NumericReadout { id, numeric, value } => self.state.begin_field(NumericFieldBegin {
                    id: id.clone(), rect, value: cur(id, *value), font_size: UI_FONT_PX, scale: ctx.scale, policy: NumericControlPolicy(numeric.clone()),
                }, event),
                PanelPart::NumericDial { id, numeric, value } => self.state.begin_dial(NumericDialBegin {
                    id: id.clone(), rect, value: cur(id, *value), policy: NumericControlPolicy(numeric.clone()),
                }, event),
                _ => return None,
            }
        } else { return None; };
        Some(self.apply(sliders, upd, || ctx.alloc_action_seq()))
    }

    pub fn blur(&mut self, sliders: &mut AppSliderGroup, alloc: impl FnMut() -> u64) -> Update<AppIntent> {
        self.state.handle_focus_lost().map_or_else(Update::ignored, |u| self.apply(sliders, u, alloc))
    }

    pub fn key(&mut self, sliders: &mut AppSliderGroup, key: &KeyPress, focused: Option<NodeId>, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let (panel, secondary) = (self.panel, self.secondary.get());
        handle_mounted_numeric_key(&mut self.state, sliders, key, focused, ctx,
            |id| Self::scoped(panel, secondary, id, true), |id| Self::scoped(panel, secondary, id, false))
            .map_or_else(Update::ignored, |u| self.apply(sliders, u, || ctx.alloc_action_seq()))
    }

    pub fn ime(&mut self, sliders: &mut AppSliderGroup, ime: &ImeEvent) -> Update<AppIntent> {
        self.state.handle_ime(ime).map_or_else(Update::ignored, |u| self.apply(sliders, u, || 0))
    }

    pub fn focus_lost(&mut self, sliders: &mut AppSliderGroup, node: NodeId) -> Update<AppIntent> {
        let (panel, secondary) = (self.panel, self.secondary.get());
        let matches = |id| Self::scoped(panel, secondary, id, true) == node;
        if self.state.editing_id().is_some_and(matches) { return self.blur(sliders, || 0); }
        if self.state.focused_control().is_some_and(matches) { self.state.clear_inactive_focus(); }
        Update::ignored()
    }

    pub fn wheel(&mut self, sliders: &mut AppSliderGroup, delta: [f32; 2], modifiers: KeyModifiers, part: &PanelPart) -> Option<Update<AppIntent>> {
        use layer_ui_kit::components::number_row::NumericControlPolicy;
        let (id, numeric, value) = match part {
            PanelPart::NumericReadout { id, numeric, value } | PanelPart::NumericDial { id, numeric, value }
                | PanelPart::Slider { id, numeric, value, .. } => (id, numeric, value),
            _ => return None,
        };
        let cur = sliders.optimistic_value(id).unwrap_or(*value);
        self.state.handle_wheel(id.clone(), delta[1], modifiers, cur, &NumericControlPolicy(numeric.clone()))
            .map(|u| self.apply(sliders, u, || 0))
    }

    pub fn cancel(&mut self, sliders: &mut AppSliderGroup) -> Update<AppIntent> {
        let upd = self.state.cancel();
        self.apply(sliders, upd, || 0)
    }
}

pub(crate) fn handle_mounted_numeric_key(
    controls: &mut ctk::NumericControlsState<SliderId, layer_ui_kit::components::number_row::NumericControlPolicy>,
    sliders: &AppSliderGroup, key: &KeyPress, focused: Option<NodeId>, ctx: &PanelEventCtx<'_>,
    readout_node: impl Fn(&SliderId) -> NodeId,
    slider_node: impl Fn(&SliderId) -> NodeId,
) -> Option<NumericControlsUpdate<SliderId>> {
    use ctk::{NumericDialBegin, NumericFieldBegin, NumericRangeBegin};
    use ctk::text_edit::{KEYSYM_RETURN, KEYSYM_KP_ENTER, KEYSYM_SPACE, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP, KEYSYM_DOWN, KEYSYM_HOME, KEYSYM_END};
    use layer_ui_kit::components::number_row::NumericControlPolicy;
    if controls.has_active_drag() || controls.is_editing() {
        return controls.handle_key(key);
    }
    if key.modifiers.ctrl || key.modifiers.alt || key.modifiers.logo { return None; }
    let node = focused?;
    let enter = matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE);
    let arrows = matches!(key.keysym, KEYSYM_LEFT | KEYSYM_RIGHT | KEYSYM_UP | KEYSYM_DOWN | KEYSYM_HOME | KEYSYM_END);
    if !enter && !arrows { return None; }
    let cur = |id: &SliderId, base: f32| sliders.optimistic_value(id).unwrap_or(base);
    for (&rect, scroll, _, &hit) in ctx.hits.iter_entries() {
        if hit.mount != ctx.panel_mount { continue; }
        let dy = scroll.and_then(|sid| ctx.scroll_offsets.iter().find(|s| s.scroll_id == sid)).map_or(0.0, |s| -s.delta_y);
        let rect = rect.translate(0.0, dy);
        let upd = ctx.parts.with_panel(hit, |_, part| match part {
            PanelPart::NumericReadout { id, numeric, value } if enter && readout_node(id) == node => {
                Some(controls.begin_keyboard_field(NumericFieldBegin {
                    id: id.clone(), rect, value: cur(id, *value), font_size: layer_ui_kit::UI_FONT_PX,
                    scale: ctx.scale, policy: NumericControlPolicy(numeric.clone()),
                }))
            }
            PanelPart::NumericDial { id, numeric, value } if arrows && readout_node(id) == node => {
                controls.focus_dial(NumericDialBegin {
                    id: id.clone(), rect, value: cur(id, *value), policy: NumericControlPolicy(numeric.clone()),
                });
                controls.handle_key(key)
            }
            PanelPart::Slider { id, numeric, value, .. } if arrows && slider_node(id) == node => {
                let value = cur(id, *value);
                let next = match key.keysym {
                    KEYSYM_HOME => resolve_slider_position(numeric, value, 0.0),
                    KEYSYM_END => resolve_slider_position(numeric, value, 1.0),
                    _ => numeric.resolve(f64::from(value), NumericOperation::Step {
                        steps: if matches!(key.keysym, KEYSYM_LEFT | KEYSYM_DOWN) { -1.0 } else { 1.0 },
                    }).map_or(value, |r| r.value as f32),
                };
                Some(Update::intent(NumericControlAction::DirectValue { id: id.clone(), value: next }).with_rebuild())
            }
            PanelPart::NumericRange { ids, numerics, values, vertical } if arrows => {
                let i = ids.iter().position(|id| readout_node(id) == node)?;
                controls.focus_range(NumericRangeBegin {
                    ids: ids.clone(), rect, values: [cur(&ids[0], values[0]), cur(&ids[1], values[1])],
                    policies: [NumericControlPolicy(numerics[0].clone()), NumericControlPolicy(numerics[1].clone())],
                    vertical: *vertical,
                }, i as u8);
                controls.handle_key(key)
            }
            _ => None,
        }).flatten();
        if upd.is_some() { return upd; }
    }
    None
}

fn pointer_to_contact(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down, PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up, _ => ContactPhase::Cancel,
    }
}
pub fn slider_msg(id: &SliderId, phase: ContactPhase, value: f32) -> AppIntent {
    let gesture = |a| AppIntent::Ui(UiAction::Effect {
        action: EffectAction::Gesture { phase, action: Box::new(a) },
    });
    match id {
        SliderId::ToolbarSize(_) => AppIntent::Ui(UiAction::SetToolSetting { id: "size".into(), value }),
        SliderId::ToolbarStrength(_) => AppIntent::Ui(UiAction::SetBrushStrength { value }),
        SliderId::ToolSetting(id) => AppIntent::Ui(UiAction::ToolSettingContact {
            id: (*id).into(), phase, value: Some(value),
        }),
        SliderId::LayerOpacity(l) => gesture(EffectAction::LayerOpacity { layer: *l, opacity: value }),
        SliderId::LayerProperty { layer, key } => gesture(EffectAction::Number {
            layer: *layer, key: key.clone(), operation: NumericOperation::Value { value: f64::from(value) },
        }),
        SliderId::GradientPosition { target, index } => gradient::position_action(target, *index, NumericOperation::Value { value: f64::from(value) }, Some(phase)),
        SliderId::ProofNumber(key) => AppIntent::Proof(ProofAction::Number {
            key: (*key).into(), value: f64::from(value), phase: Some(phase),
        }),
    }
}
pub fn handle_scroll_view_pointer(
    scroll: &mut ScrollView, event: &PointerEvent, part: Option<&PanelPart>, ctx: &PanelEventCtx<'_>,
) -> Update<AppIntent> {
    let area = if event.phase == PointerPhase::Down && ctk::allows_drag_scroll(event.source) {
        match part {
            Some(PanelPart::ScrollArea { key, tx, max_scroll_y }) =>
                ctx.property_nodes.scroll(*key).map(|b| (b.scroll_id, *tx, *max_scroll_y)),
            Some(part) if part.button_action().is_some() =>
                hit_test_scroll(ctx.hits, ctx.parts, event.pos).filter(|(_, _, key, ..)| *key == scroll.key())
                    .map(|(_, _, _, sid, tx, max_y, _)| (sid, tx, max_y)),
            _ => None,
        }
    } else { None };
    let released = (event.phase == PointerPhase::Up && scroll.has_active_drag())
        .then(|| part?.button_action().cloned().map(AppIntent::Ui)).flatten();
    scroll.handle_pointer(event, area, released)
}

pub fn registered_content_panels() -> Vec<Panel> {
    BUILTIN_PANELS.iter().copied()
        .filter(|p| !matches!(p, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_))).collect()
}
pub fn measure_header_action(snapshot: &UiSnapshot, viewport_width: f32) -> UiAction {
    let g = resolve_header_geometry(snapshot, viewport_width);
    let mut items = g.items.clone();
    for (ids, bounds) in g.hidden.iter().zip(g.overflow) {
        if let Some(b) = bounds { items.extend(ids.iter().map(|&id| HeaderItemBounds { id, bounds: b })); }
    }
    items.retain(|m| snapshot.layout.workspace.layout.header.entry(m.id).is_ok());
    UiAction::MeasureHeader { height: g.size.height(), items }
}

const POLICY_MAX_METRIC_SCALE: f32 = 8.0;
pub fn measure_panel_batch(
    snapshot: &UiSnapshot, viewport: [f32; 2], scale: f32, dark: bool, generation: u64,
) -> PanelMeasurementBatch {
    let metrics = &CAPY_METRICS;
    let context = PanelMetricContext {
        generation: generation.max(1), scale: scale.clamp(0.5, POLICY_MAX_METRIC_SCALE),
        layout_grid: 1.0, text_scale: 1.0,
        style: metric_style_tag(snapshot.settings.platform, scale, dark),
    };
    let empty = PanelMeasurementBatch { context: context.clone(), reports: Vec::new() };
    let requests = snapshot.layout_input.with_panel_measurements(empty)
        .map(|i| i.resolve(viewport).measurement_requests).unwrap_or_default();
    let doc_size = snapshot.document.tabs.iter().find(|t| t.active)
        .or_else(|| snapshot.document.tabs.first()).map_or([2048, 1536], |t| [t.width, t.height]);
    let theme = if dark { layer_ui_kit::CapyTheme::dark_default() } else { layer_ui_kit::CapyTheme::light_default() };
    let h = metrics.typography.header;
    let tab_ts = TextStyle::new(h.size).with_weight(h.weight)
        .with_line_height(Some(h.line_height / h.size.max(1.0)));
    let reports = requests.into_iter().map(|request| {
        let width = request.width.max(panel::DEFAULT_MEASURE_WIDTH);
        let inner_width = (width - metrics.spacing.panel_inset * 2.0).max(panel::DEFAULT_MEASURE_INNER_MIN);
        let mctx = PanelMeasureContext { snapshot, metrics, width, inner_width, doc_size };
        let p = request.identity.panel;
        let (content_height, scroll) = PanelBody::new(
            p, scroll_keys::for_panel(p), crate::a11y::LAYER_RENAME_NODE_ID,
        ).as_module().measure(&mctx);
        let title = snapshot.layout.workspace.layout.panel(p)
            .map_or_else(|_| p.localized_label(&snapshot.settings.localization).to_string(),
                |c| c.title_localized(&snapshot.settings.localization));
        let mw = with_shared_measurer(|c| c.measure(TextMeasureRequest::new(&title, tab_ts)).width);
        let tab_w = layer_ui_kit::components::surface::dock_tab_width(&theme, ctk::SurfaceTone::Opaque, mw, true, true);
        PanelMeasurementReport {
            request, context: context.clone(), tab_widths: Some([tab_w, metrics.tab_icon_only_width]),
            body: Some(PanelBodyMeasurement { actual_width: width, content_height, scroll }),
        }
    }).collect();
    PanelMeasurementBatch { context, reports }
}

pub(crate) use layer_ui_kit::theme::srgb_from_rgb_color;
pub(crate) fn linear_srgb_from_rgb_color(c: RgbColor) -> [f32; 4] {
    c.linear_in(RgbSpace::Srgb).unwrap_or(c.rgba)
}
