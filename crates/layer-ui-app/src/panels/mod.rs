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

use layer_core::color::hdr::SdrRendition;
use layer_core::color::{RgbColor, RgbSpace};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CloseDecision, ContactPhase, DockLayout, EffectAction, GroupPlacement,
    HeaderItemBounds, NumericControl, NumericOperation, Panel, PanelBodyMeasurement,
    PanelMeasurementBatch, PanelMeasurementReport, PanelMetricContext, PanelScrollMeasurement,
    UiAction, UiSnapshot,
};
use ctk_scene::Rect;
use ctk::{
    EventResponse, ImeCursorState, ImeEvent, InlineTextEditor, KeyPress, PointerEvent,
    PointerPhase, ScrollBinding, ScrollHitOffset, ScrollAreaKey, ScrollView, SliderGroup, SliderHit,
    WindowCommand,
};
use crate::SliderId;

use crate::header::resolve_header_geometry;
use crate::hit::{HitTarget, SceneHits};
use crate::host::DirectGestureBinding;
use crate::panel_ctx::{
    PanelContentContext, resolve_slider_fill_and_text, resolve_slider_position,
};
use crate::property_nodes::ScenePropertyNodes;
use crate::theme::{CAPY_TOKENS, CapyTokens, metric_style_tag};

pub type AppSliderGroup = SliderGroup<SliderId, NumericControl>;

#[derive(Clone, Debug)]
pub enum AppMsg {
    Ui(UiAction),
    Proof(ProofAction),
    Window(WindowCommand),
    SelectDrawingTab(String),
    CloseConfirm(u32, CloseDecision),
    WorkspaceCloseRecovery(bool),
    OpenMenu(ApplicationMenu, Rect),
}

pub enum PanelHostEvent<'a> {
    SetThumbnail {
        layer_id: u64,
        mask: bool,
        revision: u64,
        texture_id: u64,
    },
    SetProofTextureReady(bool),
    SetInlineRenameText(&'a str),
    SetInlineRenameRect {
        rect: Rect,
        scale: f32,
    },
    CommitInlineRename,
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

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn bits(self) -> u32 {
        self.0
    }
}

pub struct PanelMeasureContext<'a> {
    pub snapshot: &'a UiSnapshot,
    pub theme: &'a CapyTokens,
    pub width: f32,
    pub inner_width: f32,
    pub doc_size: [u32; 2],
}

pub struct PanelEventCtx<'a> {
    pub snapshot: Option<&'a UiSnapshot>,
    pub hits: &'a SceneHits,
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

