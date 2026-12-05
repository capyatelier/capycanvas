use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign};

use crate::dispatch::{DoubleClickTracker, PointerEvent, PointerPhase};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing, TextInputCatalog, TypeStyle};
use crate::text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineTextEditor,
    KEYSYM_ESCAPE, KeyModifiers, KeyPress,
};
use crate::widget::dial::{DialOutcome, DialState};
use crate::widget::range_slider::{RANGE_SLIDER_INSET, RangeSliderOutcome, RangeSliderState};
use crate::widget::text_input::TextInputView;

pub const SCRUB_DRAG_SLOP: f32 = 3.0;
pub const READOUT_PAD_X: f32 = 6.0;

pub trait NumberFieldPolicy {
    fn scrub(&self, origin: f64, pixels: f64, fine: bool) -> f64;
    fn step(&self, current: f64, steps: f64, fine: bool) -> f64;
    fn parse(&self, text: &str) -> Option<f64>;
    fn edit_text(&self, value: f64) -> String;
    fn default_value(&self) -> Option<f64> {
        None
    }
    fn fill_of(&self, _value: f64) -> f32 {
        0.0
    }
    fn value_at(&self, fill: f32) -> f64 {
        f64::from(fill)
    }
    fn dial_scale(&self) -> f64 {
        1.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearNumberPolicy {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub fine_divisor: f64,
    pub pixels_per_step: f64,
    pub digits: u32,
    pub default_value: Option<f64>,
}

impl LinearNumberPolicy {
    pub const fn new(min: f64, max: f64, step: f64, digits: u32) -> Self {
        Self {
            min,
            max,
            step,
            fine_divisor: 10.0,
            pixels_per_step: 4.0,
            digits,
            default_value: None,
        }
    }

    pub const fn with_default(mut self, value: f64) -> Self {
        self.default_value = Some(value);
        self
    }

    fn clamp_round(&self, v: f64, fine: bool) -> f64 {
        let inc = if fine {
            (self.step / self.fine_divisor.max(1.0)).max(1e-6)
        } else {
            self.step.max(1e-6)
        };
        let snapped = (v / inc).round() * inc;
        snapped.clamp(self.min, self.max)
    }
}

impl NumberFieldPolicy for LinearNumberPolicy {
    fn scrub(&self, origin: f64, pixels: f64, fine: bool) -> f64 {
        if pixels == 0.0 {
            return origin.clamp(self.min, self.max);
        }
        let scale = if fine { self.fine_divisor.max(1.0) } else { 1.0 };
        let delta = pixels * self.step / self.pixels_per_step.max(1.0) / scale;
        self.clamp_round(origin + delta, fine)
    }

    fn step(&self, current: f64, steps: f64, fine: bool) -> f64 {
        let scale = if fine { self.fine_divisor.max(1.0) } else { 1.0 };
        self.clamp_round(current + steps * self.step / scale, fine)
    }

    fn parse(&self, text: &str) -> Option<f64> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return self.default_value;
        }
        let v: f64 = trimmed.parse().ok()?;
        v.is_finite().then(|| v.clamp(self.min, self.max))
    }

    fn edit_text(&self, value: f64) -> String {
        let raw = format!("{:.*}", self.digits as usize, value);
        if raw.contains('.') {
            let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" { "0".to_owned() } else { trimmed.to_owned() }
        } else {
            raw
        }
    }

    fn default_value(&self) -> Option<f64> {
        self.default_value
    }

    fn fill_of(&self, value: f64) -> f32 {
        let span = (self.max - self.min).max(1e-6);
        ((value - self.min) / span).clamp(0.0, 1.0) as f32
    }

    fn value_at(&self, fill: f32) -> f64 {
        self.min + f64::from(fill.clamp(0.0, 1.0)) * (self.max - self.min)
    }
}

