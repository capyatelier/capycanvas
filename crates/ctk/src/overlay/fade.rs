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

    pub(crate) fn enter(motion: PopupMotion, switching: bool, reduced: bool, start_ns: u64) -> Option<Self> {
        Self::new(if switching { motion.switch } else { motion.open }, motion.curve, reduced, start_ns)
            .map(|fade| Self { scale: if switching { 1.0 } else { motion.scale }, ..fade })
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

    pub(crate) fn apply(&self, scene: &mut SceneTransaction, anchor: Rect, bounds: Rect) {
        let (opacity, scale, travel) = self.sample();
        let pivot = [
            (anchor.x + anchor.width * 0.5 - bounds.x).clamp(0.0, bounds.width),
            (anchor.y + anchor.height * 0.5 - bounds.y).clamp(0.0, bounds.height),
        ];
        let toward_anchor = if pivot[1] * 2.0 < bounds.height { -travel } else { travel };
        if self.exit { scene.hit_regions = HitTestRegions::default(); }
        scene.effects.set_opacity(EffectId::ROOT, opacity);
        scene.effects.resolve();
        scene.transforms.set_node(TransformId::ROOT, None, [pivot[0] * (1.0 - scale), pivot[1] * (1.0 - scale) + toward_anchor], [scale, scale]);
        scene.transforms.resolve();
    }
}
