use crate::hit::{OwnedHits, RoutedHit, ScrollHitOffset};

pub fn drop_target_at<T, O, D>(
    hits: &OwnedHits<T, O>, scrolls: &[ScrollHitOffset], pos: [f32; 2], declare: impl FnMut(&RoutedHit<T, O>) -> Option<D>,
) -> Option<D> {
    let mut declare = declare;
    hits.hit_path(pos, scrolls).find_map(|(hit, _)| declare(hit))
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropHover<H>(Option<H>);

impl<H> Default for DropHover<H> {
    fn default() -> Self { Self(None) }
}

impl<H: PartialEq> DropHover<H> {
    pub fn hover(&mut self, next: Option<H>) -> bool {
        let changed = self.0 != next;
        self.0 = next;
        changed
    }

    pub fn current(&self) -> Option<&H> { self.0.as_ref() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::Rect;

    #[test]
    fn only_the_topmost_hit_and_its_ancestors_can_take_a_drop() {
        let mut hits = OwnedHits::<u8, u8>::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0., 0., 100., 100.), true, None, 0, 2);
        hits.push(Rect::new(0., 50., 100., 50.), true, None, 0, 1);
        let rows = |hit: &RoutedHit<u8, u8>| (hit.target == 2).then_some("row");
        assert_eq!(drop_target_at(&hits, &[], [10., 30.], rows), Some("row"));
        assert_eq!(drop_target_at(&hits, &[], [10., 70.], rows), None, "a covering surface hides the row beneath");
        let mut hover = DropHover::default();
        assert!(hover.hover(Some("row")) && !hover.hover(Some("row")) && hover.hover(None));
        assert_eq!(hover.current(), None);
    }
}
