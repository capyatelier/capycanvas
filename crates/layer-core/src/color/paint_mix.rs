use crate::color::{RgbSpace, rgb};

const REFLECTANCE_FLOOR: f64 = 1e-4;
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];

pub const CURVE_W: [f64; 8] = [1.001161, 1.001045, 1.000407, 1.000036, 0.999784, 1.000083, 1.000405, 1.000541];
pub const CURVE_C: [f64; 8] = [0.970585, 0.976788, 0.993319, 0.995470, 0.988752, 0.713744, 0.056713, 0.014815];
pub const CURVE_M: [f64; 8] = [0.990674, 0.982289, 0.624932, 0.096094, 0.034679, 0.373322, 0.920238, 0.971767];
pub const CURVE_Y: [f64; 8] = [0.021052, 0.035493, 0.386967, 0.854629, 0.976603, 0.986678, 0.985552, 0.984729];
pub const CURVE_R: [f64; 8] = [0.031561, 0.024685, 0.006759, 0.004527, 0.011124, 0.285837, 0.943835, 0.985389];
pub const CURVE_G: [f64; 8] = [0.009556, 0.018140, 0.378310, 0.903673, 0.964902, 0.626352, 0.080593, 0.028647];
pub const CURVE_B: [f64; 8] = [0.979405, 0.965190, 0.614536, 0.144508, 0.023227, 0.013455, 0.014795, 0.015736];
pub const WEIGHT_R: [f64; 8] = [0.000055, 0.055317, -0.080073, -0.147701, -0.110956, 0.329446, 0.827689, 0.126223];
pub const WEIGHT_G: [f64; 8] = [-0.000047, -0.077595, 0.061106, 0.159347, 0.783848, 0.103115, -0.016931, -0.012843];
pub const WEIGHT_B: [f64; 8] = [0.000326, 0.946530, 0.138305, 0.029633, -0.079852, -0.019395, -0.014591, -0.000956];

struct Pigment {
    ks: [f64; 8],
    residual: [f64; 3],
    strength: f64,
}

fn reflectance(srgb_linear: [f64; 3]) -> [f64; 8] {
    let [r, g, b] = srgb_linear.map(|c| c.clamp(0.0, 1.0));
    let w = r.min(g).min(b);
    let (r0, g0, b0) = (r - w, g - w, b - w);
    let (cy, mg, yl) = (g0.min(b0), r0.min(b0), r0.min(g0));
    let (r1, g1, b1) = (r0 - mg - yl, g0 - cy - yl, b0 - cy - mg);
    std::array::from_fn(|i| {
        (w * CURVE_W[i] + cy * CURVE_C[i] + mg * CURVE_M[i] + yl * CURVE_Y[i] + r1 * CURVE_R[i] + g1 * CURVE_G[i] + b1 * CURVE_B[i])
            .clamp(REFLECTANCE_FLOOR, 1.0)
    })
}

fn project(refl: [f64; 8]) -> [f64; 3] {
    let dot = |w: [f64; 8]| (0..8).fold(0.0, |acc, i| acc + w[i] * refl[i]);
    [dot(WEIGHT_R), dot(WEIGHT_G), dot(WEIGHT_B)]
}

fn absorption(refl: f64) -> f64 {
    (1.0 - refl) * (1.0 - refl) / (2.0 * refl)
}

fn reflectance_of(ks: f64) -> f64 {
    let k = ks.max(0.0);
    1.0 / (1.0 + k + (k * k + 2.0 * k).sqrt())
}

fn pigment(srgb_linear: [f64; 3]) -> Pigment {
    let refl = reflectance(srgb_linear);
    let projected = project(refl);
    let luma = (0..3).fold(0.0, |acc, i| acc + LUMA[i] * srgb_linear[i].clamp(0.0, 1.0));
    Pigment {
        ks: refl.map(absorption),
        residual: std::array::from_fn(|i| srgb_linear[i] - projected[i]),
        strength: luma.max(REFLECTANCE_FLOOR),
    }
}

