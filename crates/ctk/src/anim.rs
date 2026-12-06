use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnimProp {
    Translation,
    Scale,
    Opacity,
}

impl AnimProp {
    pub const fn settle_tolerance(self) -> (f32, f32) {
        match self {
            Self::Translation => (0.25, 2.0),
            Self::Scale | Self::Opacity => (0.001, 0.01),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    CubicBezier { x1: f32, y1: f32, x2: f32, y2: f32 },
    Spring { stiffness: f32, damping: f32, mass: f32 },
    Smoothstep,
}

impl Curve {
    pub const EASE_OUT_CUBIC: Self = Self::CubicBezier { x1: 1.0 / 3.0, y1: 1.0, x2: 2.0 / 3.0, y2: 1.0 };
    pub const EASE_OUT_QUAD: Self = Self::CubicBezier { x1: 0.25, y1: 0.46, x2: 0.45, y2: 0.94 };
    pub const FAST_OUT_SLOW_IN: Self = Self::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.2, y2: 1.0 };

    pub const fn critical_spring(omega: f32) -> Self {
        Self::Spring { stiffness: omega * omega, damping: 2.0 * omega, mass: 1.0 }
    }

    pub fn spring_state(self, displacement: f32, velocity: f32, seconds: f32) -> Option<(f32, f32)> {
        let Self::Spring { stiffness, damping, mass } = self else { return None };
        let (d, v, t) = (displacement, velocity, seconds.max(0.0));
        let w = (stiffness / mass.max(1e-3)).max(1e-6).sqrt();
        let z = damping / (2.0 * (stiffness * mass).max(1e-6).sqrt());
        Some(if (z - 1.0).abs() < 1e-3 {
            let (b, e) = (v + w * d, (-w * t).exp());
            ((d + b * t) * e, (v - w * b * t) * e)
        } else if z < 1.0 {
            let wd = w * (1.0 - z * z).sqrt();
            let (b, e, (sin, cos)) = ((v + z * w * d) / wd, (-z * w * t).exp(), (wd * t).sin_cos());
            ((d * cos + b * sin) * e, ((b * wd - z * w * d) * cos - (d * wd + z * w * b) * sin) * e)
        } else {
            let r = w * (z * z - 1.0).sqrt();
            let (r1, r2) = (-z * w + r, -z * w - r);
            let c1 = (v - r2 * d) / (r1 - r2);
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            (c1 * e1 + (d - c1) * e2, c1 * r1 * e1 + (d - c1) * r2 * e2)
        })
    }

    pub fn sample(self, progress: f32) -> f32 {
        let x = progress.clamp(0.0, 1.0);
        if x <= 0.0 || x >= 1.0 { return x; }
        match self {
            Self::Smoothstep => x * x * (3.0 - 2.0 * x),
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

    pub const fn spring(prop: AnimProp, curve: Curve) -> Self { Self::new(prop, curve, Duration::ZERO) }

    pub const fn effective(self, reduced_motion: bool) -> Self {
        if reduced_motion {
            Self { duration: Duration::ZERO, delay: Duration::ZERO, ..self }
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_and_curves_match_ease_out_smoothstep_and_spring() {
        let tr = Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_millis(200));
        assert_eq!(tr.prop, AnimProp::Opacity);
        assert_eq!(tr.effective(true).duration, Duration::ZERO);
        assert_eq!((Curve::EASE_OUT_CUBIC.sample(0.0), Curve::EASE_OUT_CUBIC.sample(1.0)), (0.0, 1.0));
        let expected_mid = 1.0 - 0.5_f32.powi(3);
        assert!((Curve::EASE_OUT_CUBIC.sample(0.5) - expected_mid).abs() < 1e-5);
        assert!((Curve::Smoothstep.sample(0.5) - 0.5).abs() < 1e-6);
        assert!((Curve::Smoothstep.sample(0.25) - 0.15625).abs() < 1e-6);
        let spring = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
        assert!(spring.sample(0.5) > 0.5);
        assert_eq!(AnimProp::Translation.settle_tolerance(), (0.25, 2.0));
        assert_eq!(AnimProp::Scale.settle_tolerance(), (0.001, 0.01));
        assert_eq!(AnimProp::Opacity.settle_tolerance(), (0.001, 0.01));
    }
}
