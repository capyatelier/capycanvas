use display_geometry::CornerCurve;

fn arc(u: f32, radius: f32, curve: CornerCurve) -> [f32; 2] {
    let n = f64::from(curve.exponent());
    let u = f64::from(u);
    let r = f64::from(radius);
    let target = (std::f64::consts::SQRT_2 * r).powf(n);
    let mut v = (std::f64::consts::SQRT_2 * r).max(u.abs());
    for _ in 0..12 {
        let a = (v + u).max(0.0);
        let b = (v - u).max(0.0);
        let f = a.powf(n) + b.powf(n) - target;
        let df = n * (a.powf(n - 1.0) + b.powf(n - 1.0));
        let step = f / df.max(1e-18);
        v = (v - step).max(u.abs());
        if step.abs() <= 1e-12 * v.max(1.0) {
            break;
        }
    }
    let a = (v + u).max(0.0).powf(n - 1.0);
    let b = (v - u).max(0.0).powf(n - 1.0);
    [v as f32, ((b - a) / (a + b).max(1e-18)) as f32]
}

fn base(u: f32, delta: f32, curve: CornerCurve) -> [f32; 2] {
    let root = std::f32::consts::SQRT_2;
    let radius = 1. / 3.;
    if delta == 0. { return [u, 1.]; }
    let mut center = [-radius, delta - radius];
    let mut touch = [0., delta - radius];
    if delta < 1. + radius {
        let sum = 1. + radius;
        let n = curve.exponent();
        let width = (sum.powf(n) - (sum - delta).powf(n)).max(0.).powf(1. / n);
        center[0] = 1. - width;
        touch = [1. - width / sum, delta / sum];
    }
    if u <= (center[0] - delta) / root { return [u + root * delta, 1.]; }
    if u <= (touch[0] - touch[1]) / root {
        let a = arc(u - (center[0] - center[1]) / root, radius, curve);
        return [(center[0] + center[1]) / root + a[0], a[1]];
    }
    if delta >= 1. + radius && u < -1. / root { return [-u, -1.]; }
    if u < 1. / root { let a = arc(u, 1., curve); return [root - a[0], -a[1]]; }
    [u, 1.]
}

pub fn generate(curve: CornerCurve) -> Vec<[f32; 2]> {
    (0..257).flat_map(|y| (0..512).map(move |x| {
        let u = -5. + 8. * x as f32 / 511.; let delta = y as f32 / 64.;
        let mut sum = [0.; 2]; let mut weight = 0.;
        for i in 0..32 {
            let offset = -1. + 2. * (i as f32 + 0.5) / 32.; let k = (1. - offset * offset).powi(2);
            let a = base(u + offset / 12., delta, curve);
            sum[0] += k * a[0]; sum[1] += k * a[1]; weight += k;
        }
        [sum[0] / weight, sum[1] / weight]
    })).collect()
}