pub trait PanelView: Send {
    fn panel(&self) -> Panel;
    fn deps(&self) -> PanelDeps;
    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>);
    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect);

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        None
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        None
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        None
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        None
    }

    fn extra_state_revision(&self) -> u64 {
        0
    }

    fn has_extra_interaction(&self) -> bool {
        false
    }

    fn state_revision(&self) -> u64 {
        self.extra_state_revision()
            .wrapping_add(self.slider_group().map_or(0, SliderGroup::revision).wrapping_mul(31))
            .wrapping_add(self.scroll_view().map_or(0, ScrollView::revision).wrapping_mul(131))
    }

    fn has_active_interaction(&self) -> bool {
        self.has_extra_interaction()
            || self.slider_group().is_some_and(SliderGroup::has_active)
            || self.scroll_view().is_some_and(ScrollView::has_active_drag)
    }

    fn on_scroll_built(&mut self, binding: ScrollBinding) {
        if let Some(sv) = self.scroll_view_mut() {
            sv.on_binding(binding);
        }
    }

    fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(binding) = self.slider_group().and_then(slider_direct_gesture) {
            return Some(binding);
        }
        self.scroll_view().and_then(scroll_direct_gesture)
    }

    fn paint_group_body(
        &self,
        _layout: &DockLayout,
        _group: &GroupPlacement,
        body: Rect,
        ctx: &mut PanelContentContext<'_>,
    ) {
        self.paint(ctx, body);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        if let Some(sg) = self.slider_group_mut() {
            if let Some(resp) = handle_slider_group_pointer(sg, event, hit, ctx) {
                return resp;
            }
        }
        if let Some(sv) = self.scroll_view_mut() {
            handle_scroll_view_pointer(sv, event, hit, ctx)
        } else {
            handle_action_button_pointer(event, hit)
        }
    }

    fn handle_scroll(
        &mut self,
        delta: [f32; 2],
        hit: &HitTarget,
        _ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        let Some(sv) = self.scroll_view_mut() else {
            return EventResponse::default();
        };
        if let HitTarget::ScrollArea {
            transform_id,
            max_scroll_y,
            ..
        } = hit
        {
            sv.handle_wheel(delta[1], *max_scroll_y, Some(*transform_id))
        } else {
            EventResponse::default()
        }
    }

    fn handle_key(
        &mut self,
        _key: &KeyPress,
        _ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        EventResponse::default()
    }

    fn handle_ime(
        &mut self,
        _ime: &ImeEvent,
        _ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        EventResponse::default()
    }

    fn cancel_interaction(&mut self, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        let mut resp = self
            .slider_group_mut()
            .map_or_else(EventResponse::default, cancel_slider_group);
        if let Some(sv) = self.scroll_view_mut() {
            resp.merge(sv.cancel_drag());
        }
        resp
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, _scale: f32) -> bool {
        self.slider_group_mut()
            .is_some_and(|sg| sg.reconcile(snapshot.acked_action_seq))
    }

    fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        None
    }

    fn ime_state(&mut self) -> ImeCursorState {
        ImeCursorState::default()
    }

    fn optimistic_sdr(&self) -> Option<SdrRendition> {
        None
    }

    fn handle_host_event(&mut self, _event: PanelHostEvent<'_>) -> EventResponse<AppMsg> {
        EventResponse::default()
    }
}

pub struct PanelRegistry {
    panels: HashMap<Panel, Box<dyn PanelView>>,
    order: Vec<Panel>,
}

impl Default for PanelRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PanelRegistry {
    pub fn new() -> Self {
        let mut reg = Self {
            panels: HashMap::new(),
            order: Vec::new(),
        };
        reg.register(layers::LayersPanel::new());
        reg.register(brushes::BrushesPanel::new());
        reg.register(tool_set::ToolSetPanel::new(Panel::Tools));
        reg.register(tool_set::ToolSetPanel::new(Panel::BrushSets));
        reg.register(tool_set::ToolSetPanel::new(Panel::SculptSets));
        reg.register(tool_settings::ToolSettingsPanel::new());
        reg.register(sizes::SizesPanel::new());
        reg.register(color::ColorPanel::new());
        reg.register(palettes::PalettesPanel::new());
        reg.register(properties::PropertiesPanel::new());
        reg.register(adjustments::AdjustmentsPanel::new());
        reg.register(filter_types::FilterTypesPanel::new());
        reg.register(navigator::NavigatorPanel::new());
        reg.register(histogram::HistogramPanel::new(false));
        reg.register(histogram::HistogramPanel::new(true));
        reg.register(stats::StatsPanel::new());
        reg.register(proof::ProofPanel::new());
        reg.register(toolbar::ToolbarPanel::new(Panel::Toolbar));
        reg.register(toolbar::ToolbarPanel::new(Panel::Commands));
        reg
    }

