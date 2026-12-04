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
    pub const SPRING: Self = Self::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };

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
        assert!(Curve::SPRING.sample(0.5) > 0.5);
    }
}
