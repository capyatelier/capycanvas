use accesskit::{Node, NodeId};
use ctk::a11y::{SliderA11ySpec, slider_input_node, slider_node};
use ctk::{
    AxisSlider, CompactSlider, Grid, Interaction, LabeledSlider, LocalHit, MenuButton, MountId,
    PaintCtx, PartTable, ScrollAreaKey, ScrollScope, ScrollSpec, Separator, SliderCatalog,
    SliderController, Span, StableTransformPool, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, ScrollId, ShapeKind, TextAlign, TransformId};
use layer_core::GradientDefinition;
use layer_core::color::hdr::SdrRendition;
use layer_ui::{
    Axis, ContentDrawer, DockLayout, DrawerAnchor, GroupPlacement, MessageId, NumericControl,
    NumericOperation, Panel, ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    ControlIconButton, TextRole, paint_control_button, paint_control_icon_button,
    paint_gradient_bar, paint_text,
};
use layer_ui_kit::metrics::slider;
use layer_ui_kit::{CapyClass, CapyMenuButton, CapySeparator, CapySlider, CapyTheme};

use crate::SliderId;
use crate::a11y::{
    COLUMN_DRAWER_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, slider_input_node_id,
    slider_node_id,
};
use crate::hit::ComponentKey;
use crate::inventory::{ElementKind, PanelInventory};
use crate::panels::PanelPart;
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::property_nodes::PropertyTarget;

const POLICY_VERTICAL_ASPECT_THRESHOLD: f32 = 1.2;
const POLICY_SLIDER_SPAN_EPSILON: f64 = 1e-6;

pub mod scroll_keys {
    use ctk::ScrollAreaKey;
    use layer_ui::Panel;

    pub const LAYERS: ScrollAreaKey = ScrollAreaKey(1);
    pub const BRUSHES: ScrollAreaKey = ScrollAreaKey(2);
    pub const TOOL_SETTINGS: ScrollAreaKey = ScrollAreaKey(3);
    pub const PROPERTIES: ScrollAreaKey = ScrollAreaKey(4);
    pub const ADJUSTMENTS: ScrollAreaKey = ScrollAreaKey(5);
    pub const PALETTES: ScrollAreaKey = ScrollAreaKey(6);
    pub const SIZES: ScrollAreaKey = ScrollAreaKey(7);
    pub const PROOF: ScrollAreaKey = ScrollAreaKey(8);

