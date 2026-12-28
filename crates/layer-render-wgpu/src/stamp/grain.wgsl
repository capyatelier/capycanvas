const GRAIN_MODE_CONTACT: u32 = 25u;

fn contact_smoothstep01(x: f32) -> f32 {
    let u = clamp(x, 0.0, 1.0);
    return u * u * (3.0 - 2.0 * u);
}

fn apply_grain_contact(
    tip: f32,
    off: f32,
    load: f32,
    edge_softness: f32,
    rim_relief: f32,
    rim_fade: f32,
) -> f32 {
    if tip <= 0.0 {
        return 0.0;
    }
    let r = rim_relief * (1.0 - tip);
    let num = 0.5 * load - r + (1.0 + 0.25 * r) * off;
    if num <= 0.0 {
        return 0.0;
    }
    let x = num / max(edge_softness, 1e-4);
    let rim = clamp(tip / max(rim_fade, 1e-4), 0.0, 1.0);
    return contact_smoothstep01(x) * rim;
}

fn contact_top(b: f32, interior_streaks: f32) -> f32 {
    return clamp(1.0 - interior_streaks * (1.0 - b), 0.0, 1.0);
}

fn adjust_grain(raw: f32, brightness: f32, contrast: f32, invert: bool) -> f32 {
    let inv = select(raw, 1.0 - raw, invert);
    let c = select(1.0 + contrast, 1.0 / max(1.0 - contrast * 0.9, 0.05), contrast > 0.0);
    return clamp((inv - 0.5) * c + 0.5 + brightness, 0.0, 1.0);
}

fn sample_grain_texel(uv: vec2<f32>, lod: f32, sharp: bool, base: vec2<u32>, max_lvl: u32) -> vec4<f32> {
    if !sharp { return textureSampleLevel(grain_tex, grain_sampler, uv, lod); }
    if base.x > 256u || base.y > 256u {
        let lvl = min(u32(max(lod, 0.0)), max_lvl);
        let dim = max(base >> vec2<u32>(lvl), vec2<u32>(1u));
        let p = clamp(vec2<i32>(trunc(fract(uv) * vec2<f32>(dim))), vec2<i32>(0), vec2<i32>(dim) - vec2<i32>(1));
        return textureLoad(grain_tex, p, i32(lvl));
    }
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, 0.0);
    let n = fract(sin(dot(floor(1024.0 * uv), vec2<f32>(12.9898, 78.233))) * 43758.547) - 0.5;
    return vec4<f32>(clamp(raw.r + 0.22 * n, 0.0, 1.0), raw.gba);
}

fn sample_grain_raw(uv: vec2<f32>, lod: f32, sharp: bool, base: vec2<u32>, max_lvl: u32) -> f32 {
    return sample_grain_texel(uv, lod, sharp, base, max_lvl).r;
}

fn grain_burn(a: f32, g: f32) -> f32 {
    return select(select(1.0 - min(1.0, (1.0 - a) / g), 0.0, g <= 0.0), 1.0, a >= 1.0);
}

fn grain_dodge(a: f32, g: f32) -> f32 {
    return min(1.0, a / max(1.0 - g, 1.0 / 16384.0));
}

fn apply_grain_mode(tip: f32, g: f32, depth: f32, mode_in: u32) -> f32 {
    if (mode_in & 32u) != 0u { return apply_grain_ordered(tip, g, depth, mode_in & 31u); }
    return apply_grain_plain(tip, g, depth, mode_in & 31u);
}

fn eval_grain_mode(
    tip: f32,
    g: f32,
    depth: f32,
    softness: f32,
    streaks: f32,
    contact_params: vec4<f32>,
    paper_q: f32,
    mode_in: u32,
    ordered: bool,
) -> vec2<f32> {
    let mode = mode_in & 31u;
    if ordered {
        return vec2<f32>(apply_grain_ordered(tip, g, depth, mode), 1.0);
    }
    if mode == GRAIN_MODE_CONTACT {
        if contact_black_gap(g) {
            return vec2<f32>(0.0, 1.0);
        }
        let off = contact_offset(g, contact_params.x, paper_q);
        let m = apply_grain_contact(tip, off, depth, softness, contact_params.y, contact_params.z);
        if m <= 0.0 {
            return vec2<f32>(0.0, 1.0);
        }
        return vec2<f32>(m, contact_top(g, streaks));
    }
    return vec2<f32>(apply_grain_plain(tip, g, depth, mode), 1.0);
}

