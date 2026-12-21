use ctk_scene::{Color, PolylineVertex, Rect};

use crate::dispatch::{DoubleClickTracker, PointerEvent, PointerPhase};
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing};
use crate::text_edit::{KEYSYM_ESCAPE, KEYSYM_HOME, KeyModifiers, KeyPress};

const DIAL_SNAP_DEGREES: f64 = 15.0;
const DIAL_SNAP_RADII: f32 = 2.0;
const DIAL_CENTER_RADII: f32 = 0.15;
const FINE_ANGLE_SCALE: f64 = 0.25;
const INDICATOR_START_RATIO: f32 = 0.12;
const INDICATOR_END_RATIO: f32 = 0.72;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialStyle {
    pub disc_fill: Color,
    pub disc_border: Border,
    pub indicator_color: Color,
    pub focus_ring: Option<FocusRing>,
    pub indicator_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DialOutcome {
    Ignored,
    Changed { degrees: f64, commit: bool },
    Restored(f64),
    Reset,
    DoubleTapReset { default_deg: Option<f64>, fallback_deg: f64 },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DialState {
    active: bool,
    origin_deg: f64,
    last_pointer_deg: Option<f64>,
    double_click: DoubleClickTracker<()>,
}

impl DialState {
    pub const fn new() -> Self {
        Self { active: false, origin_deg: 0.0, last_pointer_deg: None, double_click: DoubleClickTracker::new() }
    }

    pub fn is_dragging(&self) -> bool {
        self.active
    }

    pub(crate) fn origin_degrees(&self) -> f64 {
        self.origin_deg
    }

    fn wrap_degrees(deg: f64) -> f64 {
        let mut w = deg.rem_euclid(360.0);
        if (w - 360.0).abs() < 1e-6 || w.abs() < 1e-6 {
            w = 0.0;
        }
        w
    }

    fn shortest_delta(prev: f64, next: f64) -> f64 {
        let mut d = (next - prev).rem_euclid(360.0);
        if d > 180.0 {
            d -= 360.0;
        }
        d
    }

    pub fn angle_from_point(rect: Rect, pos: [f32; 2], fine: bool) -> Option<(f64, f64)> {
        let radius = rect.width.min(rect.height) * 0.5;
        if radius <= 0.0 {
            return None;
        }
        let dx = pos[0] - (rect.x + rect.width * 0.5);
        let dy = pos[1] - (rect.y + rect.height * 0.5);
        let dist = dx.hypot(dy);
        if dist < radius * DIAL_CENTER_RADII {
            return None;
        }
        let raw = f64::from(dy).atan2(f64::from(dx)).to_degrees();
        let snapped = if !fine && dist <= radius * DIAL_SNAP_RADII {
            (raw / DIAL_SNAP_DEGREES).round() * DIAL_SNAP_DEGREES
        } else {
            raw
        };
        Some((Self::wrap_degrees(raw), Self::wrap_degrees(snapped)))
    }

    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        rect: Rect,
        current_deg: f64,
        default_deg: Option<f64>,
    ) -> DialOutcome {
        match event.phase {
            PointerPhase::Down => {
                self.double_click.press((), event);
                self.active = true;
                self.origin_deg = current_deg;
                if let Some((raw, snapped)) = Self::angle_from_point(rect, event.pos, event.modifiers.shift) {
                    self.last_pointer_deg = Some(raw);
                    DialOutcome::Changed { degrees: snapped, commit: false }
                } else {
                    self.last_pointer_deg = None;
                    DialOutcome::Changed { degrees: current_deg, commit: false }
                }
            }
            PointerPhase::Move => {
                if !self.active {
                    return DialOutcome::Ignored;
                }
                self.double_click.tap(event, false);
                let Some((raw, snapped)) = Self::angle_from_point(rect, event.pos, event.modifiers.shift) else {
                    return DialOutcome::Changed { degrees: current_deg, commit: false };
                };
                let next = if event.modifiers.shift {
                    if let Some(prev) = self.last_pointer_deg {
                        Self::wrap_degrees(current_deg + Self::shortest_delta(prev, raw) * FINE_ANGLE_SCALE)
                    } else {
                        raw
                    }
                } else {
                    snapped
                };
                self.last_pointer_deg = Some(raw);
                DialOutcome::Changed { degrees: next, commit: false }
            }
            PointerPhase::Up => {
                if !self.active {
                    return DialOutcome::Ignored;
                }
                self.active = false;
                self.last_pointer_deg = None;
                if self.double_click.tap(event, true).is_some() {
                    return DialOutcome::DoubleTapReset {
                        default_deg: default_deg.map(Self::wrap_degrees),
                        fallback_deg: current_deg,
                    };
                }
                DialOutcome::Changed { degrees: current_deg, commit: true }
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel(),
        }
    }

    pub fn handle_key(
        &mut self,
        key: &KeyPress,
        current_deg: f64,
        default_deg: Option<f64>,
    ) -> DialOutcome {
        if key.keysym == KEYSYM_ESCAPE && self.active {
            return self.cancel();
        }
        self.double_click.clear();
        if key.keysym == KEYSYM_HOME {
            return match default_deg {
                Some(d) => DialOutcome::Changed { degrees: Self::wrap_degrees(d), commit: true },
                None => DialOutcome::Reset,
            };
        }
        let step = if key.modifiers.shift { DIAL_SNAP_DEGREES } else { 1.0 };
        let Some(steps) = crate::text_edit::slider_key_steps(key) else { return DialOutcome::Ignored };
        let delta = step * steps;
        DialOutcome::Changed { degrees: Self::wrap_degrees(current_deg + delta), commit: true }
    }

    pub fn handle_wheel(delta_y: f32, modifiers: KeyModifiers, current_deg: f64) -> Option<f64> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return None;
        }
        let step = if modifiers.shift { 1.0 } else { DIAL_SNAP_DEGREES };
        Some(Self::wrap_degrees(current_deg + f64::from(-delta_y) * step))
    }

    pub fn cancel(&mut self) -> DialOutcome {
        self.double_click.clear();
        if self.active {
            self.active = false;
            self.last_pointer_deg = None;
            DialOutcome::Restored(self.origin_deg)
        } else {
            DialOutcome::Ignored
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dial {
    pub rect: Rect,
    pub degrees: f64,
    pub style: DialStyle,
}

impl Dial {
    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        let side = self.rect.width.min(self.rect.height);
        if side <= 0.0 {
            return;
        }
        let radius = side * 0.5;
        let disc = Rect::new(
            self.rect.x + (self.rect.width - side) * 0.5,
            self.rect.y + (self.rect.height - side) * 0.5,
            side,
            side,
        );
        ctx.declare(disc)
            .circle()
            .fill(self.style.disc_fill)
            .border(self.style.disc_border)
            .focus_ring(self.style.focus_ring)
            .finish();
        let rad = (self.degrees as f32).to_radians();
        let cx = disc.x + radius;
        let cy = disc.y + radius;
        let (cos_a, sin_a) = (rad.cos(), rad.sin());
        let p0 = [cx + cos_a * radius * INDICATOR_START_RATIO, cy + sin_a * radius * INDICATOR_START_RATIO];
        let p1 = [cx + cos_a * radius * INDICATOR_END_RATIO, cy + sin_a * radius * INDICATOR_END_RATIO];
        let width = self.style.indicator_width.max(1.5);
        let col = self.style.indicator_color.0;
        ctx.polyline(
            [
                PolylineVertex::new(p0, width, col),
                PolylineVertex::new(p1, width, col),
            ],
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::MouseButton;
    use crate::retained::SubtreeBuilder;

    fn mouse(phase: PointerPhase, pos: [f32; 2], shift: bool, now_ns: u64) -> PointerEvent {
        PointerEvent::mouse(MouseButton::Primary, phase, pos, [200.0, 200.0], now_ns)
            .with_modifiers(KeyModifiers { shift, ..KeyModifiers::default() })
    }

    #[test]
    fn dial_snaps_within_two_radii_damps_with_shift_and_double_click_resets() {
        let rect = Rect::new(0.0, 0.0, 28.0, 28.0);
        let mut dial = DialState::new();

        let down = dial.handle_pointer(&mouse(PointerPhase::Down, [14.0, 26.0], false, 100), rect, 0.0, Some(0.0));
        assert_eq!(down, DialOutcome::Changed { degrees: 90.0, commit: false });

        let fine = dial.handle_pointer(&mouse(PointerPhase::Move, [2.0, 14.0], true, 200), rect, 90.0, Some(0.0));
        assert_eq!(fine, DialOutcome::Changed { degrees: 112.5, commit: false });

        let up = dial.handle_pointer(&mouse(PointerPhase::Up, [2.0, 14.0], true, 300), rect, 112.5, Some(0.0));
        assert_eq!(up, DialOutcome::Changed { degrees: 112.5, commit: true });

        let after_drag_down = dial.handle_pointer(&mouse(PointerPhase::Down, [14.0, 26.0], false, 100_000_000), rect, 112.5, Some(0.0));
        assert_eq!(after_drag_down, DialOutcome::Changed { degrees: 90.0, commit: false });
        let after_drag_up = dial.handle_pointer(&mouse(PointerPhase::Up, [14.0, 26.0], false, 110_000_000), rect, 90.0, Some(0.0));
        assert_eq!(after_drag_up, DialOutcome::Changed { degrees: 90.0, commit: true });

        let second_down = dial.handle_pointer(&mouse(PointerPhase::Down, [14.0, 26.0], false, 200_000_000), rect, 90.0, Some(0.0));
        assert_eq!(second_down, DialOutcome::Changed { degrees: 90.0, commit: false });
        let reset = dial.handle_pointer(&mouse(PointerPhase::Up, [14.0, 26.0], false, 210_000_000), rect, 90.0, Some(0.0));
        assert_eq!(reset, DialOutcome::DoubleTapReset { default_deg: Some(0.0), fallback_deg: 90.0 });
    }

    #[test]
    fn dial_paints_disc_and_radial_indicator() {
        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([100.0, 100.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        Dial {
            rect: Rect::new(10.0, 10.0, 28.0, 28.0),
            degrees: 45.0,
            style: DialStyle {
                disc_fill: Color::WHITE,
                disc_border: Border::NONE,
                indicator_color: Color::WHITE,
                focus_ring: None,
                indicator_width: 2.5,
            },
        }
        .paint(&mut ctx);
        assert_eq!(builder.list.commands.len(), 2);
    }
}
