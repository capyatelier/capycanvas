use std::cell::Cell;

use ctk::ScrollView;
use ctk::widget::{RevealAlign, reveal_delta};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetMotion { Still, Settling, Held }

pub struct ListReveal<T> {
    request: Cell<Option<(T, RevealAlign)>>,
    placed: Cell<Option<(f32, f32)>>,
    committed: Cell<Option<f32>>,
}
impl<T> Default for ListReveal<T> {
    fn default() -> Self { Self { request: Default::default(), placed: Default::default(), committed: Default::default() } }
}
impl<T> ListReveal<T> {
    pub fn request(&self, target: T, align: RevealAlign) {
        self.request.set(Some((target, align)));
        self.committed.set(None);
    }
    pub fn clear(&self) {
        self.request.set(None);
        self.placed.set(None);
        self.committed.set(None);
    }
    pub fn place(&self, offset: f32, viewport: f32, content: f32, locate: impl FnOnce(&T) -> Option<(f32, f32)>) -> Option<f32> {
        if viewport <= 0.0 { return None; }
        if self.committed.get().is_some_and(|at| (at - offset).abs() > 0.5) { self.clear(); }
        let request = self.request.take();
        let ((start, size), align) = request.as_ref().and_then(|(target, align)| Some((locate(target)?, *align)))?;
        self.request.set(request);
        let max = (content - viewport).max(0.0);
        let clamped = offset.clamp(0.0, max);
        let next = (clamped + reveal_delta(start, size, clamped, viewport, align)).clamp(0.0, max);
        self.placed.set(Some((next, max)));
        Some(next)
    }
    pub fn scroll(&self, offset: f32, viewport: f32, content: f32, locate: impl FnOnce(&T) -> Option<(f32, f32)>) -> f32 {
        if viewport <= 0.0 { return offset; }
        self.place(offset, viewport, content, locate).unwrap_or_else(|| offset.clamp(0.0, (content - viewport).max(0.0)))
    }
    pub fn commit(&self, scroll: &mut ScrollView, motion: SheetMotion) {
        let placed = self.placed.take().filter(|_| motion != SheetMotion::Held || self.committed.get().is_none());
        if let Some((offset, max)) = placed {
            scroll.sync_offset(offset, Some(max));
            self.committed.set(Some(scroll.offset_y()));
        }
        if motion != SheetMotion::Settling && self.committed.get().is_some() { self.clear(); }
    }
}