fn apply_grain_ordered(tip: f32, g: f32, depth: f32, mode: u32) -> f32 {
    if tip <= 0.0 { return 0.0; }
    let d = clamp(depth, 0.0, 1.0);
    switch mode {
        case 2u: { return clamp(12.0 * tip * d - g, 0.0, 1.0); }
        case 3u: { let v = 12.0 * tip * d; return clamp(max(v * (1.0 - g), clamp(v - g, 0.0, 1.0)), 0.0, 1.0); }
        default: {}
    }
    if d <= 0.0 { return tip; }
    var z = tip;
    switch mode {
        case 0u: { return tip * mix(1.0, g, d); }
        case 1u: { z = max(tip - g, 0.0); }
        case 5u: { z = grain_burn(tip, g); }
        case 6u: { z = grain_dodge(tip, g); }
        case 7u: { let t = 2.0 * tip - 1.0; z = select(g + t - g * t, g * 2.0 * tip, tip <= 0.5); }
        case 8u: { z = min(tip, g); }
        case 9u: {
            let b = select(min(tip / max(2.0 - 2.0 * g, 1.0 / 16384.0), 1.0),
                1.0 - min((1.0 - tip) / max(2.0 * g, 1.0 / 16384.0), 1.0), g < 0.5);
            z = step(0.5, b);
        }
        case 11u: { z = g + tip * (1.0 - g); }
        case 12u: { z = max(0.0, tip + g - 1.0); }
        case 13u: { z = max(tip, g); }
        case 14u: { z = abs(tip - g); }
        case 15u: { z = min(1.0, tip / max(g, 1.0 / 16384.0)); }
        case 16u: { z = tip + g - tip * g; }
        case 17u: { z = min(tip + g, 1.0); }
        case 18u: { z = tip + g - 2.0 * tip * g; }
        case 19u: { let t = 2.0 * g - 1.0; z = select(tip + t - tip * t, tip * 2.0 * g, g <= 0.5); }
        case 20u: { let k = 0.5 * tip + 0.25; z = select(1.0 - 2.0 * (1.0 - g) * (1.0 - k), 2.0 * g * k, g < 0.5); }
        case 21u: { z = select(grain_dodge(tip, 2.0 * (g - 0.5)), grain_burn(tip, 2.0 * g), g <= 0.5); }
        case 22u: { z = tip + 2.0 * g - 1.0; }
        case 23u: { z = select(max(tip, 2.0 * g - 1.0), min(tip, 2.0 * g), g <= 0.5); }
        default: { return tip; }
    }
    return mix(tip, clamp(z, 0.0, 1.0), d);
}

fn apply_grain_plain(tip: f32, g: f32, depth: f32, mode: u32) -> f32 {
    if tip <= 0.0 { return 0.0; }
    let d = clamp(depth, 0.0, 1.0);
    if d <= 0.0 { return tip; }
    var z = tip;
    switch mode {
        case 1u: { return clamp(tip - (1.0 - g) * d, 0.0, 1.0); }
        case 2u: { return clamp(tip * (1.0 + 4.0 * d) - (1.0 - g) * (4.0 * d), 0.0, 1.0); }
        case 3u: { return clamp(tip * (1.0 + 2.0 * d) - (1.0 - g) * d, 0.0, 1.0); }
        case 4u: { return clamp(mix(tip, tip * g, d * clamp(1.0 - abs(2.0 * tip - 1.0), 0.0, 1.0)), 0.0, 1.0); }
        case 5u: { z = grain_burn(tip, g); }
        case 6u: { z = select(1.0, tip / (1.0 - g), 1.0 - g > tip); }
        case 7u: { z = select(1.0 - 2.0 * (1.0 - tip) * (1.0 - g), 2.0 * tip * g, tip < 0.5); }
        case 8u: { z = min(tip, g); }
        case 9u: { z = select(0.0, 1.0, tip + g >= 1.0); }
        case 10u: { return select(tip * (1.0 - d), tip, tip >= (1.0 - g) * d); }
        default: { return tip * mix(1.0, g, d); }
    }
    return clamp(mix(tip, z, d), 0.0, 1.0);
}

fn eval_cubic_anchors(anchors: vec4<f32>, r: f32) -> f32 {
    let u = clamp(r, 0.0, 1.0) * 3.0;
    let l0 = -(u - 1.0) * (u - 2.0) * (u - 3.0) * (1.0 / 6.0);
    let l1 = u * (u - 2.0) * (u - 3.0) * 0.5;
    let l2 = -u * (u - 1.0) * (u - 3.0) * 0.5;
    let l3 = u * (u - 1.0) * (u - 2.0) * (1.0 / 6.0);
    return clamp(dot(anchors, vec4<f32>(l0, l1, l2, l3)), 0.0, 1.0);
}

fn enough_paint(laid: f32) -> f32 { return min(laid / 0.015686275, 1.0); }

fn apply_alpha_threshold(a: f32, thresh: f32, no_aa: bool) -> f32 {
    let clamped = clamp(a, 0.0, 1.0);
    if thresh <= 0.0 {
        return clamped;
    }
    if no_aa {
        return select(0.0, clamped, clamped >= thresh);
    }
    let width = min(0.04, max(thresh * 0.5, 1e-4));
    let low = max(thresh - width, 0.0);
    let high = min(thresh + width, 1.0);
    return clamp(clamped * smoothstep(low, high, clamped), 0.0, 1.0);
}

fn pool_ordered(a: f32, e: f32) -> f32 {
    if a <= 0.0 || e <= 0.0 { return a; }
    let x = 4.5 * a;
    let x2 = x * x;
    let p = select(
        (1.0 - abs(sin(x) / x)) / max(a, 1e-6),
        4.5 * x * (1.0 / 6.0 - x2 / 120.0 + x2 * x2 / 5040.0),
        x < 0.5,
    );
    return clamp(a * mix(1.0, p, e), 0.0, 1.0);
}
