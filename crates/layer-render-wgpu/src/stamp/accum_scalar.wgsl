@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

fn scalar_mask(
    d: vec2<f32>, ax: vec2<f32>, ay: vec2<f32>, lod: f32, edge: f32,
    fade: vec4<f32>, post: vec3<f32>, gr: f32, gd: f32, flags: u32, grain_mode: u32,
) -> f32 {
    let loc = vec2<f32>(dot(d, ax), dot(d, ay));
    if ACCUM_ORDERED {
        var m = eval_tip_ordered(loc, lod, edge, flags);
        if (flags & FLAG_HAS_GRAIN) != 0u { m = apply_grain_ordered(m, gr, gd, grain_mode & 31u); }
        if m > 0.0 { m = post_ordered_mask(loc.y, m, lod, fade.w, post, false); }
        return m;
    }
    var t = eval_tip(loc, lod, edge, (flags & FLAG_NO_AA) != 0u);
    if (flags & FLAG_TILT_FADE) != 0u { t *= tilt_fade(d, fade.xy); }
    return select(t, apply_grain_plain(t, gr, gd, grain_mode), (flags & FLAG_HAS_GRAIN) != 0u);
}

@compute @workgroup_size(4, 16)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let sub_x = job.sub_origin & 0xffffu;
    let sub_y = job.sub_origin >> 16u;
    let side_blocks = job.tile_size >> 4u;
    let bx = wg.y % side_blocks;
    let by = wg.y / side_blocks;
    let lx = bx * 16u + lid.x * 4u;
    let ly = by * 16u + lid.y;
    let gx0 = job.origin_x + lx;
    let gy = job.origin_y + ly;
    if gy >= frame.extent_rule_flags.y || gx0 >= frame.extent_rule_flags.x {
        return;
    }
    let valid_n = min(4u, frame.extent_rule_flags.x - gx0);
    let vidx = job.slot_idx * 1024u + (sub_y + ly) * 16u + ((sub_x + lx) >> 2u);
    let rule = frame.extent_rule_flags.z;
    let flags = frame.extent_rule_flags.w;
    let grain_mode = frame.blend_params.y;
    let fresh = (job.flags & 1u) != 0u;
    let eager_load = !fresh && (rule == 1u || rule == 3u || rule == 4u);

    var s0 = 0.0;
    var s1 = 0.0;
    var s2 = 0.0;
    var s3 = 0.0;
    if eager_load {
        let raw = stroke_buf[vidx];
        let p01 = unpack2x16unorm(raw.x);
        let p23 = unpack2x16unorm(raw.y);
        s0 = p01.x;
        s1 = p01.y;
        s2 = p23.x;
        s3 = p23.y;
    }

    let wy = f32(gy) + 0.5;
    let wx0 = f32(gx0) + 0.5;
    let has_grain = (flags & FLAG_HAS_GRAIN) != 0u;
    let has_extra = (flags & FLAG_HAS_EXTRA) != 0u;
    let moving_grain = (flags & FLAG_MOVING_GRAIN) != 0u;
    let ordered = ACCUM_ORDERED;

    var gc0 = 1.0;
    var gc1 = 1.0;
    var gc2 = 1.0;
    var gc3 = 1.0;
    if has_grain && !moving_grain {
        gc0 = sample_grain_canvas(vec2<f32>(wx0, wy), flags);
        gc1 = sample_grain_canvas(vec2<f32>(wx0 + 1.0, wy), flags);
        gc2 = sample_grain_canvas(vec2<f32>(wx0 + 2.0, wy), flags);
        gc3 = sample_grain_canvas(vec2<f32>(wx0 + 3.0, wy), flags);
    }
    var sel = vec4<f32>(1.0);
    if ordered {
        sel = vec4<f32>(
            brush_selection_at(vec2<f32>(wx0, wy)), brush_selection_at(vec2<f32>(wx0 + 1.0, wy)),
            brush_selection_at(vec2<f32>(wx0 + 2.0, wy)), brush_selection_at(vec2<f32>(wx0 + 3.0, wy)),
        );
    }

    var dirty = false;
    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = load_compact_dab(i);
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let fc = unpack2x16unorm(cd.ay_packed.z);
        var eff_flow = fc.x;
        var cap = fc.y;
        var lod = 0.0;
        var edge = 0.0;
        var gd = frame.grain_params.x;
        var gxform = vec4<f32>(0.0);
        var fade = vec4<f32>(0.0);
        var post = vec3<f32>(0.0, 1.0, 0.0);
        if has_extra {
            let extra = load_dab_extra(cd.ay_packed.w);
            eff_flow = extra.params.w;
            cap = extra.color.w;
            lod = extra.params.x;
            edge = extra.params.y;
            gd = extra.params.z;
            gxform = extra.grain_xform;
            fade = extra.fade_grain_lod;
            post = extra.post;
        } else {
            let le = unpack2x16float(cd.ay_packed.w);
            lod = le.x;
            edge = le.y;
        }
        let center = cd.c_ax.xy;
        let d0 = vec2<f32>(wx0, wy) - center;
        var gr0 = gc0;
        var gr1 = gc1;
        var gr2 = gc2;
        var gr3 = gc3;
        if has_grain && moving_grain {
            let goff = select(vec2<f32>(0.0), fade.xy, ordered);
            gr0 = sample_grain_moving(d0, gxform, goff, fade.z, flags);
            gr1 = sample_grain_moving(d0 + vec2<f32>(1.0, 0.0), gxform, goff, fade.z, flags);
            gr2 = sample_grain_moving(d0 + vec2<f32>(2.0, 0.0), gxform, goff, fade.z, flags);
            gr3 = sample_grain_moving(d0 + vec2<f32>(3.0, 0.0), gxform, goff, fade.z, flags);
        }

        let f0 = eff_flow * sel.x;
        let m0 = scalar_mask(d0, ax, ay, lod, edge, fade, post, gr0, gd, flags, grain_mode);
        if m0 * sel.x > 0.0 { s0 = step_rule(rule, s0, f0 * m0, cap); dirty = true; }
        let m1 = scalar_mask(d0 + vec2<f32>(1.0, 0.0), ax, ay, lod, edge, fade, post, gr1, gd, flags, grain_mode);
        if m1 * sel.y > 0.0 && valid_n > 1u { s1 = step_rule(rule, s1, eff_flow * sel.y * m1, cap); dirty = true; }
        let m2 = scalar_mask(d0 + vec2<f32>(2.0, 0.0), ax, ay, lod, edge, fade, post, gr2, gd, flags, grain_mode);
        if m2 * sel.z > 0.0 && valid_n > 2u { s2 = step_rule(rule, s2, eff_flow * sel.z * m2, cap); dirty = true; }
        let m3 = scalar_mask(d0 + vec2<f32>(3.0, 0.0), ax, ay, lod, edge, fade, post, gr3, gd, flags, grain_mode);
        if m3 * sel.w > 0.0 && valid_n > 3u { s3 = step_rule(rule, s3, eff_flow * sel.w * m3, cap); dirty = true; }
    }

    if dirty {
        if !fresh && !eager_load {
            let raw = stroke_buf[vidx];
            let p01 = unpack2x16unorm(raw.x);
            let p23 = unpack2x16unorm(raw.y);
            if rule == 2u {
                s0 = max(p01.x, s0);
                s1 = max(p01.y, s1);
                s2 = max(p23.x, s2);
                s3 = max(p23.y, s3);
            } else {
                s0 = p01.x + (1.0 - p01.x) * s0;
                s1 = p01.y + (1.0 - p01.y) * s1;
                s2 = p23.x + (1.0 - p23.x) * s2;
                s3 = p23.y + (1.0 - p23.y) * s3;
            }
        }
        stroke_buf[vidx] = vec2<u32>(
            pack2x16unorm(vec2<f32>(clamp(s0, 0.0, 1.0), clamp(s1, 0.0, 1.0))),
            pack2x16unorm(vec2<f32>(clamp(s2, 0.0, 1.0), clamp(s3, 0.0, 1.0))),
        );
    }
}
