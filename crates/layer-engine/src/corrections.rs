use super::*;
use crate::input::calibrated_stroke_point;
use std::collections::{BTreeMap, BTreeSet};

type Token = (u64, u64);

const TOKEN_CAPACITY: usize = 8192;

pub(super) struct Capture {
    elapsed_micros: u32,
    transform: ViewTransform,
    curved: bool,
    pub(super) curve: PressureCurve,
    pub(super) tilt: crate::TiltCurve,
}

pub(super) struct EstimatedPoint {
    pub(super) indices: Vec<usize>,
    pub(super) capture: Capture,
}

#[derive(Default)]
pub(super) struct Estimates {
    pub(super) live: BTreeMap<Token, EstimatedPoint>,
    pub(super) by_index: BTreeSet<(usize, Token)>,
    pub(super) sealed: BTreeMap<Token, Capture>,
    measured: Option<(u32, f32)>,
}

impl Estimates {
    pub(super) fn clear(&mut self) {
        self.live.clear();
        self.by_index.clear();
        self.sealed.clear();
        self.measured = None;
    }

    fn measure(&mut self, elapsed_micros: u32, pressure: f32) {
        if self.measured.is_none_or(|(newest, _)| newest <= elapsed_micros) {
            self.measured = Some((elapsed_micros, pressure));
        }
    }

    pub(super) fn capture(&self, token: &Token) -> Option<&Capture> {
        self.live.get(token).map(|estimate| &estimate.capture).or_else(|| self.sealed.get(token))
    }

    fn track(&mut self, token: Token, index: usize, capture: impl FnOnce() -> Capture) {
        if let Some(existing) = self.live.get_mut(&token) {
            existing.indices.push(index);
            return;
        }
        let capture = match self.sealed.remove(&token) {
            Some(capture) => capture,
            None => {
                // Adapters release unresolved tokens on teardown. This last-resort
                // bound also protects hosts whose input driver stops sending updates.
                if self.live.len() + self.sealed.len() >= TOKEN_CAPACITY
                    && self.sealed.pop_first().is_none()
                    && let Some((evicted, estimate)) = self.live.pop_first()
                {
                    self.by_index.remove(&(estimate.indices[0], evicted));
                }
                capture()
            }
        };
        self.by_index.insert((index, token));
        self.live.insert(token, EstimatedPoint { indices: vec![index], capture });
    }

    pub(super) fn seal(&mut self, consumed: usize) {
        while let Some(&(index, token)) = self.by_index.first() && index < consumed {
            self.by_index.pop_first();
            let estimate = self.live.get_mut(&token).expect("ordered tokens are live");
            estimate.indices.retain(|index| *index >= consumed);
            if let Some(&next) = estimate.indices.first() {
                self.by_index.insert((next, token));
            } else {
                let capture = self.live.remove(&token).unwrap().capture;
                self.sealed.insert(token, capture);
            }
        }
    }

    fn release(&mut self, token: &Token) {
        if let Some(estimate) = self.live.remove(token) {
            self.by_index.remove(&(estimate.indices[0], *token));
        }
        self.sealed.remove(token);
    }

    pub(super) fn frontier(&self, geometry: usize, cutoff: u32) -> usize {
        self.by_index
            .iter()
            .take_while(|(index, _)| *index < geometry)
            .find(|(_, token)| self.live[token].capture.elapsed_micros >= cutoff)
            .map_or(geometry, |(index, _)| *index)
    }
}

impl<B: CanvasRenderer> CanvasEngine<B> {
    pub(super) fn track_estimate(&mut self, event: PenEvent, transform: ViewTransform, first_index: usize, curved: bool) {
        if event.flags.contains(SampleFlags::PREDICTED) || self.active_stroke.is_none() {
            return;
        }
        let len = self.builder.real_points().len();
        if len <= first_index {
            return;
        }
        let elapsed_micros = self.builder.real_points()[len - 1].elapsed_micros;
        if !event.flags.contains(SampleFlags::ESTIMATED) {
            return self.estimates.measure(elapsed_micros, event.pressure);
        }
        let (curve, tilt) = (&self.settings.pressure, &self.settings.tilt);
        for index in first_index..len {
            self.estimates.track((event.device_id, event.sequence), index, || Capture {
                elapsed_micros,
                transform,
                curved,
                curve: curve.clone(),
                tilt: tilt.clone(),
            });
        }
    }

