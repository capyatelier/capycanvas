use crate::color::{RgbSpace, rgb};

const KM_LO: f64 = 0.035;
const KM_HI: f64 = 0.985;
const KM_SPAN: f64 = KM_HI - KM_LO;

pub const CURVE_R: [f64; 8] = [0.0220, 0.0220, 0.0010, 0.0010, 0.0010, 0.6000, 0.9962, 0.9925];
pub const CURVE_G: [f64; 8] = [0.0010, 0.0010, 0.8760, 0.9056, 0.9668, 0.4322, 0.0010, 0.0010];
pub const CURVE_B: [f64; 8] = [0.9867, 0.9552, 0.2294, 0.0827, 0.0010, 0.0010, 0.0010, 0.0010];
pub const CURVE_C: [f64; 8] = [0.9847, 0.9762, 0.9969, 0.9986, 0.9982, 0.4027, 0.0010, 0.0010];
pub const CURVE_M: [f64; 8] = [0.9866, 0.9475, 0.4282, 0.0010, 0.0010, 0.6294, 0.9891, 0.9898];
pub const CURVE_Y: [f64; 8] = [0.0010, 0.0010, 0.9632, 0.8288, 0.9991, 0.9996, 0.9993, 0.9972];

pub const WEIGHT_R: [f64; 8] = [0.033725, 0.035384, -0.193103, -0.292761, 0.132629, 0.706605, 0.487352, 0.090170];
pub const WEIGHT_G: [f64; 8] = [-0.027641, -0.053180, 0.163742, 0.484350, 0.397987, 0.077001, -0.033558, -0.008700];
pub const WEIGHT_B: [f64; 8] = [0.230890, 0.782268, 0.126087, -0.047127, -0.059451, -0.026280, -0.005696, -0.000691];

pub fn scatter_weight(srgb_linear: [f64; 3]) -> f64 {
    let y = (0.2126 * srgb_linear[0] + 0.7152 * srgb_linear[1] + 0.0722 * srgb_linear[2]).clamp(0.0, 1.0);
    0.22 + 0.78 * y.sqrt()
}

pub fn srgb_to_ks(srgb_linear: [f64; 3]) -> ([f64; 8], f64) {
    let [r, g, b] = srgb_linear.map(|c| c.clamp(0.0, 1.0));
    let w = r.min(g).min(b);
    let (r0, g0, b0) = (r - w, g - w, b - w);
    let (cy, mg, yl) = (g0.min(b0), r0.min(b0), r0.min(g0));
    let (r1, g1, b1) = (r0 - mg - yl, g0 - cy - yl, b0 - cy - mg);
    let ks = std::array::from_fn(|i| {
        let refl = (w
            + cy * CURVE_C[i]
            + mg * CURVE_M[i]
            + yl * CURVE_Y[i]
            + r1 * CURVE_R[i]
            + g1 * CURVE_G[i]
            + b1 * CURVE_B[i])
            .clamp(0.0, 1.0);
        let rk = KM_LO + KM_SPAN * refl;
        let inv = 1.0 - rk;
        (inv * inv) / (2.0 * rk)
    });
    (ks, scatter_weight([r, g, b]))
}

pub fn ks_to_srgb(ks: [f64; 8]) -> [f64; 3] {
    let refl: [f64; 8] = std::array::from_fn(|i| {
        let k = ks[i].max(0.0);
        let rk = 1.0 + k - (k * k + 2.0 * k).sqrt();
        ((rk - KM_LO) / KM_SPAN).clamp(0.0, 1.0)
    });
    let dot = |w: [f64; 8]| {
        (0..8).fold(0.0, |acc, i| acc + w[i] * refl[i]).clamp(0.0, 1.0)
    };
    [dot(WEIGHT_R), dot(WEIGHT_G), dot(WEIGHT_B)]
}