    fn register<P: PanelView + 'static>(&mut self, panel: P) {
        let id = panel.panel();
        self.order.push(id);
        self.panels.insert(id, Box::new(panel));
    }

    pub fn registered_panels(&self) -> &[Panel] {
        &self.order
    }

    pub fn get(&self, panel: Panel) -> Option<&dyn PanelView> {
        self.panels.get(&panel).map(Box::as_ref)
    }

    pub fn ensure_panel(&mut self, panel: Panel) {
        if !self.panels.contains_key(&panel) {
            self.panels
                .insert(panel, Box::new(toolbar::ToolbarPanel::new(panel)));
        }
    }

    pub fn get_mut(&mut self, panel: Panel) -> &mut dyn PanelView {
        self.ensure_panel(panel);
        self.panels.get_mut(&panel).unwrap().as_mut()
    }

    pub fn prepare_paint_ctx(&self, panel: Panel, ctx: &mut PanelContentContext<'_>) {
        if let Some(view) = self.get(panel) {
            ctx.panel_scroll_offset = view.scroll_view().map_or(0.0, ScrollView::offset_y);
            if let Some(sg) = view.slider_group() {
                ctx.load_sliders(sg.controller());
            } else {
                ctx.slider_overrides.clear();
            }
            if let Some(sdr) = view.optimistic_sdr() {
                ctx.optimistic_sdr = Some(sdr);
            }
        } else {
            ctx.panel_scroll_offset = 0.0;
            ctx.slider_overrides.clear();
        }
    }

    pub fn paint_panel(
        &self,
        panel: Panel,
        ctx: &mut PanelContentContext<'_>,
        body: Rect,
    ) {
        self.prepare_paint_ctx(panel, ctx);
        if let Some(view) = self.get(panel) {
            view.paint(ctx, body);
        }
    }

    pub fn paint_group_body(
        &self,
        layout: &DockLayout,
        group: &GroupPlacement,
        body: Rect,
        ctx: &mut PanelContentContext<'_>,
    ) {
        self.prepare_paint_ctx(group.active, ctx);
        if let Some(view) = self.get(group.active) {
            view.paint_group_body(layout, group, body, ctx);
        }
    }

    pub fn deps(&self, panel: Panel) -> PanelDeps {
        self.get(panel)
            .map_or(toolbar::TOOLBAR_DEPS, PanelView::deps)
    }

    pub fn state_revision(&self, panel: Panel) -> u64 {
        self.get(panel).map_or(0, PanelView::state_revision)
    }

    pub fn has_any_active_interaction(&self) -> bool {
        self.panels
            .values()
            .any(|p| p.has_active_interaction())
    }

    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.panels
            .values()
            .find_map(|p| p.scroll_view().filter(|sv| sv.key() == key))
            .map_or(0.0, ScrollView::offset_y)
    }

    pub fn built_scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.panels
            .values()
            .find_map(|p| p.scroll_view().filter(|sv| sv.key() == key))
            .map_or(0.0, ScrollView::built_offset_y)
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.panels
            .values()
            .find_map(|p| p.active_direct_gesture())
    }

    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32, max_y: Option<f32>) -> bool {
        let mut changed = false;
        for panel in self.panels.values_mut() {
            if let Some(sv) = panel.scroll_view_mut().filter(|sv| sv.key() == key) {
                changed |= sv.sync_offset(offset_y, max_y);
            }
        }
        changed
    }

    pub fn on_scroll_built(&mut self, key: ScrollAreaKey, binding: ScrollBinding) {
        for panel in self.panels.values_mut() {
            if panel.scroll_view().is_some_and(|sv| sv.key() == key) {
                panel.on_scroll_built(binding);
            }
        }
    }

    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.panels.values().find_map(|p| {
            p.slider_group()
                .filter(|sg| sg.accepts(id))
                .and_then(|sg| sg.optimistic_value(id))
        })
    }

    pub fn set_slider_value(
        &mut self,
        id: &SliderId,
        value: f32,
        phase: ContactPhase,
        release_seq: Option<u64>,
    ) -> EventResponse<AppMsg> {
        let mut combined = EventResponse::default();
        let mut emitted_msg = false;
        for panel in self.panels.values_mut() {
            if let Some(sg) = panel.slider_group_mut().filter(|sg| sg.accepts(id)) {
                let mut resp = sg.set_value(id.clone(), value, release_seq, slider_msg(id, phase, value));
                if emitted_msg {
                    resp.messages.clear();
                } else if !resp.messages.is_empty() {
                    emitted_msg = true;
                }
                combined.merge(resp);
            }
        }
        if !emitted_msg {
            combined.messages.push(slider_msg(id, phase, value));
        }
        combined
    }

    pub fn reconcile_all(&mut self, snapshot: &UiSnapshot, scale: f32) -> bool {
        let mut changed = false;
        for panel in self.panels.values_mut() {
            changed |= panel.reconcile(snapshot, scale);
        }
        changed
    }

    pub fn optimistic_sdr(&self) -> Option<SdrRendition> {
        self.get(Panel::Proof).and_then(PanelView::optimistic_sdr)
    }

    pub fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.get(Panel::Layers)
            .and_then(PanelView::inline_rename_editor)
    }

    pub fn ime_state(&mut self) -> ImeCursorState {
        self.get_mut(Panel::Layers).ime_state()
    }

    pub fn send_host_event(
        &mut self,
        panel: Panel,
        event: PanelHostEvent<'_>,
    ) -> EventResponse<AppMsg> {
        self.get_mut(panel).handle_host_event(event)
    }
}

