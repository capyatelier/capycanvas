use ctk::widget::dial::{Dial, DialOutcome, DialState, DialStyle};
use ctk::widget::number_field::{
    NumberFieldOutcome, NumberFieldPolicy, NumberFieldState, NumberReadout, NumberReadoutStyle,
    READOUT_PAD_X,
};
use ctk::widget::range_slider::{
    RANGE_SLIDER_INSET, RangeSlider, RangeSliderLayout, RangeSliderOutcome, RangeSliderState,
    RangeSliderStyle,
};
use ctk::{
    Border, DoubleClickTracker, FocusRing, ImeCursorState, ImeEvent, InlineEditorGeometry,
    Interaction, KeyPress, PaintCtx, PointerEvent, PointerPhase, SliderCatalog,
};
use ctk_scene::{Color, Radii, Rect, TextAlign, TextTruncate, TransformId};
use layer_ui::{ContactPhase, NumericControl, NumericOperation, PANEL_CONTROL_METRICS};

use crate::theme::{CapyClass, CapySlider, CapyTheme, UI_FONT_PX};

pub const NUMBER_ROW_HEIGHT: f32 = PANEL_CONTROL_METRICS.slider_height;
pub const NUMBER_HEADER_HEIGHT: f32 = PANEL_CONTROL_METRICS.control_height;
pub const NUMBER_DIAL_SIZE: f32 =
    PANEL_CONTROL_METRICS.slider_height - PANEL_CONTROL_METRICS.control_spacing * 2.0;
pub const NUMBER_TRACK_LEFT_INSET: f32 = 36.0;
pub const NUMBER_TRACK_RIGHT_INSET: f32 = 76.0;
pub const NUMBER_TRACK_BAND_HEIGHT: f32 = 16.0;
pub const RANGE_ROW_HEIGHT: f32 = 44.0;

const WIDE_ROW_MIN_WIDTH: f32 = 156.0;
const READOUT_MIN_WIDTH: f32 = 36.0;
const READOUT_GAP: f32 = 4.0;
const LABEL_GAP: f32 = 6.0;
const MIN_FILL_PX: f32 = 1.5;

pub struct NumericControlPolicy<'a>(pub &'a NumericControl);

impl NumberFieldPolicy for NumericControlPolicy<'_> {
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberRowMode {
    Slider { fill: f32, thumb_transform: TransformId },
    Dial { degrees: f64 },
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberRowLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub track_rect: Option<Rect>,
    pub dial_rect: Option<Rect>,
}

#[derive(Clone, Copy, Debug)]
pub struct NumberRow<'a> {
    pub rect: Rect,
    pub label: &'a str,
    pub readout: &'a str,
    pub mode: NumberRowMode,
    pub row_state: Interaction,
    pub readout_state: Interaction,
    pub editor: Option<&'a InlineEditorGeometry>,
    pub invalid: bool,
}

