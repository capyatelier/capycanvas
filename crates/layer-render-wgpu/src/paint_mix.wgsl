const PAINT_KM_LO: f32 = 0.035;
const PAINT_KM_SPAN: f32 = 0.95;

const PAINT_R0: vec4<f32> = vec4<f32>(0.0220, 0.0220, 0.0010, 0.0010);
const PAINT_R1: vec4<f32> = vec4<f32>(0.0010, 0.6000, 0.9962, 0.9925);
const PAINT_G0: vec4<f32> = vec4<f32>(0.0010, 0.0010, 0.8760, 0.9056);
const PAINT_G1: vec4<f32> = vec4<f32>(0.9668, 0.4322, 0.0010, 0.0010);
const PAINT_B0: vec4<f32> = vec4<f32>(0.9867, 0.9552, 0.2294, 0.0827);
const PAINT_B1: vec4<f32> = vec4<f32>(0.0010, 0.0010, 0.0010, 0.0010);
const PAINT_C0: vec4<f32> = vec4<f32>(0.9847, 0.9762, 0.9969, 0.9986);
const PAINT_C1: vec4<f32> = vec4<f32>(0.9982, 0.4027, 0.0010, 0.0010);
const PAINT_M0: vec4<f32> = vec4<f32>(0.9866, 0.9475, 0.4282, 0.0010);
const PAINT_M1: vec4<f32> = vec4<f32>(0.0010, 0.6294, 0.9891, 0.9898);
const PAINT_Y0: vec4<f32> = vec4<f32>(0.0010, 0.0010, 0.9632, 0.8288);
const PAINT_Y1: vec4<f32> = vec4<f32>(0.9991, 0.9996, 0.9993, 0.9972);

const PAINT_WR0: vec4<f32> = vec4<f32>(0.033725, 0.035384, -0.193103, -0.292761);
const PAINT_WR1: vec4<f32> = vec4<f32>(0.132629, 0.706605, 0.487352, 0.090170);
const PAINT_WG0: vec4<f32> = vec4<f32>(-0.027641, -0.053180, 0.163742, 0.484350);
const PAINT_WG1: vec4<f32> = vec4<f32>(0.397987, 0.077001, -0.033558, -0.008700);
const PAINT_WB0: vec4<f32> = vec4<f32>(0.230890, 0.782268, 0.126087, -0.047127);
const PAINT_WB1: vec4<f32> = vec4<f32>(-0.059451, -0.026280, -0.005696, -0.000691);

const PAINT_MISS_RGB: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(-0.0001240, -0.0034034, -0.0001808),
    vec3<f32>(0.0000156, 0.0000041, 0.0000547),
    vec3<f32>(0.0000172, 0.0000200, 0.0000236),
);
const PAINT_MISS_CMY: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(-0.0004130, 0.0039894, 0.0002908),
    vec3<f32>(0.0000201, 0.0000010, -0.0000204),
    vec3<f32>(0.0128076, 0.0085464, 0.0086468),
);

struct PaintSpectrum {
    lo: vec4<f32>,
    hi: vec4<f32>,
    scatter: f32,
}

struct PaintBasis {
    white: f32,
    cmy: vec3<f32>,
    rgb: vec3<f32>,
}

fn paint_ks_of(refl: vec4<f32>) -> vec4<f32> {
    let rk = vec4<f32>(PAINT_KM_LO) + vec4<f32>(PAINT_KM_SPAN) * clamp(refl, vec4<f32>(0.0), vec4<f32>(1.0));
    let inv = vec4<f32>(1.0) - rk;
    return (inv * inv) / (2.0 * rk);
}

fn paint_refl_of(ks: vec4<f32>) -> vec4<f32> {
    let k = max(ks, vec4<f32>(0.0));
    let rk = vec4<f32>(1.0) + k - sqrt(k * k + 2.0 * k);
    return clamp((rk - vec4<f32>(PAINT_KM_LO)) / vec4<f32>(PAINT_KM_SPAN), vec4<f32>(0.0), vec4<f32>(1.0));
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
    let lo = vec4<f32>(b.white) + b.cmy.x * PAINT_C0 + b.cmy.y * PAINT_M0 + b.cmy.z * PAINT_Y0 + b.rgb.x * PAINT_R0 + b.rgb.y * PAINT_G0 + b.rgb.z * PAINT_B0;
    let hi = vec4<f32>(b.white) + b.cmy.x * PAINT_C1 + b.cmy.y * PAINT_M1 + b.cmy.z * PAINT_Y1 + b.rgb.x * PAINT_R1 + b.rgb.y * PAINT_G1 + b.rgb.z * PAINT_B1;
    let y = clamp(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    return PaintSpectrum(paint_ks_of(lo), paint_ks_of(hi), 0.22 + 0.78 * sqrt(y));
}

fn paint_miss(c: vec3<f32>) -> vec3<f32> {
    let b = paint_basis(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)));
    return PAINT_MISS_RGB * b.rgb + PAINT_MISS_CMY * b.cmy;
}

fn paint_ks_to_srgb(lo: vec4<f32>, hi: vec4<f32>) -> vec3<f32> {
    let r0 = paint_refl_of(lo);
    let r1 = paint_refl_of(hi);
    let projected = vec3<f32>(
        dot(PAINT_WR0, r0) + dot(PAINT_WR1, r1),
        dot(PAINT_WG0, r0) + dot(PAINT_WG1, r1),
        dot(PAINT_WB0, r0) + dot(PAINT_WB1, r1),
    );
    let estimate = projected + paint_miss(projected);
    return clamp(projected + paint_miss(estimate), vec3<f32>(0.0), vec3<f32>(1.0));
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
    let sa_in = select(working_to_srgb(a), a, WORKING_SPACE == 0u);
    let sb_in = select(working_to_srgb(b), b, WORKING_SPACE == 0u);
    let pa = paint_srgb_to_ks(sa_in);
    let pb = paint_srgb_to_ks(sb_in);
    let wa = pa.scatter * (1.0 - t);
    let wb = pb.scatter * t;
    let inv = 1.0 / max(wa + wb, 1e-12);
    let mixed = paint_ks_to_srgb((pa.lo * wa + pb.lo * wb) * inv, (pa.hi * wa + pb.hi * wb) * inv);
    return select(working_from_srgb(mixed), mixed, WORKING_SPACE == 0u);
}

fn paint_working_to_ks(c: vec3<f32>) -> PaintSpectrum {
    return paint_srgb_to_ks(select(working_to_srgb(c), c, WORKING_SPACE == 0u));
}

fn paint_ks_to_working(lo: vec4<f32>, hi: vec4<f32>) -> vec3<f32> {
    let s = paint_ks_to_srgb(lo, hi);
    return select(working_from_srgb(s), s, WORKING_SPACE == 0u);
}
