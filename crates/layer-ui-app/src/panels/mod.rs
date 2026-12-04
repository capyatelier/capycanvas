pub mod adjustments;
pub mod brushes;
pub mod color;
pub mod filter_types;
pub mod histogram;
pub mod layers;
pub mod navigator;
pub mod palettes;
pub mod proof;
pub mod properties;
pub mod sizes;
pub mod stats;
pub mod tool_set;
pub mod tool_settings;
pub mod toolbar;

use std::collections::HashMap;

use accesskit::NodeId;
use ctk::{
    ImeCursorState, ImeEvent, InlineTextEditor, KeyPress, MountId, PointerEvent, PointerPhase,
    ScrollAreaKey, ScrollBinding, ScrollHitOffset, ScrollView, SliderGroup, SliderHit, Update,
    WindowCommand, controls_revision, hash_key, with_shared_measurer,
};
use ctk_scene::{Rect, TextMeasureRequest, TextStyle, TransformId};
use layer_core::color::hdr::SdrRendition;
use layer_core::color::{RgbColor, RgbSpace};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CloseDecision, ColorShape, ContactPhase, DockLayout, EffectAction,
    GroupPlacement, HeaderItemBounds, LayerAction, NumericControl, NumericOperation, Panel,
    PanelBodyMeasurement, PanelMeasurementBatch, PanelMeasurementReport, PanelMetricContext,
    PanelScrollMeasurement, ToolbarControl, UiAction, UiSnapshot,
};
use layer_ui_kit::metrics::{panel, tabs};
use layer_ui_kit::{CAPY_METRICS, CapyMetrics, metric_style_tag};

use crate::SliderId;
use crate::header::resolve_header_geometry;
use crate::hit::SceneHits;
use crate::host::DirectGestureBinding;
use crate::panel_ctx::{
    PanelContentContext, resolve_slider_fill_and_text, resolve_slider_position,
};
use crate::property_nodes::ScenePropertyNodes;
use crate::targets::{ScenePartTables, hit_test_scroll};

use histogram::HistogramPanel;
use tool_set::ToolSetPanel;
use toolbar::ToolbarPanel;

pub type AppSliderGroup = SliderGroup<SliderId, NumericControl>;

#[derive(Debug)]
pub enum AppIntent {
    Ui(UiAction),
    Proof(ProofAction),
    Window(WindowCommand),
    SelectDrawingTab(String),
    CloseConfirm(u32, CloseDecision),
    WorkspaceCloseRecovery(bool),
    OpenAppMenu {
        menu: ApplicationMenu,
        anchor: Rect,
        opener: Option<(MountId, Option<NodeId>)>,
    },
    OpenLayerBlendMenu {
        layer_id: u64,
        anchor: Rect,
        opener: Option<(MountId, Option<NodeId>)>,
    },
    CloseActivePopup {
        restore: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelPart {
    Action(UiAction),
    CircleAction(UiAction),
    Slider {
        id: SliderId,
        tx: TransformId,
        track_offset: Rect,
        vertical: bool,
        numeric: NumericControl,
        value: f32,
    },
    ScrollArea {
        key: ScrollAreaKey,
        tx: TransformId,
        max_scroll_y: f32,
    },
    Scrollbar {
        key: ScrollAreaKey,
        track: Rect,
        content_height: f32,
        max_scroll_y: f32,
        tx: TransformId,
    },
    ToolbarTile {
        tile_id: u32,
        control: ToolbarControl,
    },
    LayerBlendButton {
        layer_id: u64,
        container_mount: MountId,
    },
    LayerRow {
        id: u64,
        tx: TransformId,
        row_offset_x: f32,
        row_width: f32,
        can_swipe_left: bool,
        right_swipe: Option<LayerAction>,
    },
    LayerRenameInput {
        id: u64,
    },
    ProofDial {
        size: f32,
    },
    CurvePlot {
        layer_id: u64,
        key: String,
        label: String,
        epoch: u64,
    },
    ColorWheelStage {
        stage_size: f32,
        wheel_offset: [f32; 2],
        wheel_size: f32,
        shape: ColorShape,
        hdr_range: Option<[f32; 2]>,
        hdr_sensitive: bool,
    },
    NavigatorOverview,
    TileGrip {
        group: u32,
        panel: Panel,
        tx: TransformId,
    },
}

impl PanelPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::Action(action) => hash_key((1u8, format!("{action:?}"))),
            Self::CircleAction(action) => hash_key((2u8, format!("{action:?}"))),
            Self::Slider { id, .. } => hash_key((3u8, id)),
            Self::ScrollArea { key, .. } => hash_key((4u8, key)),
            Self::Scrollbar { key, .. } => hash_key((5u8, key)),
            Self::ToolbarTile { tile_id, .. } => hash_key((6u8, tile_id)),
            Self::LayerBlendButton { .. } => hash_key(7u8),
            Self::LayerRow { id, .. } => hash_key((8u8, id)),
            Self::LayerRenameInput { id } => hash_key((9u8, id)),
            Self::ProofDial { .. } => hash_key(10u8),
            Self::CurvePlot { layer_id, key, .. } => hash_key((11u8, layer_id, key)),
            Self::ColorWheelStage { .. } => hash_key(12u8),
            Self::NavigatorOverview => hash_key(13u8),
            Self::TileGrip { group, panel, .. } => hash_key((14u8, group, panel)),
        }
    }
}