    fn amend_estimate(
        &mut self,
        key: Token,
        amend: impl Fn(&Capture, layer_core::StrokePoint) -> layer_core::StrokePoint,
    ) -> (bool, bool, bool, Option<usize>) {
        let consumed = self.finalized_real_points;
        let (mut changed, mut moved, mut anchored, mut first_index) = (false, false, false, None);
        if let Some(estimate) = self.estimates.live.get(&key) {
            for &index in estimate.indices.iter().filter(|index| **index >= consumed) {
                let old = self.builder.real_points()[index];
                let new = amend(&estimate.capture, old);
                if new == old {
                    continue;
                }
                let shifted = self.builder.replace_real(index, new);
                self.recording.event(crate::recording::Event::Replace(index, new.into()));
                changed = true;
                moved |= shifted;
                anchored |= shifted && index == 0;
                first_index = Some(first_index.map_or(index, |cur: usize| cur.min(index)));
            }
        }
        (changed, moved, anchored, first_index)
    }

    pub(super) fn ramp_estimates_to_lift(&mut self, lift: PenEvent) {
        let (Some((from, pressure)), [.., newest, _]) = (self.estimates.measured, self.builder.real_points()) else {
            return;
        };
        if lift.flags.contains(SampleFlags::PREDICTED) || newest.elapsed_micros <= from {
            return;
        }
        let span = (newest.elapsed_micros - from) as f32;
        let keys: Vec<Token> = self.estimates.live.keys().copied().collect();
        for key in keys {
            self.amend_estimate(key, |capture, old| {
                if old.elapsed_micros <= from {
                    return old;
                }
                let along = ((old.elapsed_micros - from) as f32 / span).min(1.);
                layer_core::StrokePoint { pressure: capture.curve.map(pressure + (lift.pressure - pressure) * along), ..old }
            });
        }
    }

    pub(super) fn correct_input(&mut self, event: PenEvent) -> bool {
        let key = (event.device_id, event.sequence);
        // All spatial/pressure policy belongs to the original observation.
        let (changed, moved, anchored, first_index) = if let Some(estimate) = self.estimates.live.get(&key) && estimate.capture.curved {
            let calibrated = calibrated_stroke_point(event, estimate.capture.transform, estimate.capture.curve.clone(), &estimate.capture.tilt, 0);
            let (changed, first_index) = self.builder.correct_curved(&estimate.indices, self.finalized_real_points, calibrated, |i, pt| {
                self.recording.event(crate::recording::Event::Replace(i, pt.into()));
            });
            (changed, false, false, first_index)
        } else {
            self.amend_estimate(key, |capture, old| layer_core::StrokePoint {
                elapsed_micros: old.elapsed_micros,
                ..calibrated_stroke_point(event, capture.transform, capture.curve.clone(), &capture.tilt, 0)
            })
        };
        if let Some(idx) = first_index {
            self.cut_ordered_destep(idx, event.surface_position);
        }
        if !event.flags.contains(SampleFlags::ESTIMATED) {
            if let Some(capture) = self.estimates.capture(&key) {
                self.estimates.measure(capture.elapsed_micros, event.pressure);
            }
            self.estimates.release(&key);
        }
        if anchored {
            self.reanchor_clone_stroke();
        }
        // A late sensor update is not fresh pressure/motion. A moved
        // sample drops preview history instead of treating delivery as input.
        if moved && let Some(active) = self.active_stroke.as_mut() {
            active.tip.prediction = crate::feedback::PredictionState::default();
            self.recording.event(crate::recording::Event::Reset);
        }
        changed
    }
}