    pub const fn for_panel(panel: Panel) -> ScrollAreaKey {
        match panel {
            Panel::Layers => LAYERS,
            Panel::Brushes => BRUSHES,
            Panel::ToolSettings => TOOL_SETTINGS,
            Panel::Properties => PROPERTIES,
            Panel::Adjustments => ADJUSTMENTS,
            Panel::Palettes => PALETTES,
            Panel::Sizes => SIZES,
            Panel::Proof => PROOF,
            Panel::Toolbar => ScrollAreaKey(101),
            Panel::Commands => ScrollAreaKey(102),
            Panel::BrushSets => ScrollAreaKey(103),
            Panel::FilterTypes => ScrollAreaKey(104),
            Panel::SculptSets => ScrollAreaKey(105),
            Panel::Tools => ScrollAreaKey(106),
            Panel::Color => ScrollAreaKey(107),
            Panel::Stats => ScrollAreaKey(108),
            Panel::Navigator => ScrollAreaKey(109),
            Panel::Histogram => ScrollAreaKey(110),
            Panel::Waveform => ScrollAreaKey(111),
            Panel::CustomToolbar(id) => ScrollAreaKey(1000 + id as u64),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PanelRenderOutput {
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PanelRenderInput {
    pub optimistic_sdr: Option<SdrRendition>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelA11y {
    pub parent: NodeId,
    pub bounds: Rect,
}

impl PanelA11y {
    pub fn group(group: &GroupPlacement) -> Self {
        let b = group.bounds;
        Self {
            parent: NodeId(PANEL_GROUP_BASE + u64::from(group.id)),
            bounds: Rect::new(b.x, b.y, b.width, b.height),
        }
    }

    pub fn drawer(snapshot: &UiSnapshot, drawer: &ContentDrawer, bounds: Rect) -> Self {
        let tool_drawer =
            snapshot.customization.drawer.as_ref().is_some_and(|d| std::ptr::eq(d, drawer));
        let parent = match drawer.anchor {
            DrawerAnchor::Column { group, .. } if !tool_drawer => {
                NodeId(COLUMN_DRAWER_BASE + u64::from(group))
            }
            _ => TOOL_DRAWER_NODE_ID,
        };
        Self { parent, bounds }
    }
}

pub struct PanelContentContext<'a> {
    pub paint: PaintCtx<'a, LocalHit, ComponentKey>,
    pub parts: &'a mut PartTable<PanelPart>,
    pub panel_mount: MountId,
    pub container_mount: MountId,
    pub panel: Panel,
    pub snapshot: &'a UiSnapshot,
    pub layout: Option<&'a DockLayout>,
    pub group: Option<&'a GroupPlacement>,
    pub theme: &'a CapyTheme,
    pub optimistic_sdr: Option<SdrRendition>,
    pub panel_scroll_offset: f32,
    pub slider_overrides: Vec<(SliderId, f32)>,
    pub allocator: &'a StableTransformPool<PropertyTarget>,
    pub a11y: PanelA11y,
    pub requested_thumbnails: &'a mut Vec<(u64, u64, bool)>,
    pub navigator_overviews: &'a mut Vec<NavigatorOverviewSpec>,
    pub inventory: Option<&'a mut PanelInventory>,
    pub visible_clip: Rect,
    pub show_scrollbars: bool,
}

impl PanelContentContext<'_> {
    pub fn interactive(&self) -> bool { self.paint.interactive }
    pub fn scroll_offset(&self, _key: ScrollAreaKey) -> f32 { self.panel_scroll_offset.max(0.0) }
    pub fn declares_a11y(&self) -> bool { self.paint.declares_a11y() }

    pub fn interaction_for(&mut self, part: &PanelPart, a11y_node: Option<NodeId>) -> Interaction {
        let probe = LocalHit::probe(self.panel_mount, part.part_key());
        self.paint.interaction_for_owned(&ComponentKey::Panel(self.panel), &probe, a11y_node)
    }

    pub fn interaction_for_action(&mut self, action: &UiAction, a11y_node: Option<NodeId>) -> Interaction {
        let probe = LocalHit::probe(self.panel_mount, PanelPart::Action(action.clone()).part_key());
        self.paint.interaction_for_owned(&ComponentKey::Panel(self.panel), &probe, a11y_node)
    }

    pub fn register_part(&mut self, part: PanelPart) -> LocalHit {
        let key = part.part_key();
        self.parts.register_hit(self.panel_mount, key, part)
    }

    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        if let Some(inv) = self.inventory.as_deref_mut() {
            let s = rect.translate(0.0, -self.paint.scroll_y());
            let clip = self.visible_clip;
            if s.width >= 1.0 && s.height >= 1.0
                && s.max_x() > clip.x && s.x < clip.max_x()
                && s.max_y() > clip.y && s.y < clip.max_y()
            {
                inv.record(kind, s, text);
            }
        }
    }

    pub fn load_sliders(&mut self, sliders: &SliderController<SliderId>) {
        self.slider_overrides.clear();
        if sliders.has_optimistic() {
            self.slider_overrides
                .extend(sliders.iter_optimistic().map(|(id, val)| (id.clone(), val)));
        }
    }

    pub fn slider_value(&self, id: &SliderId, base: f32) -> f32 {
        self.slider_overrides
            .iter()
            .find_map(|(sid, val)| (sid == id).then_some(*val))
            .unwrap_or(base)
    }

    pub fn alloc_transform(
        &mut self,
        target: PropertyTarget,
        parent: Option<TransformId>,
        translation: [f32; 2],
        scale: [f32; 2],
    ) -> TransformId {
        self.paint.alloc_transform_with_parent(self.allocator, target, parent, translation, scale)
    }

    pub fn slider_thumb(
        &mut self,
        id: &SliderId,
        track: Rect,
        vertical: bool,
        fill: f32,
    ) -> TransformId {
        let key = PropertyTarget::SliderThumb(self.panel, id.clone());
        self.paint.slider_thumb(self.allocator, key, track, vertical, fill)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_slider(
        &mut self,
        id: SliderId,
        transform_id: TransformId,
        track: Rect,
        vertical: bool,
        hit_rect: Option<Rect>,
        numeric: &NumericControl,
        value: f32,
    ) {
        let Some(rect) = hit_rect.filter(|_| self.paint.interactive) else { return };
        let scroll_y = self.paint.scroll_y();
        let scroll_id = self.paint.active_scroll().map(|s| s.scroll_id);
        let screen_rect = rect.translate(0.0, -scroll_y);
        let screen_track = track.translate(0.0, -scroll_y);
        self.declare_slider(&id, screen_rect, screen_track, numeric, value);
        let track_offset = screen_track.translate(-screen_rect.x, -screen_rect.y);
        let part = PanelPart::Slider {
            id,
            tx: transform_id,
            track_offset,
            vertical,
            numeric: numeric.clone(),
            value,
        };
        let hit = self.register_part(part);
        let cursor = if vertical { CursorIcon::NsResize } else { CursorIcon::EwResize };
        self.paint.hit_raw_cursor(screen_rect, scroll_id, cursor, hit);
    }

    pub fn push_action_hit(&mut self, rect: Rect, action: UiAction) -> Option<Rect> {
        self.push_part_cursor(rect, CursorIcon::Pointer, PanelPart::Action(action))
    }

    pub fn push_circle_action_hit(&mut self, rect: Rect, action: UiAction) -> Option<Rect> {
        let hit = self.register_part(PanelPart::CircleAction(action));
        self.paint.circle_hit_cursor(rect, CursorIcon::Pointer, hit)
    }

    pub fn push_part(&mut self, rect: Rect, part: PanelPart) -> Option<Rect> {
        let hit = self.register_part(part);
        self.paint.hit(rect, hit)
    }

    pub fn push_part_cursor(
        &mut self,
        rect: Rect,
        cursor: CursorIcon,
        part: PanelPart,
    ) -> Option<Rect> {
        let hit = self.register_part(part);
        self.paint.hit_cursor(rect, cursor, hit)
    }

    pub fn push_shaped_part(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: CursorIcon,
        part: PanelPart,
    ) -> Option<Rect> {
        let hit = self.register_part(part);
        self.paint.shaped_hit(rect, shape, radii, cursor, hit)
    }

    pub fn push_part_raw(&mut self, rect: Rect, scroll_id: Option<ScrollId>, part: PanelPart) {
        let hit = self.register_part(part);
        self.paint.hit_raw(rect, scroll_id, hit);
    }

    pub fn push_part_raw_cursor(
        &mut self,
        rect: Rect,
        cursor: CursorIcon,
        scroll_id: Option<ScrollId>,
        part: PanelPart,
    ) {
        let hit = self.register_part(part);
        self.paint.hit_raw_cursor(rect, scroll_id, cursor, hit);
    }

    pub fn declare(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        let owner = ComponentKey::Panel(self.panel);
        self.paint.a11y_owned(Some(parent.unwrap_or(self.a11y.parent)), id, owner, node);
    }

    fn declare_slider(
        &mut self,
        id: &SliderId,
        hit_rect: Rect,
        track: Rect,
        numeric: &NumericControl,
        value: f32,
    ) {
        if !self.declares_a11y() {
            return;
        }
        let (slider_author_id, input_author_id) = slider_author_ids(id);
        let label = slider_label(id, self.snapshot);
        if let Some(input_author_id) = input_author_id {
            let (_, formatted) = resolve_slider_fill_and_text(numeric, value);
            self.declare(None, slider_input_node_id(self.panel, id), || {
                slider_input_node(input_author_id, &label, formatted, hit_rect)
            });
        }
        self.declare(None, slider_node_id(self.panel, id), || {
            slider_node(&SliderA11ySpec {
                author_id: &slider_author_id,
                label: &label,
                hit_rect,
                track,
                value: f64::from(value),
                min: numeric.min,
                max: numeric.max,
                step: numeric.step,
            })
        });
    }

    pub fn with_scroll<R>(
        &mut self,
        key: ScrollAreaKey,
        viewport: Rect,
        content_height: f32,
        f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        let offset_y = self.scroll_offset(key);
        let spec = ScrollSpec { key: PropertyTarget::Scroll(key), viewport, content_height, offset_y };
        let mount = self.panel_mount;
        let parts = &mut *self.parts;
        let guard = self.paint.begin_scroll(self.allocator, spec, |tx, max_scroll_y| {
            let part = PanelPart::ScrollArea { key, tx, max_scroll_y };
            parts.register_hit(mount, part.part_key(), part)
        });
        let scope = guard.scope;
        let prev_clip = self.visible_clip;
        self.visible_clip = viewport;
        let res = f(self, scope);
        self.visible_clip = prev_clip;
        if self.show_scrollbars && scope.max_scroll_y > 0.5 {
            self.paint.show_scrollbars = true;
            let bar_part = PanelPart::Scrollbar {
                key,
                track: viewport,
                content_height,
                max_scroll_y: scope.max_scroll_y,
                tx: scope.transform,
            };
            let bar_state = self.interaction_for(&bar_part, None);
            let bar_r = self.paint.end_scroll_with_bar(
                guard,
                viewport,
                content_height,
                CapyClass,
                bar_state,
                self.theme,
            );
            if let Some(thumb) = bar_r {
                let hit = self.register_part(PanelPart::Scrollbar {
                    key,
                    track: viewport,
                    content_height,
                    max_scroll_y: scope.max_scroll_y,
                    tx: scope.transform,
                });
                let hit_band = Rect::new(
                    thumb.x,
                    viewport.y,
                    (viewport.max_x() - thumb.x).max(thumb.width),
                    viewport.height,
                );
                self.paint.hit_cursor(hit_band, CursorIcon::Pointer, hit);
            }
        } else {
            self.paint.end_scroll(guard);
        }
        res
    }

    pub fn text(&mut self, rect: Rect, text: &str, role: TextRole, align: TextAlign) {
        paint_text(&mut self.paint, self.theme, rect, text, role, align);
        self.record(ElementKind::TextRun, rect, Some(text));
    }

    pub fn label_value_row(
        &mut self,
        row: Rect,
        label: &str,
        label_role: TextRole,
        value: &str,
        value_role: TextRole,
    ) {
        let grid = Grid::new(2, row.height);
        let [lr, vr] = [0, 1].map(|i| grid.cell(row.width, i).translate(row.x, row.y));
        self.text(lr, label, label_role, TextAlign::Start);
        self.text(vr, value, value_role, TextAlign::End);
    }

    pub fn separator(&mut self, rect: Rect, class: CapySeparator) {
        Separator { class, rect }.paint(&mut self.paint, self.theme);
    }

    pub fn control_button(
        &mut self,
        rect: Rect,
        label: &str,
        text_rect: Rect,
        caption_size: bool,
        state: Interaction,
    ) {
        paint_control_button(&mut self.paint, self.theme, rect, label, text_rect, caption_size, state);
        self.record(ElementKind::Button, rect, None);
        self.record(ElementKind::TextRun, text_rect, Some(label));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn icon_button(
        &mut self,
        kind: ElementKind,
        rect: Rect,
        radius: f32,
        icon: &'static str,
        icon_size: f32,
        state: Interaction,
        secondary_icon: bool,
    ) {
        let sz = Span::Center { size: icon_size };
        let icon_rect = place(rect, sz, sz);
        let btn = ControlIconButton { rect, radius, icon, icon_rect, state, secondary_icon };
        paint_control_icon_button(&mut self.paint, self.theme, btn);
        self.record(kind, rect, None);
        self.record(ElementKind::Icon, icon_rect, Some(icon));
    }

    pub fn gradient_bar(
        &mut self,
        rect: Rect,
        radii: Radii,
        gradient: &GradientDefinition,
        selected_stop: Option<usize>,
    ) {
        paint_gradient_bar(&mut self.paint, self.theme, rect, radii, gradient, selected_stop);
    }

    pub fn menu_button(
        &mut self,
        rect: Rect,
        icon: Option<&'static str>,
        label: &str,
        action: Option<UiAction>,
    ) {
        let state = action
            .as_ref()
            .map_or(Interaction::NONE, |a| self.interaction_for_action(a, None));
        let btn = MenuButton { class: CapyMenuButton::Standard, rect, icon, label, state };
        let layout = btn.paint(&mut self.paint, self.theme);
        if let Some(action) = action {
            self.push_action_hit(rect, action);
        }
        if let (Some(icon_name), Some(ir)) = (icon, layout.icon_rect) {
            self.record(ElementKind::Icon, ir, Some(icon_name));
        }
        self.record(ElementKind::MenuButton, rect, None);
        self.record(ElementKind::TextRun, layout.text_rect, Some(label));
        let arrow = self.theme.metrics.icons.dropdown_arrow;
        self.record(ElementKind::Icon, layout.chevron_rect, Some(arrow));
    }

    pub fn numeric_slider(
        &mut self,
        id: SliderId,
        label: &str,
        numeric: &NumericControl,
        base_value: f32,
        rect: Rect,
    ) {
        if rect.width < slider::LABELED_MIN_WIDTH || rect.height < slider::LABELED_MIN_HEIGHT {
            return;
        }
        let value = self.slider_value(&id, base_value);
        let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
        let probe_key = ctk::hash_key((3u8, &id));
        let state = self.paint.interaction_for_owned(
            &ComponentKey::Panel(self.panel),
            &LocalHit::probe(self.panel_mount, probe_key),
            Some(slider_node_id(self.panel, &id)),
        );
        let style = self.theme.slider_style(CapySlider::Labeled, self.paint.tone, state);
        let layout = LabeledSlider::<CapySlider>::layout(rect, &style);
        let thumb_tx = self.slider_thumb(&id, layout.track_rect, false, fill);
        LabeledSlider {
            class: CapySlider::Labeled,
            label,
            readout: readout.as_str(),
            fill,
            rect,
            thumb_transform: thumb_tx,
            state,
        }
        .paint(&mut self.paint, self.theme);
        self.record(ElementKind::Slider, rect, Some(label));
        self.record(ElementKind::TextRun, layout.label_rect, Some(label));
        self.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));
        self.bind_slider(id, thumb_tx, layout.track_rect, false, Some(rect), numeric, value);
    }

    pub fn compact_opacity_slider(
        &mut self,
        id: SliderId,
        numeric: &NumericControl,
        base_value: f32,
        rect: Rect,
        enabled: bool,
    ) {
        if rect.width < slider::COMPACT_MIN_WIDTH || rect.height < slider::COMPACT_MIN_HEIGHT {
            return;
        }
        let value = self.slider_value(&id, base_value);
        let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
        let readout_text = format!("{readout}%");
        let thumb_tx = self.slider_thumb(&id, rect, false, fill);
        let probe_key = ctk::hash_key((3u8, &id));
        let live = self.paint.interaction_for_owned(
            &ComponentKey::Panel(self.panel),
            &LocalHit::probe(self.panel_mount, probe_key),
            Some(slider_node_id(self.panel, &id)),
        );
        let state = live.with(Interaction::DISABLED, !enabled);
        let text_r = CompactSlider {
            class: CapySlider::Compact,
            readout: readout_text.as_str(),
            fill,
            rect,
            thumb_transform: thumb_tx,
            state,
        }
        .paint(&mut self.paint, self.theme);
        self.record(ElementKind::Slider, rect, Some(readout_text.as_str()));
        self.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));
        self.bind_slider(id, thumb_tx, rect, false, enabled.then_some(rect), numeric, value);
    }

