use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::widget::dial::{Dial, DialStyle};
use ctk::widget::number_field::{
    NumberFieldPolicy, NumberReadout, NumberReadoutStyle, READOUT_PAD_X,
};
use ctk::widget::range_slider::{
    RANGE_SLIDER_INSET, RangeSlider, RangeSliderLayout, RangeSliderStyle,
};
use ctk::{Border, Button, FocusRing, Interaction, PaintCtx, SliderCatalog, TextField, TypeStyle};
use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign, TextMeasureRequest, TextStyle, TextTruncate, TransformId};
use layer_ui::{NumericControl, NumericKind, NumericOperation, PANEL_CONTROL_METRICS};
use super::controls::{ToolNumberStyle, paint_toolbar_option_compact_number, paint_text_styled};

use crate::theme::{CapyMetrics, CapySlider, CapyTextInput, CapyTheme};

pub const NUMBER_ROW_HEIGHT: f32 = PANEL_CONTROL_METRICS.slider_height;
pub const NUMBER_HEADER_HEIGHT: f32 = PANEL_CONTROL_METRICS.control_height;
pub const NUMBER_DIAL_SIZE: f32 =
    PANEL_CONTROL_METRICS.slider_height - PANEL_CONTROL_METRICS.control_spacing * 2.0;
pub const NUMBER_TRACK_RIGHT_INSET: f32 = 76.0;
pub const RANGE_ROW_HEIGHT: f32 = 44.0;

const WIDE_ROW_MIN_WIDTH: f32 = 156.0;
const READOUT_MIN_WIDTH: f32 = 36.0;
const READOUT_GAP: f32 = 4.0;
const LABEL_GAP: f32 = 6.0;
const MIN_FILL_PX: f32 = 1.5;
const PEN_PLUS_GAP: f32 = 1.0;

pub fn resolve_slider_fill_and_text(numeric: &NumericControl, value: f32) -> (f32, String) {
    match numeric.resolve(f64::from(value), NumericOperation::Format) {
        Ok(resolved) => (resolved.fill as f32, resolved.text),
        Err(_) => {
            let span = (numeric.soft_max - numeric.soft_min).max(1e-6);
            let fill = ((f64::from(value) - numeric.soft_min) / span).clamp(0.0, 1.0) as f32;
            let text = format!("{:.*}", numeric.digits as usize, f64::from(value) * numeric.scale);
            (fill, text)
        }
    }
}

pub fn zero_fill(numeric: &NumericControl) -> Option<f32> {
    (numeric.soft_min < 0.0 && numeric.soft_max > 0.0).then(|| resolve_slider_fill_and_text(numeric, 0.0).0)
}

#[derive(Clone, Copy)]
pub enum NumericNode {
    Slider { track: Rect, hit: ctk::LocalHit, index: u8 },
    Readout(ctk::LocalHit),
    Standalone(Option<ctk::LocalHit>),
}

impl NumericNode {
    pub fn binding(self) -> Option<(ctk::LocalHit, u8, bool)> {
        match self {
            Self::Slider { hit, index, .. } => Some((hit, index, false)),
            Self::Readout(hit) | Self::Standalone(Some(hit)) => Some((hit, 0, true)),
            Self::Standalone(None) => None,
        }
    }

    pub fn build(self, (author, label, editable): (String, String, bool), numeric: &NumericControl, value: f32,
        bounds: Rect, loc: &layer_ui::Localizer,
    ) -> Option<(Rect, accesskit::Node)> {
        use ctk::a11y::{SliderA11ySpec, slider_node, value_input_node};
        match self {
            Self::Slider { track, .. } => {
                let slider_author = if author.is_empty() { String::new() } else { format!("{author}-slider") };
                let spec = SliderA11ySpec { author_id: &slider_author, label: &label, hit_rect: bounds, track,
                    value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step };
                Some((spec.bounds(), slider_node(&spec)))
            }
            Self::Readout(_) if !editable => None,
            Self::Readout(_) | Self::Standalone(_) => {
                let label = if matches!(self, Self::Readout(_)) { layer_ui::NumericLabels::new(&label, loc).edit } else { label };
                let mut text = resolve_slider_fill_and_text(numeric, value).1;
                if numeric.on_screen { text = format!("{text}, {}", loc.text(layer_ui::MessageId::BRUSH_SETTINGS_SCREEN_SIZE)); }
                let node = value_input_node(if editable { author } else { String::new() }, label, text, bounds, self.binding().is_some());
                Some((bounds, node))
            }
        }
    }
}

pub struct MountedNumericControl<'a> {
    pub slider: Option<(ctk::LocalHit, accesskit::NodeId, Rect, bool)>,
    pub readout: Option<(ctk::LocalHit, accesskit::NodeId)>,
    pub readout_drags_track: bool,
    pub parent: accesskit::NodeId,
    pub author: &'a str,
    pub label: &'a str,
    pub editable: bool,
    pub numeric: &'a NumericControl,
    pub value: f32,
    pub layout: NumberRowLayout,
    pub editor: Option<(&'a TextField, bool)>,
    pub enabled: bool,
    pub loc: &'a layer_ui::Localizer,
}

impl MountedNumericControl<'_> {
    pub fn mount<O: Copy + Eq + std::hash::Hash>(
        self,
        ctx: &mut PaintCtx<'_, ctk::LocalHit, O>,
        owner: O,
        clip: Rect,
        mut on_a11y: impl FnMut(accesskit::NodeId, ctk::LocalHit, bool),
    ) {
        if let Some((hit, node, track, focus)) = self.slider {
            if self.enabled {
                if focus {
                    MountedControl { hit, spec: MountedFocus::Numeric.control(node, CursorIcon::Default), shape: MountedHitShape::Rect }
                        .bind(ctx, owner, self.layout.hit_rect, clip);
                } else {
                    ctx.hit(self.layout.hit_rect, hit);
                }
            }
            if ctx.declares_a11y()
                && let Some((bounds, mut declared)) = (NumericNode::Slider { track, hit, index: 0 })
                    .build((self.author.into(), self.label.into(), self.editable), self.numeric, self.value, self.layout.hit_rect, self.loc)
            {
                if !self.enabled { declared.set_disabled(); }
                on_a11y(node, hit, false);
                ctx.a11y_owned_scrolled(Some(self.parent), node, owner, bounds, clip, || declared);
            }
        }
        if let Some((hit, node)) = self.readout {
            let editing = self.editor.is_some();
            if self.enabled {
                let focus = if editing { MountedFocus::NumericText } else { MountedFocus::Numeric };
                let cursor = if self.readout_drags_track && !editing { CursorIcon::Default } else { ctk::CursorRole::NumericReadout { editing }.icon() };
                let world = MountedControl { hit, spec: focus.control(node, cursor), shape: MountedHitShape::Rect }
                    .bind(ctx, owner, self.layout.readout_rect, clip);
                if let Some((field, _)) = self.editor {
                    field.set_node(node);
                    field.place(world);
                }
            }
            if ctx.declares_a11y() {
                let edit_label = layer_ui::NumericLabels::new(self.label, self.loc).edit;
                if let Some((field, invalid)) = self.editor {
                    on_a11y(node, hit, true);
                    ctx.a11y_owned_scrolled(Some(self.parent), node, owner, self.layout.readout_rect, clip,
                        || field.accessibility(self.author, &edit_label, self.layout.readout_rect, invalid));
                    ctx.a11y_owned_scrolled(Some(node), ctk::a11y::text_run_id(node), owner, self.layout.readout_rect, clip,
                        || field.text_run(self.layout.readout_rect));
                } else if let Some((bounds, mut declared)) = NumericNode::Readout(hit)
                    .build((self.author.into(), self.label.into(), self.editable), self.numeric, self.value, self.layout.readout_rect, self.loc)
                {
                    if !self.enabled { declared.set_disabled(); }
                    on_a11y(node, hit, true);
                    ctx.a11y_owned_scrolled(Some(self.parent), node, owner, bounds, clip, || declared);
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct NumericControlPolicy(pub NumericControl);

impl NumberFieldPolicy for NumericControlPolicy {
    fn scrub(&self, origin: f64, pixels: f64, fine: bool) -> f64 {
        self.0
            .resolve(origin, NumericOperation::Scrub { origin, pixels, fine })
            .map_or(origin, |r| r.value)
    }

    fn step(&self, current: f64, steps: f64, fine: bool) -> f64 {
        let delta = if fine { steps * 0.1 } else { steps };
        self.0
            .resolve(current, NumericOperation::Step { steps: delta })
            .map_or(current, |r| r.value)
    }

    fn parse(&self, text: &str) -> Option<f64> {
        self.0
            .resolve(0.0, NumericOperation::Expression { text: text.to_owned() })
            .ok()
            .map(|r| r.value)
    }

    fn edit_text(&self, value: f64) -> String {
        self.0
            .resolve(value, NumericOperation::Format)
            .map_or_else(|_| format!("{value}"), |r| r.edit)
    }

    fn default_value(&self) -> Option<f64> {
        self.0.default_value
    }

    fn fill_of(&self, value: f64) -> f32 {
        self.0.resolve(value, NumericOperation::Format).map_or(0.0, |r| r.fill as f32)
    }

    fn value_at(&self, current: f64, fill: f32) -> f64 { self.0.resolve_position(current, fill) }

    fn dial_scale(&self) -> f64 {
        self.0.scale
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberRowMode {
    Slider { fill: f32, zero: Option<f32>, thumb_transform: TransformId },
    Scale { fill: f32, thumb_transform: TransformId },
    Dial { degrees: f64 },
    Number,
    Compact { icon: &'static str },
    Bar { fill: f32, zero: Option<f32>, thumb: TransformId, icon: Option<&'static str> },
    ColorTrack { kind: layer_ui::ColorTrackKind, zero: Option<f32>, thumb: TransformId },
}

impl NumberRowMode {
    pub fn for_control(style: ToolNumberStyle, numeric: &NumericControl, fill: f32, value: f32, thumb: TransformId) -> Self {
        match style {
            ToolNumberStyle::Compact { icon, .. } => Self::Compact { icon },
            ToolNumberStyle::Inline => Self::Slider { fill, zero: None, thumb_transform: thumb },
            ToolNumberStyle::Bar { icon } => Self::Bar {
                fill,
                zero: zero_fill(numeric),
                thumb,
                icon,
            },
            ToolNumberStyle::ColorTrack(kind) => Self::ColorTrack {
                kind,
                zero: (numeric.min < 0.0 && numeric.max > 0.0).then(|| resolve_slider_fill_and_text(numeric, 0.0).0),
                thumb,
            },
            ToolNumberStyle::Panel => match numeric.kind {
                NumericKind::Slider => Self::Slider { fill, zero: None, thumb_transform: thumb },
                NumericKind::Dial => Self::Dial { degrees: f64::from(value) * numeric.scale },
                NumericKind::Number => Self::Number,
            },
        }
    }
}

pub(crate) const ON_SCREEN_ICON: &str = "layer-size-on-screen-symbolic";

fn number_of(readout: &str) -> &str { readout.rsplit_once(' ').map_or(readout, |(number, _)| number) }

pub(super) fn paint_on_screen_readout<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, readout: &str, [gap, width]: [f32; 2], style: TypeStyle, color: Color) {
    let side = width.min(rect.height);
    ctx.declare(Rect { width: (rect.width - gap - width).max(0.0), ..rect })
        .text(number_of(readout), style, color, TextAlign::End).text_tabular_nums(true).max_lines(Some(1)).finish();
    ctx.declare(Rect::new(rect.max_x() - side, rect.y + (rect.height - side) * 0.5, side, side)).icon(ON_SCREEN_ICON, color, Some(side)).finish();
}

pub(super) fn on_screen_unit<T, O>(ctx: &PaintCtx<'_, T, O>, font: TypeStyle, readout: &str) -> [f32; 2] {
    let width = |text: &str| ctx.measure_styled_text(TextMeasureRequest::new(text, TextStyle::from(font).with_tabular_nums(true))).width;
    [width(" "), width(readout) - width(number_of(readout)) - width(" ")]
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NumberRowLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub hit_rect: Rect,
    pub track_rect: Option<Rect>,
    pub dial_rect: Option<Rect>,
    pub on_screen_unit: Option<[f32; 2]>,
}

pub struct InlineSlider<'a> {
    pub rect: Rect,
    pub numeric: &'a NumericControl,
    pub value: f32,
    pub state: Interaction,
    pub scale: bool,
}

pub fn paint_inline_slider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slider: InlineSlider<'_>,
    thumb: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect, f32) -> TransformId,
) -> NumberRowLayout {
    let InlineSlider { rect, numeric, value, state, scale } = slider;
    let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
    let mut layout = NumberRowLayout::for_control(ctx, theme, ToolNumberStyle::Inline, rect, numeric, ("", Some(&readout)), state);
    if scale {
        let pad = theme.metrics.form.scale_pad;
        layout.track_rect = layout.track_rect.map(|track| Rect::new(track.x + pad, track.y, (track.width - 2.0 * pad).max(0.0), track.height));
    }
    let travel = if scale { layout.scale_travel(theme) } else { layout.track_rect };
    let thumb_transform = thumb(ctx, travel.unwrap_or(layout.hit_rect), fill);
    let mode = if scale { NumberRowMode::Scale { fill, thumb_transform } } else { NumberRowMode::Slider { fill, zero: None, thumb_transform } };
    NumberRow { layout, label: "", readout: &readout, mode, slider: CapySlider::Labeled, row_state: state, readout_state: state, editor: None, invalid: false }.paint(ctx, theme)
}

#[derive(Clone, Copy)]
pub struct NumberRow<'a> {
    pub layout: NumberRowLayout,
    pub label: &'a str,
    pub readout: &'a str,
    pub mode: NumberRowMode,
    pub slider: CapySlider,
    pub row_state: Interaction,
    pub readout_state: Interaction,
    pub editor: Option<&'a TextField>,
    pub invalid: bool,
}

pub fn paint_numeric_readout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str,
    state: Interaction, editor: Option<&TextField>, invalid: bool,
) {
    paint_numeric_readout_aligned(ctx, theme, rect, text, state, editor, invalid, TextAlign::End);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_numeric_readout_aligned<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str,
    state: Interaction, editor: Option<&TextField>, invalid: bool, align: TextAlign,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let text_color = if state.contains(Interaction::DISABLED) { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };
    let fill = if state.contains(Interaction::DISABLED) {
        Color::TRANSPARENT
    } else {
        theme.flat_tint(state)
    };
    let focus_ring = state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
        color: if theme.high_contrast { c.text } else { c.accent },
        width: m.border.thumb, offset: 2.0,
    });
    NumberReadout {
        input_class: CapyTextInput::Field,
        rect, text,
        style: NumberReadoutStyle {
            fill, border: Border::NONE,
            focus_ring, radius: m.radius.control, text_color, text: m.typography.body, pad_x: READOUT_PAD_X, align,
        },
        state, editor, invalid,
    }.paint(ctx, theme);
}

