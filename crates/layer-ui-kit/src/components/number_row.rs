use ctk::widget::dial::{Dial, DialStyle};
use ctk::widget::number_field::{
    NumberFieldPolicy, NumberReadout, NumberReadoutStyle, READOUT_PAD_X,
};
use ctk::widget::range_slider::{
    RANGE_SLIDER_INSET, RangeSlider, RangeSliderLayout, RangeSliderStyle,
};
use ctk::{Border, FocusRing, InlineEditorGeometry, Interaction, PaintCtx, SliderCatalog};
use ctk_scene::{Color, Radii, Rect, TextAlign, TextMeasureRequest, TextStyle, TextTruncate, TransformId};
use layer_ui::{NumericControl, NumericKind, NumericOperation, PANEL_CONTROL_METRICS, ToolSetting, tool_setting_icon};
use super::controls::{ToolNumberStyle, paint_toolbar_option_compact_number, paint_toolbar_option_slider, toolbar_option_numeric_layout};

use crate::theme::{CapyClass, CapySlider, CapyTheme};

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
                let spec = SliderA11ySpec { author_id: &format!("{author}-slider"), label: &label, hit_rect: bounds, track,
                    value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step };
                Some((spec.bounds(), slider_node(&spec)))
            }
            Self::Readout(_) if !editable => None,
            Self::Readout(_) | Self::Standalone(_) => {
                let label = if matches!(self, Self::Readout(_)) { layer_ui::NumericLabels::new(&label, loc).edit } else { label };
                let node = value_input_node(if editable { author } else { String::new() }, label, resolve_slider_fill_and_text(numeric, value).1, bounds, self.binding().is_some());
                Some((bounds, node))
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
    Slider { fill: f32, thumb_transform: TransformId },
    Dial { degrees: f64 },
    Number,
    Compact { icon: &'static str },
    Toolbar { thumb: TransformId },
}

impl NumberRowMode {
    pub fn for_setting(style: ToolNumberStyle, setting: &ToolSetting, fill: f32, value: f32, thumb: TransformId) -> Self {
        match style {
            ToolNumberStyle::Compact { .. } => Self::Compact { icon: tool_setting_icon(setting.id) },
            ToolNumberStyle::Toolbar { .. } => Self::Toolbar { thumb },
            ToolNumberStyle::Panel => match setting.numeric.kind {
                NumericKind::Slider => Self::Slider { fill, thumb_transform: thumb },
                NumericKind::Dial => Self::Dial { degrees: f64::from(value) * setting.numeric.scale },
                NumericKind::Number => Self::Number,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberRowLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub hit_rect: Rect,
    pub track_rect: Option<Rect>,
    pub dial_rect: Option<Rect>,
}

#[derive(Clone, Copy, Debug)]
pub struct NumberRow<'a> {
    pub layout: NumberRowLayout,
    pub label: &'a str,
    pub readout: &'a str,
    pub mode: NumberRowMode,
    pub row_state: Interaction,
    pub readout_state: Interaction,
    pub editor: Option<&'a InlineEditorGeometry>,
    pub invalid: bool,
}

pub fn paint_numeric_readout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str,
    state: Interaction, editor: Option<&InlineEditorGeometry>, invalid: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let text_color = if state.contains(Interaction::DISABLED) { c.secondary_text.with_alpha(0.45) } else { c.text };
    let fill = if state.contains(Interaction::DISABLED) {
        Color::TRANSPARENT
    } else {
        theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)
    };
    let focus_ring = state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
        color: if theme.high_contrast { c.text } else { c.accent },
        width: m.border.thumb, offset: 2.0,
    });
    NumberReadout {
        input_class: CapyClass,
        rect, text,
        style: NumberReadoutStyle {
            fill, border: Border::NONE, error_border: Border::new(c.error, m.border.emphasis),
            focus_ring, radius: m.radius.control, text_color, text: m.typography.body, pad_x: READOUT_PAD_X,
        },
        state, editor, invalid,
    }.paint(ctx, theme);
}

