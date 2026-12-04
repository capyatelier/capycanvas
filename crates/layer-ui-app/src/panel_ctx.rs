use std::collections::HashMap;
use std::sync::Arc;

use layer_core::color::RgbSpace;
use layer_core::color::hdr::SdrRendition;
use layer_core::{ColorMixSpace, GradientDefinition};
use accesskit::{Action, Node, NodeId, Role};
use layer_ui::{
    Axis, ContentDrawer, DrawerAnchor, GroupPlacement, NumericControl, NumericOperation, Panel,
    TRANSPARENCY_CHECKER_CELL, ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot,
};
use ctk_scene::{
    ClipId, ClipNode, DrawCmd, EffectId, Radii, Rect, ScrollId, ScrollNode, ShapeKind, Size,
    SyncedScrollOffset, TextAlign, TextRun, TransformId,
};
use ctk::a11y::ak_rect;
use ctk::{
    AxisSlider, ColorTokens, CompactSlider, LabeledSlider, MenuButton, ScrollAreaKey,
    ScrollBinding, ScrollExtent, Separator, SliderController, SliderStyle, SubtreeTransform, Widget,
    WidgetStyle, in_scroll_hit_range, slider_thumb_offset,
};
use crate::SliderId;

use crate::inventory::{ElementKind, PanelInventory};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::color_shaders::{GradientBarStop, GradientInterpolation, gradient_bar_cmd};
use crate::a11y::{
    COLUMN_DRAWER_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, slider_input_node_id,
    slider_node_id,
};
use crate::hit::{ComponentKey, HitTarget};
use crate::property_nodes::{PropertyNodeAllocator, PropertyTarget, SliderTransformBinding};
use crate::retained::SubtreeBuilder;
use crate::drawers::resolve_drawer_placement;
use crate::theme::{CapyTokens, bounds_to_rect};

pub mod scroll_keys {
    use layer_ui::Panel;
    use ctk::ScrollAreaKey;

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
    pub scroll_bindings: HashMap<ScrollAreaKey, ScrollBinding>,
    pub slider_bindings: HashMap<(Panel, SliderId), SliderTransformBinding>,
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub layer_row_transforms: HashMap<u64, TransformId>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
    pub inline_rename_rect: Option<Rect>,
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
        Self { parent: NodeId(PANEL_GROUP_BASE + u64::from(group.id)), bounds: Rect::new(b.x, b.y, b.width, b.height) }
    }

    pub fn drawer(snapshot: &UiSnapshot, drawer: &ContentDrawer, viewport: [f32; 2], theme: &CapyTokens) -> Self {
        let tool_drawer = snapshot.customization.drawer.as_ref().is_some_and(|d| std::ptr::eq(d, drawer));
        let parent = match drawer.anchor {
            DrawerAnchor::Column { group, .. } if !tool_drawer => NodeId(COLUMN_DRAWER_BASE + u64::from(group)),
            _ => TOOL_DRAWER_NODE_ID,
        };
        let bounds = resolve_drawer_placement(drawer, &snapshot.layout.workspace.layout, viewport, theme)
            .map_or(Rect::ZERO, |p| bounds_to_rect(p.bounds));
        Self { parent, bounds }
    }
}

pub struct PanelContentContext<'a> {
    pub panel: Panel,
    pub snapshot: &'a UiSnapshot,
    pub colors: &'a ColorTokens,
    pub theme: &'a CapyTokens,
    pub tx: TransformId,
    pub clip: ClipId,
    pub effect: EffectId,
    pub interactive: bool,
    pub optimistic_sdr: Option<SdrRendition>,
    pub panel_scroll_offset: f32,
    pub slider_overrides: Vec<(SliderId, f32)>,
    pub allocator: &'a PropertyNodeAllocator,
    pub out: &'a mut SubtreeBuilder,
    pub a11y: PanelA11y,
    pub scroll_bindings: &'a mut HashMap<ScrollAreaKey, ScrollBinding>,
    pub slider_bindings: &'a mut HashMap<(Panel, SliderId), SliderTransformBinding>,
    pub requested_thumbnails: &'a mut Vec<(u64, u64, bool)>,
    pub layer_row_transforms: &'a mut HashMap<u64, TransformId>,
    pub navigator_overviews: &'a mut Vec<NavigatorOverviewSpec>,
    pub inline_rename_rect: &'a mut Option<Rect>,
    pub inventory: Option<&'a mut PanelInventory>,
    pub visible_clip: Rect,
    pub active_scroll_y: f32,
}