    pub fn toolbar_slider(
        &mut self,
        tile_id: u32,
        control: ToolbarControl,
        axis: Axis,
        rect: Rect,
        radius: f32,
    ) -> bool {
        let Some(binding) = control.slider() else { return false };
        let numeric = binding.numeric();
        let brush = &self.snapshot.brush;
        let find = |pred: fn(&str) -> bool, fallback: f32| {
            brush.tool_settings.iter().find(|s| pred(s.id)).map_or(fallback, |s| s.value)
        };
        let (slider_id, base_value) = match binding {
            ToolbarNumericBinding::BrushSize => {
                (SliderId::ToolbarSize(tile_id), find(|id| id == "size", brush.brush.diameter))
            }
            ToolbarNumericBinding::BrushStrength => (
                SliderId::ToolbarStrength(tile_id),
                find(|id| id == "flow" || id == "strength", brush.brush.opacity),
            ),
        };
        let value = self.slider_value(&slider_id, base_value);
        let (fill, _) = resolve_slider_fill_and_text(&numeric, value);
        let compact = numeric.compact_text(f64::from(value));
        let vertical =
            axis == Axis::Vertical && rect.height > rect.width * POLICY_VERTICAL_ASPECT_THRESHOLD;
        let class = if vertical { CapySlider::AxisVertical } else { CapySlider::AxisHorizontal };
        let probe_key = ctk::hash_key((3u8, &slider_id));
        let state = self.paint.interaction_for_owned(
            &ComponentKey::Panel(self.panel),
            &LocalHit::probe(self.panel_mount, probe_key),
            Some(slider_node_id(self.panel, &slider_id)),
        );
        let style = self.theme.slider_style(class, self.paint.tone, state);
        let track_rect = AxisSlider::<CapySlider>::layout_track(rect, vertical, &style);
        let thumb_tx = self.slider_thumb(&slider_id, track_rect, vertical, fill);
        self.record(ElementKind::Slider, rect, Some(compact.as_str()));
        AxisSlider {
            class,
            readout: compact.as_str(),
            fill,
            vertical,
            rect,
            radius,
            thumb_transform: thumb_tx,
            state,
        }
        .paint(&mut self.paint, self.theme);
        self.bind_slider(slider_id, thumb_tx, track_rect, vertical, Some(rect), &numeric, value);
        true
    }
}

