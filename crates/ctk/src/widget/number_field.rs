use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign};

use crate::dispatch::{DoubleClickTracker, PointerEvent, PointerPhase};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing, TextInputCatalog, TypeStyle};
use crate::text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineTextEditor,
    KEYSYM_ESCAPE, KeyModifiers, KeyPress,
};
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
}
