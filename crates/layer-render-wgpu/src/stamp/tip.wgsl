fn eval_tip(local: vec2<f32>, lod: f32, edge: f32, no_aa: bool) -> f32 {
    if lod < 0.0 {
        let r2 = dot(local, local);
        if r2 >= 1.0 {
            return 0.0;
        }
        let solid = max(1.0 - edge, 0.0);
        if r2 <= solid * solid {
            return 1.0;
        }
        return clamp((1.0 - sqrt(r2)) / edge, 0.0, 1.0);
    }
    if abs(local.x) >= 1.0 || abs(local.y) >= 1.0 {
        return 0.0;
    }
    if edge < 0.0 && dot(local, local) >= 1.0 {
        return 0.0;
    }
    let layers = max(textureNumLayers(tip_tex), 1u);
    let layer = min(u32(max(edge, 0.0) + 0.5), layers - 1u);
    let cov = textureSampleLevel(tip_tex, tip_sampler, local * 0.5 + vec2<f32>(0.5), layer, lod).r;
    if no_aa {
        return select(0.0, 1.0, cov >= 0.5);
    }
    return cov;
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
        default: { return select(s + (1.0 - s) * w, 1.0, w >= 1.0); }
    }
}
