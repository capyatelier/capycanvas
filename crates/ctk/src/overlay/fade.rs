use ctk_scene::{EffectId, HitTestRegions, Rect, SceneTransaction, TransformId};

use crate::anim::Curve;
use crate::style::PopupMotion;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PopupFade {
    start_ns: u64, now_ns: Option<u64>, duration_ns: u64, curve: Curve,
    scale: f32, offset: f32, from_opacity: f32, exit: bool,
}

impl PopupFade {
    fn new(duration: std::time::Duration, curve: Curve, reduced: bool, start_ns: u64) -> Option<Self> {
        let duration_ns = duration.as_nanos() as u64;
        (!reduced && duration_ns > 0).then_some(Self {
            start_ns, now_ns: None, duration_ns, curve, scale: 1.0, offset: 0.0, from_opacity: 1.0, exit: false,
        })
    }

    pub(crate) fn enter(motion: PopupMotion, reduced: bool, start_ns: u64) -> Option<Self> {
        Self::new(motion.open, motion.curve, reduced, start_ns).map(|fade| Self { scale: motion.scale, ..fade })
    }

    pub(crate) fn hint(motion: PopupMotion, reduced: bool, start_ns: u64) -> Option<Self> {
        Self::new(motion.hint, motion.curve, reduced, start_ns).map(|fade| Self { offset: motion.offset, ..fade })
    }

    pub(crate) fn exit(motion: PopupMotion, reduced: bool, from: Option<Self>) -> Option<Self> {
        let from_opacity = from.map_or(1.0, |fade| fade.sample().0);
        Self::new(motion.close, motion.curve, reduced, u64::MAX).map(|fade| Self { exit: true, from_opacity, ..fade })
    }

    pub(crate) fn step(&mut self, now_ns: u64) -> bool {
        self.start_ns = self.start_ns.min(now_ns);
        self.now_ns = Some(now_ns);
        now_ns - self.start_ns < self.duration_ns
    }

    pub(crate) fn sample(&self) -> (f32, f32, f32) {
        let settled = if self.exit { 0.0 } else { 1.0 };
        let progress = self.now_ns.map_or(settled, |now| (now - self.start_ns) as f32 / self.duration_ns as f32);
        let eased = self.curve.sample(progress);
        if self.exit { return (self.from_opacity * (1.0 - eased), 1.0, 0.0); }
        (eased, self.scale + (1.0 - self.scale) * eased, self.offset * (1.0 - eased))
    }

    pub(crate) fn revision(&self) -> (u32, u32, u32) {
        let (opacity, scale, travel) = self.sample();
        (opacity.to_bits(), scale.to_bits(), travel.to_bits())
    }

    fn frame_in(&self, anchor: Rect, bounds: Rect, local: bool) -> (f32, [f32; 2], [f32; 2]) {
        let (opacity, scale, travel) = self.sample();
        let origin = if local { [bounds.x, bounds.y] } else { [0.0, 0.0] };
        let pivot = [
            (anchor.x + anchor.width * 0.5).clamp(bounds.x, bounds.max_x()) - origin[0],
            (anchor.y + anchor.height * 0.5).clamp(bounds.y, bounds.max_y()) - origin[1],
        ];
        let toward_anchor = if (pivot[1] + origin[1] - bounds.y) * 2.0 < bounds.height { -travel } else { travel };
        let (translation, scale) = crate::SurfaceFrame { opacity, scale, offset: [0.0, toward_anchor] }.transform(pivot);
        (opacity, translation, scale)
    }

    pub(crate) fn window_frame(&self, anchor: Rect, bounds: Rect) -> (f32, [f32; 2], [f32; 2]) {
        self.frame_in(anchor, bounds, false)
    }

    pub(crate) fn apply(&self, scene: &mut SceneTransaction, anchor: Rect, bounds: Rect) {
        let (opacity, translation, scale) = self.frame_in(anchor, bounds, true);
        if self.exit { scene.hit_regions = HitTestRegions::default(); }
        scene.effects.set_opacity(EffectId::ROOT, opacity);
        scene.effects.resolve();
        scene.transforms.set_node(TransformId::ROOT, None, translation, scale);
        scene.transforms.resolve();
    }
}