impl<'a> PanelContentContext<'a> {
    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        if let Some(inv) = self.inventory.as_deref_mut() {
            let shifted = rect.translate(0.0, -self.active_scroll_y);
            if shifted.width >= 1.0
                && shifted.height >= 1.0
                && shifted.max_x() > self.visible_clip.x
                && shifted.x < self.visible_clip.max_x()
                && shifted.max_y() > self.visible_clip.y
                && shifted.y < self.visible_clip.max_y()
            {
                inv.record(kind, shifted, text);
            }
        }
    }

    pub fn scroll_offset(&self, _key: ScrollAreaKey) -> f32 {
        self.panel_scroll_offset.max(0.0)
    }

    pub fn load_sliders(&mut self, sliders: &SliderController<SliderId>) {
        self.slider_overrides.clear();
        if sliders.has_optimistic() {
            for (id, val) in sliders.iter_optimistic() {
                self.slider_overrides.push((id.clone(), val));
            }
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
        let id = self.allocator.id_for(target);
        self.out.transforms.push(SubtreeTransform {
            id,
            parent,
            translation,
            scale,
        });
        id
    }

    pub fn paint_widget(&mut self, widget: &mut dyn Widget, tx: TransformId, clip: ClipId) {
        ctk::paint_widget(widget, &mut self.out.list, &mut self.out.clips, tx, Some(clip), self.effect);
    }

    pub fn slider_thumb(&mut self, id: &SliderId, parent: TransformId, track: Rect, vertical: bool, fill: f32) -> TransformId {
        let target = PropertyTarget::SliderThumb(self.panel, id.clone());
        self.alloc_transform(target, Some(parent), slider_thumb_offset(track, vertical, fill), [1.0, 1.0])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_slider(
        &mut self,
        id: SliderId,
        transform_id: TransformId,
        track: Rect,
        vertical: bool,
        hit: Option<(Rect, Option<ScrollId>)>,
        numeric: &NumericControl,
        value: f32,
    ) {
        self.slider_bindings.insert((self.panel, id.clone()), SliderTransformBinding { transform_id, track, vertical });
        if let Some((rect, scroll_id)) = hit.filter(|_| self.interactive) {
            self.declare_slider(&id, rect, track, numeric, value);
            let target = HitTarget::Slider { panel: self.panel, id, transform_id, track, vertical, numeric: numeric.clone(), value };
            self.out.hits.push(rect, true, scroll_id, target);
        }
    }

    pub fn quad(
        &mut self,
        rect: Rect,
        radius: f32,
        fill: [f32; 4],
        tx: TransformId,
        clip: ClipId,
    ) {
        self.bordered_quad(rect, radius, fill, [0.0; 4], 0.0, tx, clip);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bordered_quad(
        &mut self,
        rect: Rect,
        radius: f32,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        tx: TransformId,
        clip: ClipId,
    ) {
        self.out.list.push(DrawCmd::QuadSdf {
            rect,
            radii: Radii::uniform(radius),
            shape: ShapeKind::Squircle,
            fill,
            border_color,
            border_width,
            transform: tx,
            clip: Some(clip),
            effect: self.effect,
        });
    }

    pub fn selectable_quad(
        &mut self,
        rect: Rect,
        radius: f32,
        selected: bool,
        border_width: f32,
        tx: TransformId,
        clip: ClipId,
    ) {
        let fill = if selected {
            self.colors.selection.0
        } else {
            self.colors.control_fill.0
        };
        let border = if selected { self.colors.accent.0 } else { [0.0; 4] };
        let bw = if selected { border_width } else { 0.0 };
        self.bordered_quad(rect, radius, fill, border, bw, tx, clip);
    }

    pub fn circle(
        &mut self,
        rect: Rect,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        tx: TransformId,
        clip: ClipId,
    ) {
        self.out.list.push(DrawCmd::QuadSdf {
            rect,
            radii: Radii::uniform(rect.width.min(rect.height) * 0.5),
            shape: ShapeKind::Circle,
            fill,
            border_color,
            border_width,
            transform: tx,
            clip: Some(clip),
            effect: self.effect,
        });
    }

    pub fn icon(
        &mut self,
        rect: Rect,
        name: &'static str,
        tint: [f32; 4],
        tx: TransformId,
        clip: ClipId,
    ) {
        self.out.list.push(DrawCmd::Icon {
            rect,
            name,
            tint,
            transform: tx,
            clip: Some(clip),
            effect: self.effect,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        text: impl Into<Arc<str>>,
        rect: Rect,
        font_size: f32,
        color: [f32; 4],
        weight: f32,
        align: TextAlign,
        max_lines: Option<u32>,
        tx: TransformId,
        clip: ClipId,
    ) {
        self.out.list.push(DrawCmd::TextRun(
            TextRun::new(text, rect, font_size, color, tx, Some(clip), self.effect)
                .with_weight(weight)
                .with_align(align)
                .with_max_lines(max_lines),
        ));
    }

    pub fn label(
        &mut self,
        text: impl Into<Arc<str>>,
        rect: Rect,
        font_size: f32,
        color: [f32; 4],
        tx: TransformId,
        clip: ClipId,
    ) {
        self.text(
            text,
            rect,
            font_size,
            color,
            self.theme.typography.body.weight,
            TextAlign::Start,
            Some(1),
            tx,
            clip,
        );
    }

    pub fn push_action_hit(&mut self, rect: Rect, action: UiAction) -> Option<Rect> {
        if !self.interactive {
            return None;
        }
        self.out.hits.push(rect, true, None, HitTarget::ActionButton { action });
        Some(rect)
    }

    pub fn push_scrolled_action_hit(
        &mut self,
        rect: Rect,
        viewport: Rect,
        scroll_id: ScrollId,
        scroll_y: f32,
        action: UiAction,
    ) -> Option<Rect> {
        let sy = rect.y - scroll_y;
        if !self.interactive || !in_scroll_hit_range(sy, rect.height, viewport) {
            return None;
        }
        let world = Rect::new(rect.x, sy, rect.width, rect.height);
        self.out.hits.push(world, true, Some(scroll_id), HitTarget::ActionButton { action });
        Some(world)
    }

    pub fn declares_a11y(&self) -> bool {
        self.out.declares_a11y()
    }

    pub fn declare(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        let parent = parent.unwrap_or(self.a11y.parent);
        self.out.push_a11y_owned(Some(parent), id, node, ComponentKey::Panel(self.panel));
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
            let readout_w = 68.0_f32.min(hit_rect.width);
            let readout_h = (hit_rect.height * 0.5).max(16.0).min(hit_rect.height);
            let readout_rect = Rect::new(hit_rect.max_x() - readout_w, hit_rect.y, readout_w, readout_h);
            let mut input = Node::new(Role::TextInput);
            input.set_author_id(input_author_id);
            input.set_label(format!("Edit {label}"));
            input.set_value(formatted);
            input.set_bounds(ak_rect(readout_rect));
            input.add_action(Action::SetValue);
            input.add_action(Action::Focus);
            self.declare(None, slider_input_node_id(self.panel, id), || input);
        }
        let track_h = track.height.max(16.0);
        let bounds = if track.is_empty() {
            hit_rect
        } else {
            Rect::new(track.x, track.y + (track.height - track_h) * 0.5, track.width, track_h)
        };
        let mut slider = Node::new(Role::Slider);
        slider.set_author_id(slider_author_id);
        slider.set_label(label);
        slider.set_bounds(ak_rect(bounds));
        slider.set_numeric_value(f64::from(value));
        slider.set_min_numeric_value(numeric.min);
        slider.set_max_numeric_value(numeric.max);
        slider.set_numeric_value_step(numeric.step.max(0.01));
        slider.add_action(Action::SetValue);
        slider.add_action(Action::Increment);
        slider.add_action(Action::Decrement);
        slider.add_action(Action::Focus);
        self.declare(None, slider_node_id(self.panel, id), || slider);
    }

    pub fn begin_vertical_scroll(
        &mut self,
        key: ScrollAreaKey,
        viewport_rect: Rect,
        content_height: f32,
    ) -> (ScrollId, TransformId, ClipId, f32) {
        let extent = ScrollExtent::new(
            Size::new(viewport_rect.width, viewport_rect.height),
            Size::new(viewport_rect.width, content_height),
            [0.0, self.scroll_offset(key)],
        );
        let (max_scroll_y, offset_y) = (extent.max_offset[1], extent.offset[1]);
        self.active_scroll_y = offset_y;
        self.visible_clip = viewport_rect;
        let scroll_tx = self.alloc_transform(
            PropertyTarget::Scroll(key),
            Some(self.tx),
            [0.0, -offset_y],
            [1.0, 1.0],
        );
        let scroll_clip = self.out.clips.push(ClipNode {
            parent: Some(self.clip),
            rect: viewport_rect,
            radii: Radii::ZERO,
            transform: self.tx,
        });
        let scroll_id = self.out.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new([0.0, offset_y]),
            content_size: extent.content,
            viewport_size: extent.viewport,
            transform: scroll_tx,
        });
        self.scroll_bindings.insert(
            key,
            ScrollBinding {
                scroll_id,
                transform_id: scroll_tx,
                viewport_rect,
                max_scroll_y,
            },
        );
        if self.interactive {
            self.out.hits.push(
                viewport_rect,
                true,
                Some(scroll_id),
                HitTarget::ScrollArea {
                    key,
                    scroll_id,
                    transform_id: scroll_tx,
                    max_scroll_y,
                },
            );
        }
        (scroll_id, scroll_tx, scroll_clip, offset_y)
    }
}

pub fn resolve_slider_fill_and_text(numeric: &NumericControl, value: f32) -> (f32, String) {
    match numeric.resolve(f64::from(value), NumericOperation::Format) {
        Ok(resolved) => (resolved.fill as f32, resolved.text),
        Err(_) => {
            let span = (numeric.soft_max - numeric.soft_min).max(1e-6);
            let fill = ((f64::from(value) - numeric.soft_min) / span).clamp(0.0, 1.0) as f32;
            (
                fill,
                format!(
                    "{:.*}",
                    numeric.digits as usize,
                    f64::from(value) * numeric.scale
                ),
            )
        }
    }
}

pub fn resolve_slider_position(numeric: &NumericControl, current: f32, position: f32) -> f32 {
    numeric
        .resolve(
            f64::from(current),
            NumericOperation::Position {
                position: f64::from(position.clamp(0.0, 1.0)),
            },
        )
        .map_or(current, |resolved| resolved.value as f32)
}

pub fn paint_gradient_bar_def(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    radii: Radii,
    gradient: &GradientDefinition,
    selected_stop: Option<usize>,
    tx: TransformId,
    clip: ClipId,
) {
    let stops: Vec<GradientBarStop> = gradient
        .stops
        .iter()
        .take(32)
        .map(|s| {
            let linear_rgba = s
                .color
                .linear_in(RgbSpace::Srgb)
                .unwrap_or([0.0, 0.0, 0.0, s.color.rgba[3]]);
            GradientBarStop {
                position: s.position.clamp(0.0, 1.0),
                linear_rgba,
            }
        })
        .collect();
    let interpolation = match gradient.interpolation {
        ColorMixSpace::Oklab => GradientInterpolation::Oklab,
        ColorMixSpace::LinearRgb => GradientInterpolation::LinearRgb,
        ColorMixSpace::Classic => GradientInterpolation::Classic,
    };
    ctx.out.list.push(gradient_bar_cmd(
        rect,
        radii,
        &stops,
        interpolation,
        TRANSPARENCY_CHECKER_CELL,
        tx,
        Some(clip),
        ctx.effect,
    ));
    ctx.out.list.push(DrawCmd::QuadSdf {
        rect,
        radii,
        shape: ShapeKind::Squircle,
        fill: [0.0, 0.0, 0.0, 0.0],
        border_color: ctx.colors.border.0,
        border_width: 1.0,
        transform: tx,
        clip: Some(clip),
        effect: ctx.effect,
    });
    if let Some(selected) = selected_stop {
        let inset = 6.0_f32;
        let span = (rect.width - inset * 2.0).max(1.0);
        for (i, stop) in stops.iter().enumerate() {
            let cx = rect.x + inset + stop.position * span;
            let cy = rect.max_y() + 6.0;
            let rad = if i == selected { 4.0 } else { 2.5 };
            ctx.out.list.push(DrawCmd::QuadSdf {
                rect: Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0),
                radii: Radii::uniform(rad),
                shape: ShapeKind::Circle,
                fill: if i == selected {
                    ctx.colors.accent.0
                } else {
                    ctx.colors.text.0
                },
                border_color: [0.0, 0.0, 0.0, 0.0],
                border_width: 0.0,
                transform: tx,
                clip: Some(clip),
                effect: ctx.effect,
            });
        }
    }
}

