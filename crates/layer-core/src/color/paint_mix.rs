use crate::color::{RgbSpace, rgb};

const REFLECTANCE_FLOOR: f64 = 1e-4;
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];

pub const BASIS_R: [f64; 5] = [0.0242014, 0.0058148, 0.0105688, 0.3059982, 0.9260437];
pub const BASIS_G: [f64; 5] = [0.0220395, 0.6094957, 0.9608113, 0.6835389, 0.0594970];
pub const BASIS_B: [f64; 5] = [0.9537591, 0.3846895, 0.0286199, 0.0104629, 0.0144593];
pub const WEIGHT_R: [f64; 5] = [0.0382149, -0.1241112, -0.2177113, 0.3307818, 0.9728257];
pub const WEIGHT_G: [f64; 5] = [-0.0754528, 0.1190480, 0.8992253, 0.0988971, -0.0417175];
pub const WEIGHT_B: [f64; 5] = [1.0052110, 0.1139055, -0.0685363, -0.0364070, -0.0141732];

struct Pigment {
    ks: [f64; 5],
    residual: [f64; 3],
    strength: f64,
}

fn project(refl: [f64; 5]) -> [f64; 3] {
    let dot = |w: [f64; 5]| (0..5).fold(0.0, |acc, i| acc + w[i] * refl[i]);
    [dot(WEIGHT_R), dot(WEIGHT_G), dot(WEIGHT_B)]
}

fn absorption(refl: f64) -> f64 {
    0.5 * (1.0 / refl + refl) - 1.0
}

fn reflectance_of(ks: f64) -> f64 {
    let k = ks.max(0.0);
    1.0 / (1.0 + k + (k * (k + 2.0)).sqrt())
}

fn pigment(srgb_linear: [f64; 3]) -> Pigment {
    let clamped = srgb_linear.map(|c| c.clamp(0.0, 1.0));
    let raw = std::array::from_fn(|i| clamped[0] * BASIS_R[i] + clamped[1] * BASIS_G[i] + clamped[2] * BASIS_B[i]);
    let refl = raw.map(|v| v.max(REFLECTANCE_FLOOR));
    let floor_shift = project(std::array::from_fn(|i| refl[i] - raw[i]));
    let luma = (0..3).fold(0.0, |acc, i| acc + LUMA[i] * clamped[i]);
    Pigment {
        ks: refl.map(absorption),
        residual: std::array::from_fn(|i| (srgb_linear[i] - clamped[i]) - floor_shift[i]),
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

    fn linear_to_lab(rgb: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = rgb::apply(RgbSpace::Srgb.to_xyz(), rgb);
        let f = |t: f64| {
            let t = t.max(0.0);
            if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
        };
        let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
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
    fn five_band_stays_within_delta_e_two_of_eight_band_reference() {
        for (a, b, reference) in [
            ([0.0, 0.015209, 0.234551], [0.973445, 0.64448, 0.0], [0.050976, 0.293464, 0.047726]),
            ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.381993, 0.382187, 0.382]),
            ([0.637597, 0.006995, 0.01033], [1.0, 1.0, 1.0], [0.950625, 0.108302, 0.131543]),
            ([1.0, 0.215861, 0.0], [0.0, 0.116971, 1.0], [0.067179, 0.196224, 0.036223]),
            ([0.806952, 0.48515, 0.274677], [0.102242, 0.027321, 0.01033], [0.475118, 0.211216, 0.099873]),
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.229977, 0.095147, 0.00307]),
            ([0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.058071, 0.2866, 0.084945]),
            ([0.58, 0.045, 0.032], [0.021, 0.1, 0.4], [0.088527, 0.066345, 0.066909]),
            ([0.0, 0.351533, 0.745404], [0.745404, 0.0, 0.144128], [0.106192, 0.0426, 0.299414]),
            ([0.637597, 0.006995, 0.01033], [0.01033, 0.049707, 0.637597], [0.07583, 0.019255, 0.035387]),
            ([0.01033, 0.049707, 0.637597], [1.0, 1.0, 1.0], [0.149981, 0.379035, 0.910835]),
            ([0.144128, 0.01096, 0.323143], [1.0, 0.83077, 0.043735], [0.55113, 0.238928, 0.10002]),
        ] {
            let de = crate::color::lab::delta_e_2000(linear_to_lab(reference), linear_to_lab(mix_srgb(a, b, 0.5)));
            assert!(de <= 2.0, "{a:?} + {b:?}: dE00 = {de:.3} > 2.0");
        }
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
