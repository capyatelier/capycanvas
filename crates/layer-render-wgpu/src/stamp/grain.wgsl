fn adjust_grain(raw: f32, brightness: f32, contrast: f32, invert: bool) -> f32 {
    let inv = select(raw, 1.0 - raw, invert);
    let c = select(1.0 + contrast, 1.0 / max(1.0 - contrast * 0.9, 0.05), contrast > 0.0);
    return clamp((inv - 0.5) * c + 0.5 + brightness, 0.0, 1.0);
}

fn apply_grain_mode(tip: f32, g: f32, depth: f32, mode: u32) -> f32 {
    if tip <= 0.0 {
        return 0.0;
    }
    let d = clamp(depth, 0.0, 1.0);
    if d <= 0.0 {
        return tip;
    }
    switch mode {
        case 1u: {
            return clamp(tip - (1.0 - g) * d, 0.0, 1.0);
        }
        case 2u: {
            return clamp(tip * (1.0 + 4.0 * d) - (1.0 - g) * (4.0 * d), 0.0, 1.0);
        }
        case 3u: {
            return clamp(tip * (1.0 + 2.0 * d) - (1.0 - g) * d, 0.0, 1.0);
        }
        case 4u: {
            let edge = clamp(1.0 - abs(2.0 * tip - 1.0), 0.0, 1.0);
            return clamp(mix(tip, tip * g, d * edge), 0.0, 1.0);
        }
        case 5u: {
            let inv = 1.0 - tip;
            var burned = 0.0;
            if tip >= 1.0 {
                burned = 1.0;
            } else if g > inv {
                burned = 1.0 - inv / g;
            }
            return clamp(mix(tip, burned, d), 0.0, 1.0);
        }
        case 6u: {
            let inv_g = 1.0 - g;
            var dodged = 1.0;
            if inv_g > tip {
                dodged = tip / inv_g;
            }
            return clamp(mix(tip, dodged, d), 0.0, 1.0);
        }
        case 7u: {
            let ov = select(1.0 - 2.0 * (1.0 - tip) * (1.0 - g), 2.0 * tip * g, tip < 0.5);
            return clamp(mix(tip, ov, d), 0.0, 1.0);
        }
        case 8u: {
            return clamp(mix(tip, min(tip, g), d), 0.0, 1.0);
        }
        case 9u: {
            let hm = select(0.0, 1.0, tip + g >= 1.0);
            return clamp(mix(tip, hm, d), 0.0, 1.0);
        }
        case 10u: {
            let th = (1.0 - g) * d;
            return select(tip * (1.0 - d), tip, tip >= th);
        }
        default: {
            return tip * mix(1.0, g, d);
        }
    }
}

fn eval_cubic_anchors(anchors: vec4<f32>, r: f32) -> f32 {
    let u = clamp(r, 0.0, 1.0) * 3.0;
    let l0 = -(u - 1.0) * (u - 2.0) * (u - 3.0) * (1.0 / 6.0);
    let l1 = u * (u - 2.0) * (u - 3.0) * 0.5;
    let l2 = -u * (u - 1.0) * (u - 3.0) * 0.5;
    let l3 = u * (u - 1.0) * (u - 2.0) * (1.0 / 6.0);
    return clamp(dot(anchors, vec4<f32>(l0, l1, l2, l3)), 0.0, 1.0);
}