pub fn paint_separator_line(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    tx: TransformId,
    clip: ClipId,
) {
    let colors = ctx.colors;
    ctx.paint_widget(&mut Separator { colors, rect }, tx, clip);
}

#[derive(Clone, Copy, Debug)]
pub struct PaintTarget {
    pub tx: TransformId,
    pub clip: ClipId,
    pub scroll_id: Option<ScrollId>,
    pub scroll_y: f32,
}

impl PaintTarget {
    pub fn static_in(ctx: &PanelContentContext<'_>) -> Self {
        Self {
            tx: ctx.tx,
            clip: ctx.clip,
            scroll_id: None,
            scroll_y: 0.0,
        }
    }

    pub fn scrolled(tx: TransformId, clip: ClipId, scroll_id: ScrollId, scroll_y: f32) -> Self {
        Self {
            tx,
            clip,
            scroll_id: Some(scroll_id),
            scroll_y,
        }
    }
}

pub struct MenuButtonRowProps<'a> {
    pub rect: Rect,
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub target: PaintTarget,
    pub viewport: Rect,
    pub action: Option<UiAction>,
}

pub fn paint_menu_button_row(ctx: &mut PanelContentContext<'_>, props: MenuButtonRowProps<'_>) {
    let style = WidgetStyle::new(ctx.theme);
    let r = props.rect;
    let mut button = MenuButton { colors: ctx.colors, style: &style, rect: r, icon: props.icon, label: props.label };
    let layout = button.geometry();
    ctx.paint_widget(&mut button, props.target.tx, props.target.clip);
    if let (Some(icon_name), Some(ir)) = (props.icon, layout.icon_rect) {
        ctx.record(ElementKind::Icon, ir, Some(icon_name));
    }
    ctx.record(ElementKind::MenuButton, r, None);
    ctx.record(ElementKind::TextRun, layout.text_rect, Some(props.label));
    ctx.record(
        ElementKind::Icon,
        layout.chevron_rect,
        Some("pan-down-symbolic"),
    );
    if ctx.interactive {
        if let Some(act) = props.action {
            let sy = r.y - props.target.scroll_y;
            if in_scroll_hit_range(sy, r.height, props.viewport) {
                ctx.out.hits.push(
                    Rect::new(
                        r.x,
                        sy,
                        r.width,
                        r.height,
                    ),
                    true,
                    props.target.scroll_id,
                    HitTarget::ActionButton { action: act },
                );
            }
        }
    }
}

