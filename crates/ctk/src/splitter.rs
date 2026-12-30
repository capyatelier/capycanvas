use accesskit::Node;
use contact_gestures::Axis;
use ctk_scene::Rect;

use crate::dispatch::PointerEvent;
use crate::drag::{DirectDrag, DirectStep};
use crate::text_edit::{KEYSYM_DOWN, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP};
use crate::update::Update;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splitter {
    pub axis: Axis,
    pub value: f32,
    pub range: [f32; 2],
    pub step: f32,
    pub pitch: f32,
    pub double_click: Option<f32>,
}

impl Splitter {
    fn clamp(&self, value: f32) -> f32 { value.clamp(self.range[0], self.range[1].max(self.range[0])) }

    pub fn dragged(&self, delta: [f32; 2]) -> f32 {
        let along = if self.axis == Axis::Horizontal { delta[0] } else { delta[1] };
        self.clamp(self.value + along / self.pitch).round()
    }

    pub fn key(&self, keysym: u32) -> Option<f32> {
        let toward = match (self.axis, keysym) {
            (Axis::Horizontal, KEYSYM_LEFT) | (Axis::Vertical, KEYSYM_UP) => -1.0,
            (Axis::Horizontal, KEYSYM_RIGHT) | (Axis::Vertical, KEYSYM_DOWN) => 1.0,
            _ => return None,
        };
        Some(self.clamp(self.value + toward * self.step * self.pitch.signum()))
    }

    pub fn node(&self, author_id: impl Into<String>, bounds: Rect) -> Node {
        let mut node = crate::a11y::splitter_node(author_id, bounds, self.axis == Axis::Horizontal);
        node.set_numeric_value(f64::from(self.value));
        node.set_min_numeric_value(f64::from(self.range[0]));
        node.set_max_numeric_value(f64::from(self.range[1]));
        node.set_numeric_value_step(f64::from(self.step));
        node
    }

    pub fn held(slot: &Option<DirectDrag<Self>>) -> Option<f32> { slot.as_ref().map(|drag| drag.payload.dragged(drag.delta())) }