pub fn slider_direct_gesture(sliders: &AppSliderGroup) -> Option<DirectGestureBinding> {
    sliders
        .controller()
        .active_drag_info()
        .map(|(transform_id, track, vertical)| DirectGestureBinding::SliderThumb {
            transform_id,
            track,
            vertical,
        })
}

pub fn scroll_direct_gesture(scroll: &ScrollView<AppMsg>) -> Option<DirectGestureBinding> {
    let (key, transform_id, origin_y, start_offset_y, max_scroll_y, slop_cleared) =
        scroll.active_drag_info()?;
    Some(DirectGestureBinding::Scroll {
        key,
        transform_id,
        origin_y,
        start_offset_y,
        max_scroll_y,
        slop_cleared,
    })
}

pub fn handle_slider_group_pointer(
    sliders: &mut AppSliderGroup,
    event: &PointerEvent,
    hit: Option<&HitTarget>,
    ctx: &mut PanelEventCtx<'_>,
) -> Option<EventResponse<AppMsg>> {
    let slider_hit = match hit {
        Some(HitTarget::Slider {
            id,
            transform_id,
            track,
            vertical,
            numeric,
            value,
            ..
        }) => Some(SliderHit {
            id,
            transform_id: *transform_id,
            track: *track,
            vertical: *vertical,
            value: *value,
            meta: numeric,
        }),
        _ => None,
    };
    sliders.handle_pointer(
        event,
        slider_hit,
        || ctx.alloc_action_seq(),
        |numeric, current, frac| {
            let next_val = resolve_slider_position(numeric, current, frac);
            let (fill, _) = resolve_slider_fill_and_text(numeric, next_val);
            (next_val, fill)
        },
        |id, phase, val| slider_msg(id, pointer_to_contact(phase), val),
    )
}

pub fn cancel_slider_group(sliders: &mut AppSliderGroup) -> EventResponse<AppMsg> {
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

pub fn slider_msg(id: &SliderId, phase: ContactPhase, value: f32) -> AppMsg {
    match id {
        SliderId::ToolbarSize(_) => AppMsg::Ui(UiAction::SetToolSetting {
            id: "size".into(),
            value,
        }),
        SliderId::ToolbarStrength(_) => AppMsg::Ui(UiAction::SetBrushStrength { value }),
        SliderId::ToolSetting(setting_id) => AppMsg::Ui(UiAction::ToolSettingContact {
            id: (*setting_id).into(),
            phase,
            value: Some(value),
        }),
        SliderId::LayerOpacity(layer) => AppMsg::Ui(UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::LayerOpacity {
                    layer: *layer,
                    opacity: value,
                }),
            },
        }),
        SliderId::LayerProperty { layer, key } => AppMsg::Ui(UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Number {
                    layer: *layer,
                    key: key.clone(),
                    operation: NumericOperation::Value {
                        value: f64::from(value),
                    },
                }),
            },
        }),
        SliderId::ProofNumber(key) => AppMsg::Proof(ProofAction::Number {
            key: (*key).into(),
            value: f64::from(value),
            phase: Some(phase),
        }),
    }
}

pub fn handle_action_button_pointer(
    event: &PointerEvent,
    hit: Option<&HitTarget>,
) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down {
        return EventResponse::default();
    }
    match hit {
        Some(HitTarget::ActionButton { action } | HitTarget::CircleActionButton { action }) => {
            EventResponse::action(AppMsg::Ui(action.clone()))
        }
        _ => EventResponse::default(),
    }
}

