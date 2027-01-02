override ACCUM_DIRECT: bool = false;
override ACCUM_FAST: bool = false;

fn sample_color_grain_canvas(world: vec2<f32>, flags: u32) -> f32 {
    if ACCUM_FAST {
        let uv = canvas_grain_uv(world, frame.grain_tile, frame.grain_axes);
        let raw = textureSampleLevel(grain_tex, grain_sampler, uv, frame.grain_params.y).r;
        return select(raw, 1.0 - raw, (flags & FLAG_INVERT_GRAIN) != 0u);
    }
    return sample_grain_canvas(world, flags);
}

fn eval_color_grain(
    tip: f32, d: vec2<f32>, canvas_g: f32, paper_q: f32, extra: DabExtra,
    has_grain: bool, moving_grain: bool, flags: u32, grain_mode: u32,
    color: ptr<function, vec3<f32>>,
) -> vec2<f32> {
    if ACCUM_FAST { return vec2<f32>(select(tip, tip * mix(1.0, canvas_g, extra.params.z), has_grain), 1.0); }
    if tip <= 0.0 || !has_grain { return vec2<f32>(tip, 1.0); }
    var g = canvas_g;
    var raw = vec4<f32>(0.0);
    if moving_grain {
        let goff = select(extra.post.xy, extra.fade_grain_lod.xy, ACCUM_ORDERED);
        raw = sample_grain_dab_texel(d, extra.grain_xform, goff, extra.fade_grain_lod.z, flags);
        g = adjust_grain(raw.r, frame.grain_params.z, frame.grain_params.w, (flags & FLAG_INVERT_GRAIN) != 0u);
    }
    let gt = eval_grain_mode(
        tip, g, extra.params.z, extra.fade_grain_lod.w, extra.post.z,
        frame.contact_params, paper_q, grain_mode, ACCUM_ORDERED,
    );
    let strip_mode = u32(frame.tip_second_color.w);
    if moving_grain && strip_mode != 0u && gt.x > 0.0 {
        *color = resolve_picture_pigment(strip_mode, raw, *color, flags, extra.hit_id);
    }
    return gt;
}

fn step_color(
    rule: u32, blend_code: u32, state: vec4<f32>, color: vec3<f32>, w_in: f32, cap: f32, ordered: bool,
) -> vec4<f32> {
    let w = clamp(w_in, 0.0, 1.0);
    if w <= 0.0 { return state; }
    let a = state.a;
    switch rule {
        case 1u: {
            if cap <= a { return state; }
            let sa = clamp(w * ((cap - a) / (1.0 - a)), 0.0, 1.0);
            let a_next = select(min(cap, a + w * (cap - a)), cap, w >= 1.0);
            return vec4<f32>(state.rgb * (1.0 - sa) + color * sa, a_next);
        }
        case 2u: {
            if ordered { return max(state, vec4<f32>(color * w, w)); }
            if w > a { return vec4<f32>(state.rgb + color * (w - a), w); }
            return state;
        }
        case 3u: {
            let rem = 1.0 - a;
            let sa = clamp(w * rem, 0.0, 1.0);
            return vec4<f32>(state.rgb * (1.0 - sa) + color * sa, clamp(a + sa * rem, 0.0, 1.0));
        }
        case 4u: {
            if cap <= a { return state; }
            let u = clamp(w * ((cap - a) / max(1.0 - a, 1e-6)), 0.0, 1.0);
            return vec4<f32>(color * u, u) + state * (1.0 - u);
        }
        case 5u: {
            if cap <= 0.0 { return state; }
            var k = w;
            if a > cap {
                k = w * (cap / a);
            }
            let a_next = step_rule(1u, a, w, cap);
            return vec4<f32>(state.rgb * (1.0 - k) + color * (w * cap), a_next);
        }
        default: {
            if ACCUM_FAST {
                if (blend_code & 255u) == 1u {
                    let a_next = w + a * (1.0 - w);
                    return vec4<f32>(state.rgb * (1.0 - w + w * color) + color * (w * (1.0 - a)), a_next);
                }
            } else if blend_mode(blend_code) != 0u {
                return blend_composite(vec4<f32>(color * w, w), state, blend_code);
            }
            let a_next = select(clamp(a + (1.0 - a) * w, 0.0, 1.0), 1.0, w >= 1.0);
            return vec4<f32>(state.rgb * (1.0 - w) + color * w, a_next);
        }
    }
}