pub enum PanelHostEvent {
    SetThumbnail { layer_id: u64, mask: bool, revision: u64, texture_id: u64 },
    SetProofTextureReady(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PanelDeps(u32);

impl PanelDeps {
    pub const NONE: Self = Self(0);
    pub const DOCUMENT_LAYERS: Self = Self(1 << 0);
    pub const DOCUMENT_PROPERTIES: Self = Self(1 << 1);
    pub const DOCUMENT_ADJUSTMENTS: Self = Self(1 << 2);
    pub const DOCUMENT_FILTERS: Self = Self(1 << 3);
    pub const DOCUMENT_TABS: Self = Self(1 << 4);
    pub const BRUSH_STATE: Self = Self(1 << 5);
    pub const BRUSH_COLORS: Self = Self(1 << 6);
    pub const BRUSH_LIBRARY: Self = Self(1 << 7);
    pub const BRUSH_TOOL_SETTINGS: Self = Self(1 << 8);
    pub const BRUSH_TOOL_SET: Self = Self(1 << 9);
    pub const BRUSH_TOOL_OPTIONS: Self = Self(1 << 10);
    pub const COMMANDS: Self = Self(1 << 11);
    pub const CAMERA: Self = Self(1 << 12);
    pub const HISTOGRAMS: Self = Self(1 << 13);
    pub const STATS: Self = Self(1 << 14);
    pub const PROOF: Self = Self(1 << 15);
    pub const HDR: Self = Self(1 << 16);
    pub const COUNT: usize = 17;

    pub const fn union(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub const fn intersects(self, other: Self) -> bool { (self.0 & other.0) != 0 }
    pub const fn bits(self) -> u32 { self.0 }
}

pub struct PanelMeasureContext<'a> {
    pub snapshot: &'a UiSnapshot,
    pub metrics: &'a CapyMetrics,
    pub width: f32,
    pub inner_width: f32,
    pub doc_size: [u32; 2],
}

pub struct PanelEventCtx<'a> {
    pub snapshot: Option<&'a UiSnapshot>,
    pub hits: &'a SceneHits,
    pub parts: &'a ScenePartTables,
    pub scroll_offsets: &'a [ScrollHitOffset],
    pub property_nodes: &'a ScenePropertyNodes,
    pub scale: f32,
    pub next_action_seq: &'a mut u64,
}

impl PanelEventCtx<'_> {
    pub fn alloc_action_seq(&mut self) -> u64 {
        let seq = *self.next_action_seq;
        *self.next_action_seq += 1;
        seq
    }
}