pub const EDITOR_PEN_HEIGHT: f32 = 24.0;
pub const EDITOR_PEN_PAD_X: f32 = 9.0;

pub struct PenDynamicsButton<'a> {
    pub rect: Rect,
    pad_x: f32,
    icon_size: f32,
    inputs: &'a [layer_ui::PenInput],
    more: Option<String>,
}
impl<'a> PenDynamicsButton<'a> {
    pub fn place<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, caption: &mut Rect, label: &str,
        details: &'a layer_ui::ToolSettingDetails) -> Option<Self> {
        Self::place_with_room(ctx, theme, caption, label, details, 2)
    }

    pub fn place_with_room<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, caption: &mut Rect, label: &str,
        details: &'a layer_ui::ToolSettingDetails, room: usize) -> Option<Self> {
        if details.dynamics.is_empty() { return None; }
        let gap = PANEL_CONTROL_METRICS.compound_spacing;
        Self::place_inputs(ctx, theme, caption, label, &details.inputs, room, (gap, gap, 14.))
    }

    pub fn place_editor<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, caption: &mut Rect, label: &str,
        details: &'a layer_ui::ToolSettingDetails) -> Option<Self> {
        if details.dynamics.is_empty() { return None; }
        let [height, pad_x, icon_size] = theme.metrics.form.editor_pen_button;
        Self::place_inputs_with_icon(ctx, theme, caption, label, &details.inputs, 3, (pad_x, 1.0, height, icon_size))
    }

    fn place_inputs<T, O>(
        ctx: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        caption: &mut Rect,
        label: &str,
        inputs: &'a [layer_ui::PenInput],
        room: usize,
        (pad_x, lead_gap, height): (f32, f32, f32),
    ) -> Option<Self> {
        Self::place_inputs_with_icon(ctx, theme, caption, label, inputs, room, (pad_x, lead_gap, height, 14.))
    }

    fn place_inputs_with_icon<T, O>(
        ctx: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        caption: &mut Rect,
        label: &str,
        inputs: &'a [layer_ui::PenInput],
        room: usize,
        (pad_x, lead_gap, height, icon_size): (f32, f32, f32, f32),
    ) -> Option<Self> {
        let shown = inputs.len().min(room);
        let more = (shown < inputs.len()).then(|| format!("+{}", inputs.len() - shown));
        let gap = PANEL_CONTROL_METRICS.compound_spacing;
        let content_width = if inputs.is_empty() {
            icon_size + PEN_PLUS_GAP + ctx.measure_text("+", theme.metrics.typography.caption, None).width.ceil()
        } else {
            let icon_count = shown as f32;
            icon_count * icon_size + (icon_count - 1.) * gap
                + more.as_ref().map_or(0., |n| ctx.measure_text(n, theme.metrics.typography.caption, None).width.ceil() + gap)
        };
        let width = 2. * pad_x + content_width.max(theme.metrics.icon.md);
        let natural = ctx.measure_text(label, theme.metrics.typography.body, None).width.ceil();
        if caption.width < width + lead_gap { return None; }
        caption.width = natural.min(caption.width - width - lead_gap);
        let rect = Rect::new(
            caption.max_x() + lead_gap,
            caption.y + ((caption.height - height) * 0.5).round(),
            width,
            height,
        );
        Some(Self { rect, pad_x, icon_size, inputs: &inputs[..shown], more })
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, state: Interaction,
        mut record: impl FnMut(super::ElementKind, Rect, Option<&str>)) {
        use super::ElementKind;
        let dim = if theme.high_contrast { 0.90 } else { 0.55 };
        let opacity = if self.inputs.is_empty() { dim * theme.metrics.form.pen_add_opacity } else { dim };
        let ink = theme.palette.text.with_alpha(opacity);
        let fill = theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16);
        if state.is_hovered() || state.is_pressed() || state.is_focus_visible() {
            let ring = state.is_focus_visible().then_some(FocusRing { color: theme.palette.accent, width: theme.metrics.border.thumb, offset: 2. });
            ctx.declare(self.rect).radius(theme.metrics.radius.control).fill(fill).focus_ring(ring).finish();
        }
        let gap = PANEL_CONTROL_METRICS.compound_spacing;
        let icon_y = self.rect.y + ((self.rect.height - self.icon_size) * 0.5).round();
        let text_h = theme.metrics.typography.caption.line_height.min(self.rect.height);
        let text_y = self.rect.y + ((self.rect.height - text_h) * 0.5).round();
        let mut x = self.rect.x + self.pad_x;
        if self.inputs.is_empty() {
            let r = Rect::new(x, icon_y, self.icon_size, self.icon_size);
            ctx.declare(r).icon("layer-pen-symbolic", ink, None).finish();
            record(ElementKind::Icon, r, Some("layer-pen-symbolic"));
            let plus_x = r.max_x() + PEN_PLUS_GAP;
            let plus_r = Rect::new(plus_x, text_y, (self.rect.max_x() - plus_x - self.pad_x).max(0.), text_h);
            super::controls::paint_text_styled(ctx, plus_r, "+", theme.metrics.typography.caption, ink, TextAlign::Start, Some(1));
            record(ElementKind::TextRun, plus_r, Some("+"));
            return;
        }
        for input in self.inputs {
            let icon = input.icon();
            let r = Rect::new(x, icon_y, self.icon_size, self.icon_size);
            ctx.declare(r).icon(icon, ink, None).finish();
            record(ElementKind::Icon, r, Some(icon));
            x = r.max_x() + gap;
        }
        if let Some(more) = &self.more {
            let r = Rect::new(x, text_y, (self.rect.max_x() - x - self.pad_x).max(0.), text_h);
            super::controls::paint_text_styled(ctx, r, more, theme.metrics.typography.caption, ink, TextAlign::Start, Some(1));
            record(ElementKind::TextRun, r, Some(more));
        }
    }
}

pub struct PanelPopover { pub outline: ctk_scene::PopupOutline, pub content: Rect }

impl PanelPopover {
    fn paint<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect, width: f32, height: f32) -> Self {
        let menu = theme.popup_menu_style(crate::CapyMenu::Button, None);
        let inset = theme.metrics.spacing.panel_inset + menu.surface.border.width;
        let surface = ctk::PopoverSurface::place(opener, ctk_scene::Size::new(width + inset*2., height + inset*2.),
            viewport, theme.metrics.spacing.panel_inset, &menu);
        ctx.record_damage(surface.ink_bounds(&menu).intersect(viewport));
        surface.paint(ctx, &menu);
        Self { outline: surface.outline, content: surface.outline.rect.expand(-inset) }
    }

    pub fn number<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect) -> Self {
        let mut p = Self::paint(ctx, theme, opener, viewport, 220. + 24., theme.metrics.slider_row_height() + 24.);
        p.content = p.content.expand(-12.);
        p
    }

    pub fn titled_width(viewport: Rect) -> (f32, f32) {
        let width = 284.0_f32.min((viewport.width - 24.0).max(220.0));
        (width, (width - 20.0).max(160.0))
    }

    pub fn titled<T, O>(
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        opener: Rect,
        viewport: Rect,
        title: &str,
        width: f32,
        body_height: f32,
    ) -> (Self, Rect) {
        let m = &theme.metrics;
        let header_h = m.typography.header.line_height.max(m.control_height);
        let max_body = (viewport.height - 120.0).max(m.control_height * 2.0);
        let clamped = body_height.min(max_body).max(m.control_height);
        let width = width.min((viewport.width - 24.0).max(220.0));
        let surface = Self::paint(ctx, theme, opener, viewport, width, 10.0 + header_h + m.spacing.md + clamped + 10.0);
        let c = surface.content;
        let heading = Rect::new(
            c.x + 10.0,
            c.y + 10.0 + (header_h - m.typography.header.line_height) * 0.5,
            (c.width - 20.0).max(0.0),
            m.typography.header.line_height,
        );
        paint_text_styled(ctx, heading, title, m.typography.header, theme.palette.text, TextAlign::Start, Some(1));
        let body_y = c.y + 10.0 + header_h + m.spacing.md;
        let body_h = (c.max_y() - body_y - 10.0).max(0.0).min(clamped);
        let body = Rect::new(c.x + 10.0, body_y, (c.width - 20.0).max(0.0), body_h);
        (surface, body)
    }
}

