use ctk_scene::{EffectId, Rect, SceneTransaction, TransformId};

use crate::anim::Curve;
use crate::style::PopupMotion;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PopupEntrance { start_ns: u64, now_ns: Option<u64>, duration_ns: u64, curve: Curve, scale: f32 }

impl PopupEntrance {
    pub(crate) fn begin(motion: PopupMotion, switching: bool, reduced: bool, start_ns: u64) -> Option<Self> {
        let duration_ns = if switching { motion.switch } else { motion.open }.as_nanos() as u64;
        (!reduced && duration_ns > 0).then_some(Self {
            start_ns, now_ns: None, duration_ns, curve: motion.curve, scale: if switching { 1.0 } else { motion.scale },
        })
    }

    pub(crate) fn step(&mut self, now_ns: u64) -> bool {
        self.start_ns = self.start_ns.min(now_ns);
        self.now_ns = Some(now_ns);
        now_ns - self.start_ns < self.duration_ns
    }

    pub(crate) fn sample(&self) -> (f32, f32) {
        let progress = self.now_ns.map_or(1.0, |now| (now - self.start_ns) as f32 / self.duration_ns as f32);
        let eased = self.curve.sample(progress);
        (eased, self.scale + (1.0 - self.scale) * eased)
    }

    pub(crate) fn apply(&self, scene: &mut SceneTransaction, anchor: Rect, bounds: Rect) {
        let (opacity, scale) = self.sample();
        let pivot = [
            (anchor.x + anchor.width * 0.5 - bounds.x).clamp(0.0, bounds.width),
            (anchor.y + anchor.height * 0.5 - bounds.y).clamp(0.0, bounds.height),
        ];
        scene.effects.set_opacity(EffectId::ROOT, opacity);
        scene.effects.resolve();
        scene.transforms.set_node(TransformId::ROOT, None, pivot.map(|p| p * (1.0 - scale)), [scale, scale]);
        scene.transforms.resolve();
    }
}