pub fn mix_srgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    if t <= 0.0 || a == b {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (pa, pb) = (pigment(a), pigment(b));
    let wa = pa.strength * (1.0 - t) * (1.0 - t);
    let wb = pb.strength * t * t;
    let total = wa + wb;
    let mixed = project(std::array::from_fn(|i| reflectance_of((pa.ks[i] * wa + pb.ks[i] * wb) / total)));
    std::array::from_fn(|i| mixed[i] + (pa.residual[i] * wa + pb.residual[i] * wb) / total)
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

    fn srgb8(c: [f64; 3]) -> [u8; 3] {
        c.map(|v| {
            let v = v.clamp(0.0, 1.0);
            let e = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (e * 255.0).round() as u8
        })
    }

    fn linear(code: [u8; 3]) -> [f64; 3] {
        code.map(|c| {
            let v = f64::from(c) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        })
    }

    #[test]
    fn paint_mixes_like_the_spectral_pigment_model() {
        for (a, b, t, expected) in [
            ([0x00, 0x21, 0x85], [0xfc, 0xd2, 0x00], 0.5, [0x3d, 0x93, 0x3e]),
            ([0x00, 0x00, 0x00], [0xff, 0xff, 0xff], 0.5, [0xa6, 0xa6, 0xa6]),
            ([0xd1, 0x14, 0x1a], [0xff, 0xff, 0xff], 0.5, [0xfa, 0x56, 0x61]),
            ([0xff, 0x80, 0x00], [0x00, 0x60, 0xff], 0.5, [0x47, 0x7c, 0x34]),
            ([0xe8, 0xb9, 0x8f], [0x5a, 0x2e, 0x1a], 0.5, [0xb7, 0x7f, 0x59]),
        ] {
            let got = srgb8(mix_srgb(linear(a), linear(b), t));
            assert!(got.iter().zip(expected).all(|(g, e)| g.abs_diff(e) <= 8), "{a:02x?} + {b:02x?} at {t}: {got:02x?}, expected about {expected:02x?}");
        }
        let brown = mix_srgb([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.5);
        assert!(brown[0] > brown[1] && brown[1] > brown[2], "expected warm brown, got {brown:?}");
    }

    #[test]
    fn unmixed_bright_and_wide_colors_come_back_unchanged() {
        for c in [[0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0], [0.25, 0.25, 0.25], [0.0, 0.0, 0.0], [3.0, 2.0, 0.5], [-0.05, 0.6, 0.2]] {
            let back = mix_srgb(c, [0.3, 0.6, 0.1], 1e-9);
            assert!((0..3).all(|i| (back[i] - c[i]).abs() < 1e-6), "{c:?} came back as {back:?}");
        }
        assert_eq!(mix_srgb([0.2, 0.4, 0.8], [0.9, 0.1, 0.2], 0.0), [0.2, 0.4, 0.8]);
        assert_eq!(mix_srgb([0.2, 0.4, 0.8], [0.9, 0.1, 0.2], 1.0), [0.9, 0.1, 0.2]);
        let glow = mix_srgb([4.0, 4.0, 4.0], [1.0, 1.0, 1.0], 0.5);
        assert!(glow.iter().all(|c| *c > 2.0), "a mix with a bright white keeps its brightness: {glow:?}");
    }

    #[test]
    fn mixing_a_color_into_a_near_copy_of_itself_keeps_its_hue() {
        for start in [[0.40, 0.08, 0.03], [0.05, 0.95, 0.05], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0], [1.0, 0.4, 0.0]] {
            for step in [0.001, -0.001] {
                let mut color = start;
                for _ in 0..300 {
                    color = mix_srgb(color.map(|c| c + step), color, 0.99);
                }
                for i in 0..3 {
                    assert!((color[i] - start[i]).abs() < 0.005, "repeated mixing drifted {start:?} to {color:?}");
                }
            }
        }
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
        assert_eq!(restored.transparency, crate::WetTransparency::Fill);

        let future = raw.replace(r#""stretch":0.0"#, r#""stretch":0.0,"transparency":"Evaporate""#);
        assert_eq!(serde_json::from_str::<crate::BrushWetMix>(&future).unwrap().transparency, crate::WetTransparency::Fill);
        for transparency in crate::WetTransparency::ALL {
            let saved = serde_json::to_string(&crate::BrushWetMix { transparency, ..restored }).unwrap();
            assert_eq!(serde_json::from_str::<crate::BrushWetMix>(&saved).unwrap().transparency, transparency);
        }
    }
}