fn step_direct(
    state: vec4<f32>, color: vec3<f32>, raw: f32, sel: f32,
    gx: u32, gy: u32, center: vec2<f32>, hit_id: u32, flags: u32,
) -> vec4<f32> {
    let sep = (flags & FLAG_DIRECT_SEPARATE) != 0u;
    let held = state.y;
    let u = clamp(raw * (1.0 - held), 0.0, 1.0);
    let held_next = clamp(held + u * (1.0 - held), 0.0, 1.0);
    let cur = unpack_direct_rgba(state.x, state.w);
    let p = vec4<f32>(color, 1.0);
    var shown_next = state.z;
    var res = cur;
    if sep {
        shown_next = clamp(state.z + u * (1.0 - state.z), 0.0, 1.0);
        let k = select(0.0, clamp(u / shown_next, 0.0, 1.0), shown_next > 0.0);
        res = mix(cur, p, k);
    } else {
        res = mix(cur, p, u);
        if (flags & FLAG_ALPHA_LOCKED) != 0u { res *= cur.a / max(res.a, 1e-6); }
        res = mix(cur, res, sel);
    }
    let dv = abs(vec2<i32>(i32(gx), i32(gy)) - vec2<i32>(floor(center)));
    let d = direct_dither(u32(min(dv.x, dv.y)), u32(max(dv.x, dv.y)), 0x9e3779b9u * hit_id);
    let q = quantize_rgba8_c15(res + vec4<f32>(d));
    return vec4<f32>(pack_direct_rgb(q.rgb), held_next, shown_next, 256.0 + f32(q.w));
}

struct LaidContact {
    before: vec4<f32>,
    claim: f32,
}

fn resolve_picture_pigment(mode: u32, raw: vec4<f32>, extra_rgb: vec3<f32>, flags: u32, second_off: u32) -> vec3<f32> {
    if mode == 0u {
        return extra_rgb;
    }
    let perceptual = (flags & FLAG_PERCEPTUAL) != 0u;
    if mode == 1u {
        var c = extra_rgb;
        if raw.r > 0.0 {
            var second_rgb = frame.tip_second_color.rgb;
            if (flags & FLAG_SECOND_TAIL) != 0u && second_off != 0u {
                second_rgb = bitcast<vec4<f32>>(dab_buf[frame.grain_sharp.w + second_off]).rgb;
            }
            let g = clamp(raw.g / raw.r, 0.0, 1.0);
            c = working_mix(extra_rgb, second_rgb, g);
        }
        if perceptual { return c; }
        return sdr_decode(c, WORKING_SPACE);
    }
    if raw.r <= 0.0 {
        return extra_rgb;
    }
    let srgb = clamp(raw.gba / raw.r, vec3<f32>(0.0), vec3<f32>(1.0));
    if WORKING_SPACE == 0u && perceptual {
        return srgb;
    }
    let lin = working_from_srgb(sdr_decode(srgb, 0u));
    if perceptual { return sdr_encode(lin, WORKING_SPACE); }
    return lin;
}

fn resolve_tip_color(raw: vec4<f32>, lod: f32, edge: f32, extra_rgb: vec3<f32>, flags: u32, second_off: u32) -> vec3<f32> {
    let modes = frame.blend_params.w;
    if modes == 0u || lod < 0.0 || raw.r <= 0.0 {
        return extra_rgb;
    }
    let layer = min(tip_layer(edge), 15u);
    let mode = (modes >> (layer * 2u)) & 3u;
    return resolve_picture_pigment(mode, raw, extra_rgb, flags, second_off);
}