#[derive(Default)]
pub enum NumberFieldState {
    #[default]
    Idle,
    Scrubbing {
        origin: f64,
        scrub_origin: f64,
        base_y: f32,
        last_y: f32,
        current: f64,
        fine: bool,
        moved: bool,
    },
    Editing {
        editor: Box<InlineTextEditor>,
        origin: f64,
        invalid: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberFieldOutcome {
    Ignored,
    Capture,
    Preview(f64),
    Committed(f64),
    Restored(f64),
    BeganEdit,
    EditingChanged,
    InvalidInput,
}

impl NumberFieldState {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_scrubbing(&self) -> bool {
        matches!(self, Self::Scrubbing { .. })
    }

    pub fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }

    pub fn is_invalid(&self) -> bool {
        matches!(self, Self::Editing { invalid: true, .. })
    }

    pub fn cursor(&self) -> CursorIcon {
        match self {
            Self::Editing { .. } => CursorIcon::Text,
            Self::Idle | Self::Scrubbing { .. } => CursorIcon::NsResize,
        }
    }

    pub fn active_value(&self) -> Option<f64> {
        match self {
            Self::Scrubbing { current, .. } => Some(*current),
            _ => None,
        }
    }

    pub fn editor(&self) -> Option<&InlineTextEditor> {
        match self {
            Self::Editing { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub fn editor_mut(&mut self) -> Option<&mut InlineTextEditor> {
        match self {
            Self::Editing { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub fn paint_geometry(&self) -> Option<InlineEditorGeometry> {
        self.editor().map(InlineTextEditor::paint_geometry)
    }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.editor_mut().map(InlineTextEditor::ime_state)
    }

    pub fn set_editor_box(&mut self, rect: Rect, scale: f32) {
        if let Some(editor) = self.editor_mut() {
            editor.set_box_rect(rect, scale);
        }
    }

    pub fn begin_edit(
        &mut self,
        value: f64,
        rect: Rect,
        font_size: f32,
        scale: f32,
        policy: &dyn NumberFieldPolicy,
    ) {
        let mut editor = Box::new(InlineTextEditor::new(&policy.edit_text(value), font_size, scale));
        editor.set_box_rect(rect, scale);
        *self = Self::Editing { editor, origin: value, invalid: false };
    }

    pub fn rebase_fine(&mut self, next_fine: bool) -> bool {
        let Self::Scrubbing { scrub_origin, base_y, last_y, current, fine, .. } = self else {
            return false;
        };
        if *fine == next_fine {
            return false;
        }
        *scrub_origin = *current;
        *base_y = *last_y;
        *fine = next_fine;
        true
    }

    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        readout_rect: Rect,
        current_value: f64,
        font_size: f32,
        scale: f32,
        policy: &dyn NumberFieldPolicy,
    ) -> NumberFieldOutcome {
        match event.phase {
            PointerPhase::Down => {
                if self.is_editing() {
                    return NumberFieldOutcome::EditingChanged;
                }
                *self = Self::Scrubbing {
                    origin: current_value,
                    scrub_origin: current_value,
                    base_y: event.pos[1],
                    last_y: event.pos[1],
                    current: current_value,
                    fine: event.modifiers.shift,
                    moved: false,
                };
                NumberFieldOutcome::Capture
            }
            PointerPhase::Move => {
                let Self::Scrubbing {
                    scrub_origin,
                    base_y,
                    last_y,
                    current,
                    fine,
                    moved,
                    ..
                } = self
                else {
                    return NumberFieldOutcome::Ignored;
                };
                let next_fine = event.modifiers.shift;
                if !*moved {
                    if (event.pos[1] - *base_y).abs() < SCRUB_DRAG_SLOP {
                        *fine = next_fine;
                        *last_y = event.pos[1];
                        return NumberFieldOutcome::Capture;
                    }
                    *moved = true;
                }
                if *fine != next_fine {
                    *scrub_origin = *current;
                    *base_y = *last_y;
                    *fine = next_fine;
                }
                let pixels = f64::from(*base_y - event.pos[1]);
                let next = policy.scrub(*scrub_origin, pixels, *fine);
                *current = next;
                *last_y = event.pos[1];
                NumberFieldOutcome::Preview(next)
            }
            PointerPhase::Up => {
                let prev = std::mem::replace(self, Self::Idle);
                match prev {
                    Self::Scrubbing { origin, current, moved, .. } => {
                        if moved {
                            NumberFieldOutcome::Committed(current)
                        } else {
                            self.begin_edit(origin, readout_rect, font_size, scale, policy);
                            NumberFieldOutcome::BeganEdit
                        }
                    }
                    other => {
                        *self = other;
                        NumberFieldOutcome::Ignored
                    }
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel(),
        }
    }

    pub fn handle_key(
        &mut self,
        key: &KeyPress,
        policy: &dyn NumberFieldPolicy,
    ) -> NumberFieldOutcome {
        match self {
            Self::Scrubbing { origin, .. } if key.keysym == KEYSYM_ESCAPE => {
                let restored = *origin;
                *self = Self::Idle;
                NumberFieldOutcome::Restored(restored)
            }
            Self::Scrubbing { .. } => {
                self.rebase_fine(key.modifiers.shift);
                NumberFieldOutcome::Ignored
            }
            Self::Editing { editor, origin, invalid } => match editor.handle_key(key) {
                InlineEditResult::Continue => {
                    *invalid = false;
                    NumberFieldOutcome::EditingChanged
                }
                InlineEditResult::Commit(text) => match policy.parse(&text) {
                    Some(value) => {
                        *self = Self::Idle;
                        NumberFieldOutcome::Committed(value)
                    }
                    None => {
                        *invalid = true;
                        NumberFieldOutcome::InvalidInput
                    }
                },
                InlineEditResult::Cancel => {
                    let restored = *origin;
                    *self = Self::Idle;
                    NumberFieldOutcome::Restored(restored)
                }
            },
            Self::Idle => NumberFieldOutcome::Ignored,
        }
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> NumberFieldOutcome {
        let Self::Editing { editor, invalid, .. } = self else {
            return NumberFieldOutcome::Ignored;
        };
        editor.apply_ime(ime);
        *invalid = false;
        NumberFieldOutcome::EditingChanged
    }

    pub fn handle_focus_lost(&mut self, policy: &dyn NumberFieldPolicy) -> NumberFieldOutcome {
        let prev = std::mem::replace(self, Self::Idle);
        match prev {
            Self::Editing { editor, origin, .. } => match policy.parse(&editor.committed_text()) {
                Some(value) => NumberFieldOutcome::Committed(value),
                None => NumberFieldOutcome::Restored(origin),
            },
            Self::Scrubbing { origin, .. } => NumberFieldOutcome::Restored(origin),
            Self::Idle => NumberFieldOutcome::Ignored,
        }
    }

    pub fn cancel(&mut self) -> NumberFieldOutcome {
        let prev = std::mem::replace(self, Self::Idle);
        match prev {
            Self::Scrubbing { origin, .. } | Self::Editing { origin, .. } => {
                NumberFieldOutcome::Restored(origin)
            }
            Self::Idle => NumberFieldOutcome::Ignored,
        }
    }

    pub fn handle_wheel(
        delta_y: f32,
        modifiers: KeyModifiers,
        current: f64,
        policy: &dyn NumberFieldPolicy,
    ) -> Option<f64> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return None;
        }
        Some(policy.step(current, f64::from(-delta_y), modifiers.shift))
    }

    pub fn handle_label_click<K: PartialEq>(
        tracker: &mut DoubleClickTracker<K>,
        key: K,
        pos: [f32; 2],
        now_ns: u64,
        policy: &dyn NumberFieldPolicy,
    ) -> Option<f64> {
        if tracker.record(key, pos, now_ns) {
            policy.default_value()
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberReadoutStyle {
    pub fill: Color,
    pub border: Border,
    pub error_border: Border,
    pub focus_ring: Option<FocusRing>,
    pub radius: f32,
    pub text_color: Color,
    pub text: TypeStyle,
    pub pad_x: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct NumberReadout<'a, C> {
    pub input_class: C,
    pub rect: Rect,
    pub text: &'a str,
    pub style: NumberReadoutStyle,
    pub state: Interaction,
    pub editor: Option<&'a InlineEditorGeometry>,
    pub invalid: bool,
}

impl<C: Copy> NumberReadout<'_, C> {
    pub fn paint<T, O, Th: TextInputCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        if let Some(geom) = self.editor {
            let input_state = self.state | Interaction::FOCUSED;
            TextInputView {
                class: self.input_class,
                geometry: geom,
                rect: self.rect,
                state: input_state,
            }
            .paint(ctx, theme);
            if self.invalid {
                ctx.declare(self.rect)
                    .radii(Radii::uniform(self.style.radius))
                    .border(self.style.error_border)
                    .finish();
            }
            return;
        }
        ctx.declare(self.rect)
            .radii(Radii::uniform(self.style.radius))
            .fill(self.style.fill)
            .border(self.style.border)
            .focus_ring(self.style.focus_ring)
            .finish();
        let lh = self.style.text.line_height;
        let text_r = Rect::new(
            self.rect.x + self.style.pad_x,
            self.rect.y + (self.rect.height - lh) * 0.5,
            (self.rect.width - self.style.pad_x * 2.0).max(4.0),
            lh,
        );
        ctx.declare(text_r)
            .text(self.text, self.style.text, self.style.text_color, TextAlign::End)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericControlAction<K> {
    SetValue { id: K, value: f32, phase: PointerPhase, commit: bool },
    DirectValue { id: K, value: f32 },
    Reset(K),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericControlsUpdate<K> {
    pub consumed: bool,
    pub capture: bool,
    pub release: bool,
    pub rebuild: bool,
    pub ime_changed: bool,
    pub focus_edit: Option<K>,
    pub focus_clear: bool,
    pub actions: Vec<NumericControlAction<K>>,
}

impl<K> Default for NumericControlsUpdate<K> {
    fn default() -> Self {
        Self {
            consumed: false,
            capture: false,
            release: false,
            rebuild: false,
            ime_changed: false,
            focus_edit: None,
            focus_clear: false,
            actions: Vec::new(),
        }
    }
}

pub struct NumericFieldBegin<K, P> {
    pub id: K,
    pub rect: Rect,
    pub value: f32,
    pub font_size: f32,
    pub scale: f32,
    pub policy: P,
}

pub struct NumericDialBegin<K, P> {
    pub id: K,
    pub rect: Rect,
    pub value: f32,
    pub policy: P,
}

pub struct NumericRangeBegin<K, P> {
    pub ids: [K; 2],
    pub rect: Rect,
    pub values: [f32; 2],
    pub policies: [P; 2],
    pub vertical: bool,
}

struct ActiveField<K, P> {
    id: K,
    state: NumberFieldState,
    policy: P,
    rect: Rect,
    font_size: f32,
    scrub_started: bool,
}

struct ActiveDial<K, P> {
    id: K,
    state: DialState,
    policy: P,
    rect: Rect,
    value: f32,
}

struct ActiveRange<K, P> {
    ids: [K; 2],
    policies: [P; 2],
    state: RangeSliderState,
    rect: Rect,
    fills: [f32; 2],
    vertical: bool,
}

pub struct NumericControlsState<K, P> {
    field: Option<ActiveField<K, P>>,
    dial: Option<ActiveDial<K, P>>,
    range: Option<ActiveRange<K, P>>,
    double_click: DoubleClickTracker<K>,
}

impl<K, P> Default for NumericControlsState<K, P> {
    fn default() -> Self {
        Self {
            field: None,
            dial: None,
            range: None,
            double_click: DoubleClickTracker::new(),
        }
    }
}

impl<K: Clone + PartialEq, P: NumberFieldPolicy> NumericControlsState<K, P> {
    pub const fn new() -> Self {
        Self {
            field: None,
            dial: None,
            range: None,
            double_click: DoubleClickTracker::new(),
        }
    }

    pub fn has_active_drag(&self) -> bool {
        self.field.as_ref().is_some_and(|f| f.state.is_scrubbing())
            || self.dial.as_ref().is_some_and(|d| d.state.is_dragging())
            || self.range.as_ref().is_some_and(|r| r.state.is_dragging())
    }

    pub fn is_active(&self) -> bool {
        self.has_active_drag() || self.is_editing()
    }

    pub fn is_editing(&self) -> bool {
        self.field.as_ref().is_some_and(|f| f.state.is_editing())
    }

    pub fn focused_control(&self) -> Option<&K> {
        self.field.as_ref().map(|f| &f.id)
            .or_else(|| self.dial.as_ref().map(|d| &d.id))
            .or_else(|| self.range.as_ref().map(|r| &r.ids[r.state.focused_handle as usize]))
    }

    pub fn clear_inactive_focus(&mut self) {
        if !self.has_active_drag() && !self.is_editing() {
            self.dial = None;
            self.range = None;
        }
    }

    pub fn editing_id(&self) -> Option<&K> {
        self.field.as_ref().filter(|f| f.state.is_editing()).map(|f| &f.id)
    }

    pub fn has_ime_preedit(&self) -> bool {
        self.field
            .as_ref()
            .and_then(|f| f.state.editor())
            .is_some_and(|e| e.paint_geometry().preedit_underline.is_some())
    }

    pub fn editing_geometry(&self, id: &K) -> Option<(InlineEditorGeometry, bool)> {
        self.field
            .as_ref()
            .filter(|f| &f.id == id)
            .and_then(|f| f.state.paint_geometry().map(|g| (g, f.state.is_invalid())))
    }

    pub fn active_range_handles(&self, ids: &[K; 2]) -> (Option<u8>, Option<u8>) {
        self.range
            .as_ref()
            .filter(|r| &r.ids == ids)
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
        policy: &P,
    ) -> NumericControlsUpdate<K> {
        let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
        if self.double_click.record(id.clone(), pos, now_ns) {
            out.rebuild = true;
            if let Some(def) = policy.default_value() {
                out.actions.push(NumericControlAction::DirectValue { id, value: def as f32 });
            } else {
                out.actions.push(NumericControlAction::Reset(id));
            }
        }
        out
    }

    pub fn begin_field(
        &mut self,
        spec: NumericFieldBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        if let Some(active) = self.field.as_mut()
            && active.state.is_editing()
            && active.id == spec.id
        {
            active.rect = spec.rect;
            active.state.set_editor_box(spec.rect, spec.scale);
            if let Some(editor) = active.state.editor_mut() {
                editor.move_to_point(event.pos, READOUT_PAD_X);
            }
            return NumericControlsUpdate {
                consumed: true, rebuild: true, ime_changed: true,
                focus_edit: Some(spec.id),
                ..Default::default()
            };
        }
        let mut out = if self.is_editing() {
            self.handle_focus_lost().unwrap_or_default()
        } else {
            NumericControlsUpdate::default()
        };
        self.dial = None;
        self.range = None;
        let mut state = NumberFieldState::Idle;
        let _ = state.handle_pointer(
            event,
            spec.rect,
            f64::from(spec.value),
            spec.font_size,
            spec.scale,
            &spec.policy,
        );
        self.field = Some(ActiveField {
            id: spec.id,
            state,
            policy: spec.policy,
            rect: spec.rect,
            font_size: spec.font_size,
            scrub_started: false,
        });
        out.consumed = true;
        out.capture = true;
        out.rebuild = true;
        out
    }

    pub fn begin_keyboard_field(&mut self, spec: NumericFieldBegin<K, P>) -> NumericControlsUpdate<K> {
        self.dial = None;
        self.range = None;
        let mut state = NumberFieldState::Idle;
        state.begin_edit(f64::from(spec.value), spec.rect, spec.font_size, spec.scale, &spec.policy);
        let id = spec.id;
        self.field = Some(ActiveField {
            id: id.clone(), state, policy: spec.policy, rect: spec.rect,
            font_size: spec.font_size, scrub_started: false,
        });
        NumericControlsUpdate { consumed: true, rebuild: true, ime_changed: true,
            focus_edit: Some(id), ..Default::default() }
    }

    pub fn focus_dial(&mut self, spec: NumericDialBegin<K, P>) {
        self.field = None;
        self.range = None;
        self.dial = Some(ActiveDial { id: spec.id, state: DialState::new(), policy: spec.policy, rect: spec.rect, value: spec.value });
    }

    pub fn focus_range(&mut self, spec: NumericRangeBegin<K, P>, handle: u8) {
        self.field = None;
        self.dial = None;
        let mut state = RangeSliderState::new();
        state.set_focused_handle(handle);
        let fills = [
            spec.policies[0].fill_of(f64::from(spec.values[0])),
            spec.policies[1].fill_of(f64::from(spec.values[1])),
        ];
        self.range = Some(ActiveRange { ids: spec.ids, policies: spec.policies, state, rect: spec.rect, fills, vertical: spec.vertical });
    }

    pub fn begin_dial(
        &mut self,
        spec: NumericDialBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        let mut out = if self.is_editing() {
            self.handle_focus_lost().unwrap_or_default()
        } else {
            NumericControlsUpdate::default()
        };
        self.range = None;
        let mut state = self.dial.take().filter(|a| a.id == spec.id).map_or_else(DialState::new, |a| a.state);
        let scale = spec.policy.dial_scale();
        let cur_deg = f64::from(spec.value) * scale;
        let def_deg = spec.policy.default_value().map(|d| d * scale);
        let outcome = state.handle_pointer(event, spec.rect, cur_deg, def_deg);
        out.consumed = true;
        out.capture = true;
        out.focus_edit = Some(spec.id.clone());
        let mut val = spec.value;
        if let DialOutcome::Changed { degrees, commit } = outcome {
            val = (degrees / scale) as f32;
            out.actions.push(if commit {
                NumericControlAction::DirectValue { id: spec.id.clone(), value: val }
            } else {
                NumericControlAction::SetValue { id: spec.id.clone(), value: val, phase: PointerPhase::Down, commit: false }
            });
            out.rebuild = true;
            if commit {
                out.capture = false;
                out.release = true;
            }
        } else if matches!(outcome, DialOutcome::Reset) {
            out.actions.push(NumericControlAction::Reset(spec.id.clone()));
            out.capture = false;
            out.release = true;
            out.rebuild = true;
        }
        self.dial = Some(ActiveDial {
            id: spec.id,
            state,
            policy: spec.policy,
            rect: spec.rect,
            value: val,
        });
        out
    }

    pub fn begin_range(
        &mut self,
        spec: NumericRangeBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        let mut out = if self.is_editing() {
            self.handle_focus_lost().unwrap_or_default()
        } else {
            NumericControlsUpdate::default()
        };
        let mut fills = [
            spec.policies[0].fill_of(f64::from(spec.values[0])),
            spec.policies[1].fill_of(f64::from(spec.values[1])),
        ];
        self.dial = None;
        let mut state = self.range.take().filter(|r| r.ids == spec.ids).map_or_else(RangeSliderState::new, |r| r.state);
        out.consumed = true;
        out.capture = true;
        if let RangeSliderOutcome::Changed { values: next, handle, .. } = state.handle_pointer_axis(
            event,
            spec.rect,
            RANGE_SLIDER_INSET,
            fills,
            0.0,
            spec.vertical,
        ) {
            fills = next;
            let idx = usize::from(handle);
            out.focus_edit = Some(spec.ids[idx].clone());
            out.actions.push(NumericControlAction::SetValue {
                id: spec.ids[idx].clone(),
                value: spec.policies[idx].value_at(next[idx]) as f32,
                phase: PointerPhase::Down,
                commit: false,
            });
            out.rebuild = true;
        }
        self.range = Some(ActiveRange {
            ids: spec.ids,
            policies: spec.policies,
            state,
            rect: spec.rect,
            fills,
            vertical: spec.vertical,
        });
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
        if self.range.as_ref().is_some_and(|r| r.state.is_dragging()) {
            let mut active = self.range.take().unwrap();
            let outcome = active.state.handle_pointer_axis(
                event,
                active.rect,
                RANGE_SLIDER_INSET,
                active.fills,
                0.0,
                active.vertical,
            );
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                RangeSliderOutcome::Changed { values, handle, commit } => {
                    active.fills = values;
                    let idx = usize::from(handle);
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.ids[idx].clone(),
                        value: active.policies[idx].value_at(values[idx]) as f32,
                        phase: if commit { PointerPhase::Up } else { PointerPhase::Move },
                        commit,
                    });
                    out.rebuild = true;
                    if commit { out.release = true; }
                    self.range = Some(active);
                }
                RangeSliderOutcome::Restored(vals) => {
                    let i = usize::from(active.state.focused_handle);
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.ids[i].clone(), value: active.policies[i].value_at(vals[i]) as f32,
                        phase: PointerPhase::Cancel, commit: true,
                    });
                    out.release = true;
                    out.rebuild = true;
                }
                RangeSliderOutcome::Ignored => {}
            }
            return Some(out);
        }
        if self.dial.as_ref().is_some_and(|d| d.state.is_dragging()) {
            let mut active = self.dial.take().unwrap();
            let dial_scale = active.policy.dial_scale();
            let cur_deg = f64::from(active.value) * dial_scale;
            let def_deg = active.policy.default_value().map(|d| d * dial_scale);
            let outcome = active.state.handle_pointer(event, active.rect, cur_deg, def_deg);
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                DialOutcome::Changed { degrees, commit } => {
                    active.value = (degrees / dial_scale) as f32;
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id.clone(),
                        value: active.value,
                        phase: if commit { PointerPhase::Up } else { PointerPhase::Move },
                        commit,
                    });
                    out.rebuild = true;
                    if commit { out.release = true; }
                    self.dial = Some(active);
                }
                DialOutcome::Restored(deg) => {
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id,
                        value: (deg / dial_scale) as f32,
                        phase: PointerPhase::Cancel,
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
            let cur = active.state.active_value().unwrap_or(0.0);
            let outcome = active.state.handle_pointer(
                event,
                active.rect,
                cur,
                active.font_size,
                scale,
                &active.policy,
            );
            let mut out = NumericControlsUpdate { consumed: true, ..Default::default() };
            match outcome {
                NumberFieldOutcome::Preview(val) => {
                    if !active.scrub_started {
                        out.actions.push(NumericControlAction::SetValue {
                            id: active.id.clone(), value: cur as f32, phase: PointerPhase::Down, commit: false,
                        });
                        active.scrub_started = true;
                    }
                    out.actions.push(NumericControlAction::SetValue {
                        id: active.id.clone(),
                        value: val as f32,
                        phase: PointerPhase::Move,
                        commit: false,
                    });
                    out.rebuild = true;
                    self.field = Some(active);
                }
                NumberFieldOutcome::Committed(val) => {
                    out.actions.push(if active.scrub_started {
                        NumericControlAction::SetValue { id: active.id, value: val as f32, phase: PointerPhase::Up, commit: true }
                    } else {
                        NumericControlAction::DirectValue { id: active.id, value: val as f32 }
                    });
                    out.release = true;
                    out.rebuild = true;
                }
                NumberFieldOutcome::BeganEdit => {
                    out.focus_edit = Some(active.id.clone());
                    out.ime_changed = true;
                    out.release = true;
                    out.rebuild = true;
                    self.field = Some(active);
                }
                NumberFieldOutcome::Restored(val) => {
                    if active.scrub_started {
                        out.actions.push(NumericControlAction::SetValue {
                            id: active.id, value: val as f32, phase: PointerPhase::Cancel, commit: true,
                        });
                    }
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
            let was_editing = active.state.is_editing();
            let was_scrubbing = active.state.is_scrubbing();
            match active.state.handle_key(key, &active.policy) {
                NumberFieldOutcome::Committed(val) => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        ime_changed: was_editing,
                        focus_clear: was_editing,
                        actions: vec![NumericControlAction::DirectValue { id: active.id, value: val as f32 }],
                        ..Default::default()
                    });
                }
                NumberFieldOutcome::Restored(val) => {
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        release: was_scrubbing,
                        rebuild: true,
                        ime_changed: was_editing,
                        focus_clear: was_editing,
                        actions: active.scrub_started.then(|| NumericControlAction::SetValue {
                            id: active.id, value: val as f32, phase: PointerPhase::Cancel, commit: true,
                        }).into_iter().collect(),
                        ..Default::default()
                    });
                }
                NumberFieldOutcome::EditingChanged => {
                    self.field = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        ime_changed: true,
                        ..Default::default()
                    });
                }
                NumberFieldOutcome::InvalidInput => {
                    self.field = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        ..Default::default()
                    });
                }
                _ => self.field = Some(active),
            }
        }
        if let Some(mut active) = self.dial.take() {
            let dial_scale = active.policy.dial_scale();
            let cur_deg = f64::from(active.value) * dial_scale;
            let def_deg = active.policy.default_value().map(|d| d * dial_scale);
            match active.state.handle_key(key, cur_deg, def_deg) {
                DialOutcome::Changed { degrees, .. } => {
                    active.value = (degrees / dial_scale) as f32;
                    let id = active.id.clone();
                    let val = active.value;
                    self.dial = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::DirectValue { id, value: val }],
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
                            value: (deg / dial_scale) as f32,
                            phase: PointerPhase::Cancel,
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
                    let id = active.ids[idx].clone();
                    let val = active.policies[idx].value_at(values[idx]) as f32;
                    self.range = Some(active);
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        rebuild: true,
                        actions: vec![NumericControlAction::DirectValue { id, value: val }],
                        ..Default::default()
                    });
                }
                RangeSliderOutcome::Restored(vals) => {
                    let i = usize::from(active.state.focused_handle);
                    let actions = vec![NumericControlAction::SetValue {
                        id: active.ids[i].clone(), value: active.policies[i].value_at(vals[i]) as f32,
                        phase: PointerPhase::Cancel, commit: true,
                    }];
                    return Some(NumericControlsUpdate {
                        consumed: true,
                        release: true,
                        rebuild: true,
                        actions,
                        ..Default::default()
                    });
                }
                RangeSliderOutcome::Ignored => self.range = Some(active),
            }
        }
        None
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> Option<NumericControlsUpdate<K>> {
        let active = self.field.as_mut()?;
        (active.state.handle_ime(ime) != NumberFieldOutcome::Ignored).then(|| NumericControlsUpdate {
            consumed: true,
            rebuild: true,
            ime_changed: true,
            ..Default::default()
        })
    }

    pub fn handle_wheel(
        &mut self,
        id: K,
        delta_y: f32,
        modifiers: KeyModifiers,
        current: f32,
        policy: &P,
    ) -> Option<NumericControlsUpdate<K>> {
        let mut out = if self.is_editing() {
            let mut u = self.handle_focus_lost().unwrap_or_default();
            u.focus_clear = true;
            u
        } else {
            NumericControlsUpdate::default()
        };
        let base = out
            .actions
            .iter()
            .rev()
            .find_map(|a| match a {
                NumericControlAction::SetValue { id: aid, value, .. }
                | NumericControlAction::DirectValue { id: aid, value } if aid == &id => Some(*value),
                _ => None,
            })
            .unwrap_or(current);
        let next = NumberFieldState::handle_wheel(delta_y, modifiers, f64::from(base), policy)?;
        out.consumed = true;
        out.rebuild = true;
        out.actions.push(NumericControlAction::DirectValue { id, value: next as f32 });
        Some(out)
    }

    pub fn handle_focus_lost(&mut self) -> Option<NumericControlsUpdate<K>> {
        let mut active = self.field.take()?;
        let was_editing = active.state.is_editing();
        let action = match active.state.handle_focus_lost(&active.policy) {
            NumberFieldOutcome::Committed(val) => Some(NumericControlAction::DirectValue { id: active.id, value: val as f32 }),
            NumberFieldOutcome::Restored(val) if active.scrub_started => Some(NumericControlAction::SetValue {
                id: active.id, value: val as f32, phase: PointerPhase::Cancel, commit: true,
            }),
            _ => None,
        };
        Some(NumericControlsUpdate {
            consumed: false,
            rebuild: true,
            ime_changed: was_editing,
            actions: action.into_iter().collect(),
            ..Default::default()
        })
    }

    pub fn cancel(&mut self) -> NumericControlsUpdate<K> {
        let mut out = NumericControlsUpdate::default();
        if let Some(mut f) = self.field.take() {
            let was_editing = f.state.is_editing();
            if let NumberFieldOutcome::Restored(val) = f.state.cancel() {
                if f.scrub_started {
                    out.actions.push(NumericControlAction::SetValue {
                        id: f.id, value: val as f32, phase: PointerPhase::Cancel, commit: true,
                    });
                }
                out.rebuild = true;
                out.ime_changed |= was_editing;
                out.focus_clear |= was_editing;
            }
        }
        if let Some(mut d) = self.dial.take()
            && let DialOutcome::Restored(deg) = d.state.cancel()
        {
            let scale = d.policy.dial_scale();
            out.actions.push(NumericControlAction::SetValue {
                id: d.id,
                value: (deg / scale) as f32,
                phase: PointerPhase::Cancel,
                commit: true,
            });
            out.rebuild = true;
        }
        if let Some(mut r) = self.range.take()
            && let RangeSliderOutcome::Restored(vals) = r.state.cancel()
        {
            let i = usize::from(r.state.focused_handle);
            out.actions.push(NumericControlAction::SetValue {
                id: r.ids[i].clone(), value: r.policies[i].value_at(vals[i]) as f32,
                phase: PointerPhase::Cancel, commit: true,
            });
            out.rebuild = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::MouseButton;
    use crate::text_edit::{KEYSYM_RETURN, KeyModifiers};

    fn mouse(phase: PointerPhase, y: f32, shift: bool) -> PointerEvent {
        PointerEvent::mouse(MouseButton::Primary, phase, [40.0, y], [400.0, 400.0], 1)
            .with_modifiers(KeyModifiers { shift, ..KeyModifiers::default() })
    }

    fn key(keysym: u32, utf8: &str) -> KeyPress {
        KeyPress { keysym, utf8: utf8.to_owned(), modifiers: KeyModifiers::default() }
    }

    #[test]
    fn scrub_shift_fine_rebase_has_zero_jump_and_escape_restores() {
        let policy = LinearNumberPolicy::new(0.0, 200.0, 1.0, 2);
        let rect = Rect::new(100.0, 10.0, 68.0, 26.0);
        let mut field = NumberFieldState::Idle;
        assert_eq!(field.cursor(), CursorIcon::NsResize);

        assert_eq!(
            field.handle_pointer(&mouse(PointerPhase::Down, 100.0, false), rect, 50.0, 14.0, 1.0, &policy),
            NumberFieldOutcome::Capture,
        );
        assert_eq!(
            field.handle_pointer(&mouse(PointerPhase::Move, 80.0, false), rect, 50.0, 14.0, 1.0, &policy),
            NumberFieldOutcome::Preview(55.0),
        );
        assert_eq!(
            field.handle_pointer(&mouse(PointerPhase::Move, 80.0, true), rect, 55.0, 14.0, 1.0, &policy),
            NumberFieldOutcome::Preview(55.0),
        );
        let fine_move = field.handle_pointer(&mouse(PointerPhase::Move, 76.0, true), rect, 55.0, 14.0, 1.0, &policy);
        assert_eq!(fine_move, NumberFieldOutcome::Preview(55.1));

        assert_eq!(
            field.handle_pointer(&mouse(PointerPhase::Move, 76.0, false), rect, 55.1, 14.0, 1.0, &policy),
            NumberFieldOutcome::Preview(55.1),
        );

        assert_eq!(
            field.handle_key(&key(KEYSYM_ESCAPE, ""), &policy),
            NumberFieldOutcome::Restored(50.0),
        );
        assert!(field.is_idle());
    }

    #[test]
    fn click_enters_edit_mode_commits_or_cancels_and_focus_lost_commits() {
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1).with_default(42.0);
        let rect = Rect::new(100.0, 10.0, 68.0, 26.0);
        let mut field = NumberFieldState::Idle;

        field.handle_pointer(&mouse(PointerPhase::Down, 20.0, false), rect, 25.0, 14.0, 1.0, &policy);
        assert_eq!(
            field.handle_pointer(&mouse(PointerPhase::Up, 21.0, false), rect, 25.0, 14.0, 1.0, &policy),
            NumberFieldOutcome::BeganEdit,
        );
        assert!(field.is_editing());
        assert_eq!(field.cursor(), CursorIcon::Text);

        field.handle_key(&key(0x0037, "7"), &policy);
        field.handle_key(&key(0x0035, "5"), &policy);
        assert_eq!(
            field.handle_key(&key(KEYSYM_RETURN, ""), &policy),
            NumberFieldOutcome::Committed(75.0),
        );
        assert!(field.is_idle());

        field.begin_edit(75.0, rect, 14.0, 1.0, &policy);
        field.handle_key(&key(0x0061, "a"), &policy);
        assert_eq!(
            field.handle_key(&key(KEYSYM_RETURN, ""), &policy),
            NumberFieldOutcome::InvalidInput,
        );
        assert!(field.is_invalid());
        assert_eq!(
            field.handle_key(&key(KEYSYM_ESCAPE, ""), &policy),
            NumberFieldOutcome::Restored(75.0),
        );

        field.begin_edit(75.0, rect, 14.0, 1.0, &policy);
        field.handle_key(&key(0x0031, "1"), &policy);
        field.handle_key(&key(0x0032, "2"), &policy);
        assert_eq!(field.handle_focus_lost(&policy), NumberFieldOutcome::Committed(12.0));
    }

    #[test]
    fn wheel_steps_and_double_click_resets_to_default() {
        let policy = LinearNumberPolicy::new(0.0, 100.0, 2.0, 1).with_default(30.0);
        let normal = KeyModifiers::default();
        let fine = KeyModifiers { shift: true, ..KeyModifiers::default() };

        assert_eq!(NumberFieldState::handle_wheel(-1.0, normal, 10.0, &policy), Some(12.0));
        let fine_val = NumberFieldState::handle_wheel(-1.0, fine, 10.0, &policy).unwrap();
        assert!((fine_val - 10.2).abs() < 1e-9);

        let mut clicks = DoubleClickTracker::new();
        assert_eq!(NumberFieldState::handle_label_click(&mut clicks, "size", [10.0, 10.0], 100, &policy), None);
        assert_eq!(
            NumberFieldState::handle_label_click(&mut clicks, "size", [11.0, 10.0], 200_000_000, &policy),
            Some(30.0),
        );
    }

    #[test]
    fn numeric_controls_state_arbitrates_edit_ime_wheel_and_both_range_axes() {
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1).with_default(20.0);
        let rect = Rect::new(150.0, 10.0, 68.0, 26.0);
        let mut ctrls: NumericControlsState<&str, LinearNumberPolicy> = NumericControlsState::new();

        let down = mouse(PointerPhase::Down, 20.0, false);
        let u0 = ctrls.begin_field(
            NumericFieldBegin { id: "size", rect, value: 24.0, font_size: 14.0, scale: 1.0, policy },
            &down,
        );
        assert!(u0.capture && ctrls.has_active_drag() && !ctrls.is_editing());

        let up = mouse(PointerPhase::Up, 20.0, false);
        let u1 = ctrls.continue_pointer(&up, 1.0).unwrap();
        assert!(u1.release && u1.ime_changed && u1.focus_edit == Some("size"));
        assert!(ctrls.is_editing() && !ctrls.has_active_drag());

        let pre = ctrls.handle_ime(&ImeEvent {
            preedit: Some("5".to_owned()),
            preedit_cursor: Some((0, 1)),
            ..ImeEvent::default()
        });
        assert!(pre.unwrap().ime_changed && ctrls.has_ime_preedit());
        let esc_pre = ctrls.handle_key(&key(KEYSYM_ESCAPE, "")).unwrap();
        assert!(esc_pre.consumed && !esc_pre.focus_clear && ctrls.is_editing() && !ctrls.has_ime_preedit());

        let commit = ctrls.handle_ime(&ImeEvent { commit: Some("64".to_owned()), ..ImeEvent::default() });
        assert!(commit.unwrap().ime_changed);
        let ret = ctrls.handle_key(&key(KEYSYM_RETURN, "")).unwrap();
        assert!(ret.focus_clear && ret.ime_changed && !ctrls.is_editing());
        assert_eq!(
            ret.actions,
            vec![NumericControlAction::DirectValue { id: "size", value: 64.0 }],
        );

        let wheel = ctrls.handle_wheel("size", -2.0, KeyModifiers::default(), 64.0, &policy).unwrap();
        assert_eq!(
            wheel.actions,
            vec![NumericControlAction::DirectValue { id: "size", value: 66.0 }],
        );

        let vrect = Rect::new(0.0, 0.0, 32.0, 116.0);
        let v_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [16.0, 28.0], [300.0, 300.0], 10);
        let r0 = ctrls.begin_range(
            NumericRangeBegin {
                ids: ["lo", "hi"],
                rect: vrect,
                values: [20.0, 80.0],
                policies: [policy, policy],
                vertical: true,
            },
            &v_down,
        );
        assert!(r0.capture && ctrls.has_active_drag());
        let v_up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [16.0, 48.0], [300.0, 300.0], 11);
        let r1 = ctrls.continue_pointer(&v_up, 1.0).unwrap();
        assert!(r1.release && !ctrls.has_active_drag());
        assert!(matches!(
            r1.actions.as_slice(),
            [NumericControlAction::SetValue { id: "hi", value, commit: true, .. }] if (*value - 60.0).abs() < 1e-2
        ));
    }
}
