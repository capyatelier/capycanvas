fn ordered_j(x_in: f32) -> f32 {
    let x = clamp(x_in, -1.5, 1.5);
    if x < -0.5 { let u = x + 1.5; return u * u * u / 6.0; }
    if x > 0.5 { let u = 1.5 - x; return 1.0 - u * u * u / 6.0; }
    return 0.5 + 0.75 * x - x * x * x / 3.0;
}

fn eval_tip_flags(local: vec2<f32>, lod: f32, edge: f32, flags: u32) -> f32 {
    if (flags & 64u) == 0u {
        return eval_tip(local, lod, edge, (flags & 8u) != 0u);
    }
    return eval_tip_ordered(local, lod, edge, flags);
}

fn tip_layer(edge: f32) -> u32 {
    let layers = max(textureNumLayers(tip_tex), 1u);
    return min(u32(max(edge, 0.0) + 0.5), layers - 1u);
}

fn apply_tip_no_aa(cov: f32, lod: f32, no_aa: bool) -> f32 {
    if lod >= 0.0 && no_aa {
        return select(0.0, 1.0, cov >= 0.5);
    }
    return cov;
}

fn eval_tip_ordered(local: vec2<f32>, lod: f32, edge: f32, flags: u32) -> f32 {
    let no_aa = (flags & 8u) != 0u;
    if lod < 0.0 {
        let r = -lod;
        let d = length(local) * r;
        let inner = min(edge, 0.999) * r;
        let outer = r + 0.5;
        if no_aa {
            let rim = clamp(r - d + 0.5, 0.0, 1.0);
            return select(min(rim, 1.0 - smoothstep(inner, outer, d)), 0.0, rim <= 0.0);
        }
        let lod_cap = select(5.0, 4.0, (flags & 128u) != 0u);
        let q = 2.0 * (r / 0.797 + 0.70710678);
        let l = clamp(log2(1024.0 / q), 0.0, 2.0 + lod_cap);
        let b = fract(l);
        let t = q * exp2(floor(l)) / 1024.0;
        let e = mix(ordered_j((r - d) / t), ordered_j((r - d) / (2.0 * t)), b);
        let w = sqrt((outer - inner) * (outer - inner) + 5.0 * mix(t * t, 4.0 * t * t, b));
        let m = 0.5 * (inner + outer);
        return min(e, 1.0 - smoothstep(max(0.0, m - 0.5 * w), m + 0.5 * w, d));
    }
    let uv = local * 0.5 + vec2<f32>(0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return 0.0;
    }
    let layer = tip_layer(edge);
    if no_aa {
        let dims = vec2<f32>(textureDimensions(tip_tex, 0));
        let tc = clamp(vec2<i32>(floor(uv * dims)), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));
        return textureLoad(tip_tex, tc, i32(layer), 0).r;
    }
    return textureSampleLevel(tip_tex, tip_sampler, uv, layer, lod).r;
}

fn eval_tip_texel(local: vec2<f32>, lod: f32, edge: f32) -> vec4<f32> {
    if lod < 0.0 {
        let r2 = dot(local, local);
        if r2 >= 1.0 {
            return vec4<f32>(0.0);
        }
        let solid = max(1.0 - edge, 0.0);
        if r2 <= solid * solid {
            return vec4<f32>(1.0, 0.0, 0.0, 0.0);
        }
        return vec4<f32>(round_fade(clamp((1.0 - sqrt(r2)) / edge, 0.0, 1.0), -lod * edge), 0.0, 0.0, 0.0);
    }
    if abs(local.x) >= 1.0 || abs(local.y) >= 1.0 {
        return vec4<f32>(0.0);
    }
    if edge < 0.0 && dot(local, local) >= 1.0 {
        return vec4<f32>(0.0);
    }
    return textureSampleLevel(tip_tex, tip_sampler, local * 0.5 + vec2<f32>(0.5), tip_layer(edge), lod);
}

fn eval_tip(local: vec2<f32>, lod: f32, edge: f32, no_aa: bool) -> f32 {
    return apply_tip_no_aa(eval_tip_texel(local, lod, edge).r, lod, no_aa);
}

fn step_rule(rule: u32, s: f32, w_in: f32, cap: f32) -> f32 {
    let w = clamp(w_in, 0.0, 1.0);
    switch rule {
        case 1u: {
            if cap <= s {
                return s;
            }
            return select(min(cap, s + w * (cap - s)), cap, w >= 1.0);
        }
        case 2u: { return max(s, w); }
        case 3u: {
            let rem = 1.0 - s;
            return s + w * rem * rem;
        }
        case 4u: {
            if cap <= s { return s; }
            let u = clamp(w * ((cap - s) / max(1.0 - s, 1e-6)), 0.0, 1.0);
            return clamp(u + s * (1.0 - u), 0.0, 1.0);
        }
        default: { return select(s + (1.0 - s) * w, 1.0, w >= 1.0); }
    }
}

fn is_contact_cap_rule(rule: u32) -> bool {
    return rule == 0u || rule == 1u || rule == 4u;
}

fn step_scalar_contact(rule: u32, s: f32, w: f32, cap: f32, top: f32, contact: bool) -> f32 {
    let use_cap = contact && is_contact_cap_rule(rule);
    return step_rule(select(rule, 1u, use_cap), s, w, select(cap, cap * top, use_cap));
}

fn step_fractional_cap(s: f32, w_in: f32, c: f32) -> vec2<f32> {
    let w = clamp(w_in, 0.0, 1.0);
    if w <= 0.0 || s >= c {
        return vec2<f32>(s, 0.0);
    }
    let delta = w * (c - s);
    let sa = clamp(delta / max(1.0 - s, 1e-5), 0.0, 1.0);
    let next_s = select(min(c, s + delta), c, w >= 1.0);
    return vec2<f32>(next_s, sa);
}

fn lay_contact(rule: u32, before: f32, s: f32, w: f32, cap: f32, joined: bool) -> f32 {
    if !joined { return step_rule(rule, s, w, cap); }
    return max(s, step_rule(rule, before, w, cap));
}

fn post_ordered_mask(loc_y: f32, m_in: f32, lod: f32, grad_k: f32, post: vec3<f32>, direct: bool) -> f32 {
    var m = m_in;
    if !direct && grad_k > 0.0 {
        let g = 1.0 - grad_k * (1.0 - clamp(loc_y * post.x + 0.5, 0.0, 1.0));
        m *= g * g * g;
    }
    if post.y > 1.0 { m = clamp(post.y * m - post.z, 0.0, 1.0); }
    if !direct && lod < 0.0 { let s = min(-2.0 * lod, 1.0); m *= s * s; }
    return m;
}
