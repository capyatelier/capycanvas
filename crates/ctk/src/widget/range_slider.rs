use ctk_scene::{Color, Radii, Rect};

use crate::dispatch::{PointerEvent, PointerPhase};
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing};
use crate::text_edit::{KEYSYM_ESCAPE, KeyPress};

pub const RANGE_SLIDER_INSET: f32 = 8.0;
const GRAB_RADIUS: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeSliderStyle {
    pub track_fill: Color,
    pub range_fill: Color,
    pub handle_fill: Color,
    pub handle_active_fill: Color,
    pub handle_border: Border,
    pub focus_ring: Option<FocusRing>,
    pub track_height: f32,
    pub handle_width: f32,
    pub handle_height: f32,
    pub handle_radius: f32,
    pub inset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeSliderLayout {
    pub track_rect: Rect,
    pub low_handle: Rect,
    pub high_handle: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RangeSliderOutcome {
    Ignored,
    Changed { values: [f32; 2], handle: u8, commit: bool },
    Restored([f32; 2]),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RangeSliderState {
    pub active_handle: Option<u8>,
    pub focused_handle: u8,
    origin: [f32; 2],
    grab_offset: f32,
    press: Option<crate::PressId>,
}

impl RangeSliderState {
    pub const fn new() -> Self {
        Self { active_handle: None, focused_handle: 0, origin: [0.0, 1.0], grab_offset: 0.0, press: None }
    }

    pub fn is_dragging(&self) -> bool {
        self.active_handle.is_some()
    }

    pub(crate) fn press_id(&self) -> Option<crate::PressId> {
        self.active_handle.and(self.press)
    }

    pub fn set_focused_handle(&mut self, handle: u8) {
        self.focused_handle = handle.min(1);
    }

    fn clamp_pair(values: [f32; 2], handle: u8, min_sep: f32) -> [f32; 2] {
        let sep = min_sep.clamp(0.0, 1.0);
        if handle == 0 {
            let high = values[1].clamp(sep, 1.0);
            let low = values[0].clamp(0.0, (high - sep).max(0.0));
            [low, high]
        } else {
            let low = values[0].clamp(0.0, (1.0 - sep).max(0.0));
            let high = values[1].clamp((low + sep).min(1.0), 1.0);
            [low, high]
        }
    }

    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        rect: Rect,
        inset: f32,
        values: [f32; 2],
        min_sep: f32,
    ) -> RangeSliderOutcome {
        self.handle_pointer_axis(event, rect, inset, values, min_sep, false)
    }

    pub fn handle_pointer_axis(
        &mut self,
        event: &PointerEvent,
        rect: Rect,
        inset: f32,
        values: [f32; 2],
        min_sep: f32,
        vertical: bool,
    ) -> RangeSliderOutcome {
        let axis_pos = if vertical { event.pos[1] } else { event.pos[0] };
        let extent = if vertical { rect.height } else { rect.width };
        let eff_inset = inset.min((extent - 4.0).max(0.0) * 0.25);
        let span = (extent - eff_inset * 2.0).max(1.0);
        let origin_coord = if vertical { rect.max_y() - eff_inset } else { rect.x + eff_inset };
        let sign = if vertical { -1.0_f32 } else { 1.0_f32 };
        let coord_of = |v: f32| origin_coord + sign * v.clamp(0.0, 1.0) * span;
        let norm_of = |c: f32| (sign * (c - origin_coord) / span).clamp(0.0, 1.0);
        match event.phase {
            PointerPhase::Down => {
                if event.yields_to(self.press_id()) {
                    return RangeSliderOutcome::Ignored;
                }
                let low_c = coord_of(values[0]);
                let high_c = coord_of(values[1]);
                let d_low = (axis_pos - low_c).abs();
                let d_high = (axis_pos - high_c).abs();
                let handle = if (d_low - d_high).abs() < 1e-3 {
                    u8::from(if vertical { axis_pos <= low_c } else { axis_pos >= low_c })
                } else {
                    u8::from(d_high < d_low)
                };
                let target_c = if handle == 0 { low_c } else { high_c };
                let dist = axis_pos - target_c;
                self.active_handle = Some(handle);
                self.focused_handle = handle;
                self.origin = values;
                self.press = Some(event.press_or_alloc());
                if dist.abs() <= GRAB_RADIUS {
                    self.grab_offset = dist;
                    RangeSliderOutcome::Changed {
                        values: Self::clamp_pair(values, handle, min_sep),
                        handle,
                        commit: false,
                    }
                } else {
                    self.grab_offset = 0.0;
                    let mut next = values;
                    next[usize::from(handle)] = norm_of(axis_pos);
                    RangeSliderOutcome::Changed {
                        values: Self::clamp_pair(next, handle, min_sep),
                        handle,
                        commit: false,
                    }
                }
            }
            _ if !event.belongs_to(self.press_id()) => RangeSliderOutcome::Ignored,
            PointerPhase::Move => {
                let Some(handle) = self.active_handle else {
                    return RangeSliderOutcome::Ignored;
                };
                let mut next = values;
                next[usize::from(handle)] = norm_of(axis_pos - self.grab_offset);
                RangeSliderOutcome::Changed {
                    values: Self::clamp_pair(next, handle, min_sep),
                    handle,
                    commit: false,
                }
            }
            PointerPhase::Up => {
                let Some(handle) = self.active_handle.take() else {
                    return RangeSliderOutcome::Ignored;
                };
                self.press = None;
                let mut next = values;
                next[usize::from(handle)] = norm_of(axis_pos - self.grab_offset);
                RangeSliderOutcome::Changed {
                    values: Self::clamp_pair(next, handle, min_sep),
                    handle,
                    commit: true,
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel(),
        }
    }

    pub fn handle_key(
        &mut self,
        key: &KeyPress,
        values: [f32; 2],
        step: f32,
        fine_step: f32,
        min_sep: f32,
    ) -> RangeSliderOutcome {
        if key.keysym == KEYSYM_ESCAPE && self.active_handle.is_some() {
            return self.cancel();
        }
        let Some(steps) = crate::text_edit::slider_key_steps(key) else { return RangeSliderOutcome::Ignored };
        let delta = steps as f32 * if key.modifiers.shift { fine_step } else { step };
        let handle = self.active_handle.unwrap_or(self.focused_handle).min(1);
        let mut next = values;
        next[usize::from(handle)] += delta;
        RangeSliderOutcome::Changed {
            values: Self::clamp_pair(next, handle, min_sep),
            handle,
            commit: true,
        }
    }

    pub fn cancel(&mut self) -> RangeSliderOutcome {
        self.press = None;
        if self.active_handle.take().is_some() {
            RangeSliderOutcome::Restored(self.origin)
        } else {
            RangeSliderOutcome::Ignored
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeSlider {
    pub rect: Rect,
    pub low: f32,
    pub high: f32,
    pub active_handle: Option<u8>,
    pub focused_handle: Option<u8>,
    pub style: RangeSliderStyle,
}

impl RangeSlider {
    pub fn layout(&self) -> RangeSliderLayout {
        self.layout_axis(false)
    }

    pub fn layout_axis(&self, vertical: bool) -> RangeSliderLayout {
        let s = &self.style;
        if vertical {
            let eff_inset = s.inset.min((self.rect.height - 4.0).max(0.0) * 0.25);
            let y0 = self.rect.y + eff_inset;
            let span = (self.rect.height - eff_inset * 2.0).max(1.0);
            let cx = self.rect.x + self.rect.width * 0.5;
            let track_rect = Rect::new(cx - s.track_height * 0.5, y0, s.track_height, span);
            let low_y = y0 + span - self.low.clamp(0.0, 1.0) * span;
            let high_y = y0 + span - self.high.clamp(0.0, 1.0) * span;
            let hx = cx - s.handle_height * 0.5;
            let low_handle = Rect::new(hx, low_y + 1.0, s.handle_height, s.handle_width);
            let high_handle = Rect::new(hx, high_y - s.handle_width - 1.0, s.handle_height, s.handle_width);
            return RangeSliderLayout { track_rect, low_handle, high_handle };
        }
        let eff_inset = s.inset.min((self.rect.width - 4.0).max(0.0) * 0.25);
        let x0 = self.rect.x + eff_inset;
        let span = (self.rect.width - eff_inset * 2.0).max(1.0);
        let cy = self.rect.y + self.rect.height * 0.5;
        let track_rect = Rect::new(x0, cy - s.track_height * 0.5, span, s.track_height);
        let low_x = x0 + self.low.clamp(0.0, 1.0) * span;
        let high_x = x0 + self.high.clamp(0.0, 1.0) * span;
        let hy = cy - s.handle_height * 0.5;
        let low_handle = Rect::new(low_x - s.handle_width - 1.0, hy, s.handle_width, s.handle_height);
        let high_handle = Rect::new(high_x + 1.0, hy, s.handle_width, s.handle_height);
        RangeSliderLayout { track_rect, low_handle, high_handle }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) -> RangeSliderLayout {
        self.paint_axis(ctx, false)
    }

    pub fn paint_axis<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, vertical: bool) -> RangeSliderLayout {
        let layout = self.layout_axis(vertical);
        let s = &self.style;
        let tr = layout.track_rect;
        let track_radii = Radii::uniform(tr.width.min(tr.height) * 0.5);
        ctx.declare(tr).radii(track_radii).fill(s.track_fill).finish();
        if vertical {
            let low_y = tr.max_y() - self.low.clamp(0.0, 1.0) * tr.height;
            let high_y = tr.max_y() - self.high.clamp(0.0, 1.0) * tr.height;
            let seg_h = (low_y - high_y).max(0.0);
            if seg_h > 0.5 {
                let seg = Rect::new(tr.x, high_y, tr.width, seg_h);
                ctx.declare(seg).radii(track_radii).fill(s.range_fill).finish();
            }
        } else {
            let low_x = tr.x + self.low.clamp(0.0, 1.0) * tr.width;
            let high_x = tr.x + self.high.clamp(0.0, 1.0) * tr.width;
            let seg_w = (high_x - low_x).max(0.0);
            if seg_w > 0.5 {
                let seg = Rect::new(low_x, tr.y, seg_w, tr.height);
                ctx.declare(seg).radii(track_radii).fill(s.range_fill).finish();
            }
        }
        let handle_radii = Radii::uniform(s.handle_radius);
        for (idx, hrect) in [layout.low_handle, layout.high_handle].into_iter().enumerate() {
            let handle_id = idx as u8;
            let fill = if self.active_handle == Some(handle_id) {
                s.handle_active_fill
            } else {
                s.handle_fill
            };
            let focus = if self.focused_handle == Some(handle_id) { s.focus_ring } else { None };
            ctx.declare(hrect)
                .radii(handle_radii)
                .fill(fill)
                .border(s.handle_border)
                .focus_ring(focus)
                .finish();
        }
        layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::MouseButton;
    use crate::retained::SubtreeBuilder;
    use crate::text_edit::{KEYSYM_LEFT, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KeyModifiers};

    fn mouse(phase: PointerPhase, x: f32) -> PointerEvent {
        PointerEvent::mouse(MouseButton::Primary, phase, [x, 12.0], [300.0, 100.0], 1)
    }

    #[test]
    fn range_slider_dual_handles_min_separation_and_escape_restore() {
        let rect = Rect::new(0.0, 0.0, 116.0, 24.0);
        let mut state = RangeSliderState::new();
        let out = state.handle_pointer(&mouse(PointerPhase::Down, 10.0), rect, 8.0, [0.2, 0.8], 0.1);
        assert!(matches!(out, RangeSliderOutcome::Changed { handle: 0, commit: false, .. }));
        let clamped = state.handle_pointer(&mouse(PointerPhase::Move, 105.0), rect, 8.0, [0.2, 0.8], 0.1);
        assert_eq!(
            clamped,
            RangeSliderOutcome::Changed { values: [0.7, 0.8], handle: 0, commit: false },
        );
        let esc = KeyPress {
            keysym: KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        };
        assert_eq!(
            state.handle_key(&esc, [0.7, 0.8], 0.05, 0.01, 0.1),
            RangeSliderOutcome::Restored([0.2, 0.8]),
        );
        assert!(!state.is_dragging());
    }

    #[test]
    fn k10_page_keys_move_sliders_dials_and_ranges_ten_steps() {
        let page = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
        let mut state = RangeSliderState::new();
        state.set_focused_handle(1);
        let RangeSliderOutcome::Changed { values, .. } = state.handle_key(&page(KEYSYM_PAGE_UP), [0.0, 0.05], 0.01, 0.001, 0.05) else { panic!("Page Up moves the range") };
        assert!((values[1] - 0.15).abs() < 1e-6, "{values:?}");
        let mut dial = crate::widget::dial::DialState::default();
        assert!(matches!(dial.handle_key(&page(KEYSYM_PAGE_DOWN), 90.0, None), crate::widget::dial::DialOutcome::Changed { degrees, .. } if (degrees - 80.0).abs() < 1e-9));
        assert_eq!(crate::text_edit::slider_key_steps(&page(KEYSYM_PAGE_UP)), Some(crate::text_edit::PAGE_STEPS));
    }

    #[test]
    fn range_slider_keyboard_step_and_facing_handles_paint() {
        let mut state = RangeSliderState::new();
        state.set_focused_handle(1);
        let key = KeyPress {
            keysym: KEYSYM_LEFT,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        };
        assert_eq!(
            state.handle_key(&key, [0.5, 0.55], 0.1, 0.01, 0.05),
            RangeSliderOutcome::Changed { values: [0.5, 0.55], handle: 1, commit: true },
        );
        let style = RangeSliderStyle {
            track_fill: Color::WHITE,
            range_fill: Color::WHITE,
            handle_fill: Color::WHITE,
            handle_active_fill: Color::WHITE,
            handle_border: Border::NONE,
            focus_ring: None,
            track_height: 4.0,
            handle_width: 6.0,
            handle_height: 14.0,
            handle_radius: 2.0,
            inset: RANGE_SLIDER_INSET,
        };
        let widget = RangeSlider {
            rect: Rect::new(0.0, 0.0, 120.0, 24.0),
            low: 0.5,
            high: 0.5,
            active_handle: None,
            focused_handle: Some(0),
            style,
        };
        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([200.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let layout = widget.paint(&mut ctx);
        assert!(layout.low_handle.max_x() < layout.high_handle.x);
        assert_eq!(builder.list.commands.len(), 3);
    }

    #[test]
    fn range_slider_vertical_drags_both_low_and_high_handles() {
        let rect = Rect::new(0.0, 0.0, 28.0, 116.0);
        let mut state = RangeSliderState::new();
        let down_lo = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [14.0, 88.0], [300.0, 300.0], 1);
        let out_lo = state.handle_pointer_axis(&down_lo, rect, 8.0, [0.2, 0.8], 0.05, true);
        assert!(matches!(out_lo, RangeSliderOutcome::Changed { handle: 0, commit: false, .. }));
        let move_lo = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [14.0, 68.0], [300.0, 300.0], 2);
        let moved_lo = state.handle_pointer_axis(&move_lo, rect, 8.0, [0.2, 0.8], 0.05, true);
        assert_eq!(moved_lo, RangeSliderOutcome::Changed { values: [0.4, 0.8], handle: 0, commit: false });
        let up_lo = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [14.0, 68.0], [300.0, 300.0], 3);
        let committed_lo = state.handle_pointer_axis(&up_lo, rect, 8.0, [0.4, 0.8], 0.05, true);
        assert_eq!(committed_lo, RangeSliderOutcome::Changed { values: [0.4, 0.8], handle: 0, commit: true });

        let down_hi = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [14.0, 28.0], [300.0, 300.0], 4);
        let out_hi = state.handle_pointer_axis(&down_hi, rect, 8.0, [0.4, 0.8], 0.05, true);
        assert!(matches!(out_hi, RangeSliderOutcome::Changed { handle: 1, commit: false, .. }));
        let up_hi = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [14.0, 48.0], [300.0, 300.0], 5);
        let committed_hi = state.handle_pointer_axis(&up_hi, rect, 8.0, [0.4, 0.8], 0.05, true);
        assert_eq!(committed_hi, RangeSliderOutcome::Changed { values: [0.4, 0.6], handle: 1, commit: true });

        let style = RangeSliderStyle {
            track_fill: Color::WHITE,
            range_fill: Color::WHITE,
            handle_fill: Color::WHITE,
            handle_active_fill: Color::WHITE,
            handle_border: Border::NONE,
            focus_ring: None,
            track_height: 4.0,
            handle_width: 6.0,
            handle_height: 14.0,
            handle_radius: 2.0,
            inset: RANGE_SLIDER_INSET,
        };
        let widget = RangeSlider {
            rect,
            low: 0.4,
            high: 0.6,
            active_handle: None,
            focused_handle: None,
            style,
        };
        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([100.0, 140.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let layout = widget.paint_axis(&mut ctx, true);
        assert!(layout.high_handle.max_y() < layout.low_handle.y);
    }
}
