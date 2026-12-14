const PAINT_FLOOR: f32 = 0.0001;

const PAINT_W0: vec4<f32> = vec4<f32>(1.001161, 1.001045, 1.000407, 1.000036);
const PAINT_W1: vec4<f32> = vec4<f32>(0.999784, 1.000083, 1.000405, 1.000541);
const PAINT_C0: vec4<f32> = vec4<f32>(0.970585, 0.976788, 0.993319, 0.995470);
const PAINT_C1: vec4<f32> = vec4<f32>(0.988752, 0.713744, 0.056713, 0.014815);
const PAINT_M0: vec4<f32> = vec4<f32>(0.990674, 0.982289, 0.624932, 0.096094);
const PAINT_M1: vec4<f32> = vec4<f32>(0.034679, 0.373322, 0.920238, 0.971767);
const PAINT_Y0: vec4<f32> = vec4<f32>(0.021052, 0.035493, 0.386967, 0.854629);
const PAINT_Y1: vec4<f32> = vec4<f32>(0.976603, 0.986678, 0.985552, 0.984729);
const PAINT_R0: vec4<f32> = vec4<f32>(0.031561, 0.024685, 0.006759, 0.004527);
const PAINT_R1: vec4<f32> = vec4<f32>(0.011124, 0.285837, 0.943835, 0.985389);
const PAINT_G0: vec4<f32> = vec4<f32>(0.009556, 0.018140, 0.378310, 0.903673);
const PAINT_G1: vec4<f32> = vec4<f32>(0.964902, 0.626352, 0.080593, 0.028647);
const PAINT_B0: vec4<f32> = vec4<f32>(0.979405, 0.965190, 0.614536, 0.144508);
const PAINT_B1: vec4<f32> = vec4<f32>(0.023227, 0.013455, 0.014795, 0.015736);
const PAINT_WR0: vec4<f32> = vec4<f32>(0.000055, 0.055317, -0.080073, -0.147701);
const PAINT_WR1: vec4<f32> = vec4<f32>(-0.110956, 0.329446, 0.827689, 0.126223);
const PAINT_WG0: vec4<f32> = vec4<f32>(-0.000047, -0.077595, 0.061106, 0.159347);
const PAINT_WG1: vec4<f32> = vec4<f32>(0.783848, 0.103115, -0.016931, -0.012843);
const PAINT_WB0: vec4<f32> = vec4<f32>(0.000326, 0.946530, 0.138305, 0.029633);
const PAINT_WB1: vec4<f32> = vec4<f32>(-0.079852, -0.019395, -0.014591, -0.000956);

struct PaintSpectrum {
    lo: vec4<f32>,
    hi: vec4<f32>,
    residual: vec3<f32>,
    strength: f32,
}

struct PaintBasis {
    white: f32,
    cmy: vec3<f32>,
    rgb: vec3<f32>,
}

fn paint_ks_of(refl: vec4<f32>) -> vec4<f32> {
    let inv = vec4<f32>(1.0) - refl;
    return (inv * inv) / (2.0 * refl);
}

fn paint_refl_of(ks: vec4<f32>) -> vec4<f32> {
    let k = max(ks, vec4<f32>(0.0));
    return vec4<f32>(1.0) / (vec4<f32>(1.0) + k + sqrt(k * k + 2.0 * k));
}

fn paint_project(r0: vec4<f32>, r1: vec4<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(PAINT_WR0, r0) + dot(PAINT_WR1, r1),
        dot(PAINT_WG0, r0) + dot(PAINT_WG1, r1),
        dot(PAINT_WB0, r0) + dot(PAINT_WB1, r1),
    );
}

fn paint_basis(c: vec3<f32>) -> PaintBasis {
    let w = min(c.r, min(c.g, c.b));
    let r0 = c.r - w;
    let g0 = c.g - w;
    let b0 = c.b - w;
    let cy = min(g0, b0);
    let mg = min(r0, b0);
    let yl = min(r0, g0);
    return PaintBasis(w, vec3<f32>(cy, mg, yl), vec3<f32>(r0 - mg - yl, g0 - cy - yl, b0 - cy - mg));
}

fn paint_srgb_to_ks(c_in: vec3<f32>) -> PaintSpectrum {
    let c = clamp(c_in, vec3<f32>(0.0), vec3<f32>(1.0));
    let b = paint_basis(c);
    let lo = clamp(b.white * PAINT_W0 + b.cmy.x * PAINT_C0 + b.cmy.y * PAINT_M0 + b.cmy.z * PAINT_Y0 + b.rgb.x * PAINT_R0 + b.rgb.y * PAINT_G0 + b.rgb.z * PAINT_B0, vec4<f32>(PAINT_FLOOR), vec4<f32>(1.0));
    let hi = clamp(b.white * PAINT_W1 + b.cmy.x * PAINT_C1 + b.cmy.y * PAINT_M1 + b.cmy.z * PAINT_Y1 + b.rgb.x * PAINT_R1 + b.rgb.y * PAINT_G1 + b.rgb.z * PAINT_B1, vec4<f32>(PAINT_FLOOR), vec4<f32>(1.0));
    let strength = max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), PAINT_FLOOR);
    return PaintSpectrum(paint_ks_of(lo), paint_ks_of(hi), c_in - paint_project(lo, hi), strength);
}

fn paint_ks_to_srgb(lo: vec4<f32>, hi: vec4<f32>, residual: vec3<f32>) -> vec3<f32> {
    return paint_project(paint_refl_of(lo), paint_refl_of(hi)) + residual;
}

fn paint_mix_working(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> {
    if t <= 0.0 || all(a == b) {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    if all(abs(a - b) < vec3<f32>(1e-4)) {
        return mix(a, b, t);
    }
    let pa = paint_working_to_ks(a);
    let pb = paint_working_to_ks(b);
    let wa = pa.strength * (1.0 - t) * (1.0 - t);
    let wb = pb.strength * t * t;
    let inv = 1.0 / (wa + wb);
    return paint_ks_to_working((pa.lo * wa + pb.lo * wb) * inv, (pa.hi * wa + pb.hi * wb) * inv, (pa.residual * wa + pb.residual * wb) * inv);
}

fn paint_working_to_ks(c: vec3<f32>) -> PaintSpectrum {
    return paint_srgb_to_ks(select(working_to_srgb(c), c, WORKING_SPACE == 0u));
}

fn paint_ks_to_working(lo: vec4<f32>, hi: vec4<f32>, residual: vec3<f32>) -> vec3<f32> {
    let s = paint_ks_to_srgb(lo, hi, residual);
    return select(working_from_srgb(s), s, WORKING_SPACE == 0u);
}
