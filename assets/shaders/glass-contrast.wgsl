const GLASS_CONTRAST_L: vec3<f32> = vec3<f32>(0.2104542553, 0.7936177850, -0.0040720468);
const GLASS_CONTRAST_A: vec3<f32> = vec3<f32>(1.9779984951, -2.4285922050, 0.4505937099);
const GLASS_CONTRAST_B: vec3<f32> = vec3<f32>(0.0259040371, 0.7827717662, -0.8086757660);
const GLASS_CONTRAST_GAMUT_KNEE: f32 = 0.8;
const GLASS_CONTRAST_GAMUT_LIMIT: f32 = 0.95;
const GLASS_CONTRAST_MAX_GAIN: f32 = 1.5;

fn glass_contrast_roots(linear_srgb: vec3<f32>) -> vec3<f32> {
    let rgb = clamp(linear_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let lms = vec3<f32>(
        dot(rgb, vec3<f32>(0.4122214708, 0.5363325363, 0.0514459929)),
        dot(rgb, vec3<f32>(0.2119034982, 0.6806995451, 0.1073969566)),
        dot(rgb, vec3<f32>(0.0883024619, 0.2817188376, 0.6299787005)),
    );
    return select(vec3<f32>(0.0), pow(max(lms, vec3<f32>(1e-30)), vec3<f32>(1.0 / 3.0)), lms > vec3<f32>(0.0));
}

fn glass_contrast_linear(lightness: f32, a: f32, b: f32) -> vec3<f32> {
    let roots = vec3<f32>(
        lightness + 0.3963377774 * a + 0.2158037573 * b,
        lightness - 0.1055613458 * a - 0.0638541728 * b,
        lightness - 0.0894841775 * a - 1.2914855480 * b,
    );
    let lms = roots * roots * roots;
    return vec3<f32>(
        dot(lms, vec3<f32>(4.0767416621, -3.3077115913, 0.2309699292)),
        dot(lms, vec3<f32>(-1.2684380046, 2.6097574011, -0.3413193965)),
        dot(lms, vec3<f32>(-0.0041960863, -0.7034186147, 1.7076147010)),
    );
}

fn glass_contrast_side(rule: vec4<f32>) -> f32 {
    return select(-1.0, 1.0, rule.y > 0.0);
}

fn glass_contrast_limit(rule: vec4<f32>, headroom: f32) -> f32 {
    return select(rule.x, 1.0 - rule.x, rule.y > 0.0) - headroom;
}

fn glass_contrast_resting(lightness: f32, rule: vec4<f32>) -> f32 {
    return max(glass_contrast_side(rule) * (lightness - rule.x), abs(rule.y));
}

fn glass_contrast_moved(resting: f32, rule: vec4<f32>, toward: bool, limit: f32) -> f32 {
    return min(max(resting + select(1.0, -1.0, toward) * abs(rule.w), rule.z), limit);
}

struct GlassContrastSpread {
    low: f32,
    high: f32,
};

struct GlassContrastStepBlend {
    stepped: bool,
    toward_weight: f32,
};

fn glass_contrast_encode_step(toward_weight: f32) -> f32 {
    return 1.0 + clamp(toward_weight, 0.0, 1.0);
}

fn glass_contrast_decode_step(direction: f32) -> GlassContrastStepBlend {
    return GlassContrastStepBlend(direction > 0.0, clamp(direction - 1.0, 0.0, 1.0));
}

fn glass_contrast_spread() -> GlassContrastSpread {
    return GlassContrastSpread(1e9, -1e9);
}

fn glass_contrast_include(spread: GlassContrastSpread, resting: f32) -> GlassContrastSpread {
    return GlassContrastSpread(min(spread.low, resting), max(spread.high, resting));
}

fn glass_contrast_settled(resting: f32, rule: vec4<f32>, limit: f32) -> f32 {
    if rule.w < 0.0 && resting <= rule.z {
        return glass_contrast_encode_step(0.0);
    }
    if rule.w > 0.0 && resting >= limit {
        return glass_contrast_encode_step(1.0);
    }
    return 0.0;
}

fn glass_contrast_fixed_direction(rule: vec4<f32>, kind: f32) -> f32 {
    if kind > 1.5 || (rule.w > 0.0 && abs(rule.y) - rule.w >= rule.z) {
        return glass_contrast_encode_step(select(0.0, 1.0, rule.w > 0.0));
    }
    return 0.0;
}

fn glass_contrast_direction(spread: GlassContrastSpread, rule: vec4<f32>, limit: f32) -> f32 {
    if rule.w == 0.0 || spread.low > spread.high {
        return 0.0;
    }
    let step = abs(rule.w);
    let toward_fit = clamp((spread.low - rule.z) / step, 0.0, 1.0);
    let away_fit = clamp((limit - spread.high) / step, 0.0, 1.0);
    let toward_weight = select(
        smoothstep(0.0, 1.0, toward_fit - away_fit),
        1.0 - smoothstep(0.0, 1.0, away_fit - toward_fit),
        rule.w > 0.0,
    );
    return glass_contrast_encode_step(toward_weight);
}

fn glass_contrast_paper_t(q: vec2<f32>, paper_x: vec4<f32>, paper_y: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(dot(q, paper_x.xy) + paper_x.z + 0.5, dot(q, paper_y.xy) + paper_y.z + 0.5);
}

fn glass_contrast_paper_quad_state(
    t00: vec2<f32>,
    t10: vec2<f32>,
    t01: vec2<f32>,
    t11: vec2<f32>,
    half: vec2<f32>,
) -> i32 {
    if any(half <= vec2<f32>(0.0)) {
        return 0;
    }
    let lo = min(min(t00, t10), min(t01, t11));
    let hi = max(max(t00, t10), max(t01, t11));
    if any(hi + half <= vec2<f32>(0.0)) || any(lo - half >= vec2<f32>(1.0)) {
        return 0;
    }
    if all(lo + half >= vec2<f32>(1.0)) && all(hi - half <= vec2<f32>(0.0)) {
        return 2;
    }
    return 1;
}

fn glass_contrast_surround_weight_t(t: vec2<f32>, half: vec2<f32>) -> f32 {
    let lo = clamp(t + half, vec2<f32>(0.0), vec2<f32>(1.0));
    let hi = clamp(t - half, vec2<f32>(0.0), vec2<f32>(1.0));
    let c = lo * lo * (3.0 - 2.0 * lo) - hi * hi * (3.0 - 2.0 * hi);
    return 1.0 - c.x * c.y;
}

fn glass_contrast_body(linear_srgb: vec3<f32>, rule: vec4<f32>, chroma_falloff: f32, chroma_cut: f32, direction: f32, step_weight: f32, limit: f32) -> vec3<f32> {
    let roots = glass_contrast_roots(linear_srgb);
    let base = dot(roots, GLASS_CONTRAST_L);
    let side = glass_contrast_side(rule);
    var depth = glass_contrast_resting(base, rule);
    let blend = glass_contrast_decode_step(direction);
    if blend.stepped {
        var moved = glass_contrast_moved(depth, rule, false, limit);
        if blend.toward_weight > 0.0 {
            moved = mix(moved, glass_contrast_moved(depth, rule, true, limit), blend.toward_weight);
        }
        depth = mix(depth, moved, step_weight);
    }
    let lightness = rule.x + side * depth;
    let ratio = lightness / max(base, 1e-4);
    let keep = min(clamp(1.0 - abs(lightness - base) / chroma_falloff, 0.0, 1.0), 1.0 - chroma_cut * step_weight) * min(ratio, GLASS_CONTRAST_MAX_GAIN) * min(0.5 + 0.5 * ratio, 1.0);
    let a = dot(roots, GLASS_CONTRAST_A) * keep;
    let b = dot(roots, GLASS_CONTRAST_B) * keep;
    let grey = vec3<f32>(lightness * lightness * lightness);
    let reach = glass_contrast_linear(lightness, a, b) - grey;
    let room = select(grey / max(-reach, vec3<f32>(1e-6)), (vec3<f32>(1.0) - grey) / max(reach, vec3<f32>(1e-6)), reach > vec3<f32>(0.0));
    let fit = min(min(room.x, room.y), room.z);
    let over = max(1.0 - GLASS_CONTRAST_GAMUT_KNEE * fit, 0.0);
    return clamp(grey + reach * (1.0 - over * over / (over + (GLASS_CONTRAST_GAMUT_LIMIT - GLASS_CONTRAST_GAMUT_KNEE) * fit)), vec3<f32>(0.0), vec3<f32>(1.0));
}