impl NumberRowLayout {
    fn panel(rect: Rect, theme: &CapyTheme, kind: NumericKind, natural: f32) -> NumberRowLayout {
        let m = &theme.metrics;
        let readout_w = natural.ceil().min((rect.width - READOUT_GAP).max(0.0));
        if kind == NumericKind::Slider {
            let layout = ctk::LabeledSliderLayout::row(rect, m.typography.body.line_height, 4.0, Some(readout_w));
            let tr = layout.track_rect;
            let top = tr.y - m.spacing.md;
            return Self { label_rect: layout.label_rect, readout_rect: layout.readout_rect, track_rect: Some(tr), dial_rect: None,
                hit_rect: Rect::new(rect.x, top, (layout.readout_rect.x - rect.x).max(tr.width), rect.max_y() - top) };
        }
        let is_dial = kind == NumericKind::Dial;
        let header_h = NUMBER_HEADER_HEIGHT.min(rect.height);
        let readout_col = if rect.width >= WIDE_ROW_MIN_WIDTH { NUMBER_TRACK_RIGHT_INSET }
            else { (rect.width * 0.42).clamp(READOUT_MIN_WIDTH.min(rect.width * 0.5), NUMBER_TRACK_RIGHT_INSET) };
        let dial_reserve = if is_dial { NUMBER_DIAL_SIZE + m.spacing.sm } else { 0.0 };
        let label_h = m.typography.body.line_height.min(header_h);
        let label_y = rect.y + (rect.height - label_h) * 0.5;
        let label_w = (rect.width - readout_col - dial_reserve - LABEL_GAP).max(12.0);
        let readout_y = rect.y + (rect.height - header_h) * 0.5;
        let readout_rect = Rect::new(rect.max_x() - readout_w, readout_y, readout_w, header_h);
        let dial_rect = is_dial.then(|| {
            let side = NUMBER_DIAL_SIZE.min(rect.height);
            Rect::new(
                (rect.max_x() - readout_col - side).max(rect.x),
                rect.y + (rect.height - side) * 0.5,
                side,
                side,
            )
        });
        NumberRowLayout {
            label_rect: Rect::new(rect.x, label_y, label_w, label_h),
            readout_rect, track_rect: None, dial_rect, hit_rect: rect,
        }
    }

    pub fn for_setting<T, O>(
        ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, style: ToolNumberStyle, rect: Rect,
        setting: &ToolSetting, readout: Option<&str>, state: Interaction,
    ) -> Self {
        match style {
            ToolNumberStyle::Panel => {
                let width = readout.map_or(68.0, |text| {
                    let font = theme.metrics.typography.body;
                    let style = TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
                    ctx.measure_styled_text(TextMeasureRequest::new(text, style)).width + 2.0 * READOUT_PAD_X
                });
                Self::panel(rect, theme, setting.numeric.kind, width)
            }
            ToolNumberStyle::Compact { .. } => Self { label_rect: Rect::ZERO, readout_rect: rect, track_rect: Some(rect), hit_rect: rect, dial_rect: None },
            ToolNumberStyle::Toolbar { text } => {
                let m = &theme.metrics;
                let style = theme.slider_style(CapySlider::ToolbarOption, ctx.tone, state);
                let (lw, track) = toolbar_option_numeric_layout(rect, &setting.label, text, style.track_height, m.spacing.sm);
                let line = |x, w, h| Rect::new(x, rect.y + (rect.height - h) * 0.5, w, h);
                Self { label_rect: line(rect.x + m.spacing.xs, lw, style.label_text.line_height),
                    readout_rect: line(track.max_x() + m.spacing.sm, 36.0, style.readout_text.line_height),
                    track_rect: Some(track), hit_rect: Rect::new(track.x, rect.y, track.width, rect.height), dial_rect: None }
            }
        }
    }
}