pub struct NumericSliderProps<'a> {
    pub id: SliderId,
    pub label: &'a str,
    pub numeric: &'a NumericControl,
    pub base_value: f32,
    pub rect: Rect,
    pub target: PaintTarget,
}

pub fn paint_numeric_slider(ctx: &mut PanelContentContext<'_>, props: NumericSliderProps<'_>) {
    let rect = props.rect;
    if rect.width < 24.0 || rect.height < 18.0 {
        return;
    }
    let value = ctx.slider_value(&props.id, props.base_value);
    let (fill, readout) = resolve_slider_fill_and_text(props.numeric, value);
    let style = SliderStyle::new(ctx.theme);
    let thumb_d = style.thumb_diameter;
    let label_h = style.label_height.min(rect.height * 0.48);
    let track_h = style.track_height;
    let track_y = rect.y + label_h + ((rect.height - label_h - track_h) * 0.5).max(3.0);
    let track_x = rect.x + thumb_d * 0.5;
    let track_w = (rect.width - thumb_d).max(8.0);
    let track_rect = Rect::new(track_x, track_y, track_w, track_h);

    let thumb_tx = ctx.slider_thumb(&props.id, props.target.tx, track_rect, false, fill);

    let mut slider = LabeledSlider {
        colors: ctx.colors,
        style: &style,
        label: props.label,
        readout: readout.as_str(),
        fill,
        rect,
        thumb_transform: thumb_tx,
    };
    let layout = slider.geometry();
    ctx.paint_widget(&mut slider, props.target.tx, props.target.clip);
    ctx.record(ElementKind::Slider, rect, Some(props.label));
    ctx.record(ElementKind::TextRun, layout.label_rect, Some(props.label));
    ctx.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));
    let track = layout.track_rect.translate(0.0, -props.target.scroll_y);
    let hit = rect.translate(0.0, -props.target.scroll_y);
    ctx.bind_slider(props.id, thumb_tx, track, false, Some((hit, props.target.scroll_id)), props.numeric, value);
}

