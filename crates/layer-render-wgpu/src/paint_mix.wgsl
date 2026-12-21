const PAINT_FLOOR: f32 = 0.0001;

const PAINT_MR0: vec4<f32> = vec4<f32>(0.0242014, 0.0058148, 0.0105688, 0.3059982);
const PAINT_MR1: f32 = 0.9260437;
const PAINT_MG0: vec4<f32> = vec4<f32>(0.0220395, 0.6094957, 0.9608113, 0.6835389);
const PAINT_MG1: f32 = 0.0594970;
const PAINT_MB0: vec4<f32> = vec4<f32>(0.9537591, 0.3846895, 0.0286199, 0.0104629);
const PAINT_MB1: f32 = 0.0144593;
const PAINT_WR0: vec4<f32> = vec4<f32>(0.0382149, -0.1241112, -0.2177113, 0.3307818);
const PAINT_WR1: f32 = 0.9728257;
const PAINT_WG0: vec4<f32> = vec4<f32>(-0.0754528, 0.1190480, 0.8992253, 0.0988971);
const PAINT_WG1: f32 = -0.0417175;
const PAINT_WB0: vec4<f32> = vec4<f32>(1.0052110, 0.1139055, -0.0685363, -0.0364070);
const PAINT_WB1: f32 = -0.0141732;

struct PaintSpectrum {
    lo: vec4<f32>,
    hi: f32,
    residual: vec3<f32>,
    strength: f32,
}

fn paint_ks_of4(refl: vec4<f32>) -> vec4<f32> {
    return 0.5 * (vec4<f32>(1.0) / refl + refl) - vec4<f32>(1.0);
}

fn paint_ks_of1(refl: f32) -> f32 {
    return 0.5 * (1.0 / refl + refl) - 1.0;
}

fn paint_refl_of4(ks: vec4<f32>) -> vec4<f32> {
    let k = max(ks, vec4<f32>(0.0));
    return vec4<f32>(1.0) / (vec4<f32>(1.0) + k + sqrt(k * (k + 2.0)));
}

fn paint_refl_of1(ks: f32) -> f32 {
    let k = max(ks, 0.0);
    return 1.0 / (1.0 + k + sqrt(k * (k + 2.0)));
}

fn paint_project(r0: vec4<f32>, r1: f32) -> vec3<f32> {
    return vec3<f32>(
        dot(PAINT_WR0, r0) + PAINT_WR1 * r1,
        dot(PAINT_WG0, r0) + PAINT_WG1 * r1,
        dot(PAINT_WB0, r0) + PAINT_WB1 * r1,
    );
}

fn paint_srgb_to_ks(c_in: vec3<f32>) -> PaintSpectrum {
    let c = clamp(c_in, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = max(c.r * PAINT_MR0 + c.g * PAINT_MG0 + c.b * PAINT_MB0, vec4<f32>(PAINT_FLOOR));
    let hi = max(c.r * PAINT_MR1 + c.g * PAINT_MG1 + c.b * PAINT_MB1, PAINT_FLOOR);
    let strength = max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), PAINT_FLOOR);
    return PaintSpectrum(paint_ks_of4(lo), paint_ks_of1(hi), c_in - c, strength);
}

fn paint_ks_to_srgb(lo: vec4<f32>, hi: f32, residual: vec3<f32>) -> vec3<f32> {
    return paint_project(paint_refl_of4(lo), paint_refl_of1(hi)) + residual;
}

fn paint_mix_working(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> {
    return paint_mix_by_share(a, b, t, 0.0);
}

fn paint_mix_by_share(a: vec3<f32>, b: vec3<f32>, t: f32, linear_shares: f32) -> vec3<f32> {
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
    let wa = pa.strength * (1.0 - t) * mix(1.0 - t, 1.0, linear_shares);
    let wb = pb.strength * t * mix(t, 1.0, linear_shares);
    let inv = 1.0 / (wa + wb);
    return paint_ks_to_working((pa.lo * wa + pb.lo * wb) * inv, (pa.hi * wa + pb.hi * wb) * inv, (pa.residual * wa + pb.residual * wb) * inv);
}

fn paint_working_to_ks(c: vec3<f32>) -> PaintSpectrum {
    return paint_srgb_to_ks(select(working_to_srgb(c), c, WORKING_SPACE == 0u));
}

fn paint_ks_to_working(lo: vec4<f32>, hi: f32, residual: vec3<f32>) -> vec3<f32> {
    let s = paint_ks_to_srgb(lo, hi, residual);
    return select(working_from_srgb(s), s, WORKING_SPACE == 0u);
}
