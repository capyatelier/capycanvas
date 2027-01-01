use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign};

use crate::component::{TrackDrag, slider_fraction};
use crate::dispatch::{CaptureAction, PointerEvent, PointerPhase, PressId, PressMap};
use crate::{Update, UpdateOp};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing, TextInputCatalog, TypeStyle};
use crate::text_edit::{ImeCursorState, ImeEvent, KEYSYM_ESCAPE, KeyModifiers, KeyPress, slider_key_steps};
use crate::widget::dial::{DialOutcome, DialState};
use crate::widget::range_slider::{RANGE_SLIDER_INSET, RangeSliderOutcome, RangeSliderState};
use crate::widget::text_field::{TextField, TextFieldEvent, TextFieldView};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrubDrag {
    start_y: f32,
    moved: bool,
}

impl ScrubDrag {
    pub fn press(event: &PointerEvent) -> Self { Self { start_y: event.pos[1], moved: false } }
    pub fn moved(&self) -> bool { self.moved }
    pub fn pixels(&self, y: f32) -> f32 { self.start_y - y }

    pub fn drag(&mut self, event: &PointerEvent) -> Option<f32> {
        let pixels = self.pixels(event.pos[1]);
        self.moved |= pixels.abs() >= event.slop();
        self.moved.then_some(pixels)
    }
}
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
    fn value_at(&self, _current: f64, fill: f32) -> f64 {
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

    fn value_at(&self, _current: f64, fill: f32) -> f64 {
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
        drag: ScrubDrag,
        press: PressId,
    },
    Editing {
        field: TextField,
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

fn wheel_steps(delta_y: f32) -> Option<f64> {
    (delta_y.is_finite() && delta_y != 0.0).then_some(-f64::from(delta_y))
}

impl NumberFieldState {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_scrubbing(&self) -> bool {
        matches!(self, Self::Scrubbing { .. })
    }

    pub(crate) fn press_id(&self) -> Option<PressId> {
        match self {
            Self::Scrubbing { press, .. } => Some(*press),
            _ => None,
        }
    }

    pub fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }

    pub fn is_invalid(&self) -> bool {
        matches!(self, Self::Editing { invalid: true, .. })
    }

    pub fn cursor(&self) -> CursorIcon {
        crate::CursorRole::NumericReadout { editing: self.is_editing() }.icon()
    }

    pub fn active_value(&self) -> Option<f64> {
        match self {
            Self::Scrubbing { current, .. } => Some(*current),
            _ => None,
        }
    }

    pub fn field(&self) -> Option<&TextField> {
        match self {
            Self::Editing { field, .. } => Some(field),
            _ => None,
        }
    }

    pub fn field_mut(&mut self) -> Option<&mut TextField> {
        match self {
            Self::Editing { field, .. } => Some(field),
            _ => None,
        }
    }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.field_mut().and_then(TextField::ime_state)
    }

    pub fn select_text(&mut self, event: &PointerEvent, rect: Rect, scale: f32) -> Update<TextFieldEvent> {
        let Some(field) = self.field_mut() else { return Update::ignored() };
        field.set_scale(scale);
        field.place(Some(rect));
        field.pointer(event, true)
    }

    pub fn begin_edit(
        &mut self,
        value: f64,
        rect: Rect,
        font_size: f32,
        scale: f32,
        policy: &dyn NumberFieldPolicy,
    ) {
        let mut field = TextField::new(crate::TextFieldKind::Number);
        field.open(&policy.edit_text(value), font_size, scale);
        field.place(Some(rect));
        *self = Self::Editing { field, origin: value, invalid: false };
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
                if event.yields_to(self.press_id()) {
                    return NumberFieldOutcome::Ignored;
                }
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
                    drag: ScrubDrag { start_y: event.pos[1], moved: false },
                    press: event.press_or_alloc(),
                };
                NumberFieldOutcome::Capture
            }
            _ if !event.belongs_to(self.press_id()) => NumberFieldOutcome::Ignored,
            PointerPhase::Move => {
                let Self::Scrubbing {
                    scrub_origin,
                    base_y,
                    last_y,
                    current,
                    fine,
                    drag,
                    ..
                } = self
                else {
                    return NumberFieldOutcome::Ignored;
                };
                let next_fine = event.modifiers.shift;
                if drag.drag(event).is_none() {
                    *fine = next_fine;
                    *last_y = event.pos[1];
                    return NumberFieldOutcome::Capture;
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
                    Self::Scrubbing { origin, current, drag, .. } => {
                        if drag.moved() {
                            NumberFieldOutcome::Committed(current)
                        } else if event.activation().is_some() {
                            self.begin_edit(origin, readout_rect, font_size, scale, policy);
                            NumberFieldOutcome::BeganEdit
                        } else {
                            NumberFieldOutcome::Restored(origin)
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
        self.handle_key_with_effects(key, policy).0
    }

    pub(crate) fn handle_key_with_effects(
        &mut self,
        key: &KeyPress,
        policy: &dyn NumberFieldPolicy,
    ) -> (NumberFieldOutcome, Vec<crate::Effect>) {
        match self {
            Self::Scrubbing { origin, .. } if key.keysym == KEYSYM_ESCAPE => {
                let restored = *origin;
                *self = Self::Idle;
                (NumberFieldOutcome::Restored(restored), Vec::new())
            }
            Self::Scrubbing { .. } => {
                self.rebase_fine(key.modifiers.shift);
                (NumberFieldOutcome::Ignored, Vec::new())
            }
            Self::Editing { field, origin, invalid } => {
                let update = field.key(key);
                let mut effects = Vec::new();
                let mut intent = None;
                for op in update.ops {
                    match op {
                        UpdateOp::Effect(effect) => effects.push(effect),
                        UpdateOp::Intent(event) if intent.is_none() => intent = Some(event),
                        _ => {}
                    }
                }
                let outcome = match intent {
                    Some(TextFieldEvent::Submitted(text)) => self.commit_text(&text, policy),
                    Some(TextFieldEvent::Cancelled) => {
                        let restored = *origin;
                        *self = Self::Idle;
                        NumberFieldOutcome::Restored(restored)
                    }
                    _ => {
                        *invalid = false;
                        NumberFieldOutcome::EditingChanged
                    }
                };
                (outcome, effects)
            }
            Self::Idle => (NumberFieldOutcome::Ignored, Vec::new()),
        }
    }

    fn commit_text(&mut self, text: &str, policy: &dyn NumberFieldPolicy) -> NumberFieldOutcome {
        if let Some(value) = policy.parse(text) {
            *self = Self::Idle;
            NumberFieldOutcome::Committed(value)
        } else {
            if let Self::Editing { invalid, .. } = self { *invalid = true; }
            NumberFieldOutcome::InvalidInput
        }
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> NumberFieldOutcome {
        let Self::Editing { field, invalid, .. } = self else {
            return NumberFieldOutcome::Ignored;
        };
        let _ = field.ime(ime);
        *invalid = false;
        NumberFieldOutcome::EditingChanged
    }

    pub fn handle_focus_lost(&mut self, policy: &dyn NumberFieldPolicy) -> NumberFieldOutcome {
        let prev = std::mem::replace(self, Self::Idle);
        match prev {
            Self::Editing { field, origin, .. } => match policy.parse(&field.value()) {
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
        Some(policy.step(current, wheel_steps(delta_y)?, modifiers.shift))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberReadoutStyle {
    pub fill: Color,
    pub border: Border,
    pub focus_ring: Option<FocusRing>,
    pub radius: f32,
    pub text_color: Color,
    pub text: TypeStyle,
    pub pad_x: f32,
    pub align: TextAlign,
}

#[derive(Clone, Copy)]
pub struct NumberReadout<'a, C> {
    pub input_class: C,
    pub rect: Rect,
    pub text: &'a str,
    pub style: NumberReadoutStyle,
    pub state: Interaction,
    pub editor: Option<&'a TextField>,
    pub invalid: bool,
}

impl<C: Copy> NumberReadout<'_, C> {
    pub fn paint<T, O, Th: TextInputCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        if let Some(field) = self.editor {
            TextFieldView {
                class: self.input_class,
                field,
                rect: self.rect,
                state: self.state | Interaction::FOCUSED,
                placeholder: None,
                invalid: self.invalid,
            }
            .paint(ctx, theme);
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
            .text(self.text, self.style.text, self.style.text_color, self.style.align)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericControlAction<K> {
    SetValue { id: K, value: f32, phase: PointerPhase, commit: bool, press: PressId },
    DirectValue { id: K, value: f32 },
    Reset(K),
    LabelTap(K),
    DoubleTapReset { id: K, default: Option<f32>, fallback: Option<f32>, press: Option<PressId> },
    FocusEdit(K),
    ClearFocus,
}

pub type NumericControlsUpdate<K> = Update<NumericControlAction<K>>;

fn numeric_focus<K>(out: &mut NumericControlsUpdate<K>, focus: NumericControlAction<K>) {
    out.ops.insert(0, UpdateOp::Intent(focus));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumericBarGesture {
    pub track: Rect,
    pub on_number: bool,
}

pub struct NumericFieldBegin<K, P> {
    pub id: K,
    pub rect: Rect,
    pub value: f32,
    pub font_size: f32,
    pub scale: f32,
    pub policy: P,
    pub bar: Option<NumericBarGesture>,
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

pub enum NumericTarget<K, P> {
    Readout(NumericFieldBegin<K, P>),
    Dial(NumericDialBegin<K, P>),
    Slider { id: K, value: f32, policy: P },
    Range(NumericRangeBegin<K, P>),
    Label(K, Rect, P),
}

struct ActiveField<K, P> {
    id: K,
    state: NumberFieldState,
    policy: P,
    rect: Rect,
    font_size: f32,
    scrub_started: bool,
    allow_edit: bool,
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
    origins: [f32; 2],
    vertical: bool,
}

enum BarSliderPhase {
    PendingNumber { down_pos: [f32; 2] },
    Track(TrackDrag),
}

struct ActiveBarSlider<K, P> {
    id: K,
    policy: P,
    track: Rect,
    font_size: f32,
    scale: f32,
    origin: f64,
    current: f64,
    phase: BarSliderPhase,
}

impl<K: Clone, P: NumberFieldPolicy> ActiveBarSlider<K, P> {
    fn start_track(&mut self, press: PressId, event: &PointerEvent, out: &mut NumericControlsUpdate<K>) {
        let (drag, fill) = TrackDrag::begin(self.track, false, true, event);
        self.current = self.policy.value_at(self.origin, fill);
        out.push_intent(NumericControlAction::SetValue {
            id: self.id.clone(), value: self.current as f32, phase: PointerPhase::Down, commit: false, press,
        });
        self.phase = BarSliderPhase::Track(drag);
    }
}

enum ActiveNumericDrag<K, P> {
    Scrub(ActiveField<K, P>),
    Dial(ActiveDial<K, P>),
    Range(ActiveRange<K, P>),
    Bar(ActiveBarSlider<K, P>),
    Label(K, Rect, P),
}

impl<K: PartialEq, P> ActiveNumericDrag<K, P> {
    fn holds_key(&self, key: &K) -> bool {
        match self {
            Self::Scrub(f) => &f.id == key,
            Self::Dial(d) => &d.id == key,
            Self::Range(r) => &r.ids[0] == key || &r.ids[1] == key,
            Self::Bar(b) => &b.id == key,
            Self::Label(id, ..) => id == key,
        }
    }
}

enum FocusedNumeric<K, P> {
    Dial(ActiveDial<K, P>),
    Range(ActiveRange<K, P>),
}

pub struct NumericControlsState<K, P> {
    editing: Option<ActiveField<K, P>>,
    focused: Option<FocusedNumeric<K, P>>,
    drags: PressMap<ActiveNumericDrag<K, P>>,
}

impl<K, P> Default for NumericControlsState<K, P> {
    fn default() -> Self {
        Self {
            editing: None,
            focused: None,
            drags: PressMap::new(),
        }
    }
}

pub fn step_numeric_key<P: NumberFieldPolicy>(key: &KeyPress, value: f32, policy: &P) -> Option<f32> {
    use crate::text_edit::{KEYSYM_END, KEYSYM_HOME};
    if key.modifiers.chorded() { return None; }
    Some(match key.keysym {
        KEYSYM_HOME => policy.value_at(f64::from(value), 0.0),
        KEYSYM_END => policy.value_at(f64::from(value), 1.0),
        _ => policy.step(f64::from(value), slider_key_steps(key)?, false),
    } as f32)
}

impl<K: Clone + PartialEq, P: NumberFieldPolicy> NumericControlsState<K, P> {
    pub const fn new() -> Self {
        Self {
            editing: None,
            focused: None,
            drags: PressMap::new(),
        }
    }

    pub fn has_active_drag(&self) -> bool {
        self.drags.iter().any(|(_, drag)| !matches!(drag, ActiveNumericDrag::Label(..)))
    }

    pub fn is_active(&self) -> bool {
        self.has_active_drag() || self.is_editing()
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    pub fn cancel_editing(&mut self) -> bool {
        self.editing.take().is_some()
    }

    pub fn focused_control(&self) -> Option<&K> {
        self.editing.as_ref().map(|f| &f.id)
            .or_else(|| self.drags.iter().find_map(|(_, d)| match d {
                ActiveNumericDrag::Scrub(f) => Some(&f.id),
                ActiveNumericDrag::Dial(d) => Some(&d.id),
                ActiveNumericDrag::Range(r) => Some(&r.ids[r.state.focused_handle as usize]),
                ActiveNumericDrag::Bar(b) => Some(&b.id),
                ActiveNumericDrag::Label(..) => None,
            }))
            .or_else(|| self.focused.as_ref().map(|f| match f {
                FocusedNumeric::Dial(d) => &d.id,
                FocusedNumeric::Range(r) => &r.ids[r.state.focused_handle as usize],
            }))
    }

    pub fn clear_inactive_focus(&mut self) {
        if !self.has_active_drag() && !self.is_editing() {
            self.focused = None;
        }
    }

    pub fn editing_id(&self) -> Option<&K> {
        self.editing.as_ref().map(|f| &f.id)
    }

    pub fn editor(&self) -> Option<&TextField> {
        self.editing.as_ref().and_then(|f| f.state.field())
    }

    pub fn attach_editor(&self, node: accesskit::NodeId) {
        if let Some(field) = self.editor() {
            field.set_node(node);
        }
    }

    pub fn has_ime_preedit(&self) -> bool {
        self.editor().is_some_and(TextField::is_composing)
    }

    pub fn editing_field(&self, id: &K) -> Option<(&TextField, bool)> {
        self.editing
            .as_ref()
            .filter(|f| &f.id == id)
            .and_then(|f| f.state.field().map(|field| (field, f.state.is_invalid())))
    }

    pub fn active_range_handles(&self, ids: &[K; 2]) -> (Option<u8>, Option<u8>) {
        if let Some(r) = self.drags.iter().find_map(|(_, d)| match d {
            ActiveNumericDrag::Range(r) if &r.ids == ids => Some(r),
            _ => None,
        }) {
            return (r.state.active_handle, Some(r.state.focused_handle));
        }
        match self.focused.as_ref() {
            Some(FocusedNumeric::Range(r)) if &r.ids == ids => (r.state.active_handle, Some(r.state.focused_handle)),
            _ => (None, None),
        }
    }

    pub fn keyboard_request(&self) -> Option<u64> {
        self.editor().and_then(TextField::keyboard_request)
    }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.editing.as_mut().and_then(|f| f.state.ime_state())
    }

    fn prune_drags_for_down(&mut self, event: &PointerEvent) {
        self.drags.retain_live(event);
        self.drags.retain(|p, _| !p.source.matches_continuation(event.source));
    }

    fn begin_edit_guard(&mut self, event: &PointerEvent, clear_focus: bool) -> (bool, NumericControlsUpdate<K>) {
        let concurrent = !self.drags.is_empty() || event.has_other_live_press();
        if concurrent {
            for drag in self.drags.values_mut() {
                if let ActiveNumericDrag::Scrub(field) = drag { field.allow_edit = false; }
            }
            (true, Update::ignored())
        } else {
            if clear_focus { self.focused = None; }
            (false, self.finish_editing())
        }
    }

    pub fn pointer(
        &mut self, event: &PointerEvent, scale: f32,
        target: impl FnOnce() -> Option<NumericTarget<K, P>>,
    ) -> Option<NumericControlsUpdate<K>> {
        if event.phase != PointerPhase::Down { return self.continue_pointer(event, scale); }
        let editor_held = event.yields_to(self.editing.as_ref().and_then(|f| f.state.field().and_then(TextField::press_id)));
        let target = target()?;
        let holds = |key: &K| self.drags.iter().any(|(p, d)| d.holds_key(key) && event.yields_to(p));
        let concurrent = !self.drags.is_empty() || event.has_other_live_press();
        let blocked = editor_held || match &target {
            NumericTarget::Slider { .. } => return None,
            NumericTarget::Readout(f) => holds(&f.id) || (concurrent && self.editing_id() == Some(&f.id)),
            NumericTarget::Dial(d) => holds(&d.id) || (concurrent && self.editing_id() == Some(&d.id)),
            NumericTarget::Range(r) => r.ids.iter().any(&holds) || (concurrent && self.editing_id().is_some_and(|id| r.ids.contains(id))),
            NumericTarget::Label(id, _, _) => holds(id) || (concurrent && self.editing_id() == Some(id)),
        };
        if blocked { return Some(Update::consumed()); }
        self.prune_drags_for_down(event);
        Some(match target {
            NumericTarget::Slider { .. } => unreachable!(),
            NumericTarget::Readout(field) => self.begin_field(field, event),
            NumericTarget::Dial(dial) => self.begin_dial(dial, event),
            NumericTarget::Range(range) => self.begin_range(range, event),
            NumericTarget::Label(id, rect, policy) => self.begin_label(id, rect, policy, event),
        })
    }

    pub fn mounted_key(
        &mut self, key: &KeyPress,
        target: impl FnOnce(bool) -> Option<NumericTarget<K, P>>,
        focused: impl Fn(&K) -> bool,
    ) -> Option<NumericControlsUpdate<K>> {
        use crate::text_edit::{KEYSYM_HOME, KEYSYM_END};
        if self.is_active() { return self.handle_key(key); }
        if key.modifiers.chorded() { return None; }
        let edit = crate::text_edit::activation_key(key);
        if !edit && !matches!(key.keysym, KEYSYM_HOME | KEYSYM_END) && slider_key_steps(key).is_none() { return None; }
        let step_slider = |id: K, value: f32, policy: &P| -> Option<NumericControlsUpdate<K>> {
            let value = step_numeric_key(key, value, policy)?;
            Some(Update::intent(NumericControlAction::DirectValue { id, value }).with_rebuild())
        };
        match target(edit)? {
            NumericTarget::Readout(field) if edit && field.bar.is_none_or(|b| b.on_number) => Some(self.begin_keyboard_field(field)),
            NumericTarget::Readout(field) if !edit && field.bar.is_some_and(|b| !b.on_number) => step_slider(field.id, field.value, &field.policy),
            NumericTarget::Dial(dial) if !edit => { self.focus_dial(dial); self.handle_key(key) }
            NumericTarget::Range(range) if !edit => {
                let handle = range.ids.iter().position(focused)?;
                self.focus_range(range, RangeSliderState::new()).state.set_focused_handle(handle as u8);
                self.handle_key(key)
            }
            NumericTarget::Slider { id, value, policy } if !edit => step_slider(id, value, &policy),
            _ => None,
        }
    }

    pub fn blur_control(&mut self, matches: impl Fn(&K) -> bool) -> Option<NumericControlsUpdate<K>> {
        if self.editing_id().is_some_and(&matches) { return self.handle_focus_lost(); }
        if self.focused_control().is_some_and(matches) { self.clear_inactive_focus(); }
        None
    }

    pub fn begin_label(&mut self, id: K, rect: Rect, policy: P, event: &PointerEvent) -> NumericControlsUpdate<K> {
        let mut out = Update::consumed();
        if event.is_double_click() {
            out.rebuild = true;
            out.push_intent(NumericControlAction::DoubleTapReset {
                id, default: policy.default_value().map(|d| d as f32), fallback: None, press: None,
            });
            return out;
        }
        if event.source.contact_device().is_some() {
            self.drags.insert(event.press_or_alloc(), ActiveNumericDrag::Label(id, rect, policy));
            out = out.with_capture();
        }
        out
    }

    fn finish_editing(&mut self) -> NumericControlsUpdate<K> {
        if self.is_editing() { self.handle_focus_lost().unwrap_or_default() } else { Update::ignored() }
    }

    pub fn begin_field(
        &mut self,
        spec: NumericFieldBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        if let Some(active) = self.editing.as_mut()
            && active.id == spec.id
        {
            active.rect = spec.bar.map_or(spec.rect, |b| b.track);
            let mut out = active.state.select_text(event, active.rect, spec.scale).flat_map(|_| Update::ignored());
            numeric_focus(&mut out, NumericControlAction::FocusEdit(spec.id));
            return out;
        }
        if let Some(bar) = spec.bar {
            return self.begin_bar_slider(spec, bar, event);
        }
        let (concurrent, mut out) = self.begin_edit_guard(event, true);
        let mut state = NumberFieldState::Idle;
        let _ = state.handle_pointer(
            event,
            spec.rect,
            f64::from(spec.value),
            spec.font_size,
            spec.scale,
            &spec.policy,
        );
        self.drags.insert(event.press_or_alloc(), ActiveNumericDrag::Scrub(ActiveField {
            id: spec.id,
            state,
            policy: spec.policy,
            rect: spec.rect,
            font_size: spec.font_size,
            scrub_started: false,
            allow_edit: !concurrent,
        }));
        out.consumed = true;
        out.rebuild = true;
        out.with_pointer_cursor_capture()
    }

    fn double_tap_reset(
        id: K, default: Option<f32>, fallback: Option<f32>, press: Option<PressId>, release: bool,
    ) -> NumericControlsUpdate<K> {
        let out = Update::intent(NumericControlAction::DoubleTapReset { id, default, fallback, press }).with_rebuild();
        if release { out.with_release() } else { out }
    }

    fn finish_bar_slider_double(
        &mut self, spec: NumericFieldBegin<K, P>, on_number: bool, fallback: f64, press: Option<PressId>, release: bool,
    ) -> NumericControlsUpdate<K> {
        if on_number {
            let mut out = self.begin_keyboard_field(NumericFieldBegin { bar: None, ..spec }).with_rebuild();
            out.consumed = true;
            if release { out.capture = CaptureAction::Release; }
            out
        } else {
            Self::double_tap_reset(spec.id, None, Some(fallback as f32), press, release)
        }
    }

    fn begin_bar_slider(
        &mut self,
        spec: NumericFieldBegin<K, P>,
        bar: NumericBarGesture,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        let (concurrent, mut out) = self.begin_edit_guard(event, true);
        let origin = f64::from(spec.value);
        if event.is_double_click() && (!concurrent || !bar.on_number) {
            let fallback = spec.policy.value_at(origin, slider_fraction(bar.track, false, event.pos));
            out.merge(self.finish_bar_slider_double(NumericFieldBegin { rect: bar.track, ..spec }, bar.on_number, fallback, None, false));
            return out;
        }
        let press = event.press_or_alloc();
        out.consumed = true;
        out.capture = CaptureAction::Request;
        out.rebuild = true;
        let mut active = ActiveBarSlider {
            id: spec.id,
            policy: spec.policy,
            track: bar.track,
            font_size: spec.font_size,
            scale: spec.scale,
            origin,
            current: origin,
            phase: BarSliderPhase::PendingNumber { down_pos: event.pos },
        };
        if !bar.on_number {
            active.start_track(press, event, &mut out);
        }
        self.drags.insert(press, ActiveNumericDrag::Bar(active));
        out
    }

    pub fn begin_keyboard_field(&mut self, spec: NumericFieldBegin<K, P>) -> NumericControlsUpdate<K> {
        let mut state = NumberFieldState::Idle;
        state.begin_edit(f64::from(spec.value), spec.rect, spec.font_size, spec.scale, &spec.policy);
        let id = spec.id.clone();
        self.focused = None;
        self.editing = Some(ActiveField {
            id: spec.id,
            state,
            policy: spec.policy,
            rect: spec.rect,
            font_size: spec.font_size,
            scrub_started: false,
            allow_edit: true,
        });
        Update::intent(NumericControlAction::FocusEdit(id)).with_ime_changed()
    }

    fn focus_dial(&mut self, spec: NumericDialBegin<K, P>) {
        self.editing = None;
        self.focused = Some(FocusedNumeric::Dial(ActiveDial {
            id: spec.id, state: DialState::new(), policy: spec.policy, rect: spec.rect, value: spec.value,
        }));
    }

    fn focus_range(&mut self, spec: NumericRangeBegin<K, P>, state: RangeSliderState) -> &mut ActiveRange<K, P> {
        self.editing = None;
        let fills = std::array::from_fn(|i| spec.policies[i].fill_of(f64::from(spec.values[i])));
        let focused = self.focused.insert(FocusedNumeric::Range(ActiveRange {
            ids: spec.ids, policies: spec.policies, state, rect: spec.rect, fills, origins: spec.values, vertical: spec.vertical,
        }));
        let FocusedNumeric::Range(range) = focused else { unreachable!() };
        range
    }

    pub fn begin_dial(
        &mut self,
        spec: NumericDialBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        let (concurrent, mut out) = self.begin_edit_guard(event, false);
        let mut state = match (!concurrent).then(|| self.focused.take()).flatten() {
            Some(FocusedNumeric::Dial(a)) if a.id == spec.id => a.state,
            _ => DialState::new(),
        };
        let scale = spec.policy.dial_scale();
        let cur_deg = f64::from(spec.value) * scale;
        let def_deg = spec.policy.default_value().map(|d| d * scale);
        let outcome = state.handle_pointer(event, spec.rect, cur_deg, def_deg);
        out.consumed = true;
        if let DialOutcome::DoubleTapReset { default_deg, fallback_deg } = outcome {
            out.merge(Self::double_tap_reset(spec.id, default_deg.map(|d| (d / scale) as f32), Some((fallback_deg / scale) as f32), None, false));
            return out;
        }
        let press = event.press_or_alloc();
        out.capture = CaptureAction::Request;
        if !concurrent {
            numeric_focus(&mut out, NumericControlAction::FocusEdit(spec.id.clone()));
        }
        let mut val = spec.value;
        if let DialOutcome::Changed { degrees, commit } = outcome {
            val = (degrees / scale) as f32;
            out.push_intent(if commit {
                NumericControlAction::DirectValue { id: spec.id.clone(), value: val }
            } else {
                NumericControlAction::SetValue { id: spec.id.clone(), value: val, phase: PointerPhase::Down, commit: false, press }
            });
            out.rebuild = true;
            if commit {
                out.capture = CaptureAction::Release;
            }
        } else if matches!(outcome, DialOutcome::Reset) {
            out.push_intent(NumericControlAction::Reset(spec.id.clone()));
            out.capture = CaptureAction::Release;
            out.rebuild = true;
        }
        let active = ActiveDial {
            id: spec.id,
            state,
            policy: spec.policy,
            rect: spec.rect,
            value: val,
        };
        if active.state.is_dragging() {
            self.drags.insert(press, ActiveNumericDrag::Dial(active));
        } else if !concurrent {
            self.focused = Some(FocusedNumeric::Dial(active));
        }
        out
    }

    pub fn begin_range(
        &mut self,
        spec: NumericRangeBegin<K, P>,
        event: &PointerEvent,
    ) -> NumericControlsUpdate<K> {
        let (concurrent, mut out) = self.begin_edit_guard(event, false);
        let state = match (!concurrent).then(|| self.focused.take()).flatten() {
            Some(FocusedNumeric::Range(r)) if r.ids == spec.ids => r.state,
            _ => RangeSliderState::new(),
        };
        let fills = std::array::from_fn(|i| spec.policies[i].fill_of(f64::from(spec.values[i])));
        let mut active = ActiveRange {
            ids: spec.ids, policies: spec.policies, state, rect: spec.rect, fills, origins: spec.values, vertical: spec.vertical,
        };
        let press = event.press_or_alloc();
        out.consumed = true;
        out.capture = CaptureAction::Request;
        if let RangeSliderOutcome::Changed { values: next, handle, .. } = active.state.handle_pointer_axis(
            event, active.rect, RANGE_SLIDER_INSET, active.fills, 0.0, active.vertical,
        ) {
            active.fills = next;
            let idx = usize::from(handle);
            if !concurrent {
                numeric_focus(&mut out, NumericControlAction::FocusEdit(active.ids[idx].clone()));
            }
            out.push_intent(NumericControlAction::SetValue {
                id: active.ids[idx].clone(),
                value: active.policies[idx].value_at(f64::from(active.origins[idx]), next[idx]) as f32,
                phase: PointerPhase::Down,
                commit: false,
                press,
            });
            out.rebuild = true;
        }
        if active.state.is_dragging() {
            self.drags.insert(press, ActiveNumericDrag::Range(active));
        } else if !concurrent {
            self.focused = Some(FocusedNumeric::Range(active));
        }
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
        if let Some(field) = self.editing.as_mut().and_then(|f| f.state.field_mut())
            .filter(|f| f.is_selecting() && event.belongs_to(f.press_id()))
        {
            return Some(field.pointer(event, false).flat_map(|_| Update::ignored()));
        }
        let press = self.drags.resolve(event)?;
        let drag = self.drags.take(press)?;
        match drag {
            ActiveNumericDrag::Label(pending_id, rect, policy) => match event.phase {
                PointerPhase::Move | PointerPhase::Down => {
                    self.drags.insert(press, ActiveNumericDrag::Label(pending_id, rect, policy));
                    Some(Update::consumed())
                }
                PointerPhase::Up => {
                    let mut out = Update::consumed().with_release();
                    if event.activation().is_none() || (!rect.is_empty() && !rect.contains(event.pos)) {
                        return Some(out.veto_tap());
                    }
                    if event.is_double_click() {
                        out.rebuild = true;
                        out.push_intent(NumericControlAction::DoubleTapReset {
                            id: pending_id, default: policy.default_value().map(|d| d as f32), fallback: None, press: None,
                        });
                    } else {
                        out.push_intent(NumericControlAction::LabelTap(pending_id));
                    }
                    Some(out)
                }
                PointerPhase::Cancel | PointerPhase::Leave => Some(Update::consumed().with_release()),
            },
            ActiveNumericDrag::Range(mut active) => {
                let outcome = active.state.handle_pointer_axis(
                    event,
                    active.rect,
                    RANGE_SLIDER_INSET,
                    active.fills,
                    0.0,
                    active.vertical,
                );
                let mut out = Update::consumed();
                match outcome {
                    RangeSliderOutcome::Changed { values, handle, commit } => {
                        active.fills = values;
                        let idx = usize::from(handle);
                        let value = active.policies[idx].value_at(f64::from(active.origins[idx]), values[idx]) as f32;
                        if commit && event.is_double_click() {
                            return Some(Self::double_tap_reset(active.ids[idx].clone(), None, Some(value), Some(press), true));
                        }
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.ids[idx].clone(),
                            value,
                            phase: if commit { PointerPhase::Up } else { PointerPhase::Move },
                            commit,
                            press,
                        });
                        out.rebuild = true;
                        if commit {
                            out.capture = CaptureAction::Release;
                            if self.drags.is_empty() && !event.has_other_live_press() {
                                self.focused = Some(FocusedNumeric::Range(active));
                            }
                        } else {
                            self.drags.insert(press, ActiveNumericDrag::Range(active));
                        }
                    }
                    RangeSliderOutcome::Restored(vals) => {
                        let i = usize::from(active.state.focused_handle);
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.ids[i].clone(), value: active.policies[i].value_at(f64::from(active.origins[i]), vals[i]) as f32,
                            phase: PointerPhase::Cancel, commit: true, press,
                        });
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    RangeSliderOutcome::Ignored => {}
                }
                Some(out)
            }
            ActiveNumericDrag::Dial(mut active) => {
                let dial_scale = active.policy.dial_scale();
                let cur_deg = f64::from(active.value) * dial_scale;
                let def_deg = active.policy.default_value().map(|d| d * dial_scale);
                let outcome = active.state.handle_pointer(event, active.rect, cur_deg, def_deg);
                let mut out = Update::consumed();
                match outcome {
                    DialOutcome::Changed { degrees, commit } => {
                        active.value = (degrees / dial_scale) as f32;
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.id.clone(),
                            value: active.value,
                            phase: if commit { PointerPhase::Up } else { PointerPhase::Move },
                            commit,
                            press,
                        });
                        out.rebuild = true;
                        if commit {
                            out.capture = CaptureAction::Release;
                            if self.drags.is_empty() && !event.has_other_live_press() {
                                self.focused = Some(FocusedNumeric::Dial(active));
                            }
                        } else {
                            self.drags.insert(press, ActiveNumericDrag::Dial(active));
                        }
                    }
                    DialOutcome::Restored(deg) => {
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.id,
                            value: (deg / dial_scale) as f32,
                            phase: PointerPhase::Cancel,
                            commit: true,
                            press,
                        });
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    DialOutcome::Reset => {
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.id.clone(),
                            value: (active.state.origin_degrees() / dial_scale) as f32,
                            phase: PointerPhase::Cancel,
                            commit: true,
                            press,
                        });
                        out.push_intent(NumericControlAction::Reset(active.id));
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    DialOutcome::DoubleTapReset { default_deg, fallback_deg } => {
                        return Some(Self::double_tap_reset(active.id, default_deg.map(|d| (d / dial_scale) as f32), Some((fallback_deg / dial_scale) as f32), Some(press), true));
                    }
                    DialOutcome::Ignored => {}
                }
                Some(out)
            }
            ActiveNumericDrag::Bar(mut active) => {
                let mut out = Update::consumed();
                match event.phase {
                    PointerPhase::Move => {
                        match &mut active.phase {
                            BarSliderPhase::PendingNumber { down_pos } => {
                                if event.moved_past(*down_pos) {
                                    active.start_track(press, event, &mut out);
                                    out = out.veto_tap().with_rebuild();
                                }
                            }
                            BarSliderPhase::Track(drag) => {
                                let next = active.policy.value_at(active.origin, drag.fill(event));
                                if (next - active.current).abs() > f64::EPSILON {
                                    active.current = next;
                                    out.push_intent(NumericControlAction::SetValue {
                                        id: active.id.clone(), value: next as f32, phase: PointerPhase::Move, commit: false, press,
                                    });
                                    out.rebuild = true;
                                }
                            }
                        }
                        self.drags.insert(press, ActiveNumericDrag::Bar(active));
                    }
                    PointerPhase::Up => {
                        let double = event.is_double_click();
                        match active.phase {
                            BarSliderPhase::PendingNumber { down_pos } => {
                                if double && self.drags.is_empty() && !event.has_other_live_press() {
                                    let spec = NumericFieldBegin {
                                        id: active.id, rect: active.track, value: active.origin as f32,
                                        font_size: active.font_size, scale: active.scale, policy: active.policy, bar: None,
                                    };
                                    return Some(self.finish_bar_slider_double(spec, true, active.origin, None, true));
                                }
                                let pos = if event.moved_past(down_pos) { event.pos } else { down_pos };
                                let next = active.policy.value_at(active.origin, slider_fraction(active.track, false, pos));
                                out.push_intent(NumericControlAction::DirectValue { id: active.id, value: next as f32 });
                            }
                            BarSliderPhase::Track(mut drag) => {
                                let next = active.policy.value_at(active.origin, drag.fill(event));
                                if double {
                                    let spec = NumericFieldBegin {
                                        id: active.id, rect: active.track, value: active.origin as f32,
                                        font_size: active.font_size, scale: active.scale, policy: active.policy, bar: None,
                                    };
                                    return Some(self.finish_bar_slider_double(spec, false, next, Some(press), true));
                                }
                                out.push_intent(NumericControlAction::SetValue {
                                    id: active.id, value: next as f32, phase: PointerPhase::Up, commit: true, press,
                                });
                            }
                        }
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        Self::cancel_drag(press, ActiveNumericDrag::Bar(active), &mut out);
                    }
                    PointerPhase::Down => {
                        self.drags.insert(press, ActiveNumericDrag::Bar(active));
                    }
                }
                Some(out)
            }
            ActiveNumericDrag::Scrub(mut active) => {
                let cur = active.state.active_value().unwrap_or(0.0);
                let outcome = active.state.handle_pointer(
                    event,
                    active.rect,
                    cur,
                    active.font_size,
                    scale,
                    &active.policy,
                );
                let mut out = Update::consumed();
                match outcome {
                    NumberFieldOutcome::Preview(val) => {
                        if !active.scrub_started {
                            out.push_intent(NumericControlAction::SetValue {
                                id: active.id.clone(), value: cur as f32, phase: PointerPhase::Down, commit: false, press,
                            });
                            active.scrub_started = true;
                        }
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.id.clone(),
                            value: val as f32,
                            phase: PointerPhase::Move,
                            commit: false,
                            press,
                        });
                        out.rebuild = true;
                        self.drags.insert(press, ActiveNumericDrag::Scrub(active));
                    }
                    NumberFieldOutcome::Committed(val) => {
                        out.push_intent(if active.scrub_started {
                            NumericControlAction::SetValue { id: active.id, value: val as f32, phase: PointerPhase::Up, commit: true, press }
                        } else {
                            NumericControlAction::DirectValue { id: active.id, value: val as f32 }
                        });
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    NumberFieldOutcome::BeganEdit => {
                        out.capture = CaptureAction::Release;
                        if active.allow_edit && self.drags.is_empty() && !event.has_other_live_press() {
                            numeric_focus(&mut out, NumericControlAction::FocusEdit(active.id.clone()));
                            out.ime_changed = true;
                            out.rebuild = true;
                            self.editing = Some(active);
                        }
                    }
                    NumberFieldOutcome::Restored(val) => {
                        if active.scrub_started {
                            out.push_intent(NumericControlAction::SetValue {
                                id: active.id, value: val as f32, phase: PointerPhase::Cancel, commit: true, press,
                            });
                        }
                        out.capture = CaptureAction::Release;
                        out.rebuild = true;
                    }
                    NumberFieldOutcome::Capture => {
                        self.drags.insert(press, ActiveNumericDrag::Scrub(active));
                    }
                    _ => {}
                }
                Some(out)
            }
        }
    }

    fn cancel_drag(press: PressId, drag: ActiveNumericDrag<K, P>, out: &mut NumericControlsUpdate<K>) {
        match drag {
            ActiveNumericDrag::Label(..) => {
                out.capture = CaptureAction::Release;
            }
            ActiveNumericDrag::Bar(active) => {
                if matches!(active.phase, BarSliderPhase::Track { .. }) {
                    out.push_intent(NumericControlAction::SetValue {
                        id: active.id, value: active.origin as f32, phase: PointerPhase::Cancel, commit: true, press,
                    });
                }
                out.capture = CaptureAction::Release;
                out.rebuild = true;
            }
            ActiveNumericDrag::Scrub(mut active) => {
                if let NumberFieldOutcome::Restored(val) = active.state.cancel() {
                    if active.scrub_started {
                        out.push_intent(NumericControlAction::SetValue {
                            id: active.id, value: val as f32, phase: PointerPhase::Cancel, commit: true, press,
                        });
                    }
                    out.capture = CaptureAction::Release;
                    out.rebuild = true;
                }
            }
            ActiveNumericDrag::Dial(mut active) => {
                if let DialOutcome::Restored(deg) = active.state.cancel() {
                    let scale = active.policy.dial_scale();
                    out.push_intent(NumericControlAction::SetValue {
                        id: active.id, value: (deg / scale) as f32, phase: PointerPhase::Cancel, commit: true, press,
                    });
                    out.capture = CaptureAction::Release;
                    out.rebuild = true;
                }
            }
            ActiveNumericDrag::Range(mut active) => {
                if let RangeSliderOutcome::Restored(vals) = active.state.cancel() {
                    let i = usize::from(active.state.focused_handle);
                    out.push_intent(NumericControlAction::SetValue {
                        id: active.ids[i].clone(), value: active.policies[i].value_at(f64::from(active.origins[i]), vals[i]) as f32,
                        phase: PointerPhase::Cancel, commit: true, press,
                    });
                    out.capture = CaptureAction::Release;
                    out.rebuild = true;
                }
            }
        }
    }

    pub fn handle_key(&mut self, key: &KeyPress) -> Option<NumericControlsUpdate<K>> {
        if let Some(mut active) = self.editing.take() {
            let (outcome, effects) = active.state.handle_key_with_effects(key, &active.policy);
            match outcome {
                NumberFieldOutcome::Committed(val) => {
                    let mut out = Update::intent(NumericControlAction::DirectValue { id: active.id, value: val as f32 })
                        .with_rebuild()
                        .with_ime_changed();
                    numeric_focus(&mut out, NumericControlAction::ClearFocus);
                    for effect in effects { out = out.with_effect(effect); }
                    return Some(out);
                }
                NumberFieldOutcome::Restored(_) => {
                    let mut out = Update::consumed().with_rebuild().with_ime_changed();
                    numeric_focus(&mut out, NumericControlAction::ClearFocus);
                    for effect in effects { out = out.with_effect(effect); }
                    return Some(out);
                }
                NumberFieldOutcome::EditingChanged => {
                    self.editing = Some(active);
                    let mut out = Update::consumed().with_ime_changed();
                    for effect in effects { out = out.with_effect(effect); }
                    return Some(out);
                }
                NumberFieldOutcome::InvalidInput => {
                    self.editing = Some(active);
                    let mut out = Update::consumed().with_rebuild();
                    for effect in effects { out = out.with_effect(effect); }
                    return Some(out);
                }
                _ => self.editing = Some(active),
            }
        }
        if !self.drags.is_empty() {
            if key.keysym == KEYSYM_ESCAPE {
                let mut out = Update::consumed();
                for (press, drag) in self.drags.take_all() {
                    Self::cancel_drag(press, drag, &mut out);
                }
                return Some(out);
            }
            for (_, drag) in self.drags.iter_mut() {
                if let ActiveNumericDrag::Scrub(active) = drag {
                    active.state.rebase_fine(key.modifiers.shift);
                }
            }
            return None;
        }
        match self.focused.take() {
            Some(FocusedNumeric::Dial(mut active)) => {
                let dial_scale = active.policy.dial_scale();
                let cur_deg = f64::from(active.value) * dial_scale;
                let def_deg = active.policy.default_value().map(|d| d * dial_scale);
                match active.state.handle_key(key, cur_deg, def_deg) {
                    DialOutcome::Changed { degrees, .. } => {
                        active.value = (degrees / dial_scale) as f32;
                        let id = active.id.clone();
                        let val = active.value;
                        self.focused = Some(FocusedNumeric::Dial(active));
                        Some(Update::intent(NumericControlAction::DirectValue { id, value: val }).with_rebuild())
                    }
                    DialOutcome::Reset => Some(Update::intent(NumericControlAction::Reset(active.id)).with_rebuild()),
                    DialOutcome::Ignored | DialOutcome::Restored(_) | DialOutcome::DoubleTapReset { .. } => {
                        self.focused = Some(FocusedNumeric::Dial(active));
                        None
                    }
                }
            }
            Some(FocusedNumeric::Range(mut active)) => {
                match active.state.handle_key(key, active.fills, 0.05, 0.01, 0.0) {
                    RangeSliderOutcome::Changed { values, handle, .. } => {
                        active.fills = values;
                        let idx = usize::from(handle);
                        let id = active.ids[idx].clone();
                        let val = active.policies[idx].value_at(f64::from(active.origins[idx]), values[idx]) as f32;
                        self.focused = Some(FocusedNumeric::Range(active));
                        Some(Update::intent(NumericControlAction::DirectValue { id, value: val }).with_rebuild())
                    }
                    RangeSliderOutcome::Ignored | RangeSliderOutcome::Restored(_) => {
                        self.focused = Some(FocusedNumeric::Range(active));
                        None
                    }
                }
            }
            None => None,
        }
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> Option<NumericControlsUpdate<K>> {
        let active = self.editing.as_mut()?;
        (active.state.handle_ime(ime) != NumberFieldOutcome::Ignored).then(|| Update::consumed().with_ime_changed())
    }

    pub fn handle_wheel(
        &mut self,
        id: K,
        delta_y: f32,
        modifiers: KeyModifiers,
        current: f32,
        policy: &P,
        stale_editor: bool,
    ) -> Option<NumericControlsUpdate<K>> {
        let mut out = Update::ignored();
        if stale_editor && self.editing.take().is_some() {
            out = Update::intent(NumericControlAction::ClearFocus).with_ime_changed();
        }
        let Some(steps) = wheel_steps(delta_y) else {
            return (!out.ops.is_empty()).then(|| { out.consumed = true; out.rebuild = true; out });
        };
        let mut base = f64::from(current);
        if let Some(active) = self.editing.as_mut() && let Some(field) = active.state.field() {
            if field.is_composing() { return Some(Update::consumed()); }
            let text = field.value();
            let NumberFieldOutcome::Committed(value) = active.state.commit_text(&text, &active.policy) else {
                return Some(Update::consumed().with_rebuild());
            };
            if active.id == id { base = value; }
            out = Update::intent(NumericControlAction::ClearFocus)
                .with_intent(NumericControlAction::DirectValue { id: active.id.clone(), value: value as f32 })
                .with_ime_changed();
            self.editing = None;
        }
        let next = policy.step(base, steps, modifiers.shift);
        out.consumed = true;
        out.rebuild = true;
        out.push_intent(NumericControlAction::DirectValue { id, value: next as f32 });
        Some(out)
    }

    pub fn handle_focus_lost(&mut self) -> Option<NumericControlsUpdate<K>> {
        let mut active = self.editing.take()?;
        let action = match active.state.handle_focus_lost(&active.policy) {
            NumberFieldOutcome::Committed(val) => Some(NumericControlAction::DirectValue { id: active.id, value: val as f32 }),
            _ => None,
        };
        Some(Update { ops: action.into_iter().map(UpdateOp::Intent).collect(),
            rebuild: true, ime_changed: true, ..Update::ignored() })
    }

    pub fn cancel(&mut self) -> NumericControlsUpdate<K> {
        let mut out = Update::ignored();
        self.focused = None;
        if let Some(mut f) = self.editing.take()
            && let NumberFieldOutcome::Restored(_) = f.state.cancel()
        {
            out.rebuild = true;
            out.ime_changed = true;
            numeric_focus(&mut out, NumericControlAction::ClearFocus);
        }
        for (press, drag) in self.drags.take_all() {
            Self::cancel_drag(press, drag, &mut out);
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
            field.handle_pointer(&mouse(PointerPhase::Up, 21.0, false).delivered(true, None, 1, None), rect, 25.0, 14.0, 1.0, &policy),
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

        struct LabelRig { ctrls: NumericControlsState<&'static str, LinearNumberPolicy>, policy: LinearNumberPolicy, rect: Rect }
        impl crate::Component for LabelRig {
            type Key = u8;
            type Target = u8;
            type Msg = NumericControlAction<&'static str>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
                crate::LeafOffers::tap(crate::TapBinding::CONTROL)
            }
            fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<NumericControlAction<&'static str>> {
                let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                self.ctrls.pointer(ev, 1.0, || Some(NumericTarget::Label("size", self.rect, self.policy))).unwrap_or_else(Update::ignored)
            }
        }
        let label_rect = Rect::new(0.0, 0.0, 80.0, 24.0);
        let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(LabelRig { ctrls: NumericControlsState::new(), policy, rect: label_rect });
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(label_rect, true, None, 1, 1);
        let mut tap = |pos: [f32; 2], down_ns: u64, up_ns: u64| {
            let d = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [400.0, 400.0], down_ns);
            let u = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [400.0, 400.0], up_ns);
            let hit = hits.routed_hit_scrolled(pos, &[]);
            let _ = comps.route_mounted_pointer(&mut (), &hits, &[], d, hit.clone());
            comps.route_mounted_pointer(&mut (), &hits, &[], u, hit).0
        };
        assert_eq!(tap([10.0, 10.0], 100, 10_000_000).intents_vec(), vec![NumericControlAction::LabelTap("size")]);
        assert_eq!(
            tap([11.0, 10.0], 200_000_000, 210_000_000).intents_vec(),
            vec![NumericControlAction::DoubleTapReset { id: "size", default: Some(30.0), fallback: None, press: None }],
        );
    }

    #[test]
    fn numeric_controls_state_arbitrates_edit_ime_wheel_and_both_range_axes() {
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1).with_default(20.0);
        let rect = Rect::new(150.0, 10.0, 68.0, 26.0);
        let mut ctrls: NumericControlsState<&str, LinearNumberPolicy> = NumericControlsState::new();

        let down = mouse(PointerPhase::Down, 20.0, false);
        let u0 = ctrls.begin_field(
            NumericFieldBegin { id: "size", rect, value: 24.0, font_size: 14.0, scale: 1.0, policy, bar: None },
            &down,
        );
        assert!(u0.requests_capture() && ctrls.has_active_drag() && !ctrls.is_editing());

        let up = mouse(PointerPhase::Up, 20.0, false).delivered(true, None, 1, None);
        let u1 = ctrls.continue_pointer(&up, 1.0).unwrap();
        assert!(u1.releases_capture() && u1.ime_changed && u1.intents_iter().eq([&NumericControlAction::FocusEdit("size")]));
        assert!(ctrls.is_editing() && !ctrls.has_active_drag());

        let pre = ctrls.handle_ime(&ImeEvent {
            preedit: Some("5".to_owned()),
            preedit_cursor: Some((0, 1)),
            ..ImeEvent::default()
        });
        assert!(pre.unwrap().ime_changed && ctrls.has_ime_preedit());
        let esc_pre = ctrls.handle_key(&key(KEYSYM_ESCAPE, "")).unwrap();
        assert!(esc_pre.consumed && !esc_pre.intents_iter().any(|a| matches!(a, NumericControlAction::ClearFocus)) && ctrls.is_editing() && !ctrls.has_ime_preedit());

        let commit = ctrls.handle_ime(&ImeEvent { commit: Some("64".to_owned()), ..ImeEvent::default() });
        assert!(commit.unwrap().ime_changed);
        let ret = ctrls.handle_key(&key(KEYSYM_RETURN, "")).unwrap();
        assert!(ret.ime_changed && !ctrls.is_editing());
        assert_eq!(
            ret.intents_vec(),
            vec![NumericControlAction::ClearFocus, NumericControlAction::DirectValue { id: "size", value: 64.0 }],
        );

        let wheel = ctrls.handle_wheel("size", -2.0, KeyModifiers::default(), 64.0, &policy, false).unwrap();
        assert_eq!(
            wheel.intents_vec(),
            vec![NumericControlAction::DirectValue { id: "size", value: 66.0 }],
        );

        let _ = ctrls.begin_keyboard_field(NumericFieldBegin { id: "size", rect, value: 66.0,
            font_size: 14.0, scale: 1.0, policy, bar: None });
        let _ = ctrls.handle_ime(&ImeEvent { commit: Some("42".to_owned()), ..ImeEvent::default() });
        let wheel_from_edit = ctrls.handle_wheel("size", -2.0, KeyModifiers::default(), 66.0, &policy, false).unwrap();
        assert!(wheel_from_edit.ime_changed && wheel_from_edit.rebuild && !ctrls.is_editing());
        assert_eq!(wheel_from_edit.intents_vec(), vec![NumericControlAction::ClearFocus,
            NumericControlAction::DirectValue { id: "size", value: 42.0 },
            NumericControlAction::DirectValue { id: "size", value: 44.0 }]);

        let _ = ctrls.begin_keyboard_field(NumericFieldBegin { id: "size", rect, value: 18.0,
            font_size: 14.0, scale: 1.0, policy, bar: None });
        let _ = ctrls.handle_ime(&ImeEvent { commit: Some("99".to_owned()), ..ImeEvent::default() });
        let wheel_stale = ctrls.handle_wheel("size", -2.0, KeyModifiers::default(), 18.0, &policy, true).unwrap();
        assert!(wheel_stale.ime_changed && wheel_stale.rebuild && !ctrls.is_editing());
        assert_eq!(wheel_stale.intents_vec(), vec![NumericControlAction::ClearFocus,
            NumericControlAction::DirectValue { id: "size", value: 20.0 }]);

        let _ = ctrls.begin_keyboard_field(NumericFieldBegin { id: "size", rect, value: 18.0,
            font_size: 14.0, scale: 1.0, policy, bar: None });
        let zero_stale = ctrls.handle_wheel("size", 0.0, KeyModifiers::default(), 18.0, &policy, true).unwrap();
        assert!(zero_stale.consumed && zero_stale.ime_changed && zero_stale.rebuild && !ctrls.is_editing());
        assert_eq!(zero_stale.intents_vec(), vec![NumericControlAction::ClearFocus]);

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
        assert!(r0.requests_capture() && ctrls.has_active_drag());
        let v_up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [16.0, 48.0], [300.0, 300.0], 11);
        let r1 = ctrls.continue_pointer(&v_up, 1.0).unwrap();
        assert!(r1.releases_capture() && !ctrls.has_active_drag());
        assert!(matches!(
            r1.intents_vec().as_slice(),
            [NumericControlAction::SetValue { id: "hi", value, commit: true, .. }] if (*value - 60.0).abs() < 1e-2
        ));
    }

    #[test]
    fn bar_slider_clicks_double_clicks_and_drags_follow_table_for_every_device() {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Device { Mouse, Pen, Touch }
        let dc = crate::dispatch::DoubleClickPolicy { interval_ns: 400_000_000, distance: 4.0 };
        let make_ev = |dev: Device, phase: PointerPhase, pos: [f32; 2], ns: u64| match dev {
            Device::Mouse => PointerEvent::mouse(MouseButton::Primary, phase, pos, [400.0, 400.0], ns),
            Device::Pen => PointerEvent::pen(1, phase, pos, [400.0, 400.0], ns),
            Device::Touch => PointerEvent::touch(1, phase, pos, [400.0, 400.0], ns),
        }.with_double_click(dc);
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1).with_default(20.0);
        let track = Rect::new(100.0, 10.0, 200.0, 26.0);
        let readout = Rect::new(250.0, 10.0, 50.0, 26.0);
        let spec = |value: f32, on_number: bool| NumericFieldBegin {
            id: "tolerance",
            rect: if on_number { readout } else { track },
            value,
            font_size: 14.0,
            scale: 1.0,
            policy,
            bar: Some(NumericBarGesture { track, on_number }),
        };

        struct BarRig { ctrls: NumericControlsState<&'static str, LinearNumberPolicy>, value: f32, policy: LinearNumberPolicy, track: Rect, readout: Rect }
        impl crate::Component for BarRig {
            type Key = u8;
            type Target = bool;
            type Msg = NumericControlAction<&'static str>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &bool, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
                crate::LeafOffers::tap(crate::TapBinding::CONTROL)
            }
            fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, bool, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&crate::RoutedHit<bool, u8>>, _: Rect, input: crate::ComponentInput<'_, bool, u8>) -> Update<NumericControlAction<&'static str>> {
                let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let on_number = hit.is_some_and(|h| h.target);
                let u = self.ctrls.pointer(ev, 1.0, || Some(NumericTarget::Readout(NumericFieldBegin {
                    id: "tolerance",
                    rect: if on_number { self.readout } else { self.track },
                    value: self.value,
                    font_size: 14.0,
                    scale: 1.0,
                    policy: self.policy,
                    bar: Some(NumericBarGesture { track: self.track, on_number }),
                }))).unwrap_or_else(Update::ignored);
                for intent in u.intents_iter() {
                    if let NumericControlAction::DirectValue { value, .. } | NumericControlAction::SetValue { value, .. } = intent {
                        self.value = *value;
                    }
                }
                u
            }
        }
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(track, true, None, 1, false);
        hits.push(readout, true, None, 1, true);

        for dev in [Device::Mouse, Device::Pen, Device::Touch] {
            for on_number in [true, false] {
                let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.set_double_click_policy(dc);
                comps.push(BarRig { ctrls: NumericControlsState::new(), value: 50.0, policy, track, readout });
                let send = |comps: &mut crate::Components<BarRig>, phase, pos, ns| {
                    let ev = make_ev(dev, phase, pos, ns);
                    let hit = hits.routed_hit_scrolled(pos, &[]);
                    comps.route_mounted_pointer(&mut (), &hits, &[], ev, hit).0
                };
                let x = if on_number { 270.0 } else { 150.0 };
                let expected = if on_number { 85.0 } else { 25.0 };
                let d1 = send(&mut comps, PointerPhase::Down, [x, 23.0], 1_000_000);
                assert!(comps.has_capture());
                let u1 = send(&mut comps, PointerPhase::Up, [x, 23.0], 10_000_000);
                assert!(!comps.has_capture() && !comps.iter().next().unwrap().ctrls.is_editing());
                let moved = d1.intents_vec().into_iter().chain(u1.intents_vec()).last().expect("single click moves value");
                match moved {
                    NumericControlAction::DirectValue { id: "tolerance", value }
                    | NumericControlAction::SetValue { id: "tolerance", value, commit: true, .. } => {
                        assert!((value - expected).abs() < 1e-2, "single click value {value} != {expected}");
                    }
                    other => panic!("unexpected single click action: {other:?}"),
                }

                let d2 = send(&mut comps, PointerPhase::Down, [x, 23.0], 100_000_000);
                if dev == Device::Mouse {
                    assert!(comps.has_capture() && !comps.iter().next().unwrap().ctrls.is_editing());
                    let u2 = send(&mut comps, PointerPhase::Up, [x, 23.0], 110_000_000);
                    assert!(!comps.has_capture());
                    if on_number {
                        assert!(comps.iter().next().unwrap().ctrls.is_editing());
                        assert!(u2.ime_changed && u2.intents_vec() == vec![NumericControlAction::FocusEdit("tolerance")]);
                    } else {
                        assert!(!comps.iter().next().unwrap().ctrls.is_editing());
                        assert!(matches!(u2.intents_vec().last(), Some(NumericControlAction::DoubleTapReset { id: "tolerance", default: None, fallback: Some(_), press: Some(_) })));
                    }
                } else {
                    assert!(!comps.has_capture());
                    if on_number {
                        assert!(comps.iter().next().unwrap().ctrls.is_editing(), "pen/touch opens editor at Down2");
                        assert!(d2.ime_changed && d2.intents_vec() == vec![NumericControlAction::FocusEdit("tolerance")]);
                    } else {
                        assert!(!comps.iter().next().unwrap().ctrls.is_editing());
                        assert!(matches!(d2.intents_vec().as_slice(), [NumericControlAction::DoubleTapReset { id: "tolerance", default: None, fallback: Some(_), press: None }]));
                    }
                    let u2 = send(&mut comps, PointerPhase::Up, [x, 23.0], 110_000_000);
                    assert!(u2.intents_vec().is_empty());
                }

                let mut drag_h: NumericControlsState<&str, LinearNumberPolicy> = NumericControlsState::new();
                let _ = drag_h.begin_field(spec(50.0, on_number), &make_ev(dev, PointerPhase::Down, [x, 23.0], 1_000_000));
                let mh = drag_h.continue_pointer(&make_ev(dev, PointerPhase::Move, [x - 40.0, 23.0], 20_000_000), 1.0).unwrap();
                let uh = drag_h.continue_pointer(&make_ev(dev, PointerPhase::Up, [x - 40.0, 23.0], 40_000_000), 1.0).unwrap();
                assert!(mh.has_intents() && uh.releases_capture() && !drag_h.is_editing());
                assert!(matches!(
                    uh.intents_vec().as_slice(),
                    [NumericControlAction::SetValue { id: "tolerance", value, commit: true, .. }]
                        if (*value - (expected - 20.0)).abs() < 1e-2
                ));

                if on_number {
                    for (end, want) in [([270.0, 3.0], 85.0_f32), ([250.0, 3.0], 75.0_f32)] {
                        let mut drag_v: NumericControlsState<&str, LinearNumberPolicy> = NumericControlsState::new();
                        let _ = drag_v.begin_field(spec(50.0, true), &make_ev(dev, PointerPhase::Down, [270.0, 23.0], 1_000_000));
                        let mv = drag_v.continue_pointer(&make_ev(dev, PointerPhase::Move, end, 20_000_000), 1.0).unwrap();
                        let uv = drag_v.continue_pointer(&make_ev(dev, PointerPhase::Up, end, 40_000_000), 1.0).unwrap();
                        assert!(mv.has_intents() && uv.releases_capture() && !drag_v.is_editing());
                        assert!(matches!(
                            uv.intents_vec().as_slice(),
                            [NumericControlAction::SetValue { id: "tolerance", value, commit: true, .. }]
                                if (*value - want).abs() < 1e-2
                        ), "vertical/diagonal drag over number to {end:?} sets track x value {want}, got {:?} / {:?}", mv.intents_vec(), uv.intents_vec());
                    }
                }
            }
        }

        let mut shift_drag: NumericControlsState<&str, LinearNumberPolicy> = NumericControlsState::new();
        let shift = crate::KeyModifiers { shift: true, ..Default::default() };
        let mut down = make_ev(Device::Mouse, PointerPhase::Down, [270.0, 23.0], 1_000_000);
        down.modifiers = shift;
        let _ = shift_drag.begin_field(spec(50.0, true), &down);
        let mut mv1 = make_ev(Device::Mouse, PointerPhase::Move, [250.0, 23.0], 20_000_000);
        mv1.modifiers = shift;
        let _ = shift_drag.continue_pointer(&mv1, 1.0).unwrap();
        let mut mv2 = make_ev(Device::Mouse, PointerPhase::Move, [210.0, 23.0], 30_000_000);
        mv2.modifiers = shift;
        let _ = shift_drag.continue_pointer(&mv2, 1.0).unwrap();
        let mut up = make_ev(Device::Mouse, PointerPhase::Up, [210.0, 23.0], 40_000_000);
        up.modifiers = shift;
        let su = shift_drag.continue_pointer(&up, 1.0).unwrap();
        assert!(matches!(
            su.intents_vec().as_slice(),
            [NumericControlAction::SetValue { id: "tolerance", value, commit: true, .. }]
                if (*value - 70.0).abs() < 1e-2
        ), "mouse shift drag still fine-adjusts at 0.25x gain, got {:?}", su.intents_vec());
    }

    #[test]
    fn numeric_controls_clipboard_keys_emit_clipboard_effects() {
        let mut ctrls = NumericControlsState::new();
        let rect = Rect::new(0.0, 0.0, 80.0, 22.0);
        let _ = ctrls.begin_keyboard_field(NumericFieldBegin {
            id: "size",
            rect,
            value: 42.0,
            font_size: 14.0,
            scale: 1.0,
            policy: LinearNumberPolicy::new(0.0, 100.0, 1.0, 0),
            bar: None,
        });
        let node = accesskit::NodeId(77);
        ctrls.attach_editor(node);
        let primary = |ch: char| KeyPress {
            keysym: u32::from(ch),
            utf8: String::new(),
            modifiers: KeyModifiers::press_primary(crate::PrimaryModifier::Control),
        };
        let copy = ctrls.handle_key(&primary('c')).expect("copy handled");
        assert!(
            copy.effects_vec().contains(&crate::Effect::WriteClipboardText("42".into())),
            "numeric field Copy must emit WriteClipboardText, got {:?}",
            copy.effects_vec()
        );
        let cut = ctrls.handle_key(&primary('x')).expect("cut handled");
        assert!(
            cut.effects_vec().contains(&crate::Effect::WriteClipboardText("42".into())),
            "numeric field Cut must emit WriteClipboardText, got {:?}",
            cut.effects_vec()
        );
        assert_eq!(ctrls.editor().unwrap().value(), "");
        let paste = ctrls.handle_key(&primary('v')).expect("paste handled");
        assert!(
            paste.effects_vec().contains(&crate::Effect::ReadClipboardText(node)),
            "numeric field Paste must emit ReadClipboardText(node), got {:?}",
            paste.effects_vec()
        );
        let _ = ctrls.handle_ime(&ImeEvent { commit: Some("64".into()), ..ImeEvent::default() });
        assert_eq!(ctrls.editor().unwrap().value(), "64");
        let _ = ctrls.handle_key(&primary('z')).expect("undo handled");
        assert_eq!(ctrls.editor().unwrap().value(), "");
        let mut redo = primary('z');
        redo.modifiers.shift = true;
        let _ = ctrls.handle_key(&redo).expect("redo handled");
        assert_eq!(ctrls.editor().unwrap().value(), "64");
    }

    #[test]
    fn range_mouse_double_click_drag_keeps_dragged_value_and_clean_double_click_resets() {
        let policy = LinearNumberPolicy::new(0.0, 1.0, 0.01, 2);
        let rect = Rect::new(0.0, 0.0, 200.0, 26.0);
        struct RangeRig {
            ctrls: NumericControlsState<&'static str, LinearNumberPolicy>,
            values: [f32; 2],
            rect: Rect,
            policy: LinearNumberPolicy,
        }
        impl crate::Component for RangeRig {
            type Key = u8;
            type Target = u8;
            type Msg = NumericControlAction<&'static str>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, ev: &PointerEvent, _: Rect) -> crate::LeafOffers {
                let offers = crate::GestureOffers::drag_control(
                    ev.source,
                    crate::GestureOffers::TAP | crate::GestureOffers::drag(crate::DragClaim::Horizontal),
                );
                crate::LeafOffers { gestures: offers, tap: Some(crate::TapBinding::CONTROL), drag_keeps: None }
            }
            fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<NumericControlAction<&'static str>> {
                let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let u = self.ctrls.pointer(ev, 1.0, || Some(NumericTarget::Range(NumericRangeBegin {
                    ids: ["black", "white"],
                    rect: self.rect,
                    values: self.values,
                    policies: [self.policy, self.policy],
                    vertical: false,
                }))).unwrap_or_else(Update::ignored);
                for intent in u.intents_iter() {
                    if let NumericControlAction::SetValue { id, value, .. } = intent {
                        self.values[usize::from(*id == "white")] = *value;
                    }
                }
                u
            }
        }
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(rect, true, None, 1, 1);
        let ms = 1_000_000u64;
        let dc = crate::dispatch::DoubleClickPolicy { interval_ns: 400 * ms, distance: 4.0 };
        for (label, s1, s2) in [
            ("mouse", crate::PointerSource::Mouse { button: MouseButton::Primary }, crate::PointerSource::Mouse { button: MouseButton::Primary }),
            ("touch", crate::PointerSource::Touch { id: 1 }, crate::PointerSource::Touch { id: 2 }),
        ] {
            let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(RangeRig { ctrls: NumericControlsState::new(), values: [0.2, 0.8], rect, policy });
            let mut send = |source, phase, pos: [f32; 2], ns| {
                let ev = PointerEvent::from_source(source, phase, pos, [400.0, 400.0], ns).with_device_ns(ns).with_double_click(dc);
                let hit = hits.routed_hit_scrolled(pos, &[]);
                comps.route_mounted_pointer(&mut (), &hits, &[], ev, hit).0.intents_vec()
            };
            let handle_x = rect.x + RANGE_SLIDER_INSET + 0.2 * (rect.width - RANGE_SLIDER_INSET * 2.0);
            let _ = send(s1, PointerPhase::Down, [handle_x, 13.0], 100 * ms);
            let _ = send(s1, PointerPhase::Up, [handle_x, 13.0], 110 * ms);
            let d2 = send(s2, PointerPhase::Down, [handle_x, 13.0], 170 * ms);
            assert!(!d2.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { .. })), "{label}: second press must not reset on Down: {d2:?}");
            let _ = send(s2, PointerPhase::Move, [handle_x + 40.0, 13.0], 185 * ms);
            let up = send(s2, PointerPhase::Up, [handle_x + 40.0, 13.0], 200 * ms);
            assert!(!up.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { .. })), "{label}: dragging second press must not reset: {up:?}");
            assert!(up.iter().any(|a| matches!(a, NumericControlAction::SetValue { id: "black", value, commit: true, .. } if *value > 0.35)), "{label}: dragged value kept: {up:?}");

            let _ = send(s1, PointerPhase::Down, [handle_x + 40.0, 13.0], 1_000 * ms);
            let _ = send(s1, PointerPhase::Up, [handle_x + 40.0, 13.0], 1_010 * ms);
            let d2 = send(s2, PointerPhase::Down, [handle_x + 40.0, 13.0], 1_070 * ms);
            assert!(!d2.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { .. })), "{label}: clean second press waits for release");
            let up = send(s2, PointerPhase::Up, [handle_x + 40.0, 13.0], 1_085 * ms);
            assert!(up.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { id: "black", .. })), "{label}: clean double tap resets on release: {up:?}");
        }
    }

    #[test]
    fn numeric_controls_and_widgets_ignore_other_contacts_while_dragging() {
        let vp = [400.0, 400.0];
        let rect = Rect::new(20.0, 20.0, 200.0, 32.0);
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1);
        let mouse = crate::PointerSource::Mouse { button: MouseButton::Primary };
        let touch = crate::PointerSource::Touch { id: 1 };
        let ev = |source, phase, pos, t| PointerEvent::from_source(source, phase, pos, vp, t).with_device_ns(t);

        let mut ctrls = NumericControlsState::new();
        let _ = ctrls.begin_field(
            NumericFieldBegin { id: "f", rect, value: 50.0, font_size: 13.0, scale: 1.0, policy, bar: None },
            &ev(mouse, PointerPhase::Down, [60.0, 36.0], 1),
        );
        for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            assert!(ctrls.continue_pointer(&ev(touch, phase, [60.0, 200.0], 2), 1.0).is_none(), "scrubbing must ignore touch {phase:?}");
        }
        assert!(ctrls.continue_pointer(&ev(mouse, PointerPhase::Up, [60.0, 36.0], 3), 1.0).is_some());

        let mut ctrls = NumericControlsState::new();
        let _ = ctrls.begin_field(
            NumericFieldBegin { id: "b", rect, value: 50.0, font_size: 13.0, scale: 1.0, policy, bar: Some(NumericBarGesture { track: rect, on_number: false }) },
            &ev(mouse, PointerPhase::Down, [100.0, 36.0], 1),
        );
        for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            assert!(ctrls.continue_pointer(&ev(touch, phase, [200.0, 36.0], 2), 1.0).is_none(), "bar slider must ignore touch {phase:?}");
        }
        assert!(ctrls.continue_pointer(&ev(mouse, PointerPhase::Up, [120.0, 36.0], 3), 1.0).is_some());

        let mut ctrls = NumericControlsState::new();
        let dial_rect = Rect::new(20.0, 20.0, 80.0, 80.0);
        let _ = ctrls.begin_dial(
            NumericDialBegin { id: "d", rect: dial_rect, value: 0.0, policy: LinearNumberPolicy::new(0.0, 360.0, 1.0, 0) },
            &ev(mouse, PointerPhase::Down, [90.0, 60.0], 1),
        );
        for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            assert!(ctrls.continue_pointer(&ev(touch, phase, [60.0, 90.0], 2), 1.0).is_none(), "dial must ignore touch {phase:?}");
        }
        assert!(ctrls.continue_pointer(&ev(mouse, PointerPhase::Up, [60.0, 90.0], 3), 1.0).is_some());

        let mut ctrls = NumericControlsState::new();
        let _ = ctrls.begin_range(
            NumericRangeBegin { ids: ["lo", "hi"], rect, values: [20.0, 80.0], policies: [policy, policy], vertical: false },
            &ev(mouse, PointerPhase::Down, [60.0, 36.0], 1),
        );
        for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            assert!(ctrls.continue_pointer(&ev(touch, phase, [180.0, 36.0], 2), 1.0).is_none(), "range slider must ignore touch {phase:?}");
        }
        assert!(ctrls.continue_pointer(&ev(mouse, PointerPhase::Up, [80.0, 36.0], 3), 1.0).is_some());

        let mut ctrls = NumericControlsState::new();
        let _ = ctrls.begin_label("l", rect, policy, &ev(mouse, PointerPhase::Down, [60.0, 36.0], 1));
        for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            assert!(ctrls.continue_pointer(&ev(touch, phase, [60.0, 36.0], 2), 1.0).is_none(), "label hold must ignore touch {phase:?}");
        }
        assert!(ctrls.continue_pointer(&ev(mouse, PointerPhase::Up, [60.0, 36.0], 3), 1.0).is_some());

        let mut ctrls = NumericControlsState::new();
        let pm = PressId::alloc(mouse);
        let pt = PressId::alloc(touch);
        let ev_p = |source, press, held: Option<PressId>, phase, pos, t| {
            let e = ev(source, phase, pos, t).with_press_id(Some(press));
            match held { Some(h) => e.with_held(h), None => e }
        };
        let target_for = |id, value| Some(NumericTarget::Readout(NumericFieldBegin {
            id, rect, value, font_size: 13.0, scale: 1.0, policy, bar: None,
        }));
        assert!(ctrls.pointer(&ev_p(mouse, pm, None, PointerPhase::Down, [60.0, 36.0], 1), 1.0, || target_for("a", 50.0)).is_some());
        let dup = ctrls.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Down, [60.0, 36.0], 2), 1.0, || target_for("a", 50.0)).unwrap();
        assert!(dup.consumed && dup.capture == CaptureAction::None && dup.ops.is_empty());
        let second = ctrls.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Down, [60.0, 36.0], 3), 1.0, || target_for("b", 20.0)).unwrap();
        assert!(second.consumed && second.requests_capture());
        let mv_a = ctrls.pointer(&ev_p(mouse, pm, Some(pt), PointerPhase::Move, [60.0, 6.0], 4), 1.0, || None).unwrap();
        let mv_b = ctrls.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Move, [60.0, 80.0], 5), 1.0, || None).unwrap();
        assert!(mv_a.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent(NumericControlAction::SetValue { id: "a", press, .. }) if *press == pm)));
        assert!(mv_b.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent(NumericControlAction::SetValue { id: "b", press, .. }) if *press == pt)));
        let up_a = ctrls.pointer(&ev_p(mouse, pm, Some(pt), PointerPhase::Up, [60.0, 6.0], 6), 1.0, || None).unwrap();
        assert!(up_a.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent(NumericControlAction::SetValue { id: "a", phase: PointerPhase::Up, press, .. }) if *press == pm)));
        let mv_b2 = ctrls.pointer(&ev_p(touch, pt, None, PointerPhase::Move, [60.0, 96.0], 7), 1.0, || None).unwrap();
        assert!(mv_b2.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent(NumericControlAction::SetValue { id: "b", press, .. }) if *press == pt)));
        let up_b = ctrls.pointer(&ev_p(touch, pt, None, PointerPhase::Up, [60.0, 96.0], 8), 1.0, || None).unwrap();
        assert!(up_b.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent(NumericControlAction::SetValue { id: "b", phase: PointerPhase::Up, press, .. }) if *press == pt)));
        assert!(!ctrls.is_editing());

        let open_editor = |id: &'static str, value: f32, typed: &str| {
            let mut c = NumericControlsState::new();
            let _ = c.begin_keyboard_field(NumericFieldBegin {
                id, rect, value, font_size: 13.0, scale: 1.0, policy, bar: None,
            });
            let _ = c.handle_ime(&ImeEvent { commit: Some(typed.into()), ..ImeEvent::default() });
            assert_eq!(c.editing_id(), Some(&id));
            c
        };

        let mut dial_c = open_editor("d", 10.0, "77");
        let dial_policy = LinearNumberPolicy::new(0.0, 360.0, 1.0, 0);
        let dial_target = || Some(NumericTarget::Dial(NumericDialBegin { id: "d", rect: dial_rect, value: 77.0, policy: dial_policy }));
        let d_blocked = dial_c.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Down, [90.0, 60.0], 1), 1.0, dial_target).unwrap();
        assert!(d_blocked.consumed && !d_blocked.requests_capture() && d_blocked.ops.is_empty() && dial_c.editing_id() == Some(&"d"));
        let d_solo = dial_c.pointer(&ev_p(mouse, pm, None, PointerPhase::Down, [90.0, 60.0], 2), 1.0, dial_target).unwrap();
        assert!(d_solo.requests_capture() && !dial_c.is_editing());
        assert!(d_solo.intents_vec().iter().any(|a| matches!(a, NumericControlAction::DirectValue { id: "d", value } if (*value - 77.0).abs() < 1e-2)));

        let mut range_c = open_editor("lo", 20.0, "35");
        let range_target = || Some(NumericTarget::Range(NumericRangeBegin { ids: ["lo", "hi"], rect, values: [35.0, 80.0], policies: [policy, policy], vertical: false }));
        let r_blocked = range_c.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Down, [60.0, 36.0], 1), 1.0, range_target).unwrap();
        assert!(r_blocked.consumed && !r_blocked.requests_capture() && r_blocked.ops.is_empty() && range_c.editing_id() == Some(&"lo"));
        let r_solo = range_c.pointer(&ev_p(mouse, pm, None, PointerPhase::Down, [60.0, 36.0], 2), 1.0, range_target).unwrap();
        assert!(r_solo.requests_capture() && !range_c.is_editing());
        assert!(r_solo.intents_vec().iter().any(|a| matches!(a, NumericControlAction::DirectValue { id: "lo", value } if (*value - 35.0).abs() < 1e-2)));

        let mut label_c = open_editor("l", 20.0, "45");
        let label_policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 1).with_default(50.0);
        let label_target = || Some(NumericTarget::Label("l", rect, label_policy));
        let l_blocked = label_c.pointer(&ev_p(touch, pt, Some(pm), PointerPhase::Down, [60.0, 36.0], 1), 1.0, label_target).unwrap();
        assert!(l_blocked.consumed && !l_blocked.requests_capture() && l_blocked.ops.is_empty() && label_c.editing_id() == Some(&"l"));
        let l_solo = label_c.pointer(&ev_p(mouse, pm, None, PointerPhase::Down, [60.0, 36.0], 2), 1.0, label_target).unwrap();
        assert!(l_solo.requests_capture());
        let mut label_dc = open_editor("l", 20.0, "45");
        let l_dbl = label_dc.pointer(&ev_p(mouse, pm, None, PointerPhase::Down, [60.0, 36.0], 3).with_tap_hit(2, [60.0, 36.0], [60.0, 36.0]), 1.0, label_target).unwrap();
        assert!(l_dbl.intents_vec().iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { id: "l", default: Some(d), .. } if (*d - 50.0).abs() < 1e-2)));
    }
}