pub struct PenDynamicsPopover {
    pub outline: ctk_scene::PopupOutline,
    pub rows: Rect,
    pub rows_height: f32,
    footer: Rect,
    first: Rect,
    label_width: f32,
    pitch: f32,
}
impl PenDynamicsPopover {
    pub fn paint<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect,
        title: &str, setting: &layer_ui::ToolSetting, link: Option<&str>) -> Self {
        let m = &theme.metrics;
        let two_lines = if setting.details.dynamics.iter().any(|d| !d.range.is_empty()) { m.typography.body.line_height + m.typography.caption.line_height } else { 0. };
        let pitch = (m.control_height + m.spacing.sm).max(two_lines + m.spacing.md);
        let lead = ((two_lines - m.control_height) * 0.5).max(0.);
        let header = m.typography.header.line_height + m.spacing.sm + m.typography.caption.line_height + m.spacing.md + lead;
        let footer_height = if link.is_some() { pitch } else { 0. };
        let height = 10. + header + setting.details.dynamics.len() as f32 * pitch - m.spacing.sm + footer_height + 12.;
        let width = (if link.is_some() { 346.0_f32 } else { 280.0 + 24.0 }).min((viewport.width - 2.0 * (m.spacing.panel_inset + 12.0)).max(220.0));
        let surface = PanelPopover::paint(ctx, theme, opener, viewport, width, height);
        let content = surface.content;
        let line = |y, height| Rect::new(content.x + 12., y, (content.width - 24.).max(0.), height);
        let heading = line(content.y + 10., m.typography.header.line_height);
        let sub = line(heading.max_y() + m.spacing.sm, m.typography.caption.line_height);
        super::controls::paint_text_styled(ctx, heading, title, m.typography.header, theme.palette.text, TextAlign::Start, Some(1));
        super::controls::paint_text_styled(ctx, sub, &setting.label, m.typography.caption, theme.palette.secondary_text, TextAlign::Start, Some(1));
        let first = line(sub.max_y() + m.spacing.md + lead, m.control_height);
        let max_label = ctx.measure_text("0", m.typography.body, None).width * 14.;
        let dynamics = &setting.details.dynamics;
        let label_width = dynamics.iter().flat_map(|d| [(&d.name, m.typography.body), (&d.range, m.typography.caption)])
            .map(|(text, style)| ctx.measure_text(text, style, None).width.ceil()).fold(0., f32::max).min(max_label).min(first.width);
        let bottom = content.max_y() - 12. - if link.is_some() { m.control_height } else { 0. };
        let rows_height = lead + dynamics.len() as f32 * pitch - if link.is_some() { 0. } else { m.spacing.sm };
        let rows = Rect::new(content.x, first.y - lead, content.width, (bottom - first.y + lead).clamp(0., rows_height));
        let footer_width = link.map_or(0., |link| ctx.measure_text(link, m.typography.body, None).width.ceil() + m.spacing.sm * 3. + m.icon.chevron);
        let footer = Rect { y: rows.max_y(), width: footer_width, ..first.translate(-m.spacing.sm, 0.) };
        Self { outline: surface.outline, rows, rows_height, footer, first, label_width, pitch }
    }
    pub fn paint_labels<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, setting: &layer_ui::ToolSetting) {
        let m = &theme.metrics;
        for (i, d) in setting.details.dynamics.iter().enumerate() {
            let label = Rect { width: self.label_width, ..self.first.translate(0., i as f32 * self.pitch) };
            let two_lines = m.typography.body.line_height + m.typography.caption.line_height;
            let line = if d.range.is_empty() { label } else { Rect { y: label.y + (label.height - two_lines) * 0.5, height: m.typography.body.line_height, ..label } };
            paint_text_styled(ctx, line, &d.name, m.typography.body, theme.palette.text, TextAlign::Start, Some(1));
            if !d.range.is_empty() {
                let range = Rect { y: line.max_y(), height: m.typography.caption.line_height, ..line };
                paint_text_styled(ctx, range, &d.range, m.typography.caption, theme.palette.secondary_text, TextAlign::Start, Some(1));
            }
        }
    }
    pub fn mount_link<O: Copy + Eq + std::hash::Hash>(&self, ctx: &mut PaintCtx<'_, ctk::LocalHit, O>, theme: &CapyTheme, link: &str,
        (hit, id, state): (ctk::LocalHit, accesskit::NodeId, Interaction), (owner, parent, clip): (O, accesskit::NodeId, Rect)) {
        let m = &theme.metrics;
        let border = if state.is_focus_visible() { Border::new(theme.palette.accent, m.border.selected) } else { Border::NONE };
        ctx.declare(self.footer).radii(Radii::uniform(m.radius.control)).fill(theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)).border(border).finish();
        let icon = Rect::new(self.footer.max_x() - m.spacing.sm - m.icon.chevron, self.footer.y + (self.footer.height - m.icon.chevron) * 0.5, m.icon.chevron, m.icon.chevron);
        let text = Rect { x: self.footer.x + m.spacing.sm, width: icon.x - self.footer.x - m.spacing.sm * 2., ..self.footer };
        paint_text_styled(ctx, text, link, m.typography.body, theme.palette.secondary_text, TextAlign::Start, Some(1));
        ctx.declare(icon).icon("go-next-symbolic", theme.palette.secondary_text, Some(m.icon.chevron)).finish();
        MountedControl { hit, spec: MountedFocus::Button.control(id, CursorIcon::Default), shape: MountedHitShape::Rect }.bind(ctx, owner, self.footer, clip);
        if ctx.declares_a11y() {
            ctx.a11y_owned_scrolled(Some(parent), id, owner, self.footer, clip, || {
                let mut node = ctk::a11y::labeled_node(accesskit::Role::Button, "", link, Some(self.footer));
                ctk::a11y::set_click_enabled(&mut node, true);
                node
            });
        }
    }
    pub fn row(&self, m: &CapyMetrics, idx: usize) -> Rect {
        let before = (self.label_width + m.spacing.md).min(self.first.width);
        Rect { x: self.first.x + before, width: self.first.width - before, ..self.first.translate(0., idx as f32 * self.pitch) }
    }
}

pub struct SettingsBarPopoverRow {
    pub row: Rect, pub eye: Rect, pub icon: Rect, pub label: Rect, pub control: Rect, pub grip: Rect,
}

impl SettingsBarPopoverRow {
    pub fn square_control(&self) -> Rect {
        Rect::new(self.control.x, self.control.y, self.control.height, self.control.height)
    }
}

#[derive(Clone, Copy)]
pub struct SettingsBarEditAction<'a> {
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub changed: bool,
}

#[derive(Clone, Copy, Default)]
pub struct SettingsBarPopoverOptions<'a> {
    pub has_position: bool,
    pub touch_targets: bool,
    pub has_toggle: bool,
    pub edit: Option<SettingsBarEditAction<'a>>,
    pub bottom_extra: f32,
}

pub struct SettingsBarPopover {
    pub outline: ctk_scene::PopupOutline,
    pub reset: Rect,
    pub list: Rect,
    pub divider: Option<Rect>,
    pub position_row: Option<Rect>,
    pub toggle: Option<Rect>,
    pub edit: Option<Rect>,
    pub content_height: f32,
    pub body_height: f32,
    pub pitch: f32,
    row_height: f32,
    touch_targets: bool,
}

impl SettingsBarPopover {
    pub const WIDTH: f32 = 455.0;
    const TOUCH_TARGET: f32 = 44.0;

    pub fn target(&self, rect: Rect) -> Rect {
        if !self.touch_targets { return rect; }
        let (w, h) = (rect.width.max(Self::TOUCH_TARGET), rect.height.max(Self::TOUCH_TARGET));
        Rect::new(rect.x - (w - rect.width) * 0.5, rect.y - (h - rect.height) * 0.5, w, h)
    }

    pub fn phone_header_band(theme: &CapyTheme) -> f32 {
        let m = &theme.metrics;
        m.drawer.padding + m.typography.header.line_height.max(m.control_height)
    }

    fn metrics(m: &CapyMetrics, count: usize, options: SettingsBarPopoverOptions<'_>) -> (f32, f32, f32, f32, f32, f32) {
        let (row_height, pitch) = (m.control_height + m.spacing.sm + 2.0, m.control_height + m.spacing.md + 2.0);
        let content_height = if count == 0 { 0.0 } else { count as f32 * pitch - (pitch - row_height) };
        let header_h = m.typography.header.line_height.max(m.control_height);
        let has_section = options.has_position || options.has_toggle;
        let divider_h = if has_section { m.spacing.md + 1.0 + m.spacing.sm } else { 0.0 };
        let pos_h = if !options.has_position { 0.0 } else if options.touch_targets { 88.0 } else { m.control_height };
        let between_h = if options.has_position && options.has_toggle { m.spacing.xs } else { 0.0 };
        let toggle_h = if options.has_toggle { m.control_height } else { 0.0 };
        let body_height = content_height + divider_h + pos_h + between_h + toggle_h + options.bottom_extra.max(0.0);
        (row_height, pitch, content_height, header_h, pos_h, body_height)
    }