pub fn resolve_slider_fill_and_text(numeric: &NumericControl, value: f32) -> (f32, String) {
    match numeric.resolve(f64::from(value), NumericOperation::Format) {
        Ok(resolved) => (resolved.fill as f32, resolved.text),
        Err(_) => {
            let span = (numeric.soft_max - numeric.soft_min).max(POLICY_SLIDER_SPAN_EPSILON);
            let fill = ((f64::from(value) - numeric.soft_min) / span).clamp(0.0, 1.0) as f32;
            let text = format!("{:.*}", numeric.digits as usize, f64::from(value) * numeric.scale);
            (fill, text)
        }
    }
}

pub fn resolve_slider_position(numeric: &NumericControl, current: f32, position: f32) -> f32 {
    let op = NumericOperation::Position { position: f64::from(position.clamp(0.0, 1.0)) };
    numeric.resolve(f64::from(current), op).map_or(current, |r| r.value as f32)
}

fn slider_author_ids(id: &SliderId) -> (String, Option<String>) {
    match id {
        SliderId::ToolSetting(name) => {
            (format!("tool-setting-{name}-slider"), Some(format!("tool-setting-{name}")))
        }
        SliderId::LayerOpacity(_) => ("layer-opacity-slider".to_owned(), Some("layer-opacity".to_owned())),
        SliderId::ToolbarSize(tile) => (format!("toolbar-size-{tile}-slider"), None),
        SliderId::ToolbarStrength(tile) => (format!("toolbar-strength-{tile}-slider"), None),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}-slider"), None),
        SliderId::ProofNumber(key) => (format!("proof-{key}-slider"), None),
    }
}

fn slider_label(id: &SliderId, snap: &UiSnapshot) -> String {
    let loc = &snap.settings.localization;
    match id {
        SliderId::ToolbarSize(_) => loc.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE).to_string(),
        SliderId::ToolbarStrength(_) => loc.text(MessageId::WORKSPACE_CONTROL_BRUSH_OPACITY).to_string(),
        SliderId::ToolSetting(name) => snap
            .brush
            .tool_settings
            .iter()
            .find(|ts| ts.id == *name)
            .map_or_else(|| (*name).to_owned(), |ts| ts.label.to_string()),
        SliderId::LayerOpacity(_) => loc.text(MessageId::RESOURCES_OPACITY).to_string(),
        SliderId::LayerProperty { key, .. } => snap
            .document
            .layer_properties
            .controls
            .iter()
            .find(|c| c.key == *key)
            .map_or_else(|| key.clone(), |c| c.label.clone()),
        SliderId::ProofNumber(key) => (*key).to_owned(),
    }
}
