const JOIN_MULTIPLY: u32 = 1u;
const JOIN_WASH: u32 = 2u;
const JOIN_NORMAL: u32 = 7u;
const JOIN_DARKEN: u32 = 8u;
const JOIN_LIGHTEN: u32 = 9u;
const JOIN_LINEAR_BURN: u32 = 10u;
const JOIN_COLOR_BURN: u32 = 11u;
const JOIN_COLOR_DODGE: u32 = 12u;
const JOIN_OVERLAY: u32 = 13u;
const JOIN_HARD_MIX: u32 = 14u;
const JOIN_DIFFERENCE: u32 = 15u;
const JOIN_DIVIDE: u32 = 16u;
const JOIN_LINEAR_HEIGHT: u32 = 17u;
const JOIN_LINEAR_LIGHT: u32 = 18u;

fn damp_increase(m: f32, j: f32) -> f32 {
    return min(m, j) + enough_paint(m) * max(j - m, 0.0);
}

fn second_coverage(p_in: f32, s_in: f32, role: u32, k_in: f32) -> f32 {
    let p = clamp(p_in, 0.0, 1.0);
    let s = clamp(s_in, 0.0, 1.0);
    let k = clamp(k_in, 0.0, 1.0);
    if k <= 0.0 { return p; }
    if role == JOIN_NORMAL {
        return clamp(p + k * s * (1.0 - p), 0.0, 1.0);
    }
    if p <= 0.0 { return 0.0; }
    switch role {
        case 1u: { return apply_grain_ordered(p, s, k, 0u); }
        case 2u: { return mix(p, min(min(p, s), saturate(3.0 * p + s - 1.0)), k); }
        case 8u: { return mix(p, apply_grain_ordered(p, s, 1.0, 8u), k); }
        case 9u: { return mix(p, damp_increase(p, apply_grain_ordered(p, s, 1.0, 13u)), k); }
        case 10u: { return mix(p, apply_grain_ordered(p, s, 1.0, 12u), k); }
        case 11u: { return mix(p, apply_grain_ordered(p, s, 1.0, 5u), k); }
        case 12u: { return mix(p, damp_increase(p, apply_grain_ordered(p, s, 1.0, 6u)), k); }
        case 13u: { return mix(p, apply_grain_ordered(p, s, 1.0, 7u), k); }
        case 14u: { return mix(p, damp_increase(p, select(0.0, 1.0, p + s >= 1.0)), k); }
        case 15u: { return mix(p, damp_increase(p, apply_grain_ordered(p, s, 1.0, 14u)), k); }
        case 16u: { return mix(p, damp_increase(p, apply_grain_ordered(p, s, 1.0, 15u)), k); }
        case 17u: { return mix(p, min(1.0, p * (2.0 - s)), k); }
        case 18u: { return mix(p, damp_increase(p, apply_grain_ordered(p, s, 1.0, 22u)), k); }
        default: { return p; }
    }
}