fn accum_hit_pixel(
    gx: u32, gy: u32, world: vec2<f32>, center: vec2<f32>, ax: vec2<f32>, ay: vec2<f32>,
    extra: DabExtra, canvas_g: f32, paper_q: f32, sel: f32, rule: u32, blend_code: u32, flags: u32, grain_mode: u32,
    pidx: u32, loaded: ptr<function, bool>, state: ptr<function, vec4<f32>>, dirty: ptr<function, bool>,
    joined: bool, laid: ptr<function, LaidContact>,
) {
    if !joined { *laid = LaidContact(*state, 0.0); }
    let direct = !ACCUM_FAST && ACCUM_DIRECT;
    let ordered = ACCUM_ORDERED;
    if direct && (flags & FLAG_DIRECT_SEPARATE) == 0u && sel <= 0.0 { return; }
    let d = world - center;
    let loc = tip_local(world, center, ax, ay);
    var tip = 0.0;
    var color = extra.color.rgb;
    if ordered {
        tip = eval_tip_ordered(loc, extra.params.x, extra.params.y, flags);
    } else {
        let raw = eval_tip_texel(loc, extra.params.x, extra.params.y);
        tip = apply_tip_no_aa(raw.r, extra.params.x, (flags & FLAG_NO_AA) != 0u);
        if (flags & FLAG_TILT_FADE) != 0u { tip *= tilt_fade(d, extra.fade_grain_lod.xy); }
        if !ACCUM_FAST && frame.blend_params.w != 0u && tip > 0.0 {
            color = resolve_tip_color(raw, extra.params.x, extra.params.y, extra.color.rgb, flags, extra.hit_id);
        }
    }
    if direct && tip * clamp(extra.params.w, 0.0, 1.0) <= 0.0 { return; }
    let moving_grain = !ACCUM_FAST && (flags & FLAG_MOVING_GRAIN) != 0u;
    let gt = eval_color_grain(
        tip, d, canvas_g, paper_q, extra, (flags & FLAG_HAS_GRAIN) != 0u, moving_grain, flags, grain_mode, &color,
    );
    var m = gt.x;
    let top = gt.y;
    if ordered && m > 0.0 { m = post_ordered_mask(loc.y, m, extra.params.x, extra.fade_grain_lod.w, extra.post, direct); }
    if !direct && ordered { m *= sel; }
    if !direct && m <= 0.0 { return; }
    if !(*loaded) { *state = load_color_state(pidx); (*laid).before = *state; *loaded = true; }
    let strength = extra.params.w * m;
    let claim = strength * top;
    if joined && claim <= (*laid).claim { return; }
    (*laid).claim = claim;
    if joined { *state = (*laid).before; }
    if direct {
        let raw = clamp(strength, 0.0, 1.0);
        *state = step_direct(*state, color, raw, sel, gx, gy, center, extra.hit_id, flags);
        *dirty = true;
    } else if !ACCUM_FAST && !ordered && (flags & FLAG_HAS_GRAIN) != 0u
        && (grain_mode & 31u) == GRAIN_MODE_CONTACT
        && top < 1.0 && is_contact_cap_rule(rule)
    {
        let stepped = step_fractional_cap((*state).a, strength, extra.color.w * top);
        if stepped.y > 0.0 {
            let sa = stepped.y;
            if rule == 0u && blend_mode(blend_code) != 0u {
                *state = blend_composite(vec4<f32>(color * sa, sa), *state, blend_code);
            } else {
                *state = vec4<f32>((*state).rgb * (1.0 - sa) + color * sa, stepped.x);
            }
            *dirty = true;
        }
    } else {
        let cap = select(extra.color.w, extra.color.w * top, rule == 5u);
        let next = step_color(rule, blend_code, *state, color, strength, cap, ordered);
        if any(next != *state) {
            *state = next;
            *dirty = true;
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

    let wy = f32(gy) + 0.5;
    let wx0 = f32(gx0) + 0.5;
    var grain0 = 1.0;
    var grain1 = 1.0;
    if has_grain && !moving_grain {
        grain0 = sample_color_grain_canvas(vec2<f32>(wx0, wy), flags);
        if has_p1 { grain1 = sample_color_grain_canvas(vec2<f32>(wx0 + 1.0, wy), flags); }
    }
    var pt0 = 0.0;
    var pt1 = 0.0;
    let paper_p = frame.contact_params.w;
    if !ACCUM_FAST && paper_p > 0.0 {
        pt0 = sample_paper_tooth(vec2<f32>(wx0, wy), paper_p);
        if has_p1 { pt1 = sample_paper_tooth(vec2<f32>(wx0 + 1.0, wy), paper_p); }
    }
    var sel0 = 1.0;
    var sel1 = 1.0;
    if !ACCUM_FAST && ACCUM_ORDERED && (flags & FLAG_DIRECT_SEPARATE) == 0u {
        sel0 = brush_selection_at(vec2<f32>(wx0, wy));
        if has_p1 { sel1 = brush_selection_at(vec2<f32>(wx0 + 1.0, wy)); }
    }

    var loaded0 = fresh;
    var loaded1 = fresh;
    var state0 = vec4<f32>(0.0);
    var state1 = vec4<f32>(0.0);
    var dirty0 = false;
    var dirty1 = false;
    var laid0 = LaidContact(vec4<f32>(0.0), 0.0);
    var laid1 = LaidContact(vec4<f32>(0.0), 0.0);

    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = load_compact_dab(i);
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let extra = load_dab_extra(cd.ay_packed.w);
        let center = cd.c_ax.xy;
        let joined = joins_contact(cd);
        accum_hit_pixel(
            gx0, gy, vec2<f32>(wx0, wy), center, ax, ay, extra, grain0, pt0, sel0,
            rule, blend_code, flags, grain_mode, pidx0, &loaded0, &state0, &dirty0, joined, &laid0,
        );
        if has_p1 {
            accum_hit_pixel(
                gx0 + 1u, gy, vec2<f32>(wx0 + 1.0, wy), center, ax, ay, extra, grain1, pt1, sel1,
                rule, blend_code, flags, grain_mode, pidx0 + 1u, &loaded1, &state1, &dirty1, joined, &laid1,
            );
        }
    }

    if dirty0 { store_color_state(pidx0, state0); }
    if dirty1 { store_color_state(pidx0 + 1u, state1); }
}