    pub fn natural_height(m: &CapyMetrics, pad_y: f32, count: usize, options: SettingsBarPopoverOptions<'_>) -> f32 {
        let (_, _, _, header_h, _, body_height) = Self::metrics(m, count, options);
        pad_y + header_h + m.spacing.md + body_height + pad_y
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect, title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>) -> Self {
        let height = Self::natural_height(&theme.metrics, 10.0, count, options);
        let width = Self::WIDTH.min((viewport.width - 24.0).max(240.0));
        let surface = PanelPopover::paint(ctx, theme, opener, viewport, width, height);
        Self {
            outline: surface.outline,
            ..Self::paint_in(ctx, theme, surface.content, 10.0, 8.0, [10.0; 2], title, reset_label, count, options)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_in<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, c: Rect,
        pad_x: f32, list_pad_x: f32, [pad_y, pad_bottom]: [f32; 2],
        title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>,
    ) -> Self {
        let m = &theme.metrics;
        let (row_height, pitch, content_height, header_h, pos_h, body_height) = Self::metrics(m, count, options);
        let has_section = options.has_position || options.has_toggle;
        let button_y = c.y + pad_y + (header_h - m.control_height) * 0.5;
        let edit = options.edit.map(|edit| {
            let w = super::controls::tool_action_button_width(ctx, theme, edit.icon, edit.label, true, edit.changed);
            Rect::new(c.max_x() - pad_x - w, button_y, w, m.control_height)
        });
        let reset_w = theme.button_natural_width(crate::CapyButton::Ghost, ctx.tone, |s| ctx.measure_text(reset_label, s, None).width.ceil());
        let reset_end = edit.map_or(c.max_x() - pad_x, |edit| edit.x - m.spacing.sm);
        let reset = Rect::new(reset_end - reset_w, button_y, reset_w, m.control_height);
        let heading = Rect::new(c.x + pad_x, c.y + pad_y + (header_h - m.typography.header.line_height) * 0.5, (reset.x - m.spacing.sm - (c.x + pad_x)).max(0.0), m.typography.header.line_height);
        paint_text_styled(ctx, heading, title, m.typography.header, theme.palette.text, TextAlign::Start, Some(1));
        let body_y = c.y + pad_y + header_h + m.spacing.md;
        let list = Rect::new(c.x + list_pad_x, body_y, (c.width - list_pad_x * 2.0).max(0.0), (c.max_y() - body_y - pad_bottom).max(0.0));
        let mut cursor_y = list.y + content_height;
        let divider = has_section.then(|| {
            let div_y = cursor_y + m.spacing.md;
            let div = Rect::new(c.x + pad_x, div_y, (c.width - pad_x * 2.0).max(0.0), 1.0);
            cursor_y = div_y + 1.0 + m.spacing.sm;
            div
        });
        let position_row = options.has_position.then(|| {
            let r = Rect::new(c.x + list_pad_x, cursor_y, (c.width - list_pad_x * 2.0).max(0.0), pos_h);
            cursor_y = r.max_y();
            r
        });
        if options.has_position && options.has_toggle {
            cursor_y += m.spacing.xs;
        }
        let toggle = options.has_toggle.then(|| Rect::new(c.x + list_pad_x, cursor_y, (c.width - list_pad_x * 2.0).max(0.0), m.control_height));
        Self { outline: ctk_scene::PopupOutline::rectangular(c), reset, list, divider, position_row, toggle, edit, content_height, body_height, pitch, row_height, touch_targets: options.touch_targets }
    }

    pub fn paint_divider<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        if let Some(div) = self.divider {
            ctx.declare(div).fill(theme.palette.divider).finish();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_position_row<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, label: &str, active: usize, states: [Interaction; 6], touch_targets: bool,
    ) -> [Rect; 6] {
        let (m, c) = (&theme.metrics, &theme.palette);
        let (gap, mark_w) = (2.0, 18.0);
        let mark_h = ((m.control_height - gap) * 0.5).floor().max(6.0);
        let (hit_w, hit_h, hit_gap) = if touch_targets { (Self::TOUCH_TARGET, Self::TOUCH_TARGET, 0.0) } else { (mark_w, mark_h, gap) };
        let x0 = (row.max_x() - if touch_targets { 0.0 } else { 2.0 } - (3.0 * hit_w + 2.0 * hit_gap)).max(row.x);
        let y0 = row.y + (row.height - (2.0 * hit_h + hit_gap)) * 0.5;
        let hits = std::array::from_fn(|i| Rect::new(x0 + (i % 3) as f32 * (hit_w + hit_gap), y0 + (i / 3) as f32 * (hit_h + hit_gap), hit_w, hit_h));
        let text_x = Self::columns(theme, row, true).label.x;
        let lh = m.typography.body.line_height.min(row.height);
        let text_r = Rect::new(text_x, row.y + (row.height - lh) * 0.5, (hits[0].x - m.spacing.md - text_x).max(0.0), lh);
        paint_text_styled(ctx, text_r, label, m.typography.body, c.text, TextAlign::Start, Some(1));
        for (i, (&hit, state)) in hits.iter().zip(states).enumerate() {
            let cell = if touch_targets {
                Rect::new(hit.x + ((hit.width - mark_w) * 0.5).floor(), hit.y + ((hit.height - mark_h) * 0.5).floor(), mark_w, mark_h)
            } else {
                hit
            };
            let selected = i == active;
            let fill = if selected { c.accent } else if state.is_pressed() { c.control_active } else if state.is_hovered() { c.control_hover } else { c.control_fill };
            let border = if selected && theme.high_contrast { Border::new(c.accent_fg, m.border.standard) }
                else if theme.high_contrast { theme.high_contrast_border() }
                else if selected { Border::NONE } else { Border::new(c.border, m.border.standard) };
            let focus = ctk::ButtonCatalog::button_style(theme, crate::CapyButton::Ghost, ctx.tone, state).focus_ring;
            let radius = m.radius.control.min(cell.height * 0.35);
            ctx.declare(cell).radius(radius).fill(fill).border(border).focus_ring(focus).finish();
        }
        hits
    }

    pub fn paint_edit<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, edit: SettingsBarEditAction<'_>, state: Interaction) {
        let _ = super::controls::paint_tool_action_button(ctx, theme, rect, edit.icon, edit.label, true, edit.changed, state);
    }

    pub fn paint_reset<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str, state: Interaction) {
        let _ = Button::new(crate::CapyButton::Ghost, rect).label(label).state(state).paint(ctx, theme);
    }

    pub fn paint_toggle<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, checked: bool, label: &str, state: Interaction) {
        let columns = Self::columns(theme, row, true);
        let style = ctk::CheckboxCatalog::checkbox_style(theme, crate::CapyCheckbox::Standard, ctx.tone, state.with(Interaction::SELECTED, checked));
        let side = style.box_size.min(row.height);
        let box_x = columns.eye.x + (columns.eye.width - side) * 0.5;
        ctk::Checkbox { class: crate::CapyCheckbox::Standard, rect: Rect::new(box_x, row.y, side, row.height), checked, label: None, state }.paint(ctx, theme);
        let text_r = Rect::new(columns.label.x, row.y + (row.height - style.label_text.line_height) * 0.5, (row.max_x() - columns.label.x).max(0.0), style.label_text.line_height);
        ctx.declare(text_r).text(label, style.label_text, style.label_color, TextAlign::Start).max_lines(Some(1)).finish();
    }

    pub fn paint_check<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, checked: bool, state: Interaction) {
        ctk::Checkbox {
            class: crate::CapyCheckbox::Compact,
            rect,
            checked,
            label: None,
            state,
        }
        .paint(ctx, theme);
    }

    pub fn row(&self, theme: &CapyTheme, idx: usize, has_icon: bool) -> SettingsBarPopoverRow {
        Self::columns(theme, Rect::new(self.list.x, self.list.y + idx as f32 * self.pitch, self.list.width, self.row_height), has_icon)
    }

    fn columns(theme: &CapyTheme, row: Rect, has_icon: bool) -> SettingsBarPopoverRow {
        let m = &theme.metrics;
        let (gap, h) = (m.spacing.sm, m.control_height.min(row.height));
        let cy = row.y + (row.height - h) * 0.5;
        let eye = Rect::new(row.x, cy, m.form.eye_width, h);
        let grip = Rect::new(row.max_x() - m.form.grip_width, cy, m.form.grip_width, h);
        let control_w = (146.0_f32).min((row.width * 0.44).max(96.0));
        let control = Rect::new((grip.x - gap - control_w).max(eye.max_x() + gap), cy, control_w, h);
        let mut lx = eye.max_x() + gap;
        let icon = if has_icon {
            let r = Rect::new(lx, row.y + (row.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
            lx = r.max_x() + gap;
            r
        } else { Rect::ZERO };
        let lh = m.typography.body.line_height.min(row.height);
        let label = Rect::new(lx, row.y + (row.height - lh) * 0.5, (control.x - m.spacing.md - lx).max(0.0), lh);
        SettingsBarPopoverRow { row, eye, icon, label, control, grip }
    }

    pub fn paint_row_meta<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: &SettingsBarPopoverRow, icon: Option<&'static str>, label: &str, visible: bool, dragged: bool) {
        let fg = if dragged { theme.palette.text.with_alpha(theme.metrics.form.drag_source_opacity) }
            else if visible { theme.palette.text } else { theme.palette.secondary_text };
        if let Some(icon) = icon && !row.icon.is_empty() {
            ctx.declare(row.icon).icon(icon, fg, Some(theme.metrics.icon.md)).finish();
        }
        if !row.label.is_empty() {
            paint_text_styled(ctx, row.label, label, theme.metrics.typography.body, fg, TextAlign::Start, Some(1));
        }
    }
}

impl NumberRowLayout {
    pub(crate) fn scale_knob(&self, theme: &CapyTheme) -> f32 { theme.metrics.icon.md + 2.0 * theme.metrics.border.standard }

    pub(crate) fn scale_travel(&self, theme: &CapyTheme) -> Option<Rect> {
        let inset = (self.scale_knob(theme) + 2.0 * theme.metrics.form.scale_knob_margin) * 0.5;
        self.track_rect.map(|track| Rect::new(track.x + inset, track.y, (track.width - 2.0 * inset).max(0.0), track.height))
    }

    fn inline<T, O>(ctx: &PaintCtx<'_, T, O>, rect: Rect, theme: &CapyTheme, numeric: &NumericControl) -> Self {
        let (font, gap) = (theme.metrics.typography.body, theme.metrics.spacing.md.min(rect.width));
        let style = TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
        let text_width = numeric.width_samples(false).iter().fold(READOUT_MIN_WIDTH, |width, sample|
            width.max(ctx.measure_styled_text(TextMeasureRequest::new(sample, style)).width.ceil()));
        let value_width = (text_width + READOUT_PAD_X * 2.).min(rect.width - gap);
        let hit_rect = Rect::new(rect.x, rect.y, rect.width - value_width - gap, rect.height);
        let track = Rect::new(hit_rect.x, hit_rect.y + (hit_rect.height - 4.) * 0.5, hit_rect.width, 4.);
        Self { hit_rect, track_rect: Some(track),
            readout_rect: Rect::new(hit_rect.max_x() + gap, rect.y, value_width, rect.height), ..Self::default() }
    }

    fn with_on_screen_unit<T, O>(self, ctx: &PaintCtx<'_, T, O>, font: TypeStyle, numeric: &NumericControl, readout: Option<&str>) -> Self {
        Self { on_screen_unit: readout.filter(|_| numeric.on_screen).map(|text| on_screen_unit(ctx, font, text)), ..self }
    }

    pub fn brush_setting<T, O>(ctx: &PaintCtx<'_, T, O>, rect: Rect, theme: &CapyTheme, numeric: &NumericControl, readout: Option<&str>) -> Self {
        let m = &theme.metrics;
        let width = readout.map_or(68.0, |text| {
            let font = m.typography.body;
            let style = TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
            ctx.measure_styled_text(TextMeasureRequest::new(text, style)).width + 2.0 * READOUT_PAD_X
        });
        Self::slider_row(rect, theme, m.form.brush_slider_slots, width).with_on_screen_unit(ctx, m.typography.body, numeric, readout)
    }

    fn slider_row(rect: Rect, theme: &CapyTheme, slots: ctk::SliderRowSlots, natural: f32) -> Self {
        let readout_w = natural.ceil().min((rect.width - READOUT_GAP).max(0.0));
        let layout = ctk::LabeledSliderLayout::row(rect, slots, theme.metrics.typography.body.line_height, 4.0, Some(readout_w));
        let label_rect = Rect { width: (layout.readout_rect.x - rect.x).max(0.), ..layout.label_rect };
        Self { label_rect, readout_rect: layout.readout_rect, track_rect: Some(layout.track_rect),
            hit_rect: layout.row_track_hit(rect, slots), ..Self::default() }
    }

    pub(crate) fn panel(rect: Rect, theme: &CapyTheme, kind: NumericKind, natural: f32) -> NumberRowLayout {
        let m = &theme.metrics;
        if kind == NumericKind::Slider {
            return Self::slider_row(rect, theme, m.slider_row_slots(), natural);
        }
        let readout_w = natural.ceil().min((rect.width - READOUT_GAP).max(0.0));
        let is_dial = kind == NumericKind::Dial;
        let header_h = m.control_height.min(rect.height);
        let dial_size = m.drawer_scaled(NUMBER_DIAL_SIZE);
        let readout_col = if rect.width >= WIDE_ROW_MIN_WIDTH { NUMBER_TRACK_RIGHT_INSET }
            else { (rect.width * 0.42).clamp(READOUT_MIN_WIDTH.min(rect.width * 0.5), NUMBER_TRACK_RIGHT_INSET) };
        let dial_reserve = if is_dial { dial_size + m.spacing.sm } else { 0.0 };
        let label_h = m.typography.body.line_height.min(header_h);
        let label_y = rect.y + (rect.height - label_h) * 0.5;
        let label_w = (rect.width - readout_col - dial_reserve - LABEL_GAP).max(12.0);
        let readout_y = rect.y + (rect.height - header_h) * 0.5;
        let readout_rect = Rect::new(rect.max_x() - readout_w, readout_y, readout_w, header_h);
        let dial_rect = is_dial.then(|| {
            let side = dial_size.min(rect.height);
            Rect::new(
                (rect.max_x() - readout_col - side).max(rect.x),
                rect.y + (rect.height - side) * 0.5,
                side,
                side,
            )
        });
        NumberRowLayout {
            label_rect: Rect::new(rect.x, label_y, label_w, label_h),
            readout_rect, dial_rect, hit_rect: rect, ..Self::default()
        }
    }

