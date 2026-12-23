#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerCurve {
    exponent: f32,
}

impl Default for CornerCurve {
    fn default() -> Self {
        Self::SQUIRCLE
    }
}

fn superellipse_e_grad_with(
    q: [f32; 2],
    half: [f32; 2],
    eval: impl FnOnce(f32) -> (f32, f32),
) -> [f32; 3] {
    let hs = [half[0].max(1e-4), half[1].max(1e-4)];
    let v = [q[0].abs() / hs[0], q[1].abs() / hs[1]];
    let m = v[0].max(v[1]);
    if m == 0.0 {
        return [0.0; 3];
    }
    let t = v[0].min(v[1]) / m;
    let (g, dg) = eval(t);
    let dm = g - t * dg;
    let (gx, gy) = if v[0] >= v[1] { (dm, dg) } else { (dg, dm) };
    let sx = if q[0] < 0.0 { -1.0 } else if q[0] > 0.0 { 1.0 } else { 0.0 };
    let sy = if q[1] < 0.0 { -1.0 } else if q[1] > 0.0 { 1.0 } else { 0.0 };
    [m * g, sx * gx / hs[0], sy * gy / hs[1]]
}

fn superellipse_sdf_from_e_grad([e, gx, gy]: [f32; 3], half: [f32; 2]) -> f32 {
    let gl = gx.hypot(gy);
    if gl > 1e-6 { (e - 1.0) / gl } else { -half[0].max(1e-4).min(half[1].max(1e-4)) }
}

impl CornerCurve {
    pub const CIRCLE: Self = Self::new(2.0);
    pub const SQUIRCLE: Self = Self::new(4.0);

    pub const fn new(exponent: f32) -> Self {
        assert!(exponent >= 2.0 && exponent <= 4.0);
        Self { exponent }
    }

    pub const fn exponent(self) -> f32 {
        self.exponent
    }

    pub const fn is_circle(self) -> bool {
        self.exponent <= 2.0
    }

    pub fn norm(self, x: f32, y: f32) -> f32 {
        let ax = x.abs();
        let ay = y.abs();
        let m = ax.max(ay);
        if m == 0.0 {
            return 0.0;
        }
        if self.is_circle() {
            return ax.hypot(ay);
        }
        let t = ax.min(ay) / m;
        m * (1.0 + t.powf(self.exponent)).powf(1.0 / self.exponent)
    }

