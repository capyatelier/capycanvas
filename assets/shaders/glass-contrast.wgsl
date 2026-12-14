const GLASS_CONTRAST_L: vec3<f32> = vec3<f32>(0.2104542553, 0.7936177850, -0.0040720468);
const GLASS_CONTRAST_A: vec3<f32> = vec3<f32>(1.9779984951, -2.4285922050, 0.4505937099);
const GLASS_CONTRAST_B: vec3<f32> = vec3<f32>(0.0259040371, 0.7827717662, -0.8086757660);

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
    toward: f32,
    away: f32,
};

fn glass_contrast_spread() -> GlassContrastSpread {
    return GlassContrastSpread(1e9, -1e9, 1e9, 1e9);
}

fn glass_contrast_include(spread: GlassContrastSpread, resting: f32, rule: vec4<f32>, limit: f32) -> GlassContrastSpread {
    return GlassContrastSpread(
        min(spread.low, resting),
        max(spread.high, resting),
        min(spread.toward, abs(glass_contrast_moved(resting, rule, true, limit) - resting)),
        min(spread.away, abs(glass_contrast_moved(resting, rule, false, limit) - resting)),
    );
}

fn glass_contrast_settled(resting: f32, rule: vec4<f32>, limit: f32) -> f32 {
    if rule.w < 0.0 && resting == rule.z {
        return -1.0;
    }
    if rule.w > 0.0 && resting >= limit {
        return 1.0;
    }
    return 0.0;
}

fn glass_contrast_fixed_direction(rule: vec4<f32>, kind: f32) -> f32 {
    if kind > 1.5 || (rule.w > 0.0 && abs(rule.y) - rule.w >= rule.z) {
        return select(-1.0, 1.0, rule.w > 0.0);
    }
    return 0.0;
}

fn glass_contrast_clears(rgb: vec3<f32>, rule: vec4<f32>) -> bool {
    let edge = rule.x + glass_contrast_side(rule) * abs(rule.y);
    if rule.y > 0.0 {
        let low = (edge + 0.0040720468) / 1.0040720403;
        return min(min(rgb.r, rgb.g), rgb.b) >= low * low * low;
    }
    let high = max(edge, 0.0) / 1.0040720403;
    return max(max(rgb.r, rgb.g), rgb.b) <= high * high * high;
}

fn glass_contrast_direction(spread: GlassContrastSpread, rule: vec4<f32>, limit: f32) -> f32 {
    if rule.w == 0.0 || spread.low > spread.high {
        return 0.0;
    }
    let step = abs(rule.w);
    let toward_fits = spread.low - step >= rule.z;
    let away_fits = spread.high + step <= limit;
    var toward: bool;
    if rule.w > 0.0 {
        toward = toward_fits || (!away_fits && spread.toward >= spread.away);
    } else {
        toward = !away_fits && (toward_fits || spread.toward > spread.away);
    }
    return select(-1.0, 1.0, toward);
}

fn glass_contrast_body(linear_srgb: vec3<f32>, rule: vec4<f32>, chroma_falloff: f32, chroma_cut: f32, direction: f32, limit: f32) -> vec3<f32> {
    let rgb = clamp(linear_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    if direction == 0.0 && chroma_cut == 0.0 && glass_contrast_clears(rgb, rule) {
        return rgb;
    }
    let roots = glass_contrast_roots(rgb);
    let base = dot(roots, GLASS_CONTRAST_L);
    let side = glass_contrast_side(rule);
    let own = side * (base - rule.x);
    var depth = max(own, abs(rule.y));
    if direction != 0.0 {
        depth = glass_contrast_moved(depth, rule, direction > 0.0, limit);
    }
    if depth == own && chroma_cut == 0.0 {
        return rgb;
    }
    let lightness = rule.x + side * depth;
    let keep = min(clamp(1.0 - abs(lightness - base) / chroma_falloff, 0.0, 1.0), 1.0 - chroma_cut);
    let a = dot(roots, GLASS_CONTRAST_A) * keep;
    let b = dot(roots, GLASS_CONTRAST_B) * keep;
    let grey = vec3<f32>(lightness * lightness * lightness);
    let reach = glass_contrast_linear(lightness, a, b) - grey;
    let room = select(grey / max(-reach, vec3<f32>(1e-6)), (vec3<f32>(1.0) - grey) / max(reach, vec3<f32>(1e-6)), reach > vec3<f32>(0.0));
    return clamp(grey + reach * clamp(min(min(room.x, room.y), room.z), 0.0, 1.0), vec3<f32>(0.0), vec3<f32>(1.0));
}