pub enum PanelEvent<'a, 'b> {
    Pointer {
        event: &'a PointerEvent,
        part: Option<&'a PanelPart>,
        hit_rect: Rect,
        ctx: &'a mut PanelEventCtx<'b>,
    },
    Scroll { delta: [f32; 2], part: &'a PanelPart },
    Key(&'a KeyPress),
    Ime(&'a ImeEvent),
    FocusLost,
    Cancel,
    Reconcile { snapshot: &'a UiSnapshot, scale: f32 },
    Host(PanelHostEvent),
}

pub trait PanelModule: Send {
    fn panel(&self) -> Panel;
    fn deps(&self) -> PanelDeps;
    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>);
    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect);
    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent>;
}

pub fn dispatch_standard_panel_event(
    scroll: Option<&mut ScrollView<AppIntent>>,
    sliders: Option<&mut AppSliderGroup>,
    event: PanelEvent<'_, '_>,
) -> Update<AppIntent> {
    match event {
        PanelEvent::Pointer { event, part, hit_rect, ctx } => {
            if let Some(sg) = sliders
                && let Some(upd) = handle_slider_group_pointer(sg, event, part, hit_rect, ctx)
            {
                return upd;
            }
            if let Some(sv) = scroll {
                if let Some(upd) = handle_scrollbar_pointer(sv, event, part) {
                    return upd;
                }
                handle_scroll_view_pointer(sv, event, part, ctx)
            } else {
                handle_action_button_pointer(event, part)
            }
        }
        PanelEvent::Scroll { delta, part } => match (scroll, part) {
            (Some(sv), PanelPart::ScrollArea { tx, max_scroll_y, .. }) => {
                sv.handle_wheel(delta[1], *max_scroll_y, Some(*tx))
            }
            _ => Update::ignored(),
        },
        PanelEvent::Cancel => {
            let mut upd = sliders.map_or_else(Update::ignored, cancel_slider_group);
            if let Some(sv) = scroll {
                upd.merge(sv.cancel_drag());
            }
            upd
        }
        PanelEvent::Reconcile { snapshot, .. } => {
            if let Some(sg) = sliders {
                let _ = sg.reconcile(snapshot.acked_action_seq);
            }
            Update::ignored()
        }
        PanelEvent::Key(_) | PanelEvent::Ime(_) | PanelEvent::FocusLost | PanelEvent::Host(_) => {
            Update::ignored()
        }
    }
}

pub fn handle_scrollbar_pointer(
    scroll: &mut ScrollView<AppIntent>,
    event: &PointerEvent,
    part: Option<&PanelPart>,
) -> Option<Update<AppIntent>> {
    match part {
        Some(PanelPart::Scrollbar { track, content_height, tx, .. }) => {
            scroll.handle_scrollbar_pointer(event, *track, *content_height, Some(*tx))
        }
        _ => scroll.handle_scrollbar_pointer(event, Rect::ZERO, 0.0, None),
    }
}

macro_rules! panel_init {
    ($ty:ty) => { <$ty>::new() };
    ($ty:ty, $init:expr) => { $init };
}

macro_rules! panel_default_impl {
    ($ty:ty) => {
        impl Default for $ty {
            fn default() -> Self { Self::new() }
        }
    };
    ($ty:ty, $init:expr) => {};
}

macro_rules! define_panel_registry {
    (
        builtins: [ $( ($variant:ident, $field:ident : $ty:ty $(= $init:expr)?) ),* $(,)? ],
        scrolls: [ $( $s_variant:ident => $s_field:ident ),* $(,)? ],
        sliders: [ $( $g_variant:ident => $g_field:ident ),* $(,)? ],
    ) => {
        $( panel_default_impl!($ty $(, $init)?); )*

        const BUILTIN_PANEL_ORDER: [Panel; 19] = [ $( Panel::$variant ),* ];

        pub struct PanelRegistry {
            $( pub(crate) $field: $ty, )*
            custom_toolbars: HashMap<u32, ToolbarPanel>,
        }

        impl Default for PanelRegistry {
            fn default() -> Self { Self::new() }
        }

        impl PanelRegistry {
            pub fn new() -> Self {
                Self {
                    $( $field: panel_init!($ty $(, $init)?), )*
                    custom_toolbars: HashMap::new(),
                }
            }

            pub fn registered_panels(&self) -> &[Panel] { &BUILTIN_PANEL_ORDER }

            pub fn ensure_panel(&mut self, panel: Panel) {
                if let Panel::CustomToolbar(id) = panel {
                    self.custom_toolbars.entry(id).or_insert_with(|| ToolbarPanel::new(panel));
                }
            }

            pub fn get(&self, panel: Panel) -> Option<&dyn PanelModule> {
                match panel {
                    $( Panel::$variant => Some(&self.$field), )*
                    Panel::CustomToolbar(id) => {
                        self.custom_toolbars.get(&id).map(|p| p as &dyn PanelModule)
                    }
                }
            }

            pub fn get_mut(&mut self, panel: Panel) -> &mut dyn PanelModule {
                self.ensure_panel(panel);
                match panel {
                    $( Panel::$variant => &mut self.$field, )*
                    Panel::CustomToolbar(id) => self.custom_toolbars.get_mut(&id).unwrap(),
                }
            }

            fn scroll_view_of(&self, panel: Panel) -> Option<&ScrollView<AppIntent>> {
                match panel { $( Panel::$s_variant => Some(&self.$s_field.scroll), )* _ => None }
            }

            fn slider_group_of(&self, panel: Panel) -> Option<&AppSliderGroup> {
                match panel {
                    $( Panel::$g_variant => Some(&self.$g_field.sliders), )*
                    Panel::CustomToolbar(id) => self.custom_toolbars.get(&id).map(|p| &p.sliders),
                    _ => None,
                }
            }

            fn all_scroll_views(&self) -> [&ScrollView<AppIntent>; 12] {
                [ $( &self.$s_field.scroll ),* ]
            }

            fn all_scroll_views_mut(&mut self) -> [&mut ScrollView<AppIntent>; 12] {
                [ $( &mut self.$s_field.scroll ),* ]
            }

            fn all_slider_groups(&self) -> impl Iterator<Item = &AppSliderGroup> {
                [ $( &self.$g_field.sliders ),* ]
                    .into_iter()
                    .chain(self.custom_toolbars.values().map(|p| &p.sliders))
            }

            fn all_slider_groups_mut(&mut self) -> impl Iterator<Item = &mut AppSliderGroup> {
                [ $( &mut self.$g_field.sliders ),* ]
                    .into_iter()
                    .chain(self.custom_toolbars.values_mut().map(|p| &mut p.sliders))
            }
        }
    };
}

define_panel_registry! {
    builtins: [
        (Layers, layers: layers::LayersPanel),
        (Brushes, brushes: brushes::BrushesPanel),
        (Tools, tools: ToolSetPanel = ToolSetPanel::new(Panel::Tools)),
        (BrushSets, brush_sets: ToolSetPanel = ToolSetPanel::new(Panel::BrushSets)),
        (SculptSets, sculpt_sets: ToolSetPanel = ToolSetPanel::new(Panel::SculptSets)),
        (ToolSettings, tool_settings: tool_settings::ToolSettingsPanel),
        (Sizes, sizes: sizes::SizesPanel),
        (Color, color: color::ColorPanel),
        (Palettes, palettes: palettes::PalettesPanel),
        (Properties, properties: properties::PropertiesPanel),
        (Adjustments, adjustments: adjustments::AdjustmentsPanel),
        (FilterTypes, filter_types: filter_types::FilterTypesPanel),
        (Navigator, navigator: navigator::NavigatorPanel),
        (Histogram, histogram: HistogramPanel = HistogramPanel::new(false)),
        (Waveform, waveform: HistogramPanel = HistogramPanel::new(true)),
        (Stats, stats: stats::StatsPanel),
        (Proof, proof: proof::ProofPanel),
        (Toolbar, toolbar: ToolbarPanel = ToolbarPanel::new(Panel::Toolbar)),
        (Commands, commands: ToolbarPanel = ToolbarPanel::new(Panel::Commands)),
    ],
    scrolls: [
        Layers => layers, Brushes => brushes, Tools => tools, BrushSets => brush_sets,
        SculptSets => sculpt_sets, ToolSettings => tool_settings, Sizes => sizes,
        Palettes => palettes, Properties => properties, Adjustments => adjustments,
        FilterTypes => filter_types, Stats => stats,
    ],
    sliders: [
        Layers => layers, ToolSettings => tool_settings, Sizes => sizes, Properties => properties,
        Proof => proof, Toolbar => toolbar, Commands => commands,
    ],
}

impl PanelRegistry {
    pub fn prepare_paint_ctx(&self, panel: Panel, ctx: &mut PanelContentContext<'_>) {
        ctx.panel_scroll_offset = self.scroll_view_of(panel).map_or(0.0, ScrollView::offset_y);
        if let Some(sg) = self.slider_group_of(panel) {
            ctx.load_sliders(sg.controller());
        } else {
            ctx.slider_overrides.clear();
        }
        if panel == Panel::Proof
            && let Some(sdr) = self.proof.optimistic_sdr()
        {
            ctx.optimistic_sdr = Some(sdr);
        }
    }

    pub fn paint_panel(&self, panel: Panel, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.prepare_paint_ctx(panel, ctx);
        if let Some(module) = self.get(panel) {
            module.paint(ctx, body);
        }
    }

    pub fn paint_group_body<'a>(
        &self,
        layout: &'a DockLayout,
        group: &'a GroupPlacement,
        body: Rect,
        ctx: &mut PanelContentContext<'a>,
    ) {
        ctx.layout = Some(layout);
        ctx.group = Some(group);
        self.paint_panel(group.active, ctx, body);
        ctx.layout = None;
        ctx.group = None;
    }

    pub fn deps(&self, panel: Panel) -> PanelDeps {
        self.get(panel).map_or(toolbar::TOOLBAR_DEPS, PanelModule::deps)
    }

    pub fn state_revision(&self, panel: Panel) -> u64 {
        let extra = match panel {
            Panel::Layers => self.layers.extra_revision(),
            Panel::Proof => self.proof.extra_revision(),
            _ => 0,
        };
        controls_revision(extra, self.slider_group_of(panel), self.scroll_view_of(panel))
    }

    pub fn has_any_active_interaction(&self) -> bool {
        self.layers.has_extra_interaction()
            || self.color.has_extra_interaction()
            || self.properties.has_extra_interaction()
            || self.navigator.has_extra_interaction()
            || self.proof.has_extra_interaction()
            || self.all_slider_groups().any(SliderGroup::has_active)
            || self.all_scroll_views().into_iter().any(ScrollView::has_active_drag)
    }

    fn scroll_view_by_key(&self, key: ScrollAreaKey) -> Option<&ScrollView<AppIntent>> {
        self.all_scroll_views().into_iter().find(|sv| sv.key() == key)
    }

    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.scroll_view_by_key(key).map_or(0.0, ScrollView::offset_y)
    }

