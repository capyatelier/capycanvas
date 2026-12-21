use std::collections::VecDeque;

use crate::display::ShapeKind;
use crate::geometry::{PixelRect, Radii, Rect};
use crate::property::{ClipId, ClipTree, TransformTree};

pub(crate) const MAX_DAMAGE_HISTORY: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct DamageTracker {
    history: VecDeque<Vec<PixelRect>>,
    prev_clips: Vec<Option<(Rect, Radii, ShapeKind)>>,
    has_clip_snapshot: bool,
}

impl DamageTracker {
    pub fn new() -> Self {
        Self { history: VecDeque::with_capacity(MAX_DAMAGE_HISTORY), prev_clips: Vec::new(), has_clip_snapshot: false }
    }

    pub fn clear(&mut self) {
        self.history.clear();
        self.prev_clips.clear();
        self.has_clip_snapshot = false;
    }

    pub fn history_len(&self) -> usize { self.history.len() }

    pub fn sync_clips(&mut self, clips: &ClipTree, transforms: &TransformTree) {
        self.prev_clips.clear();
        self.prev_clips.extend(clips.ids().map(|cid| clips.resolved_shaped(cid, transforms)));
        self.has_clip_snapshot = true;
    }

    pub fn clips_changed(&self, clips: &ClipTree, transforms: &TransformTree) -> bool {
        if !self.has_clip_snapshot {
            return false;
        }
        let curr_len = clips.len();
        for idx in 0..self.prev_clips.len().max(curr_len) {
            let prev = self.prev_clips.get(idx).copied().flatten();
            let curr = (idx < curr_len)
                .then(|| clips.resolved_shaped(ClipId::from_index(idx), transforms))
                .flatten();
            if prev != curr {
                return true;
            }
        }
        false
    }

    pub fn diff_clips(
        &mut self,
        clips: &ClipTree,
        transforms: &TransformTree,
        scale: f32,
        viewport: [u32; 2],
        out: &mut Vec<PixelRect>,
    ) -> bool {
        if !self.has_clip_snapshot {
            self.sync_clips(clips, transforms);
            return false;
        }
        let curr_len = clips.len();
        let mut changed = false;
        for idx in 0..self.prev_clips.len().max(curr_len) {
            let prev = self.prev_clips.get(idx).copied().flatten();
            let curr = (idx < curr_len).then(|| clips.resolved_shaped(ClipId::from_index(idx), transforms)).flatten();
            if prev != curr {
                changed = true;
                let dirty = match (prev, curr) {
                    (Some((a, _, _)), Some((b, _, _))) => a.union(b),
                    (Some((a, _, _)), None) | (None, Some((a, _, _))) => a,
                    (None, None) => Rect::ZERO,
                };
                let px = dirty.expand(2.0).to_pixel_rect(scale, viewport).align_16(viewport);
                if !px.is_empty() {
                    out.push(px);
                }
            }
        }
        self.sync_clips(clips, transforms);
        changed
    }

    pub fn push_frame(&mut self, rects: &[PixelRect], buffer_age: u32, viewport: [u32; 2]) {
        let (mut normalized, full) = (Vec::new(), [PixelRect::full(viewport)]);
        merge_aligned(&mut normalized, if buffer_age == 0 { &full } else { rects }, viewport);
        if self.history.len() == MAX_DAMAGE_HISTORY {
            self.history.pop_back();
        }
        self.history.push_front(normalized);
    }

    pub fn redraw_damage(&self, current: &[PixelRect], buffer_age: u32, viewport: [u32; 2]) -> (Vec<PixelRect>, bool) {
        if viewport[0] == 0 || viewport[1] == 0 {
            return (Vec::new(), false);
        }
        let full = PixelRect::full(viewport);
        if buffer_age == 0 || (buffer_age as usize) > self.history.len() + 1 {
            return (vec![full], true);
        }
        let mut merged = Vec::new();
        merge_aligned(&mut merged, current, viewport);
        for frame in self.history.iter().take((buffer_age - 1) as usize) {
            merge_aligned(&mut merged, frame, viewport);
        }
        let viewport_area = full.area();
        let covered_area: u64 = merged.iter().map(|r| r.area()).sum();
        if viewport_area > 0 && covered_area.saturating_mul(10) > viewport_area.saturating_mul(7) {
            return (vec![full], true);
        }
        (merged, false)
    }
}

fn merge_aligned(dst: &mut Vec<PixelRect>, rects: &[PixelRect], viewport: [u32; 2]) {
    for rect in rects {
        let aligned = rect.align_16(viewport);
        if !aligned.is_empty() {
            merge_rect(dst, aligned);
        }
    }
}

fn rects_touch_or_overlap(a: PixelRect, b: PixelRect) -> bool {
    a.min_x() <= b.max_x() && b.min_x() <= a.max_x() && a.min_y() <= b.max_y() && b.min_y() <= a.max_y()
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
