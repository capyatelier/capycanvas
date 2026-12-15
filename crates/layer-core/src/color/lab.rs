//! CIELAB relative to the ICC D50 profile connection space white.

pub const D50: [f64; 3] = [0.9642, 1., 0.8249];

pub fn xyz_to_lab(xyz: [f64; 3]) -> [f64; 3] {
    let f = |v: f64| {
        if v > (6f64 / 29.).powi(3) {
            v.cbrt()
        } else {
            v * 841. / 108. + 4. / 29.
        }
    };
    let [x, y, z] = std::array::from_fn(|i| f(xyz[i] / D50[i]));
    [116. * y - 16., 500. * (x - y), 200. * (y - z)]
}

pub fn lab_to_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    let y = (l + 16.) / 116.;
    let f = |v: f64| {
        if v > 6. / 29. {
            v.powi(3)
        } else {
            (v - 4. / 29.) * 108. / 841.
        }
    };
    let lab = [y + a / 500., y, y - b / 200.];
    std::array::from_fn(|i| f(lab[i]) * D50[i])
}

/// CIEDE2000 colour difference (Sharma, Wu and Dalal 2005).
pub fn delta_e_2000([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
    let pow7 = |v: f64| v.powi(7);
    let mean_chroma = (a1.hypot(b1) + a2.hypot(b2)) / 2.;
    let g = 0.5 * (1. - (pow7(mean_chroma) / (pow7(mean_chroma) + pow7(25.))).sqrt());
    let (a1, a2) = (a1 * (1. + g), a2 * (1. + g));
    let (c1, c2) = (a1.hypot(b1), a2.hypot(b2));
    let hue = |b: f64, a: f64| if a == 0. && b == 0. { 0. } else { b.atan2(a).to_degrees().rem_euclid(360.) };
    let (h1, h2) = (hue(b1, a1), hue(b2, a2));
    let chromatic = c1 * c2 != 0.;
    let dh = match h2 - h1 {
        _ if !chromatic => 0.,
        d if d > 180. => d - 360.,
        d if d < -180. => d + 360.,
        d => d,
    };
    let dh = 2. * (c1 * c2).sqrt() * (dh / 2.).to_radians().sin();
    let l = (l1 + l2) / 2.;
    let c = (c1 + c2) / 2.;
    let h = match h1 + h2 {
        sum if !chromatic => sum,
        sum if (h1 - h2).abs() <= 180. => sum / 2.,
        sum if sum < 360. => (sum + 360.) / 2.,
        sum => (sum - 360.) / 2.,
    };
    let cos = |degrees: f64| degrees.to_radians().cos();
    let t = 1. - 0.17 * cos(h - 30.) + 0.24 * cos(2. * h) + 0.32 * cos(3. * h + 6.) - 0.20 * cos(4. * h - 63.);
    let rotation = -2. * (pow7(c) / (pow7(c) + pow7(25.))).sqrt()
        * (60. * (-((h - 275.) / 25.).powi(2)).exp()).to_radians().sin();
    let dl = (l2 - l1) / (1. + 0.015 * (l - 50.).powi(2) / (20. + (l - 50.).powi(2)).sqrt());
    let dc = (c2 - c1) / (1. + 0.045 * c);
    let dh = dh / (1. + 0.015 * c * t);
    (dl * dl + dc * dc + dh * dh + rotation * dc * dh).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_round_trips_white_black_and_knee() {
        let white = xyz_to_lab(D50);
        assert!(
            (white[0] - 100.).abs() < 1e-12 && white[1].abs() < 1e-12 && white[2].abs() < 1e-12
        );
        assert!(xyz_to_lab([0.; 3]).into_iter().all(|v| v.abs() < 1e-12));
        let knee = (6f64 / 29.).powi(3);
        for scale in [0.5, 0.999, 1.001, 2.] {
            let xyz = D50.map(|w| w * knee * scale);
            let back = lab_to_xyz(xyz_to_lab(xyz));
            assert!(
                back.into_iter()
                    .zip(xyz)
                    .all(|(a, b)| (a - b).abs() < 1e-12),
                "{scale}"
            );
        }
    }

    #[test]
    fn delta_e_2000_matches_sharma_reference_pairs() {
        for (a, b, expected) in [
            ([50., 2.6772, -79.7751], [50., 0., -82.7485], 2.0425),
            ([50., 0., 0.], [50., -1., 2.], 2.3669),
            ([50., 2.49, -0.001], [50., -2.49, 0.0009], 7.1792),
            ([50., 2.5, 0.], [73., 25., -18.], 27.1492),
            ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644),
            ([22.7233, 20.0904, -46.694], [23.0331, 14.973, -42.5619], 2.0373),
            ([2.0776, 0.0795, -1.135], [0.9033, -0.0636, -0.5514], 0.9082),
        ] {
            assert!((delta_e_2000(a, b) - expected).abs() < 1e-4, "{a:?} {b:?} {}", delta_e_2000(a, b));
            assert!((delta_e_2000(b, a) - expected).abs() < 1e-4);
        }
    }
}