pub fn paint_compact_opacity_slider(
    ctx: &mut PanelContentContext<'_>,
    id: SliderId,
    numeric: &NumericControl,
    base_value: f32,
    rect: Rect,
    enabled: bool,
) {
    if rect.width < 24.0 || rect.height < 14.0 {
        return;
    }
    let value = ctx.slider_value(&id, base_value);
    let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
    let readout_text = format!("{readout}%");
    let style = SliderStyle::new(ctx.theme);

    let thumb_tx = ctx.slider_thumb(&id, ctx.tx, rect, false, fill);

    let mut slider = CompactSlider {
        colors: ctx.colors,
        style: &style,
        readout: readout_text.as_str(),
        fill,
        enabled,
        rect,
        thumb_transform: thumb_tx,
    };
    let text_r = slider.text_rect();
    ctx.paint_widget(&mut slider, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Slider, rect, Some(readout_text.as_str()));
    ctx.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));

    ctx.bind_slider(id, thumb_tx, rect, false, enabled.then_some((rect, None)), numeric, value);
}

pub fn paint_toolbar_slider(
    ctx: &mut PanelContentContext<'_>,
    tile_id: u32,
    control: ToolbarControl,
    axis: Axis,
    rect: Rect,
    radius: f32,
) -> bool {
    let Some(binding) = control.slider() else {
        return false;
    };
    let numeric = binding.numeric();
    let base_value = match binding {
        ToolbarNumericBinding::BrushSize => ctx
            .snapshot
            .brush
            .tool_settings
            .iter()
            .find(|s| s.id == "size")
            .map_or(ctx.snapshot.brush.brush.diameter, |s| s.value),
        ToolbarNumericBinding::BrushStrength => ctx
            .snapshot
            .brush
            .tool_settings
            .iter()
            .find(|s| s.id == "flow" || s.id == "strength")
            .map_or(ctx.snapshot.brush.brush.opacity, |s| s.value),
    };
    let slider_id = match binding {
        ToolbarNumericBinding::BrushSize => SliderId::ToolbarSize(tile_id),
        ToolbarNumericBinding::BrushStrength => SliderId::ToolbarStrength(tile_id),
    };
    let value = ctx.slider_value(&slider_id, base_value);
    let (fill, _) = resolve_slider_fill_and_text(&numeric, value);
    let compact = numeric.compact_text(f64::from(value));
    let vertical = axis == Axis::Vertical && rect.height > rect.width * 1.2;
    let style = SliderStyle::new(ctx.theme);

    let approx_track = if vertical {
        let readout_h = 18.0_f32.min(rect.height * 0.25);
        let track_top = rect.y + readout_h + 6.0;
        let track_h = (rect.max_y() - track_top - 8.0).max(12.0);
        Rect::new(
            rect.x + (rect.width - style.track_height) * 0.5,
            track_top,
            style.track_height,
            track_h,
        )
    } else {
        let readout_w = (rect.width * 0.32).clamp(32.0, 56.0);
        let track_x = rect.x + readout_w + 10.0;
        let track_w = (rect.max_x() - track_x - 10.0).max(16.0);
        Rect::new(
            track_x,
            rect.y + (rect.height - style.track_height) * 0.5,
            track_w,
            style.track_height,
        )
    };
    let thumb_tx = ctx.slider_thumb(&slider_id, ctx.tx, approx_track, vertical, fill);

    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    let mut slider = AxisSlider {
        colors: ctx.colors,
        style: &style,
        readout: compact.as_str(),
        fill,
        vertical,
        rect,
        radius,
        thumb_transform: thumb_tx,
    };
    let track_rect = slider.track_rect();
    ctx.paint_widget(&mut slider, ctx.tx, ctx.clip);

    ctx.bind_slider(slider_id, thumb_tx, track_rect, vertical, Some((rect, None)), &numeric, value);
    true
}