impl NumberRow<'_> {
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
    ) -> NumberRowLayout {
        let layout = self.layout;
        match self.mode {
            NumberRowMode::Compact { icon } => paint_toolbar_option_compact_number(ctx, theme, layout.hit_rect, icon, self.readout, self.row_state),
            NumberRowMode::Toolbar { thumb } => paint_toolbar_option_slider(ctx, theme, &layout, self.label, self.readout, thumb, self.row_state),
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
            NumberRowMode::Toolbar { .. } => record(E::Slider, self.layout.track_rect.unwrap_or(rect), None),
            _ => record(E::Slider, rect, Some(self.label)),
        }
        if !self.layout.label_rect.is_empty() { record(E::TextRun, self.layout.label_rect, Some(self.label)); }
        if !matches!(self.mode, NumberRowMode::Compact { .. }) { record(E::TextRun, self.layout.readout_rect, Some(self.readout)); }
    }

    fn paint_panel<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) -> NumberRowLayout {
        let layout = self.layout;
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.row_state.contains(Interaction::DISABLED);
        let text_color = if disabled { c.secondary_text.with_alpha(0.45) } else { c.text };

        ctx.declare(layout.label_rect)
            .text(self.label, m.typography.body, text_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();

        paint_numeric_readout(ctx, theme, layout.readout_rect, self.readout, self.readout_state, self.editor, self.invalid);

        match self.mode {
            NumberRowMode::Slider { fill, thumb_transform } => {
                if let Some(track) = layout.track_rect {
                    let style = theme.slider_style(CapySlider::Labeled, ctx.tone, self.row_state.with(Interaction::HOVER | Interaction::PRESSED, false));
                    let radii = Radii::uniform(track.height * 0.5);
                    ctx.declare(track)
                        .radii(radii)
                        .fill(style.track_fill)
                        .border(style.track_border)
                        .focus_ring(style.focus_ring)
                        .finish();
                    let clamped = fill.clamp(0.0, 1.0);
                    ctx.with_clip(track, radii, |ctx| {
                        if track.width * clamped >= MIN_FILL_PX || !disabled {
                            ctx.with_transform(thumb_transform, |ctx| {
                                ctx.declare(Rect::new(
                                    track.x - track.width,
                                    track.y,
                                    track.width,
                                    track.height,
                                ))
                                .radii(radii)
                                .fill(style.track_filled)
                                .finish();
                            });
                        }
                    });
                }
            }
            NumberRowMode::Dial { degrees } => {
                if let Some(dial_r) = layout.dial_rect {
                    let indicator = Color::alpha_over(c.panel_opaque, c.text, 0.5);
                    let disc_fill = if disabled {
                        c.text_input_fill.with_alpha(0.4)
                    } else {
                        theme.state_tint(c.text_input_fill, self.row_state, 0.08, 0.16)
                    };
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
            NumberRowMode::Compact { .. } | NumberRowMode::Toolbar { .. } => unreachable!(),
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
        let text_color = if disabled { c.secondary_text.with_alpha(0.45) } else { c.text };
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
        let text_color = if disabled { c.secondary_text.with_alpha(0.45) } else { c.text };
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
    use ctk::{
        Component, Components, KeyModifiers, KeyPress, MouseButton, NumericControlAction,
        NumericControlsState, NumericFieldBegin, NumericRangeBegin, PointerEvent, PointerPhase,
        SceneAssembly,
    };
    use ctk_scene::{DrawCmd, TransformTree};
    use crate::theme::UI_FONT_PX;

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new();
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    #[test]
    fn number_row_matches_gtk_geometry_and_zero_idle_readout_quads() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(94.0, 376.0, 226.0, NUMBER_ROW_HEIGHT);
        let (layout, cmds) = capture([400.0, 500.0], |ctx| {
            NumberRow {
                layout: NumberRowLayout::panel(rect, &theme, NumericKind::Slider, 52.0),
                label: "Size",
                readout: "24 px",
                mode: NumberRowMode::Slider { fill: 0.5, thumb_transform: TransformId::ROOT },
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
        let fixed = ctk::LabeledSliderLayout::row(rect, theme.metrics.typography.body.line_height, 4.0, None);
        assert_eq!(fixed.track_rect, track);
        assert_eq!(fixed.label_rect, layout.label_rect);
        assert_eq!(layout.readout_rect.width, 52.0);
        assert_ne!(fixed.readout_rect.width, layout.readout_rect.width);
        assert_eq!(cmds.len(), 4);
        assert!(matches!(cmds[0], DrawCmd::TextRun(_)));
        assert!(matches!(cmds[1], DrawCmd::TextRun(_)));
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
            NumericFieldBegin { id: "size", rect, value: 24.0, font_size: UI_FONT_PX, scale: 1.0, policy: size_policy.clone() },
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

        let c1 = ctrls.label_click("size", [20.0, 20.0], 1_000, &size_policy);
        assert!(!c1.has_intents());
        let c2 = ctrls.label_click("size", [21.0, 20.0], 100_000_000, &size_policy);
        assert!(matches!(
            c2.intents_iter().cloned().collect::<Vec<_>>().as_slice(),
            [NumericControlAction::DirectValue { id: "size", value }] if (*value - 16.0).abs() < 1e-3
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
}