    pub fn built_scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.scroll_view_by_key(key).map_or(0.0, ScrollView::built_offset_y)
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.layers
            .active_direct_gesture()
            .or_else(|| self.all_slider_groups().find_map(SliderGroup::direct_gesture))
            .or_else(|| self.all_scroll_views().into_iter().find_map(ScrollView::direct_gesture))
    }

    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32, max_y: Option<f32>) -> bool {
        self.all_scroll_views_mut().into_iter().fold(false, |changed, sv| {
            changed | (sv.key() == key && sv.sync_offset(offset_y, max_y))
        })
    }

    pub fn on_scroll_built(&mut self, key: ScrollAreaKey, binding: ScrollBinding) {
        if key == self.layers.scroll.key() {
            self.layers.on_scroll_built(binding);
            return;
        }
        for sv in self.all_scroll_views_mut() {
            if sv.key() == key {
                sv.on_binding(binding);
            }
        }
    }

    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.all_slider_groups()
            .find_map(|sg| sg.accepts(id).then(|| sg.optimistic_value(id)).flatten())
    }

    pub fn set_slider_value(
        &mut self,
        id: &SliderId,
        value: f32,
        phase: ContactPhase,
        release_seq: Option<u64>,
    ) -> Update<AppIntent> {
        let mut combined = Update::ignored();
        let mut emitted = false;
        for sg in self.all_slider_groups_mut() {
            if sg.accepts(id) {
                let mut upd = sg.set_value(id.clone(), value, release_seq, slider_msg(id, phase, value));
                if emitted {
                    upd.intents.clear();
                } else if !upd.intents.is_empty() {
                    emitted = true;
                }
                combined.merge(upd);
            }
        }
        if !emitted {
            combined.intents.push(slider_msg(id, phase, value));
            combined.consumed = true;
        }
        combined
    }

    pub fn reconcile_all(&mut self, snapshot: &UiSnapshot, scale: f32) -> bool {
        let mut changed = false;
        for panel in BUILTIN_PANEL_ORDER {
            let before = self.state_revision(panel);
            let _ = self.get_mut(panel).event(PanelEvent::Reconcile { snapshot, scale });
            changed |= self.state_revision(panel) != before;
        }
        for (&id, custom) in &mut self.custom_toolbars {
            let before = custom.sliders.revision();
            let _ = custom.event(PanelEvent::Reconcile { snapshot, scale });
            let _ = id;
            changed |= custom.sliders.revision() != before;
        }
        changed
    }

    pub fn optimistic_sdr(&self) -> Option<SdrRendition> { self.proof.optimistic_sdr() }
    pub fn ime_state(&mut self) -> ImeCursorState { self.layers.ime_state() }

    pub fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.layers.inline_rename_editor()
    }

    pub fn has_ime_preedit(&self) -> bool {
        self.layers.has_ime_preedit()
    }

    pub fn send_host_event(&mut self, panel: Panel, event: PanelHostEvent) -> bool {
        let before = self.state_revision(panel);
        let _ = self.get_mut(panel).event(PanelEvent::Host(event));
        self.state_revision(panel) != before
    }
}

