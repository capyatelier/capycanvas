use super::*;
use crate::input::calibrated_stroke_point;
use std::collections::{BTreeMap, BTreeSet};

type Token = (u64, u64);

const TOKEN_CAPACITY: usize = 8192;

pub(super) struct Capture {
    elapsed_micros: u32,
    transform: ViewTransform,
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
}

impl Estimates {
    pub(super) fn clear(&mut self) {
        self.live.clear();
        self.by_index.clear();
        self.sealed.clear();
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
    pub(super) fn track_estimate(&mut self, event: PenEvent, transform: ViewTransform) {
        if !event.flags.contains(SampleFlags::ESTIMATED)
            || event.flags.contains(SampleFlags::PREDICTED)
            || self.active_stroke.is_none()
        {
            return;
        }
        let index = self.builder.real_points().len() - 1;
        let elapsed_micros = self.builder.real_points()[index].elapsed_micros;
        let (curve, tilt) = (&self.settings.pressure, &self.settings.tilt);
        self.estimates.track((event.device_id, event.sequence), index, || Capture {
            elapsed_micros,
            transform,
            curve: curve.clone(),
            tilt: tilt.clone(),
        });
    }

    pub(super) fn track_stationary_copy(&mut self) {
        let Some(source) = self.builder.last_event().filter(|source| source.flags.contains(SampleFlags::ESTIMATED)) else { return };
        if let Some(estimate) = self.estimates.live.get_mut(&(source.device_id, source.sequence)) {
            estimate.indices.push(self.builder.real_points().len() - 1);
        }
    }

    pub(super) fn correct_input(&mut self, event: PenEvent) -> bool {
        let key = (event.device_id, event.sequence);
        let consumed = self.finalized_real_points;
        let (mut changed, mut moved, mut anchored) = (false, false, false);
        if let Some(estimate) = self.estimates.live.get(&key) {
            // All spatial/pressure policy belongs to the original observation.
            let capture = &estimate.capture;
            let point = calibrated_stroke_point(event, capture.transform, capture.curve.clone(), &capture.tilt, 0);
            for &index in estimate.indices.iter().filter(|index| **index >= consumed) {
                let old = self.builder.real_points()[index];
                let new = layer_core::StrokePoint { elapsed_micros: old.elapsed_micros, ..point };
                if new == old {
                    continue;
                }
                let shifted = self.builder.replace_real(index, new);
                self.recording.event(crate::recording::Event::Replace(index, new.into()));
                changed = true;
                moved |= shifted;
                anchored |= shifted && index == 0;
            }
        }
        if !event.flags.contains(SampleFlags::ESTIMATED) {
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