    pub fn for_control<T, O>(
        ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, style: ToolNumberStyle, rect: Rect,
        numeric: &NumericControl, (_label, readout): (&str, Option<&str>), _state: Interaction,
    ) -> Self {
        match style {
            ToolNumberStyle::Inline => Self::inline(ctx, rect, theme, numeric),
            ToolNumberStyle::Panel => {
                let width = readout.map_or(68.0, |text| {
                    let font = theme.metrics.typography.body;
                    let style = TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
                    ctx.measure_styled_text(TextMeasureRequest::new(text, style)).width + 2.0 * READOUT_PAD_X
                });
                Self::panel(rect, theme, numeric.kind, width).with_on_screen_unit(ctx, theme.metrics.typography.body, numeric, readout)
            }
            ToolNumberStyle::Compact { .. } => Self { readout_rect: rect, track_rect: Some(rect), hit_rect: rect, ..Self::default() }
                .with_on_screen_unit(ctx, theme.metrics.typography.xs, numeric, readout),
            ToolNumberStyle::Bar { icon } => {
                let m = &theme.metrics;
                let pad_x = m.spacing.md + m.spacing.xs;
                let track = super::header::canvas_bar_control_rect(rect, theme);
                let min_lead = if icon.is_some() { pad_x + m.icon.md + m.spacing.sm } else { pad_x + m.spacing.lg };
                let readout_rect = readout.map_or(track, |text| {
                    let ts = TextStyle::new(m.typography.label.size).with_weight(m.typography.label.weight).with_tabular_nums(true);
                    let text_w = ctx.measure_styled_text(TextMeasureRequest::new(text, ts)).width.ceil();
                    let max_w = (track.width - min_lead).max(text_w + pad_x).min(track.width);
                    let w = (text_w + pad_x + READOUT_PAD_X).min(max_w);
                    Rect::new(track.max_x() - w, track.y, w, track.height)
                });
                Self { readout_rect, track_rect: Some(track), hit_rect: track, ..Self::default() }.with_on_screen_unit(ctx, m.typography.label, numeric, readout)
            }
            ToolNumberStyle::ColorTrack(_) => {
                let (strip_hit, readout_rect) = super::header::canvas_bar_color_track_rects(rect, theme, numeric);
                let travel = super::header::color_track_travel_rect(strip_hit);
                Self { readout_rect, track_rect: Some(travel), hit_rect: strip_hit, ..Self::default() }
            }
        }
    }
}

impl NumberRow<'_> {
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
    ) -> NumberRowLayout {
        let layout = self.layout;
        let idle_readout = if self.editor.is_none() { self.readout } else { "" };
        match self.mode {
            NumberRowMode::Compact { icon } => paint_toolbar_option_compact_number(ctx, theme, layout.hit_rect, icon, (idle_readout, layout.on_screen_unit), self.row_state),
            NumberRowMode::Bar { fill, zero, thumb, icon } => {
                let (m, c) = (&theme.metrics, &theme.palette);
                let disabled = self.row_state.contains(Interaction::DISABLED);
                let track = layout.track_rect.expect("bar slider track");
                let radii = Radii::uniform(m.radius.control.min(track.height * 0.5));
                let style = theme.slider_style(self.slider, ctx.tone, self.row_state);
                let trough_alpha = if theme.high_contrast { 0.12 } else { 0.08 };
                let fill_alpha = if theme.high_contrast { 0.22 } else { 0.13 };
                let trough = theme.state_tint(c.text.with_alpha(trough_alpha), self.row_state, 0.05, 0.09);
                ctx.declare(track).radii(radii).fill(trough).border(style.track_border).focus_ring(style.focus_ring).finish();
                let filled = c.text.with_alpha(if disabled { fill_alpha * m.form.disabled_opacity } else { fill_alpha });
                ctx.with_clip(track, radii, |ctx| if let Some(z) = zero {
                    let (zx, vx) = (track.x + track.width * z.clamp(0.0, 1.0), track.x + track.width * fill.clamp(0.0, 1.0));
                    if (vx - zx).abs() >= 1.0 { ctx.declare(Rect::new(zx.min(vx), track.y, (vx - zx).abs(), track.height)).fill(filled).finish(); }
                    ctx.declare(Rect::new(zx - 0.5, track.y + 4.0, 1.0, (track.height - 8.0).max(2.0))).fill(c.text.with_alpha(0.35)).finish();
                } else {
                    ctx.with_transform(thumb, |ctx| ctx.declare(track.translate(-track.width, 0.0)).fill(filled).finish());
                });
                let fg = if disabled { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };
                let pad_x = m.spacing.md + m.spacing.xs;
                let lh = m.typography.label.line_height.min(track.height);
                let ty = track.y + (track.height - lh) * 0.5;
                if self.editor.is_none() {
                    if let Some(icon) = icon {
                        ctx.declare(Rect::new(track.x + pad_x, track.y + (track.height - m.icon.md) * 0.5, m.icon.md, m.icon.md)).icon(icon, fg, Some(m.icon.md)).finish();
                    } else {
                        let label_right = if self.readout_state.is_focus_visible() {
                            layout.readout_rect.x
                        } else {
                            let ts = TextStyle::new(m.typography.label.size)
                                .with_weight(m.typography.label.weight)
                                .with_tabular_nums(true);
                            let readout_w = ctx.measure_styled_text(TextMeasureRequest::new(self.readout, ts).with_max_lines(Some(1))).width.ceil();
                            track.max_x() - pad_x - readout_w
                        };
                        paint_text_styled(ctx, Rect::new(track.x + pad_x, ty, (label_right - track.x - pad_x - m.spacing.sm).max(0.0), lh), self.label, m.typography.label, fg, TextAlign::Start, Some(1));
                    }
                    let value = Rect::new(layout.readout_rect.x, ty, (layout.readout_rect.width - pad_x).max(0.0), lh);
                    match layout.on_screen_unit {
                        Some(unit) => paint_on_screen_readout(ctx, value, self.readout, unit, m.typography.label, fg),
                        None => { ctx.declare(value).text(self.readout, m.typography.label, fg, TextAlign::End).text_tabular_nums(true).max_lines(Some(1)).finish(); }
                    }
                }
            }
            NumberRowMode::ColorTrack { kind, zero, thumb } => {
                let travel = layout.track_rect.expect("color track travel");
                super::header::paint_canvas_bar_color_track(
                    ctx,
                    theme,
                    super::header::ColorTrackDraw {
                        strip_hit: layout.hit_rect,
                        travel,
                        readout_rect: layout.readout_rect,
                        kind,
                        zero,
                        thumb,
                        readout: idle_readout,
                        state: self.row_state,
                    },
                );
            }
            _ => return self.paint_panel(ctx, theme),
        }
        if self.editor.is_some() || self.readout_state.is_focus_visible() {
            let text = if self.editor.is_some() { self.readout } else { "" };
            paint_numeric_readout(ctx, theme, layout.readout_rect, text, self.readout_state, self.editor, self.invalid);
        }
        layout
    }

    pub fn inventory(&self, rect: Rect, mut record: impl FnMut(super::ElementKind, Rect, Option<&str>)) {
        use super::ElementKind as E;
        match self.mode {
            NumberRowMode::Compact { .. } => record(E::Slider, rect, Some(self.readout)),
            NumberRowMode::Bar { .. } | NumberRowMode::ColorTrack { .. } => record(E::Slider, self.layout.hit_rect, None),
            NumberRowMode::Slider { .. } if self.layout.label_rect.is_empty() => record(E::Slider, self.layout.hit_rect, None),
            _ => record(E::Slider, rect, Some(self.label)),
        }
        if !self.layout.label_rect.is_empty() {
            record(E::TextRun, self.layout.label_rect, Some(self.label));
        }
        if !matches!(self.mode, NumberRowMode::Compact { .. }) { record(E::TextRun, self.layout.readout_rect, Some(self.editor.map_or(self.readout, TextField::text))); }
    }

    fn paint_panel<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) -> NumberRowLayout {
        let layout = self.layout;
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.row_state.contains(Interaction::DISABLED);
        let text_color = if disabled { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };

        if !layout.label_rect.is_empty() {
            ctx.declare(layout.label_rect)
                .text(self.label, m.typography.body, text_color, TextAlign::Start)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        }

        let unit = layout.on_screen_unit.filter(|_| self.editor.is_none());
        paint_numeric_readout(ctx, theme, layout.readout_rect, if unit.is_some() { "" } else { self.readout }, self.readout_state, self.editor, self.invalid);
        if let Some(unit) = unit {
            let (rect, lh) = (layout.readout_rect, m.typography.body.line_height);
            let value = Rect::new(rect.x + READOUT_PAD_X, rect.y + (rect.height - lh) * 0.5, (rect.width - 2.0 * READOUT_PAD_X).max(0.0), lh);
            let color = if self.readout_state.contains(Interaction::DISABLED) { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };
            paint_on_screen_readout(ctx, value, self.readout, unit, m.typography.body, color);
        }

        match self.mode {
            NumberRowMode::Slider { fill, zero, thumb_transform } => {
                if let Some(track) = layout.track_rect {
                    let style = theme.slider_style(self.slider, ctx.tone, self.row_state.with(Interaction::HOVER | Interaction::PRESSED, false));
                    let radii = Radii::capsule(track);
                    ctx.declare(track)
                        .radii(radii)
                        .fill(style.track_fill)
                        .border(style.track_border)
                        .focus_ring(style.focus_ring)
                        .finish();
                    let from = zero.unwrap_or(0.0);
                    if track.width * (fill.clamp(0.0, 1.0) - from).abs() >= MIN_FILL_PX || !disabled {
                        let end = track.height * 0.5;
                        let split = track.x + track.width * from;
                        let above = (Rect::new(split, track.y, track.max_x() - split, track.height), Radii::new(if zero.is_some() { 0.0 } else { end }, end, end, if zero.is_some() { 0.0 } else { end }), -track.width);
                        let below = zero.map(|_| (Rect::new(track.x, track.y, split - track.x, track.height), Radii::new(end, 0.0, 0.0, end), 0.0));
                        for (clip, corners, start) in std::iter::once(above).chain(below) {
                            ctx.with_clip(clip, corners, |ctx| ctx.with_transform(thumb_transform, |ctx| {
                                ctx.declare(track.translate(start, 0.0)).radii(radii).fill(style.track_filled).finish();
                            }));
                        }
                    }
                }
            }
            NumberRowMode::Scale { thumb_transform, .. } => {
                if let Some(track) = layout.track_rect {
                    let radii = Radii::capsule(track);
                    let slider = theme.slider_style(self.slider, ctx.tone, self.row_state);
                    let focus = slider.focus_ring.map(|ring| FocusRing { offset: -m.border.standard, ..ring });
                    ctx.declare(track).radii(radii).fill(slider.track_fill).finish();
                    let knob = layout.scale_knob(theme);
                    let travel = layout.scale_travel(theme).unwrap_or(track);
                    let shade = Color::rgba(0.0, 0.0, 6.0 / 255.0, 1.0);
                    ctx.with_clip(track, radii, |ctx| ctx.with_transform(thumb_transform, |ctx| {
                        ctx.declare(Rect::new(travel.x - track.width, track.y, track.width, track.height))
                            .radii(radii).fill(if disabled { c.secondary_text.with_alpha(0.42) } else { c.accent }).finish();
                    }));
                    ctx.with_transform(thumb_transform, |ctx| {
                        ctx.declare(Rect::new(travel.x - knob * 0.5, track.y + (track.height - knob) * 0.5, knob, knob))
                            .circle().fill(c.thumb)
                            .border(Border::new(shade.with_alpha(0.10), m.border.standard))
                            .shadow(ctk::Shadow { color: shade.with_alpha(0.20), offset: [0.0, 2.0], blur_radius: 4.0 })
                            .focus_ring(focus).finish();
                    });
                }
            }
            NumberRowMode::Dial { degrees } => {
                if let Some(dial_r) = layout.dial_rect {
                    let indicator = Color::alpha_over(c.panel_opaque, c.text, 0.5);
                    let track = theme.slider_style(self.slider, ctx.tone, self.row_state).track_fill;
                    let disc_fill = if disabled { track.with_alpha(track.0[3] * m.field.disabled_opacity) } else { track };
                    let dial_focus = self.row_state.contains(Interaction::FOCUS_VISIBLE).then_some(
                        FocusRing {
                            color: c.text.with_alpha(0.6),
                            width: m.border.thumb,
                            offset: 2.0,
                        },
                    );
                    Dial {
                        rect: dial_r,
                        degrees,
                        style: DialStyle {
                            disc_fill,
                            disc_border: Border::NONE,
                            indicator_color: if disabled {
                                indicator.with_alpha(0.4)
                            } else {
                                indicator
                            },
                            focus_ring: dial_focus,
                            indicator_width: 2.5,
                        },
                    }
                    .paint(ctx);
                }
            }
            NumberRowMode::Number => {}
            NumberRowMode::Compact { .. } | NumberRowMode::Bar { .. } | NumberRowMode::ColorTrack { .. } => unreachable!(),
        }

        layout
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RangeSliderRow<'a> {
    pub rect: Rect,
    pub label: &'a str,
    pub readout: &'a str,
    pub low: f32,
    pub high: f32,
    pub active_handle: Option<u8>,
    pub focused_handle: Option<u8>,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeSliderRowLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub slider_rect: Rect,
    pub slider: RangeSliderLayout,
}