pub fn handle_slider_group_pointer(
    sliders: &mut AppSliderGroup,
    event: &PointerEvent,
    part: Option<&PanelPart>,
    hit_rect: Rect,
    ctx: &mut PanelEventCtx<'_>,
) -> Option<Update<AppIntent>> {
    let slider_hit = match part {
        Some(PanelPart::Slider { id, tx, track_offset, vertical, numeric, value }) => {
            Some(SliderHit {
                id,
                transform_id: *tx,
                track: track_offset.translate(hit_rect.x, hit_rect.y),
                vertical: *vertical,
                value: *value,
                meta: numeric,
            })
        }
        _ => None,
    };
    sliders.handle_pointer(
        event,
        slider_hit,
        || ctx.alloc_action_seq(),
        |numeric, current, frac| {
            let next_val = resolve_slider_position(numeric, current, frac);
            (next_val, resolve_slider_fill_and_text(numeric, next_val).0)
        },
        |id, phase, val| slider_msg(id, pointer_to_contact(phase), val),
    )
}

pub fn cancel_slider_group(sliders: &mut AppSliderGroup) -> Update<AppIntent> {
    sliders.cancel(|id, val| slider_msg(id, ContactPhase::Cancel, val))
}

fn pointer_to_contact(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down,
        PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up,
        PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
    }
}

