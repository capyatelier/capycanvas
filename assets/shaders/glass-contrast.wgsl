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

fn glass_contrast_limit(rule: vec4<f32>) -> f32 {
    return select(rule.x, 1.0 - rule.x, rule.y > 0.0);
}

fn glass_contrast_resting(lightness: f32, rule: vec4<f32>) -> f32 {
    return max(glass_contrast_side(rule) * (lightness - rule.x), abs(rule.y));
}

fn glass_contrast_moved(resting: f32, rule: vec4<f32>, toward: bool) -> f32 {
    let step = abs(rule.w);
    if toward {
        return max(resting - step, rule.z);
    }
    return min(max(resting + step, rule.z), glass_contrast_limit(rule));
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

fn glass_contrast_include(spread: GlassContrastSpread, resting: f32, rule: vec4<f32>) -> GlassContrastSpread {
    return GlassContrastSpread(
        min(spread.low, resting),
        max(spread.high, resting),
        min(spread.toward, abs(glass_contrast_moved(resting, rule, true) - resting)),
        min(spread.away, abs(glass_contrast_moved(resting, rule, false) - resting)),
    );
}

fn glass_contrast_settled(resting: f32, rule: vec4<f32>) -> f32 {
    if rule.w < 0.0 && resting == rule.z {
        return -1.0;
    }
    if rule.w > 0.0 && resting == glass_contrast_limit(rule) {
        return 1.0;
    }
    return 0.0;
}

fn glass_contrast_always_toward(rule: vec4<f32>) -> bool {
    return rule.w > 0.0 && abs(rule.y) - rule.w >= rule.z;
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

fn glass_contrast_direction(spread: GlassContrastSpread, rule: vec4<f32>) -> f32 {
    if rule.w == 0.0 || spread.low > spread.high {
        return 0.0;
    }
    let step = abs(rule.w);
    let toward_fits = spread.low - step >= rule.z;
    let away_fits = spread.high + step <= glass_contrast_limit(rule);
    var toward: bool;
    if rule.w > 0.0 {
        toward = toward_fits || (!away_fits && spread.toward >= spread.away);
    } else {
        toward = !away_fits && (toward_fits || spread.toward > spread.away);
    }
    return select(-1.0, 1.0, toward);
}

fn glass_contrast_body(linear_srgb: vec3<f32>, rule: vec4<f32>, chroma_falloff: f32, direction: f32) -> vec3<f32> {
    let rgb = clamp(linear_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    if direction == 0.0 && glass_contrast_clears(rgb, rule) {
        return rgb;
    }
    let roots = glass_contrast_roots(rgb);
    let base = dot(roots, GLASS_CONTRAST_L);
    let side = glass_contrast_side(rule);
    let own = side * (base - rule.x);
    var depth = max(own, abs(rule.y));
    if direction != 0.0 {
        depth = glass_contrast_moved(depth, rule, direction > 0.0);
    }
    if depth == own {
        return rgb;
    }
    let lightness = rule.x + side * depth;
    let keep = clamp(1.0 - abs(lightness - base) / chroma_falloff, 0.0, 1.0);
    let a = dot(roots, GLASS_CONTRAST_A) * keep;
    let b = dot(roots, GLASS_CONTRAST_B) * keep;
    for (var i = 0u; i < 6u; i++) {
        let scale = select(select(select(select(select(0.1, 0.25, i == 4u), 0.4, i == 3u), 0.6, i == 2u), 0.8, i == 1u), 1.0, i == 0u);
        let fitted = glass_contrast_linear(lightness, a * scale, b * scale);
        if all(fitted >= vec3<f32>(-1e-4)) && all(fitted <= vec3<f32>(1.0 + 1e-4)) {
            return clamp(fitted, vec3<f32>(0.0), vec3<f32>(1.0));
        }
    }
    return vec3<f32>(lightness * lightness * lightness);
}