fn slider_author_ids(id: &SliderId) -> (String, Option<String>) {
    match id {
        SliderId::ToolSetting(name) => (
            format!("tool-setting-{name}-slider"),
            Some(format!("tool-setting-{name}")),
        ),
        SliderId::LayerOpacity(_) => (
            "layer-opacity-slider".to_owned(),
            Some("layer-opacity".to_owned()),
        ),
        SliderId::ToolbarSize(tile) => (format!("toolbar-size-{tile}-slider"), None),
        SliderId::ToolbarStrength(tile) => (format!("toolbar-strength-{tile}-slider"), None),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}-slider"), None),
        SliderId::ProofNumber(key) => (format!("proof-{key}-slider"), None),
    }
}

fn slider_label(id: &SliderId, snap: &UiSnapshot) -> String {
    match id {
        SliderId::ToolbarSize(_) => "Brush Size".to_owned(),
        SliderId::ToolbarStrength(_) => "Brush Opacity".to_owned(),
        SliderId::ToolSetting(name) => snap
            .brush
            .tool_settings
            .iter()
            .find(|ts| ts.id == *name)
            .map(|ts| ts.label.to_string())
            .unwrap_or_else(|| format!("Tool {name}")),
        SliderId::LayerOpacity(_) => "Opacity".to_owned(),
        SliderId::LayerProperty { key, .. } => format!("Layer {key}"),
        SliderId::ProofNumber(key) => format!("Proof {key}"),
    }
}
