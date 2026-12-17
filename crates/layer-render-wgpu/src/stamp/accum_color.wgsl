override ACCUM_FAST: bool = false;

fn sample_color_grain_canvas(world: vec2<f32>, flags: u32) -> f32 {
    if ACCUM_FAST {
        let p = world + frame.grain_tile.zw;
        let uv = vec2<f32>(dot(frame.grain_axes.xz, p), dot(frame.grain_axes.yw, p)) / frame.grain_tile.xy;
        let raw = textureSampleLevel(grain_tex, grain_sampler, uv, frame.grain_params.y).r;
        return select(raw, 1.0 - raw, (flags & FLAG_INVERT_GRAIN) != 0u);
    }
    return sample_grain_canvas(world, flags);
}

fn eval_color_grain(
    tip: f32, d: vec2<f32>, canvas_g: f32, extra: DabExtra,
    has_grain: bool, moving_grain: bool, flags: u32, grain_mode: u32,
) -> f32 {
    if ACCUM_FAST { return select(tip, tip * mix(1.0, canvas_g, extra.params.z), has_grain); }
    if tip <= 0.0 || !has_grain { return tip; }
    let goff = select(vec2<f32>(0.0), extra.fade_grain_lod.xy, (flags & FLAG_ORDERED_TIP) != 0u);
    let g = select(canvas_g, sample_grain_moving(d, extra.grain_xform, goff, extra.fade_grain_lod.z, flags), moving_grain);
    return apply_grain_mode(tip, g, extra.params.z, grain_mode);
}

fn step_color(rule: u32, blend_code: u32, state: vec4<f32>, color: vec3<f32>, w_in: f32, cap: f32) -> vec4<f32> {
    let w = clamp(w_in, 0.0, 1.0);
    if w <= 0.0 {
        return state;
    }
    let a = state.a;
    switch rule {
        case 1u: {
            if cap <= a {
                return state;
            }
            let sa = clamp(w * ((cap - a) / (1.0 - a)), 0.0, 1.0);
            let a_next = select(min(cap, a + w * (cap - a)), cap, w >= 1.0);
            return vec4<f32>(state.rgb * (1.0 - sa) + color * sa, a_next);
        }
        case 2u: {
            if w > a {
                return vec4<f32>(state.rgb + color * (w - a), w);
            }
            return state;
        }
        case 3u: {
            let rem = 1.0 - a;
            let sa = clamp(w * rem, 0.0, 1.0);
            let a_next = clamp(a + sa * rem, 0.0, 1.0);
            return vec4<f32>(state.rgb * (1.0 - sa) + color * sa, a_next);
        }
        default: {
            if ACCUM_FAST {
                if (blend_code & 255u) == 1u {
                    let a_next = w + a * (1.0 - w);
                    let rgb_next = state.rgb * (1.0 - w + w * color) + color * (w * (1.0 - a));
                    return vec4<f32>(rgb_next, a_next);
                }
            } else if blend_mode(blend_code) != 0u {
                return blend_composite(vec4<f32>(color * w, w), state, blend_code);
            }
            let a_next = select(clamp(a + (1.0 - a) * w, 0.0, 1.0), 1.0, w >= 1.0);
            return vec4<f32>(state.rgb * (1.0 - w) + color * w, a_next);
        }
    }
}

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let sub_x = job.sub_origin & 0xffffu;
    let sub_y = job.sub_origin >> 16u;
    let blocks_x = job.tile_size >> 4u;
    let bx = wg.y % blocks_x;
    let by = wg.y / blocks_x;
    let lx = bx * 16u + lid.x * 2u;
    let ly = by * 8u + lid.y;
    let gx0 = job.origin_x + lx;
    let gy = job.origin_y + ly;
    if gy >= frame.extent_rule_flags.y || gx0 >= frame.extent_rule_flags.x {
        return;
    }
    let has_p1 = gx0 + 1u < frame.extent_rule_flags.x;
    let pidx0 = job.slot_idx * 4096u + (sub_y + ly) * 64u + (sub_x + lx);
    let rule = frame.extent_rule_flags.z;
    let flags = frame.extent_rule_flags.w;
    let blend_code = frame.blend_params.x;
    let grain_mode = frame.blend_params.y;
    let fresh = (job.flags & 1u) != 0u;
    let has_grain = (flags & FLAG_HAS_GRAIN) != 0u;
    let moving_grain = !ACCUM_FAST && (flags & FLAG_MOVING_GRAIN) != 0u;
    let ordered = (flags & FLAG_ORDERED_TIP) != 0u;
    let tilted = !ordered && (flags & FLAG_TILT_FADE) != 0u;

    let wy = f32(gy) + 0.5;
    let wx0 = f32(gx0) + 0.5;
    var grain0 = 1.0;
    var grain1 = 1.0;
    if has_grain && !moving_grain {
        grain0 = sample_color_grain_canvas(vec2<f32>(wx0, wy), flags);
        if has_p1 {
            grain1 = sample_color_grain_canvas(vec2<f32>(wx0 + 1.0, wy), flags);
        }
    }

    var loaded0 = fresh;
    var loaded1 = fresh;
    var state0 = vec4<f32>(0.0);
    var state1 = vec4<f32>(0.0);
    var dirty0 = false;
    var dirty1 = false;

    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = compact_dabs[i];
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let extra = dab_extras[cd.ay_packed.w];
        let center = cd.c_ax.xy;
        let d0 = vec2<f32>(wx0, wy) - center;
        let loc0 = tip_local(vec2<f32>(wx0, wy), center, ax, ay);
        var tip0 = eval_tip_flags(loc0, extra.params.x, extra.params.y, flags);
        if tilted {
            tip0 *= tilt_fade(d0, extra.fade_grain_lod.xy);
        }
        var m0 = eval_color_grain(tip0, d0, grain0, extra, has_grain, moving_grain, flags, grain_mode);
        if ordered && m0 > 0.0 { m0 = post_ordered_mask(loc0.y, m0, extra.params.x, extra.fade_grain_lod.w, extra.post); }
        if m0 > 0.0 {
            if !loaded0 {
                state0 = load_color_state(pidx0);
                loaded0 = true;
            }
            state0 = step_color(rule, blend_code, state0, extra.color.rgb, extra.params.w * m0, extra.color.w);
            dirty0 = true;
        }
        if has_p1 {
            let loc1 = tip_local(vec2<f32>(wx0 + 1.0, wy), center, ax, ay);
            var tip1 = eval_tip_flags(loc1, extra.params.x, extra.params.y, flags);
            let d1 = d0 + vec2<f32>(1.0, 0.0);
            if tilted {
                tip1 *= tilt_fade(d1, extra.fade_grain_lod.xy);
            }
            var m1 = eval_color_grain(tip1, d1, grain1, extra, has_grain, moving_grain, flags, grain_mode);
            if ordered && m1 > 0.0 { m1 = post_ordered_mask(loc1.y, m1, extra.params.x, extra.fade_grain_lod.w, extra.post); }
            if m1 > 0.0 {
                if !loaded1 {
                    state1 = load_color_state(pidx0 + 1u);
                    loaded1 = true;
                }
                state1 = step_color(rule, blend_code, state1, extra.color.rgb, extra.params.w * m1, extra.color.w);
                dirty1 = true;
            }
        }
    }

    if dirty0 {
        store_color_state(pidx0, state0);
    }
    if dirty1 {
        store_color_state(pidx0 + 1u, state1);
    }
}