pub fn slider_msg(id: &SliderId, phase: ContactPhase, value: f32) -> AppIntent {
    match id {
        SliderId::ToolbarSize(_) => AppIntent::Ui(UiAction::SetToolSetting { id: "size".into(), value }),
        SliderId::ToolbarStrength(_) => AppIntent::Ui(UiAction::SetBrushStrength { value }),
        SliderId::ToolSetting(setting_id) => AppIntent::Ui(UiAction::ToolSettingContact {
            id: (*setting_id).into(),
            phase,
            value: Some(value),
        }),
        SliderId::LayerOpacity(layer) => AppIntent::Ui(UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::LayerOpacity { layer: *layer, opacity: value }),
            },
        }),
        SliderId::LayerProperty { layer, key } => AppIntent::Ui(UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Number {
                    layer: *layer,
                    key: key.clone(),
                    operation: NumericOperation::Value { value: f64::from(value) },
                }),
            },
        }),
        SliderId::ProofNumber(key) => AppIntent::Proof(ProofAction::Number {
            key: (*key).into(),
            value: f64::from(value),
            phase: Some(phase),
        }),
    }
}

pub fn handle_action_button_pointer(
    event: &PointerEvent,
    part: Option<&PanelPart>,
) -> Update<AppIntent> {
    match (event.phase, part) {
        (
            PointerPhase::Down,
            Some(PanelPart::Action(action) | PanelPart::CircleAction(action)),
        ) => Update::intent(AppIntent::Ui(action.clone())),
        _ => Update::ignored(),
    }
}

pub fn handle_scroll_view_pointer(
    scroll: &mut ScrollView<AppIntent>,
    event: &PointerEvent,
    part: Option<&PanelPart>,
    ctx: &PanelEventCtx<'_>,
) -> Update<AppIntent> {
    let (area, tap_msg) = match (event.phase, part) {
        (PointerPhase::Down, Some(PanelPart::ScrollArea { key, tx, max_scroll_y })) => (
            ctx.property_nodes.scroll(*key).map(|b| (b.scroll_id, *tx, *max_scroll_y)),
            None,
        ),
        (
            PointerPhase::Down,
            Some(PanelPart::Action(action) | PanelPart::CircleAction(action)),
        ) => (
            hit_test_scroll(ctx.hits, ctx.parts, event.pos)
                .filter(|(_, key, ..)| *key == scroll.key())
                .map(|(_, _, sid, tx, max_y, _)| (sid, tx, max_y)),
            Some(AppIntent::Ui(action.clone())),
        ),
        _ => (None, None),
    };
    scroll.handle_pointer(event, area, tap_msg)
}