pub fn mix_srgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    if t <= 0.0 || a == b {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (ks_a, sa) = srgb_to_ks(a);
    let (ks_b, sb) = srgb_to_ks(b);
    let wa = sa * (1.0 - t);
    let wb = sb * t;
    let denom = (wa + wb).max(1e-12);
    let ks = std::array::from_fn(|i| (ks_a[i] * wa + ks_b[i] * wb) / denom);
    ks_to_srgb(ks)
}

pub fn mix_linear(space: RgbSpace, a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    if t <= 0.0 || a == b {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    if space == RgbSpace::Srgb {
        return mix_srgb(a, b, t);
    }
    let to_srgb = space.linear_transform(RgbSpace::Srgb);
    let from_srgb = RgbSpace::Srgb.linear_transform(space);
    let mixed = mix_srgb(rgb::apply(to_srgb, a), rgb::apply(to_srgb, b), t);
    rgb::apply(from_srgb, mixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blue_and_yellow_mix_to_green_and_endpoints_preserve_color() {
        let green = mix_srgb([0.0, 0.0, 1.0], [1.0, 1.0, 0.0], 0.5);
        assert!(green[1] > green[0] + 0.15 && green[1] > green[2] + 0.10, "expected green, got {green:?}");
        let brown = mix_srgb([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.5);
        assert!(brown[0] > brown[1] && brown[1] > brown[2], "expected warm brown, got {brown:?}");
        let pink = mix_srgb([1.0, 0.0, 0.0], [1.0, 1.0, 1.0], 0.5);
        assert!(pink[0] > 0.9 && pink[2] > 0.05 && (pink[1] - pink[2]).abs() < 0.05, "expected rose pink, got {pink:?}");
        for c in [[0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0], [0.25, 0.25, 0.25]] {
            let (ks, _) = srgb_to_ks(c);
            let rt = ks_to_srgb(ks);
            for i in 0..3 {
                assert!((rt[i] - c[i]).abs() < 0.02, "round-trip mismatch for {c:?}: {rt:?}");
            }
        }
        assert_eq!(mix_srgb([0.2, 0.4, 0.8], [0.9, 0.1, 0.2], 0.0), [0.2, 0.4, 0.8]);
        assert_eq!(mix_srgb([0.2, 0.4, 0.8], [0.9, 0.1, 0.2], 1.0), [0.9, 0.1, 0.2]);
    }

    #[test]
    fn stamp_wet_mix_routing_and_lenient_mix_space() {
        let mut stamp = crate::default_brush(crate::DefaultBrushPreset::Paintbrush);
        assert!(stamp.is_stamp() && !stamp.mixes_stamp_paint());
        stamp.wet_mix.dilution = 0.4;
        stamp.wet_mix.pull = 0.5;
        assert_eq!(stamp.execution_class(), crate::BrushExecution::Dry);
        assert!(stamp.is_stamp() && stamp.mixes_stamp_paint());

        let mut dry_media = crate::default_brush(crate::DefaultBrushPreset::Pencil);
        assert!(dry_media.contact.is_some());
        dry_media.wet_mix.dilution = 0.4;
        assert_eq!(dry_media.execution_class(), crate::BrushExecution::Wet);
        assert!(!dry_media.is_stamp());

        for preset in crate::DefaultBrushPreset::ALL {
            let b = crate::default_brush(preset);
            assert_eq!(b.execution_class(), b.execution, "built-in preset {preset:?} changed engine");
        }

        let raw = r#"{"amount_of_paint":0.8,"density":1.0,"charge":0.5,"charge_depletion":0.2,"dilution":0.3,"attack":0.9,"pull":0.4,"blur":0.1,"wetness_jitter":0.0,"wetness":0.0,"mix_space":"FutureModel","average":0.0,"refill":0.0,"stretch":0.0}"#;
        let restored: crate::BrushWetMix = serde_json::from_str(raw).unwrap();
        assert_eq!(restored.mix_space, crate::ColorMixSpace::LinearRgb);
        assert_eq!(restored.dilution, 0.3);
        assert_eq!(restored.charge, 0.5);
    }
}