    pub fn inset_at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t.powf(self.exponent)).max(0.0).powf(1.0 / self.exponent)
    }

    pub fn safe_interior_inset(self) -> f32 {
        1.0 - 2.0_f32.powf(-1.0 / self.exponent)
    }

    pub fn circle_fit(self) -> f32 {
        self.safe_interior_inset() / Self::CIRCLE.safe_interior_inset()
    }

    pub fn point_on_quadrant(self, angle: f32) -> [f32; 2] {
        let p = 2.0 / self.exponent;
        [angle.cos().max(0.0).powf(p), angle.sin().max(0.0).powf(p)]
    }

    pub fn contains_unit(self, x: f32, y: f32) -> bool {
        self.norm(x, y) <= 1.0
    }

    pub fn superellipse_e_grad(self, q: [f32; 2], half: [f32; 2]) -> [f32; 3] {
        let n = self.exponent;
        superellipse_e_grad_with(q, half, |t| {
            let tn = t.powf(n);
            let g = (1.0 + tn).powf(1.0 / n);
            let tn1 = if t == 0.0 { 0.0 } else { t.powf(n - 1.0) };
            (g, tn1 * (1.0 + tn).powf(1.0 / n - 1.0))
        })
    }

    pub fn superellipse_sdf(self, q: [f32; 2], half: [f32; 2]) -> f32 {
        superellipse_sdf_from_e_grad(self.superellipse_e_grad(q, half), half)
    }

    pub fn poly_coeffs(self) -> [f32; 4] {
        let n = f64::from(self.exponent);
        let g_exact = |t: f64| (1.0 + t.powf(n)).powf(1.0 / n);
        let g1 = 2.0_f64.powf(1.0 / n);
        let t1 = 0.38_f64;
        let t2 = 0.684_f64;
        let mut a = [
            [1.0, 1.0, 1.0, 1.0, g1 - 1.0],
            [2.0, 3.0, 4.0, 5.0, g1 * 0.5],
            [t1.powi(2), t1.powi(3), t1.powi(4), t1.powi(5), g_exact(t1) - 1.0],
            [t2.powi(2), t2.powi(3), t2.powi(4), t2.powi(5), g_exact(t2) - 1.0],
        ];
        for col in 0..4 {
            let mut pivot = col;
            for row in (col + 1)..4 {
                if a[row][col].abs() > a[pivot][col].abs() {
                    pivot = row;
                }
            }
            a.swap(col, pivot);
            let div = a[col][col];
            for item in a[col].iter_mut().skip(col) {
                *item /= div;
            }
            let pivot_row = a[col];
            for (row, values) in a.iter_mut().enumerate() {
                if row != col {
                    let factor = values[col];
                    for (value, pivot) in values.iter_mut().zip(pivot_row).skip(col) {
                        *value -= factor * pivot;
                    }
                }
            }
        }
        [a[0][4] as f32, a[1][4] as f32, a[2][4] as f32, a[3][4] as f32]
    }

    pub fn wgsl_helpers(self) -> String {
        let [c2, c3, c4, c5] = self.poly_coeffs();
        format!(
            "const CORNER_C2: f32 = {c2:?};\n\
             const CORNER_C3: f32 = {c3:?};\n\
             const CORNER_C4: f32 = {c4:?};\n\
             const CORNER_C5: f32 = {c5:?};\n\
             fn pnl_norm(v: vec2<f32>) -> f32 {{\n\
                 let a = abs(v);\n\
                 let m = max(a.x, a.y);\n\
                 if m <= 0.0 {{ return 0.0; }}\n\
                 let t = min(a.x, a.y) / m;\n\
                 let t2 = t * t;\n\
                 return m * (1.0 + t2 * (CORNER_C2 + t * (CORNER_C3 + t * (CORNER_C4 + t * CORNER_C5))));\n\
             }}\n\
             fn superellipse_e_grad(q: vec2<f32>, hs: vec2<f32>) -> vec3<f32> {{\n\
                 let v = abs(q) / hs;\n\
                 let m = max(v.x, v.y);\n\
                 if m <= 0.0 {{ return vec3<f32>(0.0); }}\n\
                 let t = min(v.x, v.y) / m;\n\
                 let t2 = t * t;\n\
                 let g = 1.0 + t2 * (CORNER_C2 + t * (CORNER_C3 + t * (CORNER_C4 + t * CORNER_C5)));\n\
                 let dg = t * (2.0 * CORNER_C2 + t * (3.0 * CORNER_C3 + t * (4.0 * CORNER_C4 + t * (5.0 * CORNER_C5))));\n\
                 let dm = g - t * dg;\n\
                 let grad_v = select(vec2<f32>(dg, dm), vec2<f32>(dm, dg), v.x >= v.y);\n\
                 return vec3<f32>(m * g, sign(q) * grad_v / hs);\n\
             }}\n\
             fn superellipse_sdf(q: vec2<f32>, half: vec2<f32>) -> f32 {{\n\
                 let hs = max(half, vec2<f32>(1e-4));\n\
                 let eg = superellipse_e_grad(q, hs);\n\
                 let gl = length(eg.yz);\n\
                 return select(-min(hs.x, hs.y), (eg.x - 1.0) / gl, gl > 1e-6);\n\
             }}\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly_norm([c2, c3, c4, c5]: [f32; 4], x: f32, y: f32) -> f32 {
        let ax = x.abs();
        let ay = y.abs();
        let m = ax.max(ay);
        if m == 0.0 {
            return 0.0;
        }
        let t = ax.min(ay) / m;
        m * (1.0 + t * t * (c2 + t * (c3 + t * (c4 + t * c5))))
    }

    fn poly_superellipse_e_grad([c2, c3, c4, c5]: [f32; 4], q: [f32; 2], half: [f32; 2]) -> [f32; 3] {
        superellipse_e_grad_with(q, half, |t| {
            let g = 1.0 + t * t * (c2 + t * (c3 + t * (c4 + t * c5)));
            let dg = t * (2.0 * c2 + t * (3.0 * c3 + t * (4.0 * c4 + t * (5.0 * c5))));
            (g, dg)
        })
    }

    fn poly_superellipse_sdf(coeffs: [f32; 4], q: [f32; 2], half: [f32; 2]) -> f32 {
        superellipse_sdf_from_e_grad(poly_superellipse_e_grad(coeffs, q, half), half)
    }

    #[test]
    fn corner_curve_polynomial_stays_within_subpixel_budget_on_300px_corner() {
        let max_corner_err = |curve: CornerCurve, radius: f32| -> f32 {
            let coeffs = curve.poly_coeffs();
            let mut worst = 0.0_f32;
            for i in 0..=4000 {
                let angle = std::f32::consts::FRAC_PI_2 * (i as f32 / 4000.0);
                let [cx, cy] = curve.point_on_quadrant(angle);
                let x = cx * radius;
                let y = cy * radius;
                let exact = curve.norm(x, y) - radius;
                let approx = poly_norm(coeffs, x, y) - radius;
                worst = worst.max((approx - exact).abs());
            }
            worst
        };

        let err_275 = max_corner_err(CornerCurve::new(2.75), 300.0);
        assert!(err_275 < 0.025, "n = 2.75 corner error {err_275} px exceeded 0.025 px");

        for step in 0..=80 {
            let n = 2.0 + 2.0 * (step as f32 / 80.0);
            let curve = CornerCurve::new(n);
            let coeffs = curve.poly_coeffs();
            let err = max_corner_err(curve, 300.0);
            assert!(err < 0.085, "n = {n} corner error {err} px exceeded 0.085 px");

            let mut sdf_err = 0.0_f32;
            for i in 0..=1000 {
                let angle = std::f32::consts::FRAC_PI_2 * (i as f32 / 1000.0);
                let [cx, cy] = curve.point_on_quadrant(angle);
                let q = [cx * 14.0, cy * 6.0];
                sdf_err = sdf_err.max((poly_superellipse_sdf(coeffs, q, [14.0, 6.0]) - curve.superellipse_sdf(q, [14.0, 6.0])).abs());
            }
            assert!(sdf_err < 0.01, "n = {n} superellipse SDF error {sdf_err} px");

            let [e_a, gx_a, gy_a] = poly_superellipse_e_grad(coeffs, [10.0, 10.0 - 1e-4], [10.0, 10.0]);
            let [e_b, gx_b, gy_b] = poly_superellipse_e_grad(coeffs, [10.0 - 1e-4, 10.0], [10.0, 10.0]);
            assert!((e_a - e_b).abs() < 1e-4 && (gx_a - gy_b).abs() < 1e-3 && (gy_a - gx_b).abs() < 1e-3);
        }
    }

    #[test]
    fn corner_curve_accepts_qualified_endpoints() {
        assert_eq!(CornerCurve::new(2.0), CornerCurve::CIRCLE);
        assert_eq!(CornerCurve::new(4.0), CornerCurve::SQUIRCLE);
    }

    #[test]
    #[should_panic]
    fn corner_curve_rejects_below_circle() {
        let _ = CornerCurve::new(1.99);
    }

    #[test]
    #[should_panic]
    fn corner_curve_rejects_above_squircle() {
        let _ = CornerCurve::new(4.01);
    }
}
