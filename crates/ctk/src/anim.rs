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

enum SpringSolution {
    Critical { w: f32, d: f32, b: f32 },
    Underdamped { zw: f32, wd: f32, d: f32, b: f32 },
    Overdamped { r1: f32, r2: f32, c1: f32, c2: f32 },
}

impl Curve {
    pub const EASE_OUT_CUBIC: Self = Self::CubicBezier { x1: 1.0 / 3.0, y1: 1.0, x2: 2.0 / 3.0, y2: 1.0 };
    pub const EASE_OUT_QUAD: Self = Self::CubicBezier { x1: 0.25, y1: 0.46, x2: 0.45, y2: 0.94 };
    pub const FAST_OUT_SLOW_IN: Self = Self::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.2, y2: 1.0 };
    pub const CSS_EASE_OUT: Self = Self::CubicBezier { x1: 0.0, y1: 0.0, x2: 0.58, y2: 1.0 };
    pub const CSS_EASE_IN_OUT: Self = Self::CubicBezier { x1: 0.42, y1: 0.0, x2: 0.58, y2: 1.0 };

    pub const fn critical_spring(omega: f32) -> Self {
        Self::Spring { stiffness: omega * omega, damping: 2.0 * omega, mass: 1.0 }
    }

    pub const fn is_spring(self) -> bool { matches!(self, Self::Spring { .. }) }

    pub fn spring_settle_seconds(self) -> Option<f32> { self.spring_settle_from(1.0, 0.0, SPRING_EPSILON) }

    pub fn spring_first_arrival(self) -> Option<f32> {
        let Self::Spring { stiffness, damping, mass } = self else { return None };
        let (beta, omega0) = (damping / (2.0 * mass.max(1e-3)), (stiffness / mass.max(1e-3)).sqrt());
        (beta < omega0).then(|| {
            let omega1 = (omega0 * omega0 - beta * beta).sqrt();
            (std::f32::consts::PI - (omega1 / beta.max(1e-6)).atan()) / omega1
        })
    }

    pub fn spring_settle_from(self, displacement: f32, velocity: f32, epsilon: f32) -> Option<f32> {
        let Self::Spring { stiffness, damping, mass } = self else { return None };
        let (k, m, d, v) = (stiffness.max(1e-3), mass.max(1e-3), displacement, velocity);
        let w = (k / m).sqrt();
        let z = damping.max(0.0) / (2.0 * (k * m).sqrt());
        let envelope = |t: f32| if (z - 1.0).abs() < 1e-3 {
            (d.abs() + (v + w * d).abs() * t) * (-w * t).exp()
        } else if z < 1.0 {
            let wd = w * (1.0 - z * z).max(1e-6).sqrt();
            (d * d + ((v + z * w * d) / wd).powi(2)).sqrt() * (-z * w * t).exp()
        } else {
            let root = w * (z * z - 1.0).sqrt();
            let (r1, r2) = (-z * w + root, -z * w - root);
            let c1 = (v - r2 * d) / (r1 - r2);
            c1.abs() * (r1 * t).exp() + (d - c1).abs() * (r2 * t).exp()
        };
        let mut high = 1.0 / w;
        while envelope(high) > epsilon && high < 600.0 { high *= 2.0; }
        let peak = (0..=64).map(|i| high * i as f32 / 64.0).fold(0.0f32, |best, t| if envelope(t) > envelope(best) { t } else { best });
        if envelope(peak) <= epsilon { return Some(0.0); }
        let mut low = peak;
        for _ in 0..48 {
            let mid = (low + high) * 0.5;
            if envelope(mid) > epsilon { low = mid } else { high = mid }
        }
        Some(high)
    }

    fn spring_solution(self, displacement: f32, velocity: f32) -> Option<SpringSolution> {
        let Self::Spring { stiffness, damping, mass } = self else { return None };
        let (d, v) = (displacement, velocity);
        let w = (stiffness / mass.max(1e-3)).max(1e-6).sqrt();
        let z = damping / (2.0 * (stiffness * mass).max(1e-6).sqrt());
        Some(if (z - 1.0).abs() < 1e-3 {
            SpringSolution::Critical { w, d, b: v + w * d }
        } else if z < 1.0 {
            let wd = w * (1.0 - z * z).sqrt();
            SpringSolution::Underdamped { zw: z * w, wd, d, b: (v + z * w * d) / wd }
        } else {
            let r = w * (z * z - 1.0).sqrt();
            let (r1, r2) = (-z * w + r, -z * w - r);
            let c1 = (v - r2 * d) / (r1 - r2);
            SpringSolution::Overdamped { r1, r2, c1, c2: d - c1 }
        })
    }

    pub fn spring_state(self, displacement: f32, velocity: f32, seconds: f32) -> Option<(f32, f32)> {
        let t = seconds.max(0.0);
        Some(match self.spring_solution(displacement, velocity)? {
            SpringSolution::Critical { w, d, b } => {
                let e = (-w * t).exp();
                ((d + b * t) * e, (velocity - w * b * t) * e)
            }
            SpringSolution::Underdamped { zw, wd, d, b } => {
                let (e, (sin, cos)) = ((-zw * t).exp(), (wd * t).sin_cos());
                ((d * cos + b * sin) * e, ((b * wd - zw * d) * cos - (d * wd + zw * b) * sin) * e)
            }
            SpringSolution::Overdamped { r1, r2, c1, c2 } => {
                let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
                (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
            }
        })
    }

    pub fn spring_first_zero(self, displacement: f32, velocity: f32) -> Option<f32> {
        let solution = self.spring_solution(displacement, velocity)?;
        if displacement == 0.0 { return Some(0.0); }
        match solution {
            SpringSolution::Critical { d, b, .. } => if (d > 0.0 && b < 0.0) || (d < 0.0 && b > 0.0) { Some(-d / b) } else { None },
            SpringSolution::Underdamped { wd, d, b, .. } => {
                let angle = if b == 0.0 {
                    std::f32::consts::FRAC_PI_2
                } else {
                    let raw = (-d / b).atan();
                    if raw > 0.0 { raw } else { raw + std::f32::consts::PI }
                };
                Some(angle / wd)
            }
            SpringSolution::Overdamped { r1, r2, c1, c2 } => {
                let ratio = if c1 == 0.0 { 0.0 } else { -c2 / c1 };
                (ratio > 1.0).then(|| ratio.ln() / (r1 - r2))
            }
        }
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
    pub reduced: bool,
}

impl Transition {
    pub const fn new(prop: AnimProp, curve: Curve, duration: Duration) -> Self {
        Self { prop, curve, duration, delay: Duration::ZERO, reduced: false }
    }

    pub const fn for_reduced_motion(self) -> Self { Self { reduced: true, ..self } }

    pub const fn spring(prop: AnimProp, curve: Curve) -> Self { Self::new(prop, curve, Duration::ZERO) }

    pub const fn effective(self, reduced_motion: bool) -> Self {
        if reduced_motion && !self.reduced {
            Self { curve: Curve::Smoothstep, duration: Duration::ZERO, delay: Duration::ZERO, ..self }
        } else {
            self
        }
    }

    pub const fn is_instant(self) -> bool { self.duration.is_zero() && !self.curve.is_spring() }

    pub fn progress(self, elapsed_ns: u64) -> Option<f32> {
        let delay = self.delay.as_nanos() as u64;
        if self.is_instant() { return None; }
        if elapsed_ns < delay { return Some(0.0); }
        let elapsed = elapsed_ns - delay;
        if let Some(settle) = self.curve.spring_settle_seconds() {
            let seconds = elapsed as f32 * 1e-9;
            return (seconds < settle).then(|| 1.0 - self.curve.spring_state(1.0, 0.0, seconds).map_or(0.0, |(displacement, _)| displacement));
        }
        let duration = self.duration.as_nanos() as u64;
        (elapsed < duration).then(|| self.curve.sample(elapsed as f32 / duration as f32))
    }
}

pub const SPRING_EPSILON: f32 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringParams { pub damping_ratio: f32, pub mass: f32, pub stiffness: f32 }

impl SpringParams {
    pub const fn new(damping_ratio: f32, mass: f32, stiffness: f32) -> Self { Self { damping_ratio, mass, stiffness } }

    pub fn curve(self) -> Curve {
        Curve::Spring { stiffness: self.stiffness, damping: self.damping_ratio * 2.0 * (self.stiffness * self.mass).sqrt(), mass: self.mass }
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
