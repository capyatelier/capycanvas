use std::collections::HashMap;
use std::sync::Arc;

use layer_core::color::RgbSpace;
use layer_core::color::hdr::SdrRendition;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::{
    Axis, NumericControl, NumericOperation, Panel, TRANSPARENCY_CHECKER_CELL, ToolbarControl,
    ToolbarNumericBinding, UiAction, UiSnapshot,
};
use ctk_scene::{
    ClipId, ClipNode, ClipTree, DisplayList, DrawCmd, EffectId, Radii, Rect, ScrollId, ScrollNode,
    ScrollTree, ShapeKind, Size, SyncedScrollOffset, TextAlign, TextRun, TransformId,
};
use ctk::{
    AxisSliderProps, CompactSliderProps, LabeledSliderProps, MenuButtonProps, ResolvedColors,
    ScrollAreaKey, ScrollBinding, SeparatorProps, SliderController, SliderId, SubtreeTransform,
    in_scroll_hit_range, slider_thumb_offset,
};

use crate::inventory::{ElementKind, PanelInventory};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::color_shaders::{GradientBarStop, GradientInterpolation, gradient_bar_cmd};
use crate::hit::{HitRegistry, HitTarget};
use crate::property_nodes::{PropertyNodeAllocator, PropertyTarget, SliderTransformBinding};
use crate::theme::UiTheme;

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

    pub const fn panel_for_key(key: ScrollAreaKey) -> Option<Panel> {
        match key.0 {
            1 => Some(Panel::Layers),
            2 => Some(Panel::Brushes),
            3 => Some(Panel::ToolSettings),
            4 => Some(Panel::Properties),
            5 => Some(Panel::Adjustments),
            6 => Some(Panel::Palettes),
            7 => Some(Panel::Sizes),
            8 => Some(Panel::Proof),
            101 => Some(Panel::Toolbar),
            102 => Some(Panel::Commands),
            103 => Some(Panel::BrushSets),
            104 => Some(Panel::FilterTypes),
            105 => Some(Panel::SculptSets),
            106 => Some(Panel::Tools),
            107 => Some(Panel::Color),
            108 => Some(Panel::Stats),
            109 => Some(Panel::Navigator),
            110 => Some(Panel::Histogram),
            111 => Some(Panel::Waveform),
            n if n >= 1000 => Some(Panel::CustomToolbar((n - 1000) as u32)),
            _ => None,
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

pub struct PanelContentContext<'a> {
    pub panel: Panel,
    pub snapshot: &'a UiSnapshot,
    pub colors: &'a ResolvedColors,
    pub theme: &'a UiTheme,
    pub tx: TransformId,
    pub clip: ClipId,
    pub effect: EffectId,
    pub translation: [f32; 2],
    pub interactive: bool,
    pub optimistic_sdr: Option<SdrRendition>,
    pub panel_scroll_offset: f32,
    pub slider_overrides: Vec<(SliderId, f32)>,
    pub allocator: &'a PropertyNodeAllocator,
    pub subtree_transforms: &'a mut Vec<SubtreeTransform>,
    pub clips: &'a mut ClipTree,
    pub scrolls: &'a mut ScrollTree,
    pub list: &'a mut DisplayList,
    pub hits: &'a mut HitRegistry,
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
        self.subtree_transforms.push(SubtreeTransform {
            id,
            parent,
            translation,
            scale,
        });
        id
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
        self.list.push(DrawCmd::QuadSdf {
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
            self.colors.selection_glass
        } else {
            self.colors.control_fill
        };
        let border = if selected { self.colors.accent } else { [0.0; 4] };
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
        self.list.push(DrawCmd::QuadSdf {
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
        self.list.push(DrawCmd::Icon {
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
        self.list.push(DrawCmd::TextRun(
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
            self.theme.weight_regular,
            TextAlign::Start,
            Some(1),
            tx,
            clip,
        );
    }

    pub fn push_action_hit(&mut self, rect: Rect, action: UiAction) {
        if self.interactive {
            self.hits.push(
                rect.translate(self.translation[0], self.translation[1]),
                true,
                None,
                HitTarget::ActionButton { action },
            );
        }
    }

    pub fn push_scrolled_action_hit(
        &mut self,
        rect: Rect,
        viewport: Rect,
        scroll_id: ScrollId,
        scroll_y: f32,
        action: UiAction,
    ) {
        if !self.interactive {
            return;
        }
        let sy = rect.y - scroll_y;
        if in_scroll_hit_range(sy, rect.height, viewport) {
            self.hits.push(
                Rect::new(
                    rect.x + self.translation[0],
                    sy + self.translation[1],
                    rect.width,
                    rect.height,
                ),
                true,
                Some(scroll_id),
                HitTarget::ActionButton { action },
            );
        }
    }

    pub fn begin_vertical_scroll(
        &mut self,
        key: ScrollAreaKey,
        viewport_rect: Rect,
        content_height: f32,
    ) -> (ScrollId, TransformId, ClipId, f32) {
        let max_scroll_y = (content_height - viewport_rect.height).max(0.0);
        let offset_y = self.scroll_offset(key).clamp(0.0, max_scroll_y);
        self.active_scroll_y = offset_y;
        self.visible_clip = viewport_rect;
        let scroll_tx = self.alloc_transform(
            PropertyTarget::Scroll(key),
            Some(self.tx),
            [0.0, -offset_y],
            [1.0, 1.0],
        );
        let scroll_clip = self.clips.push(ClipNode {
            parent: Some(self.clip),
            rect: viewport_rect,
            radii: Radii::ZERO,
            transform: self.tx,
        });
        let scroll_id = self.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new([0.0, offset_y]),
            content_size: Size::new(viewport_rect.width, content_height.max(viewport_rect.height)),
            viewport_size: Size::new(viewport_rect.width, viewport_rect.height),
            transform: scroll_tx,
        });
        let world_viewport = viewport_rect.translate(self.translation[0], self.translation[1]);
        self.scroll_bindings.insert(
            key,
            ScrollBinding {
                scroll_id,
                transform_id: scroll_tx,
                viewport_rect: world_viewport,
                max_scroll_y,
            },
        );
        if self.interactive {
            self.hits.push(
                world_viewport,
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
    ctx.list.push(gradient_bar_cmd(
        rect,
        radii,
        &stops,
        interpolation,
        TRANSPARENCY_CHECKER_CELL,
        tx,
        Some(clip),
        ctx.effect,
    ));
    ctx.list.push(DrawCmd::QuadSdf {
        rect,
        radii,
        shape: ShapeKind::Squircle,
        fill: [0.0, 0.0, 0.0, 0.0],
        border_color: ctx.colors.border,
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
            ctx.list.push(DrawCmd::QuadSdf {
                rect: Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0),
                radii: Radii::uniform(rad),
                shape: ShapeKind::Circle,
                fill: if i == selected {
                    ctx.colors.accent
                } else {
                    ctx.colors.text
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
    SeparatorProps {
        colors: ctx.colors,
        rect,
        transform: tx,
        clip: Some(clip),
        effect: ctx.effect,
    }
    .paint(ctx.list);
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
    let style = ctx.theme.widget_style();
    let r = props.rect;
    let layout = MenuButtonProps {
        colors: ctx.colors,
        style: &style,
        rect: r,
        icon: props.icon,
        label: props.label,
        transform: props.target.tx,
        clip: Some(props.target.clip),
        effect: ctx.effect,
    }
    .paint(ctx.list);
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
                ctx.hits.push(
                    Rect::new(
                        r.x + ctx.translation[0],
                        sy + ctx.translation[1],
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
    let style = ctx.theme.slider_style();
    let thumb_d = style.thumb_diameter;
    let label_h = style.label_height.min(rect.height * 0.48);
    let track_h = style.track_height;
    let track_y = rect.y + label_h + ((rect.height - label_h - track_h) * 0.5).max(3.0);
    let track_x = rect.x + thumb_d * 0.5;
    let track_w = (rect.width - thumb_d).max(8.0);
    let track_rect = Rect::new(track_x, track_y, track_w, track_h);

    let thumb_offset = slider_thumb_offset(track_rect, false, fill);
    let thumb_tx = ctx.alloc_transform(
        PropertyTarget::SliderThumb(ctx.panel, props.id.clone()),
        Some(props.target.tx),
        thumb_offset,
        [1.0, 1.0],
    );

    let layout = LabeledSliderProps {
        colors: ctx.colors,
        style: &style,
        label: props.label,
        readout: readout.as_str(),
        fill,
        rect,
        transform: props.target.tx,
        thumb_transform: thumb_tx,
        clip: Some(props.target.clip),
        effect: ctx.effect,
    }
    .paint(ctx.list);
    ctx.record(ElementKind::Slider, rect, Some(props.label));
    ctx.record(ElementKind::TextRun, layout.label_rect, Some(props.label));
    ctx.record(
        ElementKind::TextRun,
        layout.readout_rect,
        Some(readout.as_str()),
    );

    let track_world = Rect::new(
        layout.track_rect.x + ctx.translation[0],
        layout.track_rect.y + ctx.translation[1] - props.target.scroll_y,
        layout.track_rect.width,
        layout.track_rect.height,
    );
    ctx.slider_bindings.insert(
        (ctx.panel, props.id.clone()),
        SliderTransformBinding {
            transform_id: thumb_tx,
            track: track_world,
            vertical: false,
        },
    );

    if ctx.interactive {
        let hit_rect = Rect::new(
            rect.x + ctx.translation[0],
            rect.y + ctx.translation[1] - props.target.scroll_y,
            rect.width,
            rect.height,
        );
        ctx.hits.push(
            hit_rect,
            true,
            props.target.scroll_id,
            HitTarget::Slider {
                id: props.id,
                transform_id: thumb_tx,
                track: track_world,
                vertical: false,
                numeric: props.numeric.clone(),
                value,
            },
        );
    }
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
    let style = ctx.theme.slider_style();

    let thumb_offset = slider_thumb_offset(rect, false, fill);
    let thumb_tx = ctx.alloc_transform(
        PropertyTarget::SliderThumb(ctx.panel, id.clone()),
        Some(ctx.tx),
        thumb_offset,
        [1.0, 1.0],
    );

    let text_r = CompactSliderProps {
        colors: ctx.colors,
        style: &style,
        readout: readout_text.as_str(),
        fill,
        enabled,
        rect,
        transform: ctx.tx,
        thumb_transform: thumb_tx,
        clip: Some(ctx.clip),
        effect: ctx.effect,
    }
    .paint(ctx.list, ctx.clips);
    ctx.record(ElementKind::Slider, rect, Some(readout_text.as_str()));
    ctx.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));

    let world = rect.translate(ctx.translation[0], ctx.translation[1]);
    ctx.slider_bindings.insert(
        (ctx.panel, id.clone()),
        SliderTransformBinding {
            transform_id: thumb_tx,
            track: world,
            vertical: false,
        },
    );

    if ctx.interactive && enabled {
        ctx.hits.push(
            world,
            true,
            None,
            HitTarget::Slider {
                id,
                transform_id: thumb_tx,
                track: world,
                vertical: false,
                numeric: numeric.clone(),
                value,
            },
        );
    }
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
    let style = ctx.theme.slider_style();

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
    let thumb_offset = slider_thumb_offset(approx_track, vertical, fill);
    let thumb_tx = ctx.alloc_transform(
        PropertyTarget::SliderThumb(ctx.panel, slider_id.clone()),
        Some(ctx.tx),
        thumb_offset,
        [1.0, 1.0],
    );

    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    let track_rect = AxisSliderProps {
        colors: ctx.colors,
        style: &style,
        readout: compact.as_str(),
        fill,
        vertical,
        rect,
        radius,
        transform: ctx.tx,
        thumb_transform: thumb_tx,
        clip: Some(ctx.clip),
        effect: ctx.effect,
    }
    .paint(ctx.list);

    let track_world = track_rect.translate(ctx.translation[0], ctx.translation[1]);
    ctx.slider_bindings.insert(
        (ctx.panel, slider_id.clone()),
        SliderTransformBinding {
            transform_id: thumb_tx,
            track: track_world,
            vertical,
        },
    );

    if ctx.interactive {
        let hit_world = rect.translate(ctx.translation[0], ctx.translation[1]);
        ctx.hits.push(
            hit_world,
            true,
            None,
            HitTarget::Slider {
                id: slider_id,
                transform_id: thumb_tx,
                track: track_world,
                vertical,
                numeric,
                value,
            },
        );
    }
    true
}
