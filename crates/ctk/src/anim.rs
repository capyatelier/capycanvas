use std::time::Duration;

/// Visual property animated on the compositor thread without rebuilding UI subtrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnimProp {
    Translation,
    Scale,
    Opacity,
}

/// Timing curve or spring physics driving a [`Transition`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    CubicBezier { x1: f32, y1: f32, x2: f32, y2: f32 },
    Spring { stiffness: f32, damping: f32, mass: f32 },
}

impl Curve {
    pub const EASE_OUT_CUBIC: Self = Self::CubicBezier { x1: 1.0 / 3.0, y1: 1.0, x2: 2.0 / 3.0, y2: 1.0 };

    pub fn sample(self, progress: f32) -> f32 {
        let x = progress.clamp(0.0, 1.0);
        if x <= 0.0 || x >= 1.0 { return x; }
        match self {
            Self::CubicBezier { x1, y1, x2, y2 } => {
                let cubic = |a: f32, b: f32, t: f32| {
                    let i = 1.0 - t;
                    1.0 - i * i * i - 3.0 * i * i * t * (1.0 - a) - 3.0 * i * t * t * (1.0 - b)
                };
                let mut t = x;
                for _ in 0..6 {
                    let err = cubic(x1, x2, t) - x;
                    let i = 1.0 - t;
                    let d = 3.0 * i * i * x1 + 6.0 * i * t * (x2 - x1) + 3.0 * t * t * (1.0 - x2);
                    if err.abs() < 1e-6 || d.abs() < 1e-6 { break; }
                    t = (t - err / d).clamp(0.0, 1.0);
                }
                cubic(y1, y2, t)
            }
            Self::Spring { stiffness, damping, mass } => {
                let (m, k, c) = (mass.max(1e-3), stiffness.max(1e-3), damping.max(0.0));
                let w0 = (k / m).sqrt();
                let z = c / (2.0 * (k * m).sqrt());
                let t = x * (6.0 / w0.max(1.0));
                let disp = if z < 1.0 {
                    let wd = w0 * (1.0 - z * z).sqrt();
                    (-z * w0 * t).exp() * ((wd * t).cos() + (z * w0 / wd) * (wd * t).sin())
                } else {
                    (-w0 * t).exp() * (1.0 + w0 * t)
                };
                1.0 - disp
            }
        }
    }
}

/// Declarative per-property transition pairing an [`AnimProp`] with curve and timing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub prop: AnimProp,
    pub curve: Curve,
    pub duration: Duration,
    pub delay: Duration,
}

impl Transition {
    pub const fn new(prop: AnimProp, curve: Curve, duration: Duration) -> Self {
        Self { prop, curve, duration, delay: Duration::ZERO }
    }
}

#[derive(Clone, Debug)]
pub struct EntranceTweens<K> {
    active: Vec<(K, u64)>,
    values: Vec<(K, f32)>,
    duration_ns: u64,
    curve: Curve,
}

impl<K: Copy + Eq> EntranceTweens<K> {
    pub const fn new(duration_ns: u64, curve: Curve) -> Self {
        Self { active: Vec::new(), values: Vec::new(), duration_ns, curve }
    }

    pub fn has_active(&self) -> bool { !self.active.is_empty() }

    pub fn progress(&self, key: K) -> f32 {
        self.values.iter().find_map(|&(k, p)| (k == key).then_some(p)).unwrap_or(1.0)
    }

    pub fn sync_active<I>(&mut self, keys: I, now_ns: u64, mut on_start: impl FnMut(K))
    where I: IntoIterator<Item = K>, I::IntoIter: Clone {
        let iter = keys.into_iter();
        if iter.clone().next().is_none() {
            self.active.clear();
            self.values.clear();
            return;
        }
        self.active.retain(|&(k, _)| iter.clone().any(|active| active == k));
        self.values.retain(|&(k, _)| iter.clone().any(|active| active == k));
        for key in iter {
            if !self.active.iter().any(|&(k, _)| k == key) {
                self.active.push((key, now_ns));
                on_start(key);
            }
        }
    }

    pub fn step(&mut self, now_ns: u64, mut on_finish: impl FnMut(K)) {
        self.values.clear();
        let mut idx = 0;
        while idx < self.active.len() {
            let (key, start_ns) = self.active[idx];
            let elapsed = now_ns.saturating_sub(start_ns);
            if elapsed >= self.duration_ns {
                self.active.remove(idx);
                on_finish(key);
            } else {
                self.values.push((key, self.curve.sample(elapsed as f32 / self.duration_ns as f32)));
                idx += 1;
            }
        }
    }

    pub fn sync_glass<G: Copy + Eq + std::hash::Hash, I>(&mut self, keys: I, now_ns: u64, glass: &mut crate::glass::GlassOwnership<G>, mut surface: impl FnMut(K) -> G)
    where I: IntoIterator<Item = K>, I::IntoIter: Clone {
        self.sync_active(keys, now_ns, |key| { glass.mark_moving(surface(key)); });
    }

    pub fn step_glass<G: Copy + Eq + std::hash::Hash>(&mut self, now_ns: u64, glass: &mut crate::glass::GlassOwnership<G>, mut surface: impl FnMut(K) -> G, mut next_rev: impl FnMut() -> u64) {
        self.step(now_ns, |key| { glass.mark_settled(surface(key), next_rev()); });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_and_curves_match_ease_out_cubic_and_spring() {
        let tr = Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_millis(200));
        assert_eq!(tr.prop, AnimProp::Opacity);
        assert_eq!((Curve::EASE_OUT_CUBIC.sample(0.0), Curve::EASE_OUT_CUBIC.sample(1.0)), (0.0, 1.0));
        let expected_mid = 1.0 - 0.5_f32.powi(3);
        assert!((Curve::EASE_OUT_CUBIC.sample(0.5) - expected_mid).abs() < 1e-5);
        let spring = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
        assert!(spring.sample(0.5) > 0.5);
    }

    #[test]
    fn entrance_tweens_track_start_progress_removal_and_settlement() {
        let mut tweens = EntranceTweens::new(200, Curve::EASE_OUT_CUBIC);
        let mut started = Vec::new();
        let mut finished = Vec::new();
        tweens.sync_active([1u32, 2u32], 1_000, |k| started.push(k));
        assert_eq!(started, vec![1, 2]);
        assert!(tweens.has_active());
        tweens.step(1_100, |k| finished.push(k));
        assert!((tweens.progress(1) - Curve::EASE_OUT_CUBIC.sample(0.5)).abs() < 1e-5);
        assert!(finished.is_empty());
        tweens.sync_active([1u32], 1_150, |k| started.push(k));
        assert_eq!(tweens.progress(2), 1.0);
        tweens.step(1_200, |k| finished.push(k));
        assert_eq!(finished, vec![1]);
        assert!(!tweens.has_active());
        assert_eq!(tweens.progress(1), 1.0);

        let mut glass = crate::glass::GlassOwnership::<u32>::new();
        tweens.sync_glass([7u32], 2_000, &mut glass, |k| k);
        assert_eq!(glass.state(7), crate::glass::GlassSurfaceState::Moving);
        tweens.step_glass(2_200, &mut glass, |k| k, || 3);
        assert_eq!(glass.state(7), crate::glass::GlassSurfaceState::Settling { handoff_chrome_rev: 3 });
    }
}