    pub fn track<I>(
        slot: &mut Option<DirectDrag<Self>>, start: impl FnOnce() -> Option<Self>, event: &PointerEvent,
        ack_floor: impl FnOnce() -> u64, commit: impl FnOnce(f32) -> I,
    ) -> Option<Update<I>> {
        Some(match DirectDrag::track_slot(slot, || Some((start()?, event.pos)), event, ack_floor)? {
            DirectStep::Down => Update::consumed().with_capture().with_rebuild(),
            DirectStep::Move => Update::consumed().with_rebuild(),
            DirectStep::Up(_) => {
                let edge = slot.as_ref()?.payload;
                let toggled = edge.double_click.filter(|_| event.is_double_click());
                let update = toggled.or_else(|| Self::held(slot)).filter(|&value| value != edge.value).map(|value| Update::intent(commit(value)).with_consumed(true));
                if update.is_none() || toggled.is_some() { *slot = None; }
                update.unwrap_or_else(Update::consumed).with_release().with_rebuild()
            }
            DirectStep::Cancel => Update::consumed().with_release().with_rebuild(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MouseButton, PointerPhase};

    fn edge(axis: Axis, pitch: f32) -> Splitter { Splitter { axis, value: 4.0, range: [2.0, 9.0], step: 2.0, pitch, double_click: None } }

    #[test]
    fn a_drag_follows_its_axis_in_whole_steps_and_keys_stop_at_the_range() {
        let rows = edge(Axis::Vertical, 20.0);
        assert_eq!([[90.0, 29.0], [0.0, 31.0], [0.0, -500.0], [0.0, 500.0]].map(|delta| rows.dragged(delta)), [5.0, 6.0, 2.0, 9.0]);
        assert_eq!([KEYSYM_UP, KEYSYM_DOWN, KEYSYM_LEFT].map(|key| rows.key(key)), [Some(2.0), Some(6.0), None]);
        let mirrored = edge(Axis::Horizontal, -1.0);
        assert_eq!((mirrored.dragged([-3.0, 0.0]), mirrored.key(KEYSYM_LEFT), mirrored.key(KEYSYM_RIGHT)), (7.0, Some(6.0), Some(2.0)));
        assert_eq!(Splitter { value: 8.0, ..rows }.key(KEYSYM_DOWN), Some(9.0));
    }

    #[test]
    fn a_drag_reports_its_value_once_and_a_click_reports_nothing() {
        for (moved, reported) in [(0.0, None), (42.0, Some(6.0))] {
            let mut slot = None;
            let mut values = Vec::new();
            for (phase, y) in [(PointerPhase::Down, 0.0), (PointerPhase::Move, moved), (PointerPhase::Up, moved)] {
                let event = PointerEvent::mouse(MouseButton::Primary, phase, [50.0, 50.0 + y], [200.0, 200.0], 0);
                let update = Splitter::track(&mut slot, || Some(edge(Axis::Vertical, 20.0)), &event, || 7, |value| value).unwrap();
                values.extend(update.into_intents());
                if phase == PointerPhase::Move { assert_eq!(Splitter::held(&slot), Some(4.0 + (moved / 20.0_f32).round())); }
            }
            assert_eq!(values, Vec::from_iter(reported));
            assert_eq!(slot.is_some(), reported.is_some(), "it holds the new value until the state has it");
        }
    }

    #[test]
    fn a_double_click_goes_to_the_value_of_the_edge() {
        for (double_click, reported) in [(None, None), (Some(4.0), None), (Some(2.0), Some(2.0))] {
            let mut slot = None;
            let mut values = Vec::new();
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                let event = PointerEvent::mouse(MouseButton::Primary, phase, [50.0; 2], [200.0; 2], 0).with_tap_hit(2, [50.0; 2], [50.0; 2]);
                let start = || Some(Splitter { double_click, ..edge(Axis::Vertical, 20.0) });
                values.extend(Splitter::track(&mut slot, start, &event, || 7, |value| value).unwrap().into_intents());
            }
            assert_eq!((values, slot.is_none()), (Vec::from_iter(reported), true));
        }
    }

    #[test]
    fn a_second_press_never_takes_over_a_held_splitter() {
        use crate::PressId;

        let mut slot = None;
        let mouse = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [50.0, 50.0], [200.0, 200.0], 0);
        let p1 = PressId::alloc(mouse.source);
        let p2 = PressId::alloc(crate::PointerSource::Touch { id: 1 });

        let down = Splitter::track(&mut slot, || Some(edge(Axis::Vertical, 20.0)), &mouse.with_press_id(Some(p1)), || 7, |v| v).unwrap();
        assert!(down.requests_capture());

        let on_divider = PointerEvent::touch(1, PointerPhase::Down, [50.0, 50.0], [200.0, 200.0], 1)
            .with_press_id(Some(p2))
            .with_held(p1);
        assert!(Splitter::track(&mut slot, || Some(edge(Axis::Vertical, 20.0)), &on_divider, || 7, |v| v).is_none());

        let elsewhere = PointerEvent::touch(1, PointerPhase::Down, [120.0, 120.0], [200.0, 200.0], 2)
            .with_press_id(Some(p2))
            .with_held(p1);
        assert!(Splitter::track(&mut slot, || None, &elsewhere, || 7, |v| v).is_none());

        let moved = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [50.0, 92.0], [200.0, 200.0], 3).with_press_id(Some(p1));
        assert!(Splitter::track(&mut slot, || None, &moved, || 7, |v| v).unwrap().consumed);
        assert_eq!(Splitter::held(&slot), Some(6.0));

        let cancelled = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, [50.0, 92.0], [200.0, 200.0], 4).with_press_id(Some(p1));
        let cancel_upd = Splitter::track(&mut slot, || None, &cancelled, || 7, |v| v).unwrap();
        assert!(cancel_upd.releases_capture());
        assert!(!slot.as_ref().is_some_and(DirectDrag::is_held));
        assert_eq!(Splitter::held(&slot), Some(4.0));
    }
}
