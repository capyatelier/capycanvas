use std::collections::VecDeque;

use crate::geometry::PixelRect;

pub(crate) const MAX_DAMAGE_HISTORY: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct DamageTracker {
    history: VecDeque<Vec<PixelRect>>,
}

impl DamageTracker {
    pub fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(MAX_DAMAGE_HISTORY),
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn push_frame(&mut self, rects: &[PixelRect], viewport: [u32; 2]) {
        let mut normalized = Vec::new();
        for rect in rects {
            let aligned = rect.align_16(viewport);
            if !aligned.is_empty() {
                merge_rect(&mut normalized, aligned);
            }
        }
        if self.history.len() == MAX_DAMAGE_HISTORY {
            self.history.pop_back();
        }
        self.history.push_front(normalized);
    }

    pub fn redraw_damage(
        &self,
        current: &[PixelRect],
        buffer_age: u32,
        viewport: [u32; 2],
    ) -> (Vec<PixelRect>, bool) {
        if viewport[0] == 0 || viewport[1] == 0 {
            return (Vec::new(), false);
        }
        let full = PixelRect::full(viewport);
        if buffer_age == 0 || (buffer_age as usize) > self.history.len() + 1 {
            return (vec![full], true);
        }

        let mut merged = Vec::new();
        for rect in current {
            let aligned = rect.align_16(viewport);
            if !aligned.is_empty() {
                merge_rect(&mut merged, aligned);
            }
        }
        let past_frames = (buffer_age - 1) as usize;
        for frame in self.history.iter().take(past_frames) {
            for rect in frame {
                let aligned = rect.align_16(viewport);
                if !aligned.is_empty() {
                    merge_rect(&mut merged, aligned);
                }
            }
        }

        let viewport_area = full.area();
        let covered_area: u64 = merged.iter().map(|r| r.area()).sum();
        if viewport_area > 0 && covered_area.saturating_mul(10) > viewport_area.saturating_mul(7) {
            return (vec![full], true);
        }

        (merged, false)
    }
}

fn rects_touch_or_overlap(a: PixelRect, b: PixelRect) -> bool {
    a.min_x() <= b.max_x()
        && b.min_x() <= a.max_x()
        && a.min_y() <= b.max_y()
        && b.min_y() <= a.max_y()
}

fn merge_rect(rects: &mut Vec<PixelRect>, mut rect: PixelRect) {
    while let Some(index) = rects.iter().position(|existing| {
        !existing.intersect(rect).is_empty()
            || (rects_touch_or_overlap(*existing, rect)
                && existing.union(rect).area() <= existing.area() + rect.area())
    }) {
        rect = rect.union(rects.swap_remove(index));
    }
    rects.push(rect);
}