pub fn handle_scroll_view_pointer(
    scroll: &mut ScrollView<AppMsg>,
    event: &PointerEvent,
    hit: Option<&HitTarget>,
    ctx: &PanelEventCtx<'_>,
) -> EventResponse<AppMsg> {
    let (area, tap_msg) = if event.phase == PointerPhase::Down {
        match hit {
            Some(HitTarget::ScrollArea {
                scroll_id,
                transform_id,
                max_scroll_y,
                ..
            }) => (Some((*scroll_id, *transform_id, *max_scroll_y)), None),
            Some(HitTarget::ActionButton { action } | HitTarget::CircleActionButton { action }) => {
                let area = ctx
                    .hits
                    .hit_test_scroll(event.pos)
                    .filter(|(_, key, ..)| *key == scroll.key())
                    .map(|(_, _, sid, tx, max_y, _)| (sid, tx, max_y));
                (area, Some(AppMsg::Ui(action.clone())))
            }
            _ => (None, None),
        }
    } else {
        (None, None)
    };
    scroll.handle_pointer(event, area, tap_msg)
}

pub fn registered_content_panels() -> Vec<Panel> {
    let reg = PanelRegistry::new();
    reg.registered_panels()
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

pub fn measure_panel_batch(
    snapshot: &UiSnapshot,
    viewport: [f32; 2],
    scale: f32,
    dark: bool,
    generation: u64,
) -> PanelMeasurementBatch {
    let theme = &CAPY_TOKENS;
    let registry = PanelRegistry::new();
    let context = PanelMetricContext {
        generation: generation.max(1),
        scale: scale.clamp(0.5, 8.0),
        layout_grid: 1.0,
        text_scale: 1.0,
        style: metric_style_tag(snapshot.settings.platform, scale, dark),
    };
    let empty = PanelMeasurementBatch {
        context: context.clone(),
        reports: Vec::new(),
    };
    let requests = snapshot
        .layout_input
        .with_panel_measurements(empty)
        .map(|input| input.resolve(viewport).measurement_requests)
        .unwrap_or_default();

    let pad = theme.spacing.panel_inset;
    let doc_size = snapshot
        .document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| snapshot.document.tabs.first())
        .map(|t| [t.width, t.height])
        .unwrap_or([2048, 1536]);

    let reports = requests
        .into_iter()
        .map(|request| {
            let width = request.width.max(100.0);
            let inner_width = (width - pad * 2.0).max(32.0);
            let measure_ctx = PanelMeasureContext {
                snapshot,
                theme,
                width,
                inner_width,
                doc_size,
            };
            let (content_height, scroll) = registry
                .get(request.identity.panel)
                .map_or((200.0, None), |view| view.measure(&measure_ctx));
            let title = request
                .identity
                .panel
                .localized_label(&snapshot.settings.localization);
            let tab_w = (title.len() as f32 * theme.tab_measure_char_width + 38.0)
                .max(theme.tab_measure_min_width);
            PanelMeasurementReport {
                request,
                context: context.clone(),
                tab_widths: Some([tab_w, theme.tab_icon_only_width]),
                body: Some(PanelBodyMeasurement {
                    actual_width: width,
                    content_height,
                    scroll,
                }),
            }
        })
        .collect();

    PanelMeasurementBatch { context, reports }
}

pub(crate) fn format_hex_rgb(rgb: [f32; 3]) -> String {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

pub(crate) fn rgb_hex(c: RgbColor) -> String {
    let s = srgb_from_rgb_color(c);
    format_hex_rgb([s[0], s[1], s[2]])
}

pub(crate) fn srgb_from_rgb_color(c: RgbColor) -> [f32; 4] {
    let enc = c.encoded_in(RgbSpace::Srgb).unwrap_or(c.rgba);
    [
        enc[0].clamp(0.0, 1.0),
        enc[1].clamp(0.0, 1.0),
        enc[2].clamp(0.0, 1.0),
        1.0,
    ]
}

pub(crate) fn linear_srgb_from_rgb_color(c: RgbColor) -> [f32; 4] {
    c.linear_in(RgbSpace::Srgb)
        .unwrap_or([c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3]])
}