impl NumberRow<'_> {
    pub fn layout(rect: Rect, theme: &CapyTheme, is_slider: bool, is_dial: bool) -> NumberRowLayout {
        let m = &theme.metrics;
        let header_h = NUMBER_HEADER_HEIGHT.min(rect.height);
        let wide = rect.width >= WIDE_ROW_MIN_WIDTH;
        let readout_col = if wide {
            NUMBER_TRACK_RIGHT_INSET
        } else {
            (rect.width * 0.42).clamp(READOUT_MIN_WIDTH.min(rect.width * 0.5), NUMBER_TRACK_RIGHT_INSET)
        };
        let readout_w = (readout_col - READOUT_GAP).max(READOUT_MIN_WIDTH.min(readout_col));
        let dial_reserve = if is_dial { NUMBER_DIAL_SIZE + m.spacing.sm } else { 0.0 };
        let label_h = m.typography.body.line_height.min(header_h);
        let label_y = if is_slider {
            rect.y + (header_h - label_h) * 0.5
        } else {
            rect.y + (rect.height - label_h) * 0.5
        };
        let label_w = (rect.width - readout_col - dial_reserve - LABEL_GAP).max(12.0);
        let readout_y = if is_slider {
            rect.max_y() - header_h
        } else {
            rect.y + (rect.height - header_h) * 0.5
        };
        let readout_rect = Rect::new(rect.max_x() - readout_w, readout_y, readout_w, header_h);
        let track_rect = is_slider.then(|| {
            let track_h = 4.0;
            let track_left = if wide { NUMBER_TRACK_LEFT_INSET } else { 0.0 };
            let band_h = NUMBER_TRACK_BAND_HEIGHT.min(rect.height);
            let track_y = rect.max_y() - band_h + (band_h - track_h) * 0.5;
            Rect::new(
                rect.x + track_left,
                track_y,
                (rect.width - track_left - readout_col).max(12.0),
                track_h,
            )
        });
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
            readout_rect,
            track_rect,
            dial_rect,
        }
    }

    pub fn paint<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> NumberRowLayout {
        let (is_slider, is_dial) = (
            matches!(self.mode, NumberRowMode::Slider { .. }),
            matches!(self.mode, NumberRowMode::Dial { .. }),
        );
        let layout = Self::layout(self.rect, theme, is_slider, is_dial);
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.row_state.contains(Interaction::DISABLED);
        let text_color = if disabled { c.secondary_text.with_alpha(0.45) } else { c.text };

        ctx.declare(layout.label_rect)
            .text(self.label, m.typography.body, text_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();

        let readout_fill = if self.readout_state.contains(Interaction::DISABLED) {
            Color::TRANSPARENT
        } else {
            theme.state_tint(Color::TRANSPARENT, self.readout_state, 0.08, 0.16)
        };
        let focus_ring = self.readout_state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        NumberReadout {
            input_class: CapyClass,
            rect: layout.readout_rect,
            text: self.readout,
            style: NumberReadoutStyle {
                fill: readout_fill,
                border: Border::NONE,
                error_border: Border::new(c.error, m.border.emphasis),
                focus_ring,
                radius: m.radius.control,
                text_color,
                text: m.typography.body,
                pad_x: READOUT_PAD_X,
            },
            state: self.readout_state,
            editor: self.editor,
            invalid: self.invalid,
        }
        .paint(ctx, theme);

        match self.mode {
            NumberRowMode::Slider { fill, thumb_transform } => {
                if let Some(track) = layout.track_rect {
                    let style = theme.slider_style(CapySlider::Labeled, ctx.tone, self.row_state);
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
    pub fn slider_rect(rect: Rect, theme: &CapyTheme) -> Rect {
        let header_h = theme.metrics.typography.body.line_height + 2.0;
        let sh = (rect.height - header_h).max(16.0);
        Rect::new(rect.x, rect.y + header_h, rect.width, sh)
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
        let alpha = if disabled { 0.4 } else { 1.0 };
        let focus_ring = self.state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        let slider = RangeSlider {
            rect: slider_rect,
            low: self.low,
            high: self.high,
            active_handle: self.active_handle,
            focused_handle: self.focused_handle,
            style: RangeSliderStyle {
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
            },
        }
        .paint(ctx);
        RangeSliderRowLayout { label_rect, readout_rect, slider_rect, slider }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericControlAction<K> {
    SetValue { id: K, value: f32, phase: ContactPhase, commit: bool },
    Reset(K),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericControlsUpdate<K> {
    pub consumed: bool,
    pub capture: bool,
    pub release: bool,
    pub rebuild: bool,
    pub actions: Vec<NumericControlAction<K>>,
}

impl<K> Default for NumericControlsUpdate<K> {
    fn default() -> Self {
        Self {
            consumed: false,
            capture: false,
            release: false,
            rebuild: false,
            actions: Vec::new(),
        }
    }
}

struct ActiveField<K> {
    id: K,
    state: NumberFieldState,
    numeric: NumericControl,
    rect: Rect,
}

struct ActiveDial<K> {
    id: K,
    state: DialState,
    numeric: NumericControl,
    rect: Rect,
    value: f32,
}

struct ActiveRange<K> {
    ids: [K; 2],
    numerics: [NumericControl; 2],
    state: RangeSliderState,
    rect: Rect,
    fills: [f32; 2],
}

pub struct NumericControlsState<K> {
    field: Option<ActiveField<K>>,
    dial: Option<ActiveDial<K>>,
    range: Option<ActiveRange<K>>,
    double_click: DoubleClickTracker<K>,
}

impl<K> Default for NumericControlsState<K> {
    fn default() -> Self {
        Self {
            field: None,
            dial: None,
            range: None,
            double_click: DoubleClickTracker::new(),
        }
    }
}

fn fill_of(numeric: &NumericControl, value: f32) -> f32 {
    numeric.resolve(f64::from(value), NumericOperation::Format).map_or(0.0, |r| r.fill as f32)
}

fn value_at(numeric: &NumericControl, fill: f32) -> f32 {
    let op = NumericOperation::Position { position: f64::from(fill.clamp(0.0, 1.0)) };
    numeric.resolve(0.0, op).map_or(0.0, |r| r.value as f32)
}

impl<K: Copy + PartialEq> NumericControlsState<K> {
    pub const fn new() -> Self {
        Self {
            field: None,
            dial: None,
            range: None,
            double_click: DoubleClickTracker::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.field.as_ref().is_some_and(|f| !f.state.is_idle())
            || self.dial.as_ref().is_some_and(|d| d.state.is_dragging())
            || self.range.as_ref().is_some_and(|r| r.state.is_dragging())
    }

    pub fn is_editing(&self) -> bool {
        self.field.as_ref().is_some_and(|f| f.state.is_editing())
    }

    pub fn editing_geometry(&self, id: K) -> Option<(InlineEditorGeometry, bool)> {
        self.field
            .as_ref()
            .filter(|f| f.id == id)
            .and_then(|f| f.state.paint_geometry().map(|g| (g, f.state.is_invalid())))
    }

    pub fn active_range_handles(&self, ids: [K; 2]) -> (Option<u8>, Option<u8>) {
        self.range
            .as_ref()
            .filter(|r| r.ids == ids)
            .map_or((None, None), |r| (r.state.active_handle, Some(r.state.focused_handle)))
    }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.field.as_mut().and_then(|f| f.state.ime_state())
    }

    pub fn label_click(
        &mut self,
        id: K,
        pos: [f32; 2],
        now_ns: u64,
        numeric: &NumericControl,
    ) -> NumericControlsUpdate<K> {
        let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
        if self.double_click.record(id, pos, now_ns) {
            out.rebuild = true;
            if let Some(def) = numeric.default_value {
                out.actions.push(NumericControlAction::SetValue {
                    id,
                    value: def as f32,
                    phase: ContactPhase::Up,
                    commit: true,
                });
            } else {
                out.actions.push(NumericControlAction::Reset(id));
            }
        }
        out
    }

    pub fn begin_field(
        &mut self,
        id: K,
        event: &PointerEvent,
        rect: Rect,
        value: f32,
        scale: f32,
        numeric: NumericControl,
    ) -> NumericControlsUpdate<K> {
        let mut state = NumberFieldState::Idle;
        let policy = NumericControlPolicy(&numeric);
        let _ = state.handle_pointer(event, rect, f64::from(value), UI_FONT_PX, scale, &policy);
        self.field = Some(ActiveField { id, state, numeric, rect });
        NumericControlsUpdate { consumed: true, capture: true, rebuild: true, ..Default::default() }
    }

    pub fn begin_dial(
        &mut self,
        id: K,
        event: &PointerEvent,
        rect: Rect,
        value: f32,
        numeric: NumericControl,
    ) -> NumericControlsUpdate<K> {
        let mut state = DialState::new();
        let cur_deg = f64::from(value) * numeric.scale;
        let def_deg = numeric.default_value.map(|d| d * numeric.scale);
        let outcome = state.handle_pointer(event, rect, cur_deg, def_deg);
        let mut out = NumericControlsUpdate { consumed: true, capture: true, ..Default::default() };
        let mut val = value;
        if let DialOutcome::Changed { degrees, commit } = outcome {
            val = (degrees / numeric.scale) as f32;
            out.actions.push(NumericControlAction::SetValue {
                id,
                value: val,
                phase: if commit { ContactPhase::Up } else { ContactPhase::Down },
                commit,
            });
            out.rebuild = true;
            if commit {
                out.capture = false;
                out.release = true;
                return out;
            }
        }
        self.dial = Some(ActiveDial { id, state, numeric, rect, value: val });
        out
    }

    pub fn begin_range(
        &mut self,
        ids: [K; 2],
        event: &PointerEvent,
        rect: Rect,
        values: [f32; 2],
        numerics: [NumericControl; 2],
    ) -> NumericControlsUpdate<K> {
        let mut fills = [fill_of(&numerics[0], values[0]), fill_of(&numerics[1], values[1])];
        let mut state = RangeSliderState::new();
        let mut out = NumericControlsUpdate { consumed: true, capture: true, ..Default::default() };
        if let RangeSliderOutcome::Changed { values: next, handle, .. } =
            state.handle_pointer(event, rect, RANGE_SLIDER_INSET, fills, 0.0)
        {
            fills = next;
            let idx = usize::from(handle);
            out.actions.push(NumericControlAction::SetValue {
                id: ids[idx],
                value: value_at(&numerics[idx], next[idx]),
                phase: ContactPhase::Down,
                commit: false,
            });
            out.rebuild = true;
        }
        self.range = Some(ActiveRange { ids, numerics, state, rect, fills });
        out
    }

    pub fn continue_pointer(
        &mut self,
        event: &PointerEvent,
        scale: f32,
    ) -> Option<NumericControlsUpdate<K>> {
        if event.phase == PointerPhase::Down {
            return None;
        }
        if let Some(mut active) = self.range.take() {
            let outcome = active.state.handle_pointer(event, active.rect, RANGE_SLIDER_INSET, active.fills, 0.0);
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                RangeSliderOutcome::Changed { values, handle, commit } => {
                    active.fills = values;
                    let idx = usize::from(handle);
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.ids[idx],
                        value: value_at(&active.numerics[idx], values[idx]),
                        phase: if commit { ContactPhase::Up } else { ContactPhase::Move },
                        commit,
                    });
                    out.rebuild = true;
                    if commit { out.release = true; } else { self.range = Some(active); }
                }
                RangeSliderOutcome::Restored(vals) => {
                    for i in 0..2 {
                        out.actions.push(NumericControlAction::SetValue {
                            id: active.ids[i],
                            value: value_at(&active.numerics[i], vals[i]),
                            phase: ContactPhase::Cancel,
                            commit: true,
                        });
                    }
                    out.release = true;
                    out.rebuild = true;
                }
                RangeSliderOutcome::Ignored => {}
            }
            return Some(out);
        }
        if let Some(mut active) = self.dial.take() {
            let cur_deg = f64::from(active.value) * active.numeric.scale;
            let def_deg = active.numeric.default_value.map(|d| d * active.numeric.scale);
            let outcome = active.state.handle_pointer(event, active.rect, cur_deg, def_deg);
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                DialOutcome::Changed { degrees, commit } => {
                    active.value = (degrees / active.numeric.scale) as f32;
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: active.value,
                        phase: if commit { ContactPhase::Up } else { ContactPhase::Move },
                        commit,
                    });
                    out.rebuild = true;
                    if commit { out.release = true; } else { self.dial = Some(active); }
                }
                DialOutcome::Restored(deg) => {
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: (deg / active.numeric.scale) as f32,
                        phase: ContactPhase::Cancel,
                        commit: true,
                    });
                    out.release = true;
                    out.rebuild = true;
                }
                DialOutcome::Reset => {
                    out.actions.push(NumericControlAction::Reset(active.id));
                    out.release = true;
                    out.rebuild = true;
                }
                DialOutcome::Ignored => {}
            }
            return Some(out);
        }
        if self.field.as_ref().is_some_and(|f| f.state.is_scrubbing()) {
            let mut active = self.field.take().unwrap();
            let policy = NumericControlPolicy(&active.numeric);
            let cur = active.state.active_value().unwrap_or(0.0);
            let outcome = active.state.handle_pointer(event, active.rect, cur, UI_FONT_PX, scale, &policy);
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                NumberFieldOutcome::Preview(val) => {
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: val as f32,
                        phase: ContactPhase::Move,
                        commit: false,
                    });
                    out.rebuild = true;
                    self.field = Some(active);
                }
                NumberFieldOutcome::Committed(val) => {
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: val as f32,
                        phase: ContactPhase::Up,
                        commit: true,
                    });
                    out.release = true;
                    out.rebuild = true;
                }
                NumberFieldOutcome::BeganEdit => {
                    self.field = Some(active);
                    out.release = true;
                    out.rebuild = true;
                }
                NumberFieldOutcome::Restored(val) => {
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: val as f32,
                        phase: ContactPhase::Cancel,
                        commit: true,
                    });
                    out.release = true;
                    out.rebuild = true;
                }
                NumberFieldOutcome::Capture => {
                    self.field = Some(active);
                }
                _ => {}
            }
            return Some(out);
        }
        None
    }

    pub fn handle_key(&mut self, key: &KeyPress) -> Option<NumericControlsUpdate<K>> {
        if let Some(mut active) = self.field.take() {
            let policy = NumericControlPolicy(&active.numeric);
            match active.state.handle_key(key, &policy) {
                NumberFieldOutcome::Committed(val) => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::SetValue {
                            id: active.id, value: val as f32, phase: ContactPhase::Up, commit: true,
                        }],
                        ..Default::default()
                    });
                }
                NumberFieldOutcome::Restored(val) => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        release: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::SetValue {
                            id: active.id, value: val as f32, phase: ContactPhase::Cancel, commit: true,
                        }],
                        ..Default::default()
                    });
                }
                NumberFieldOutcome::EditingChanged | NumberFieldOutcome::InvalidInput => {
                    self.field = Some(active);
                    return Some(NumericControlsUpdate { consumed: true, rebuild: true, ..Default::default() });
                }
                _ => self.field = Some(active),
            }
        }
        if let Some(mut active) = self.dial.take() {
            let cur_deg = f64::from(active.value) * active.numeric.scale;
            let def_deg = active.numeric.default_value.map(|d| d * active.numeric.scale);
            match active.state.handle_key(key, cur_deg, def_deg) {
                DialOutcome::Changed { degrees, .. } => {
                    active.value = (degrees / active.numeric.scale) as f32;
                    let id = active.id;
                    let val = active.value;
                    self.dial = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::SetValue {
                            id, value: val, phase: ContactPhase::Up, commit: true,
                        }],
                        ..Default::default()
                    });
                }
                DialOutcome::Restored(deg) => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        release: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::SetValue {
                            id: active.id,
                            value: (deg / active.numeric.scale) as f32,
                            phase: ContactPhase::Cancel,
                            commit: true,
                        }],
                        ..Default::default()
                    });
                }
                DialOutcome::Reset => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::Reset(active.id)],
                        ..Default::default()
                    });
                }
                DialOutcome::Ignored => self.dial = Some(active),
            }
        }
        if let Some(mut active) = self.range.take() {
            match active.state.handle_key(key, active.fills, 0.05, 0.01, 0.0) {
                RangeSliderOutcome::Changed { values, handle, .. } => {
                    active.fills = values;
                    let idx = usize::from(handle);
                    let id = active.ids[idx];
                    let val = value_at(&active.numerics[idx], values[idx]);
                    self.range = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::SetValue {
                            id, value: val, phase: ContactPhase::Up, commit: true,
                        }],
                        ..Default::default()
                    });
                }
                RangeSliderOutcome::Restored(vals) => {
                    let actions = (0..2)
                        .map(|i| NumericControlAction::SetValue {
                            id: active.ids[i],
                            value: value_at(&active.numerics[i], vals[i]),
                            phase: ContactPhase::Cancel,
                            commit: true,
                        })
                        .collect();
                    return Some(NumericControlsUpdate {
                        consumed: true, release: true, rebuild: true, actions, ..Default::default()
                    });
                }
                RangeSliderOutcome::Ignored => self.range = Some(active),
            }
        }
        None
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> bool {
        self.field
            .as_mut()
            .is_some_and(|f| f.state.handle_ime(ime) != NumberFieldOutcome::Ignored)
    }

    pub fn handle_focus_lost(&mut self) -> Option<NumericControlsUpdate<K>> {
        let mut active = self.field.take()?;
        let policy = NumericControlPolicy(&active.numeric);
        let action = match active.state.handle_focus_lost(&policy) {
            NumberFieldOutcome::Committed(val) => Some(NumericControlAction::SetValue {
                id: active.id, value: val as f32, phase: ContactPhase::Up, commit: true,
            }),
            NumberFieldOutcome::Restored(val) => Some(NumericControlAction::SetValue {
                id: active.id, value: val as f32, phase: ContactPhase::Cancel, commit: true,
            }),
            _ => None,
        };
        Some(NumericControlsUpdate {
            consumed: true,
            rebuild: true,
            actions: action.into_iter().collect(),
            ..Default::default()
        })
    }

    pub fn cancel(&mut self) -> NumericControlsUpdate<K> {
        let mut out = NumericControlsUpdate::default();
        if let Some(mut f) = self.field.take()
            && let NumberFieldOutcome::Restored(val) = f.state.cancel()
        {
            out.actions.push(NumericControlAction::SetValue {
                id: f.id, value: val as f32, phase: ContactPhase::Cancel, commit: true,
            });
            out.rebuild = true;
        }
        if let Some(mut d) = self.dial.take()
            && let DialOutcome::Restored(deg) = d.state.cancel()
        {
            out.actions.push(NumericControlAction::SetValue {
                id: d.id, value: (deg / d.numeric.scale) as f32, phase: ContactPhase::Cancel, commit: true,
            });
            out.rebuild = true;
        }
        if let Some(mut r) = self.range.take()
            && let RangeSliderOutcome::Restored(vals) = r.state.cancel()
        {
            for i in 0..2 {
                out.actions.push(NumericControlAction::SetValue {
                    id: r.ids[i], value: value_at(&r.numerics[i], vals[i]), phase: ContactPhase::Cancel, commit: true,
                });
            }
            out.rebuild = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::widget::number_field::NumberFieldPolicy;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn fingerprint(&self, _: &()) -> u64 { 1 }
        fn build(&mut self, _: &(), out: &mut PaintCtx<'_, (), u8>) {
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
                rect,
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
        assert_eq!(cmds.len(), 4);
        assert!(matches!(cmds[0], DrawCmd::TextRun(_)));
        assert!(matches!(cmds[1], DrawCmd::TextRun(_)));
    }

    #[test]
    fn numeric_control_policy_evaluates_expressions_and_scrubs() {
        let control = NumericControl::brush_size();
        let policy = NumericControlPolicy(&control);
        assert_eq!(policy.parse("12 * 2"), Some(24.0));
        assert_eq!(policy.scrub(120.0, 4.0, false), 121.0);
        assert!((policy.scrub(120.0, 2.0, true) - 120.1).abs() < 1e-9);
    }

    #[test]
    fn number_row_dial_and_range_row_paint_cleanly() {
        let theme = CapyTheme::dark_default();
        let ((dial_layout, range), _) = capture([300.0, 200.0], |ctx| {
            let dial_layout = NumberRow {
                rect: Rect::new(8.0, 8.0, 226.0, NUMBER_ROW_HEIGHT),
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
            (dial_layout, range)
        });
        assert_eq!(dial_layout.dial_rect.unwrap().width, NUMBER_DIAL_SIZE);
        assert!(range.slider.low_handle.max_x() < range.slider.high_handle.x);
    }

    #[test]
    fn numeric_controls_state_drives_scrub_edit_dial_range_and_double_click_reset() {
        use ctk::{KeyModifiers, KeyPress, MouseButton, PointerEvent, PointerPhase};

        let mut ctrls = NumericControlsState::new();
        let mut size_spec = NumericControl::brush_size();
        size_spec.default_value = Some(16.0);
        let rect = Rect::new(150.0, 10.0, 68.0, 26.0);

        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [170.0, 20.0], [400.0, 400.0], 1);
        let u = ctrls.begin_field("size", &down, rect, 24.0, 1.0, size_spec.clone());
        assert!(u.capture);
        let up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [170.0, 20.0], [400.0, 400.0], 2);
        let edit_u = ctrls.continue_pointer(&up, 1.0).unwrap();
        assert!(ctrls.is_editing());
        assert!(edit_u.release);

        for (sym, ch) in [(0x0031, "1"), (0x0032, "2"), (0x002a, "*"), (0x0032, "2")] {
            let k = KeyPress { keysym: sym, utf8: ch.to_owned(), modifiers: KeyModifiers::default() };
            let _ = ctrls.handle_key(&k);
        }
        let enter = KeyPress { keysym: 0xff0d, utf8: String::new(), modifiers: KeyModifiers::default() };
        let committed = ctrls.handle_key(&enter).unwrap();
        assert!(matches!(
            committed.actions.as_slice(),
            [NumericControlAction::SetValue { id: "size", value, commit: true, .. }] if (*value - 24.0).abs() < 1e-3
        ));

        let c1 = ctrls.label_click("size", [20.0, 20.0], 1_000, &size_spec);
        assert!(c1.actions.is_empty());
        let c2 = ctrls.label_click("size", [21.0, 20.0], 100_000_000, &size_spec);
        assert!(matches!(
            c2.actions.as_slice(),
            [NumericControlAction::SetValue { id: "size", value, commit: true, .. }] if (*value - 16.0).abs() < 1e-3
        ));

        let range_rect = Rect::new(0.0, 0.0, 116.0, 24.0);
        let r_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [12.0, 12.0], [400.0, 400.0], 3);
        let r_start = ctrls.begin_range(
            ["lo", "hi"],
            &r_down,
            range_rect,
            [0.2, 0.8],
            [NumericControl::percent(), NumericControl::percent()],
        );
        assert!(r_start.capture);
        let r_cancel = ctrls.cancel();
        assert_eq!(r_cancel.actions.len(), 2);
    }
}