pub fn registered_content_panels() -> Vec<Panel> {
    BUILTIN_PANEL_ORDER
        .iter()
        .copied()
        .filter(|p| !matches!(p, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)))
        .collect()
}

pub fn measure_header_action(snapshot: &UiSnapshot, viewport_width: f32) -> UiAction {
    let geometry = resolve_header_geometry(snapshot, viewport_width);
    let height = geometry.size.height();
    let mut items = geometry.items.clone();
    for (zone, ids) in geometry.hidden.iter().enumerate() {
        if let Some(bounds) = geometry.overflow[zone] {
            items.extend(ids.iter().map(|id| HeaderItemBounds { id: *id, bounds }));
        }
    }
    let header = &snapshot.layout.workspace.layout.header;
    items.retain(|m| header.entry(m.id).is_ok());
    UiAction::MeasureHeader { height, items }
}

const POLICY_MAX_METRIC_SCALE: f32 = 8.0;

pub fn measure_panel_batch(
    snapshot: &UiSnapshot,
    viewport: [f32; 2],
    scale: f32,
    dark: bool,
    generation: u64,
) -> PanelMeasurementBatch {
    let metrics = &CAPY_METRICS;
    let registry = PanelRegistry::new();
    let context = PanelMetricContext {
        generation: generation.max(1),
        scale: scale.clamp(0.5, POLICY_MAX_METRIC_SCALE),
        layout_grid: 1.0,
        text_scale: 1.0,
        style: metric_style_tag(snapshot.settings.platform, scale, dark),
    };
    let empty_batch = PanelMeasurementBatch { context: context.clone(), reports: Vec::new() };
    let requests = snapshot
        .layout_input
        .with_panel_measurements(empty_batch)
        .map(|input| input.resolve(viewport).measurement_requests)
        .unwrap_or_default();
    let pad = metrics.spacing.panel_inset;
    let doc_size = snapshot
        .document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| snapshot.document.tabs.first())
        .map_or([2048, 1536], |t| [t.width, t.height]);
    let tab_ts = TextStyle::new(metrics.typography.header.size).with_weight(metrics.typography.header.weight);
    let reports = requests
        .into_iter()
        .map(|request| {
            let width = request.width.max(panel::DEFAULT_MEASURE_WIDTH);
            let measure_ctx = PanelMeasureContext {
                snapshot,
                metrics,
                width,
                inner_width: (width - pad * 2.0).max(panel::DEFAULT_MEASURE_INNER_MIN),
                doc_size,
            };
            let (content_height, scroll) = registry
                .get(request.identity.panel)
                .map_or((panel::DEFAULT_MEASURE_HEIGHT, None), |v| v.measure(&measure_ctx));
            let title = request.identity.panel.localized_label(&snapshot.settings.localization);
            let measured_w = with_shared_measurer(|c| {
                c.measure(TextMeasureRequest::new(title.as_ref(), tab_ts)).width
            });
            let tab_w = (measured_w + tabs::MEASURE_PAD_WIDTH).max(tabs::MEASURE_MIN_WIDTH);
            PanelMeasurementReport {
                request,
                context: context.clone(),
                tab_widths: Some([tab_w, metrics.tab_icon_only_width]),
                body: Some(PanelBodyMeasurement { actual_width: width, content_height, scroll }),
            }
        })
        .collect();
    PanelMeasurementBatch { context, reports }
}

pub(crate) fn rgb_hex(c: RgbColor) -> String {
    ctk_scene::Color(srgb_from_rgb_color(c)).to_hex_rgb()
}

pub(crate) fn srgb_from_rgb_color(c: RgbColor) -> [f32; 4] {
    let enc = c.encoded_in(RgbSpace::Srgb).unwrap_or(c.rgba);
    [enc[0].clamp(0.0, 1.0), enc[1].clamp(0.0, 1.0), enc[2].clamp(0.0, 1.0), 1.0]
}

pub(crate) fn linear_srgb_from_rgb_color(c: RgbColor) -> [f32; 4] {
    c.linear_in(RgbSpace::Srgb).unwrap_or(c.rgba)
}