impl RangeSliderRow<'_> {
    pub fn paint_oriented<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, vertical: bool,
        mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
    ) -> RangeSliderRowLayout {
        use super::ElementKind;
        let layout = if vertical { self.paint_vertical(ctx, theme) } else { self.paint(ctx, theme) };
        record(ElementKind::Slider, layout.slider_rect, Some(self.label));
        if !layout.label_rect.is_empty() { record(ElementKind::TextRun, layout.label_rect, Some(self.label)); }
        record(ElementKind::TextRun, layout.readout_rect, Some(self.readout));
        layout
    }

    pub fn slider_rect(rect: Rect, theme: &CapyTheme) -> Rect {
        let header_h = theme.metrics.typography.body.line_height + 2.0;
        let sh = (rect.height - header_h).max(16.0);
        Rect::new(rect.x, rect.y + header_h, rect.width, sh)
    }

    fn range_style(&self, theme: &CapyTheme, disabled: bool) -> RangeSliderStyle {
        let (m, c) = (&theme.metrics, &theme.palette);
        let alpha = if disabled { 0.4 } else { 1.0 };
        let focus_ring = self.state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        RangeSliderStyle {
            track_fill: c.text.with_alpha(0.20 * alpha),
            range_fill: c.text.with_alpha(0.65 * alpha),
            handle_fill: c.thumb.with_alpha(alpha),
            handle_active_fill: c.accent.with_alpha(alpha),
            handle_border: Border::new(c.text.with_alpha(0.6 * alpha), m.border.standard),
            focus_ring,
            track_height: 4.0,
            handle_width: 6.0,
            handle_height: 14.0,
            handle_radius: 2.0,
            inset: RANGE_SLIDER_INSET,
        }
    }

    pub fn paint<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> RangeSliderRowLayout {
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let text_color = if disabled { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };
        let lh = m.typography.body.line_height;
        let readout_w = (self.rect.width * 0.45).clamp(48.0, 112.0);
        let label_rect = Rect::new(
            self.rect.x,
            self.rect.y,
            (self.rect.width - readout_w - LABEL_GAP).max(12.0),
            lh,
        );
        let readout_rect = Rect::new(self.rect.max_x() - readout_w, self.rect.y, readout_w, lh);
        ctx.declare(label_rect)
            .text(self.label, m.typography.body, text_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        ctx.declare(readout_rect)
            .text(self.readout, m.typography.body, text_color, TextAlign::End)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();

        let slider_rect = Self::slider_rect(self.rect, theme);
        let slider = RangeSlider {
            rect: slider_rect,
            low: self.low,
            high: self.high,
            active_handle: self.active_handle,
            focused_handle: self.focused_handle,
            style: self.range_style(theme, disabled),
        }
        .paint(ctx);
        RangeSliderRowLayout { label_rect, readout_rect, slider_rect, slider }
    }

    pub fn paint_vertical<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> RangeSliderRowLayout {
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let text_color = if disabled { c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity) } else { c.text };
        let rh = m.typography.xs.line_height.min(self.rect.height * 0.35);
        let readout_rect = Rect::new(self.rect.x + 2.0, self.rect.y + 2.0, (self.rect.width - 4.0).max(8.0), rh);
        ctx.declare(readout_rect)
            .text(self.readout, m.typography.xs, text_color, TextAlign::Center)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
        let top = readout_rect.max_y() + 2.0;
        let slider_rect = Rect::new(
            self.rect.x,
            top,
            self.rect.width,
            (self.rect.max_y() - top).max(16.0),
        );
        let slider = RangeSlider {
            rect: slider_rect,
            low: self.low,
            high: self.high,
            active_handle: self.active_handle,
            focused_handle: self.focused_handle,
            style: self.range_style(theme, disabled),
        }
        .paint_axis(ctx, true);
        RangeSliderRowLayout { label_rect: Rect::ZERO, readout_rect, slider_rect, slider }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::widget::number_field::NumberFieldPolicy;
    use crate::components::capture;
    use ctk::{
        KeyModifiers, KeyPress, MouseButton, NumericControlAction, NumericControlsState, NumericFieldBegin,
        NumericRangeBegin, PointerEvent, PointerPhase,
    };
    use ctk_scene::DrawCmd;
    use layer_ui::UI_TEXT_PX;

    #[test]
    fn popover_sliders_paint_the_libadwaita_scale_with_an_accent_fill_and_a_shadowed_knob() {
        let theme = CapyTheme::light_default();
        let c = theme.palette;
        let numeric = NumericControl::zoom(16.);
        let (_, scale) = capture([300., 60.], |ctx| paint_inline_slider(ctx, &theme, InlineSlider { rect: Rect::new(10., 10., 220., 32.), numeric: &numeric, value: 0.5, state: Interaction::default(), scale: true }, |_, _, _| TransformId::ROOT));
        assert!(scale.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, .. } if *fill == c.accent.0)));
        assert!(scale.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, shape: ctk_scene::ShapeKind::Circle, rect, .. } if *fill == c.thumb.0 && rect.width == 18.)));
        assert!(scale.iter().any(|cmd| matches!(cmd, DrawCmd::ShadowSdf { .. })));
        let (_, focused) = capture([300., 60.], |ctx| paint_inline_slider(ctx, &theme, InlineSlider { rect: Rect::new(10., 10., 220., 32.), numeric: &numeric, value: 0.5, state: Interaction::FOCUS_VISIBLE, scale: true }, |_, _, _| TransformId::ROOT));
        assert!(focused.iter().any(|cmd| matches!(cmd, DrawCmd::StrokeQuad { rect, width, offset, .. } if rect.width == 18. && *width == 2. && *offset == -1.)), "the focus ring hugs the knob like libadwaita's slider outline");
        let (_, panel) = capture([300., 60.], |ctx| paint_inline_slider(ctx, &theme, InlineSlider { rect: Rect::new(10., 10., 220., 32.), numeric: &numeric, value: 0.5, state: Interaction::default(), scale: false }, |_, _, _| TransformId::ROOT));
        assert!(!panel.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, .. } if *fill == c.accent.0)));
    }

    #[test]
    fn number_row_matches_gtk_geometry_and_zero_idle_readout_quads() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(94.0, 376.0, 226.0, NUMBER_ROW_HEIGHT);
        let (layout, cmds) = capture([400.0, 500.0], |ctx| {
            NumberRow {
                slider: CapySlider::Labeled,
                layout: NumberRowLayout::panel(rect, &theme, NumericKind::Slider, 52.0),
                label: "Size",
                readout: "24 px",
                mode: NumberRowMode::Slider { fill: 0.5, zero: None, thumb_transform: TransformId::ROOT },
                row_state: Interaction::default(),
                readout_state: Interaction::default(),
                editor: None,
                invalid: false,
            }
            .paint(ctx, &theme)
        });

        assert_eq!(rect.height, 36.0);
        assert_eq!(layout.readout_rect.height, 26.0);
        let track = layout.track_rect.expect("slider track");
        assert_eq!(track.x, 130.0);
        assert_eq!(track.width, 114.0);
        assert_eq!(track.height, 4.0);
        let fixed = ctk::LabeledSliderLayout::row(rect, ctk::SliderRowSlots::GTK, theme.metrics.typography.body.line_height, 4.0, None);
        assert_eq!(fixed.track_rect, track);
        assert_eq!(layout.label_rect.max_x(), layout.readout_rect.x);
        assert_eq!(fixed.label_rect.y, layout.label_rect.y);
        assert_eq!(layout.readout_rect.width, 52.0);
        assert_ne!(fixed.readout_rect.width, layout.readout_rect.width);
        assert_eq!(cmds.len(), 4);
        assert!(matches!(cmds[0], DrawCmd::TextRun(_)));
        assert!(matches!(cmds[1], DrawCmd::TextRun(_)));
    }

    #[test]
    fn a_size_on_screen_shows_an_icon_in_the_place_of_its_unit() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(0., 0., 226., NUMBER_ROW_HEIGHT);
        let state = Interaction::default();
        let row = |style: ToolNumberStyle, on_screen| capture([240., 60.], |ctx| {
            let numeric = NumericControl { on_screen, ..NumericControl::brush_size() };
            let layout = NumberRowLayout::for_control(ctx, &theme, style, rect, &numeric, ("Size", Some("24 px")), state);
            NumberRow { slider: CapySlider::Labeled, layout, label: "Size", readout: "24 px", mode: NumberRowMode::for_control(style, &numeric, 24., 0.5, TransformId::ROOT),
                row_state: state, readout_state: state, editor: None, invalid: false }.paint(ctx, &theme).readout_rect
        });
        let slider = |on_screen| capture([240., 60.], |ctx| super::super::controls::PanelSliderDraw { label: "Size", readout: "24 px", on_screen, fill: 0.5, rect, state }
            .paint(ctx, &theme, &ctk::StableTransformPool::<u8>::default(), 0, |_, _, _| {}).0.readout_rect);
        let compact = ToolNumberStyle::Compact { vertical: true, icon: "size" };
        for (name, [off, on]) in [
            ("panel", [false, true].map(|on| row(ToolNumberStyle::Panel, on))),
            ("bar", [false, true].map(|on| row(ToolNumberStyle::Bar { icon: None }, on))),
            ("compact", [false, true].map(|on| row(compact, on))),
            ("slider", [false, true].map(slider)),
        ] {
            assert_eq!(off.0, on.0, "{name}: no extra room");
            let run = |commands: &[DrawCmd], text: &str| commands.iter().find_map(|cmd| match cmd { DrawCmd::TextRun(run) if run.text.as_ref() == text => Some(run.rect), _ => None });
            let icon = |commands: &[DrawCmd]| commands.iter().find_map(|cmd| match cmd { DrawCmd::Icon { rect, icon, .. } if icon.as_ref() == ON_SCREEN_ICON => Some(*rect), _ => None });
            assert!(run(&off.1, "24 px").is_some() && icon(&off.1).is_none(), "{name}");
            let (number, icon) = (run(&on.1, "24").unwrap(), icon(&on.1).unwrap());
            assert!(icon.x - number.max_x() >= 2. && icon.max_x() <= on.0.max_x() && icon.width >= 8., "{name}: {number:?} {icon:?}");
        }
    }

    #[test]
    fn bar_number_paints_icon_zero_mark_and_only_editors_current_value() {
        let theme = CapyTheme::dark_default();
        let numeric = NumericControl::percent();
        let rect = Rect::new(0., 0., 160., 36.);
        let style = ToolNumberStyle::Bar { icon: Some("hardness") };
        let (_, idle_cmds) = capture([200., 40.], |ctx| {
            let state = Interaction::default();
            let layout = NumberRowLayout::for_control(ctx, &theme, style, rect, &numeric, ("Hardness", Some("100 %")), state);
            NumberRow { slider: CapySlider::Labeled, layout, label: "Hardness", readout: "100 %", mode: NumberRowMode::for_control(
                style, &numeric, 1., 1., TransformId::ROOT),
                row_state: state, readout_state: Interaction::default(), editor: None, invalid: false,
            }.paint(ctx, &theme)
        });
        assert!(idle_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_ref() == "hardness")));

        let mut editor = TextField::default();
        editor.open("37", 13., 1.);
        let (_, commands) = capture([200., 40.], |ctx| {
            let state = Interaction::default();
            let layout = NumberRowLayout::for_control(ctx, &theme, style, rect, &numeric, ("Hardness", None), state);
            NumberRow { slider: CapySlider::Labeled, layout, label: "Hardness", readout: "100 %", mode: NumberRowMode::for_control(
                style, &numeric, 1., 1., TransformId::ROOT),
                row_state: state, readout_state: Interaction::FOCUSED, editor: Some(&editor), invalid: false,
            }.paint(ctx, &theme)
        });
        assert_eq!(commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::TextRun(run) => Some(run.text.as_ref()),
            _ => None,
        }).collect::<Vec<_>>(), ["37"]);
    }

    #[test]
    fn numeric_control_policy_evaluates_expressions_and_scrubs() {
        let policy = NumericControlPolicy(NumericControl::brush_size());
        assert_eq!(policy.parse("24 * 2"), Some(48.0));
        assert_eq!(policy.scrub(120.0, 4.0, false), 121.0);
        assert!((policy.scrub(120.0, 2.0, true) - 120.1).abs() < 1e-9);
    }

    #[test]
    fn focused_slider_end_preserves_a_value_above_the_soft_limit() {
        let policy = NumericControlPolicy(NumericControl { max: 10.0, ..NumericControl::percent() });
        let end = KeyPress { keysym: ctk::text_edit::KEYSYM_END, utf8: String::new(), modifiers: KeyModifiers::default() };
        let update = NumericControlsState::new().mounted_key(&end, |_| Some(ctk::widget::number_field::NumericTarget::Slider {
            id: "gain", value: 2.125, policy,
        }), |_| true).unwrap();
        assert!(update.intents_iter().eq([&NumericControlAction::DirectValue { id: "gain", value: 2.125 }]));
    }

    #[test]
    fn number_row_dial_and_range_row_paint_cleanly() {
        let theme = CapyTheme::dark_default();
        let ((dial_layout, range, vrange), _) = capture([300.0, 200.0], |ctx| {
            let dial_layout = NumberRow {
                slider: CapySlider::Labeled,
                layout: NumberRowLayout::panel(Rect::new(8.0, 8.0, 226.0, NUMBER_ROW_HEIGHT), &theme, NumericKind::Dial, 52.0),
                label: "Angle",
                readout: "90°",
                mode: NumberRowMode::Dial { degrees: 90.0 },
                row_state: Interaction::default(),
                readout_state: Interaction::default(),
                editor: None,
                invalid: false,
            }
            .paint(ctx, &theme);
            let range = RangeSliderRow {
                rect: Rect::new(8.0, 56.0, 226.0, RANGE_ROW_HEIGHT),
                label: "Tonal Range",
                readout: "-2 – 2",
                low: 0.25,
                high: 0.75,
                active_handle: None,
                focused_handle: None,
                state: Interaction::default(),
            }
            .paint(ctx, &theme);
            let vrange = RangeSliderRow {
                rect: Rect::new(244.0, 8.0, 36.0, 90.0),
                label: "Tonal Range",
                readout: "-2–2",
                low: 0.25,
                high: 0.75,
                active_handle: None,
                focused_handle: None,
                state: Interaction::default(),
            }
            .paint_vertical(ctx, &theme);
            (dial_layout, range, vrange)
        });
        assert_eq!(dial_layout.dial_rect.unwrap().width, NUMBER_DIAL_SIZE);
        assert!(range.slider.low_handle.max_x() < range.slider.high_handle.x);
        assert!(vrange.slider.high_handle.max_y() < vrange.slider.low_handle.y);
    }

    #[test]
    fn numeric_controls_state_drives_scrub_edit_dial_range_and_double_click_reset() {
        let mut ctrls = NumericControlsState::new();
        let mut size_spec = NumericControl::brush_size();
        size_spec.default_value = Some(16.0);
        let size_policy = NumericControlPolicy(size_spec);
        let rect = Rect::new(150.0, 10.0, 68.0, 26.0);

        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [170.0, 20.0], [400.0, 400.0], 1);
        let u = ctrls.begin_field(
            NumericFieldBegin { id: "size", rect, value: 24.0, font_size: UI_TEXT_PX, scale: 1.0, policy: size_policy.clone(), bar: None },
            &down,
        );
        assert!(u.requests_capture());
        let up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [170.0, 20.0], [400.0, 400.0], 2);
        let edit_u = ctrls.continue_pointer(&up, 1.0).unwrap();
        assert!(ctrls.is_editing() && !ctrls.has_active_drag());
        assert!(edit_u.releases_capture() && edit_u.ime_changed && edit_u.intents_iter().eq([&NumericControlAction::FocusEdit("size")]));

        for (sym, ch) in [(0x0032, "2"), (0x0034, "4"), (0x002a, "*"), (0x0032, "2")] {
            let k = KeyPress { keysym: sym, utf8: ch.to_owned(), modifiers: KeyModifiers::default() };
            let _ = ctrls.handle_key(&k);
        }
        let enter = KeyPress { keysym: 0xff0d, utf8: String::new(), modifiers: KeyModifiers::default() };
        let committed = ctrls.handle_key(&enter).unwrap();
        assert!(committed.ime_changed);
        assert!(matches!(
            committed.intents_iter().cloned().collect::<Vec<_>>().as_slice(),
            [NumericControlAction::ClearFocus, NumericControlAction::DirectValue { id: "size", value }] if (*value - 48.0).abs() < 1e-3
        ));

        let label_rect = Rect::new(0.0, 0.0, 80.0, 24.0);
        struct LabelComp {
            rect: Rect,
            policy: NumericControlPolicy,
        }
        impl ctk::Component for LabelComp {
            type Key = u8;
            type Target = u8;
            type Msg = NumericControlAction<&'static str>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = NumericControlsState<&'static str, NumericControlPolicy>;
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn gesture_offers(_: &Self::EventCtx<'_>, _: &u8, _: &PointerEvent, _: Rect) -> ctk::LeafOffers {
                ctk::LeafOffers::from(ctk::GestureOffers::TAP).with_tap(ctk::TapBinding::CONTROL)
            }
            fn handle(&mut self, ctrls: &mut Self::EventCtx<'_>, _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect, input: ctk::ComponentInput<'_, u8, u8>) -> ctk::Update<NumericControlAction<&'static str>> {
                let ctk::ComponentInput::Pointer(ev, _) = input else { return ctk::Update::ignored() };
                if ev.phase == PointerPhase::Down {
                    ctrls.begin_label("size", self.rect, self.policy.clone(), ev)
                } else {
                    ctrls.continue_pointer(ev, 1.0).unwrap_or_else(ctk::Update::ignored)
                }
            }
        }
        let mut comps = ctk::Components::new(layer_ui::CAPY_CORNER_CURVE);
        let mut init = Some(LabelComp { rect: label_rect, policy: size_policy });
        comps.sync_order(&[1], |_| init.take().unwrap());
        let mut hits = ctk::OwnedHits::new(layer_ui::CAPY_CORNER_CURVE);
        hits.push(label_rect, false, None, 1u8, 1u8);
        let d1 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], [400.0, 400.0], 1_000);
        let u1 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [20.0, 20.0], [400.0, 400.0], 10_000_000);
        let _ = comps.route_pointer(&mut ctrls, &hits, d1);
        let c1 = comps.route_pointer(&mut ctrls, &hits, u1);
        assert!(c1.intents_iter().eq([&NumericControlAction::LabelTap("size")]));
        let d2 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [21.0, 20.0], [400.0, 400.0], 100_000_000);
        let u2 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [21.0, 20.0], [400.0, 400.0], 110_000_000);
        let _ = comps.route_pointer(&mut ctrls, &hits, d2);
        let c2 = comps.route_pointer(&mut ctrls, &hits, u2);
        assert!(matches!(
            c2.intents_iter().cloned().collect::<Vec<_>>().as_slice(),
            [NumericControlAction::DoubleTapReset { id: "size", default: Some(value), fallback: None }] if (*value - 16.0).abs() < 1e-3
        ));

        let range_rect = Rect::new(0.0, 0.0, 116.0, 24.0);
        let r_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [12.0, 12.0], [400.0, 400.0], 3);
        let r_start = ctrls.begin_range(
            NumericRangeBegin {
                ids: ["lo", "hi"],
                rect: range_rect,
                values: [0.2, 0.8],
                policies: [
                    NumericControlPolicy(NumericControl::percent()),
                    NumericControlPolicy(NumericControl::percent()),
                ],
                vertical: false,
            },
            &r_down,
        );
        assert!(r_start.requests_capture());
        let r_cancel = ctrls.cancel();
        assert_eq!(r_cancel.intents_iter().count(), 1);
    }

    #[test]
    fn brush_setting_slider_shares_36px_inset_and_editor_pen_button_uses_24px_hover_box() {
        let theme = CapyTheme::dark_default();
        let row = Rect::new(40.0, 20.0, 320.0, NUMBER_ROW_HEIGHT);
        let inputs = [layer_ui::PenInput::Pressure];
        let gap = PANEL_CONTROL_METRICS.compound_spacing;
        let ((brush_layout, panel_layout, editor_pen, tool_pen), _) = capture([400.0, 200.0], |ctx| {
            let bl = NumberRowLayout::brush_setting(ctx, row, &theme, &NumericControl::brush_size(), Some("18 px"));
            let pl = NumberRowLayout::panel(row, &theme, NumericKind::Slider, 48.0);
            let mut ec = bl.label_rect;
            let ep = PenDynamicsButton::place_inputs(ctx, &theme, &mut ec, "Brush size", &inputs, 3, (EDITOR_PEN_PAD_X, 1.0, EDITOR_PEN_HEIGHT)).unwrap();
            let mut tc = pl.label_rect;
            let tp = PenDynamicsButton::place_inputs(ctx, &theme, &mut tc, "Brush size", &inputs, 2, (gap, gap, 14.0)).unwrap();
            (bl, pl, ep.rect, tp.rect)
        });
        assert_eq!(brush_layout.track_rect.unwrap().x - row.x, 36.0);
        assert_eq!(brush_layout.track_rect.unwrap().x, panel_layout.track_rect.unwrap().x);
        assert_eq!(editor_pen.height, EDITOR_PEN_HEIGHT);
        assert_eq!(tool_pen.height, 14.0);
        assert!(editor_pen.width > tool_pen.width + 10.0, "editor pen button has wider side padding: editor={editor_pen:?} tool={tool_pen:?}");
        assert!(editor_pen.max_y() <= brush_layout.track_rect.unwrap().y, "editor pen hover box stays above track");

        let phone = CapyTheme::dark_default().for_phone_sheet_scale(layer_ui::PhoneSheetScale::Controls);
        let phone_row = Rect::new(40.0, 20.0, 320.0, phone.metrics.form.brush_slider_slots.row_height());
        let [ph, ppad, picon] = phone.metrics.form.editor_pen_button;
        let ((phone_bl, phone_pen), _) = capture([400.0, 200.0], |ctx| {
            let bl = NumberRowLayout::brush_setting(ctx, phone_row, &phone, &NumericControl::brush_size(), Some("18 px"));
            let mut ec = bl.label_rect;
            let ep = PenDynamicsButton::place_inputs_with_icon(ctx, &phone, &mut ec, "Brush size", &inputs, 3, (ppad, 1.0, ph, picon)).unwrap();
            (bl, ep.rect)
        });
        let phone_track = phone_bl.track_rect.unwrap();
        assert_eq!(phone_row.height, 48.0);
        assert!(phone_bl.label_rect.max_y() <= phone_track.y, "phone label {:?} clears track {phone_track:?}", phone_bl.label_rect);
        assert_eq!(phone_pen.height, 32.0);
        assert!(phone_pen.max_y() <= phone_track.y, "phone editor pen button {phone_pen:?} clears track {phone_track:?}");
    }

    #[test]
    fn bar_slider_uses_gray_fill_and_keeps_percent_unit_without_clipping() {
        let mut hc_light = CapyTheme::light_default();
        hc_light.high_contrast = true;
        let numeric = NumericControl::percent();
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default(), hc_light] {
            let rect = Rect::new(0.0, 0.0, 96.0, 36.0);
            let ((layout, measured_w), cmds) = capture([120.0, 48.0], |ctx| {
                let style = TextStyle::new(theme.metrics.typography.body.size)
                    .with_weight(theme.metrics.typography.body.weight)
                    .with_tabular_nums(true);
                let measured = ctx.measure_styled_text(TextMeasureRequest::new("100 %", style)).width.ceil();
                let layout = NumberRowLayout::for_control(
                    ctx, &theme, ToolNumberStyle::Bar { icon: Some("opacity") }, rect, &numeric, ("Opacity", Some("100 %")), Interaction::NONE,
                );
                NumberRow {
                    layout,
                    label: "Opacity",
                    readout: "100 %",
                    mode: NumberRowMode::Bar { fill: 1.0, zero: None, thumb: TransformId::ROOT, icon: Some("opacity") },
                    slider: CapySlider::Labeled,
                    row_state: Interaction::NONE,
                    readout_state: Interaction::NONE,
                    editor: None,
                    invalid: false,
                }.paint(ctx, &theme);
                (layout, measured)
            });
            let sel = theme.palette.selection.0;
            let acc = theme.palette.accent.0;
            assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == sel || *fill == acc)),
                "bar slider must use neutral gray fill, not selection or accent");
            assert!(layout.readout_rect.width >= measured_w,
                "100 % readout rect ({}) must fit measured width ({measured_w})", layout.readout_rect.width);
            assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "100 %")));
        }
    }

    #[test]
    fn bar_slider_pins_main_rect_radii_and_hit_bounds() {
        let theme = CapyTheme::light_default();
        let numeric = NumericControl::percent();
        let slot = Rect::new(81.0, 843.0, 212.0, super::super::header::CANVAS_BAR_HEIGHT_PX);
        let (layout, cmds) = capture([400.0, 900.0], |ctx| {
            let style = ToolNumberStyle::Bar { icon: None };
            let layout = NumberRowLayout::for_control(
                ctx,
                &theme,
                style,
                slot,
                &numeric,
                ("Texture strength", Some("100 %")),
                Interaction::NONE,
            );
            NumberRow {
                layout,
                label: "Texture strength",
                readout: "100 %",
                mode: NumberRowMode::for_control(style, &numeric, 1.0, 1.0, TransformId::ROOT),
                slider: CapySlider::Labeled,
                row_state: Interaction::NONE,
                readout_state: Interaction::NONE,
                editor: None,
                invalid: false,
            }
            .paint(ctx, &theme);
            layout
        });
        let expected_track = Rect::new(slot.x + 5.0, slot.y + 5.0, slot.width - 10.0, 26.0);
        assert_eq!(layout.track_rect, Some(expected_track));
        assert_eq!(layout.hit_rect, expected_track);
        let expected_radii = Radii::uniform(theme.metrics.radius.control.min(expected_track.height * 0.5));
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::QuadSdf { rect, radii, .. } if *rect == expected_track && *radii == expected_radii
        )));

        let mut custom = theme;
        custom.metrics.radius.control = 6.0;
        let (_, custom_cmds) = capture([400.0, 900.0], |ctx| {
            let style = ToolNumberStyle::Bar { icon: None };
            let layout = NumberRowLayout::for_control(
                ctx,
                &custom,
                style,
                slot,
                &numeric,
                ("Texture strength", Some("100 %")),
                Interaction::NONE,
            );
            NumberRow {
                layout,
                label: "Texture strength",
                readout: "100 %",
                mode: NumberRowMode::for_control(style, &numeric, 1.0, 1.0, TransformId::ROOT),
                slider: CapySlider::Labeled,
                row_state: Interaction::NONE,
                readout_state: Interaction::NONE,
                editor: None,
                invalid: false,
            }
            .paint(ctx, &custom);
        });
        assert!(custom_cmds.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::QuadSdf { rect, radii, .. } if *rect == expected_track && *radii == Radii::uniform(6.0)
        )));
    }

    #[test]
    fn bar_slider_reclaims_idle_readout_padding_without_colliding_on_focus_or_edit() {
        assert_eq!(READOUT_PAD_X, PANEL_CONTROL_METRICS.field_padding);
        let theme = CapyTheme::dark_default();
        let m = &theme.metrics;
        let pad_x = m.spacing.md + m.spacing.xs;
        let numeric = NumericControl::percent();
        let tight_slot = Rect::new(0.0, 0.0, 133.0, super::super::header::CANVAS_BAR_HEIGHT_PX);
        let style = ToolNumberStyle::Bar { icon: None };

        let ((layout, label_w, readout_w), idle_cmds) = capture([200.0, 48.0], |ctx| {
            let label_ts = TextStyle::new(m.typography.label.size).with_weight(m.typography.label.weight);
            let readout_ts = label_ts.with_tabular_nums(true);
            let lw = ctx.measure_styled_text(TextMeasureRequest::new("Charge", label_ts).with_max_lines(Some(1))).width;
            let rw = ctx.measure_styled_text(TextMeasureRequest::new("100 %", readout_ts).with_max_lines(Some(1))).width.ceil();
            let layout = NumberRowLayout::for_control(
                ctx, &theme, style, tight_slot, &numeric, ("Charge", Some("100 %")), Interaction::NONE,
            );
            NumberRow {
                layout,
                label: "Charge",
                readout: "100 %",
                mode: NumberRowMode::for_control(style, &numeric, 1.0, 1.0, TransformId::ROOT),
                slider: CapySlider::Labeled,
                row_state: Interaction::NONE,
                readout_state: Interaction::NONE,
                editor: None,
                invalid: false,
            }
            .paint(ctx, &theme);
            (layout, lw, rw)
        });
        let track = layout.track_rect.expect("bar track");
        assert_eq!(layout.readout_rect.width, readout_w + pad_x + READOUT_PAD_X);
        let idle_label = idle_cmds.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Charge" => Some(run.rect),
            _ => None,
        }).expect("idle Charge label run");
        assert!(
            idle_label.width >= label_w,
            "idle Charge label width {} must fit measured width {label_w}",
            idle_label.width
        );
        assert!(
            idle_label.max_x() + m.spacing.sm <= track.max_x() - pad_x - readout_w,
            "idle label {idle_label:?} must leave at least {} px before readout text",
            m.spacing.sm
        );

        let (_, focus_cmds) = capture([200.0, 48.0], |ctx| {
            let layout = NumberRowLayout::for_control(
                ctx, &theme, style, tight_slot, &numeric, ("Charge", Some("100 %")), Interaction::FOCUS_VISIBLE,
            );
            NumberRow {
                layout,
                label: "Charge",
                readout: "100 %",
                mode: NumberRowMode::for_control(style, &numeric, 1.0, 1.0, TransformId::ROOT),
                slider: CapySlider::Labeled,
                row_state: Interaction::NONE,
                readout_state: Interaction::FOCUS_VISIBLE,
                editor: None,
                invalid: false,
            }
            .paint(ctx, &theme);
        });
        let focus_label = focus_cmds.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Charge" => Some(run.rect),
            _ => None,
        }).expect("focused Charge label run");
        assert!(
            focus_label.max_x() + m.spacing.sm <= layout.readout_rect.x,
            "focused label {focus_label:?} must stop before focus ring at {}",
            layout.readout_rect.x
        );

        let mut field = TextField::new(ctk::TextFieldKind::Number);
        field.open("100", m.typography.label.size, 1.0);
        let (_, edit_cmds) = capture([200.0, 48.0], |ctx| {
            let layout = NumberRowLayout::for_control(
                ctx, &theme, style, tight_slot, &numeric, ("Charge", None), Interaction::FOCUS_VISIBLE,
            );
            NumberRow {
                layout,
                label: "Charge",
                readout: "100 %",
                mode: NumberRowMode::for_control(style, &numeric, 1.0, 1.0, TransformId::ROOT),
                slider: CapySlider::Labeled,
                row_state: Interaction::NONE,
                readout_state: Interaction::FOCUS_VISIBLE,
                editor: Some(&field),
                invalid: false,
            }
            .paint(ctx, &theme);
        });
        assert!(!edit_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Charge")));
    }

    #[test]
    fn panel_popover_number_scales_with_slider_row_slots_without_overlap() {
        use layer_ui::DrawerScale;

        let opener = Rect::new(40.0, 80.0, 200.0, 48.0);
        let viewport = Rect::new(0.0, 0.0, 600.0, 800.0);
        for (name, scale) in [
            ("unscaled", None),
            ("small-1.0", Some(DrawerScale::ONE)),
            ("medium-4/3", Some(DrawerScale::from_tile_height(48.0))),
            ("large-5/3", Some(DrawerScale::from_tile_height(60.0))),
        ] {
            let theme = CapyTheme::dark_default().for_drawer(scale);
            let slots = theme.metrics.slider_row_slots();
            let (content, _) = capture([600.0, 800.0], |ctx| {
                PanelPopover::number(ctx, &theme, opener, viewport).content
            });
            assert_eq!(content.height, theme.metrics.slider_row_height(), "{name}: popover content height");
            assert_eq!(content.height, slots.row_height(), "{name}: popover content matches slots.row_height()");
            let layout = NumberRowLayout::panel(content, &theme, NumericKind::Slider, 52.0);
            let track = layout.track_rect.expect("slider track");
            assert!(
                layout.label_rect.intersect(track).is_empty(),
                "{name}: popover label {:?} intersects track {:?} in content {:?} (slots={slots:?})",
                layout.label_rect, track, content
            );
            assert!(
                track.y - layout.label_rect.max_y() >= 4.0,
                "{name}: popover gap {} < 4 px (label {:?}, track {:?}, content {:?})",
                track.y - layout.label_rect.max_y(), layout.label_rect, track, content
            );
            assert!(
                content.height >= layout.label_rect.height + slots.band,
                "{name}: popover content height {} must fit label ({}) + band ({})",
                content.height, layout.label_rect.height, slots.band
            );
        }
    }
}
