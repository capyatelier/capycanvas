@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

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
    let eager_load = !fresh && (rule == 1u || rule == 3u);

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
    let invert_grain = (flags & FLAG_INVERT_GRAIN) != 0u;
    let has_extra = (flags & FLAG_HAS_EXTRA) != 0u;
    let no_aa = (flags & FLAG_NO_AA) != 0u;
    let moving_grain = (flags & FLAG_MOVING_GRAIN) != 0u;
    let tilted = (flags & FLAG_TILT_FADE) != 0u;

    var gc0 = 1.0;
    var gc1 = 1.0;
    var gc2 = 1.0;
    var gc3 = 1.0;
    if has_grain && !moving_grain {
        gc0 = sample_grain_canvas(vec2<f32>(wx0, wy), invert_grain);
        gc1 = sample_grain_canvas(vec2<f32>(wx0 + 1.0, wy), invert_grain);
        gc2 = sample_grain_canvas(vec2<f32>(wx0 + 2.0, wy), invert_grain);
        gc3 = sample_grain_canvas(vec2<f32>(wx0 + 3.0, wy), invert_grain);
    }

    var dirty = false;
    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = compact_dabs[i];
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let fc = unpack2x16unorm(cd.ay_packed.z);
        var eff_flow = fc.x;
        var cap = fc.y;
        var lod = 0.0;
        var edge = 0.0;
        var gd = frame.grain_params.x;
        var gxform = vec4<f32>(0.0);
        var glod = 0.0;
        var fade = vec2<f32>(0.0);
        if has_extra {
            let extra = dab_extras[cd.ay_packed.w];
            eff_flow = extra.params.w;
            cap = extra.color.w;
            lod = extra.params.x;
            edge = extra.params.y;
            gd = extra.params.z;
            gxform = extra.grain_xform;
            glod = extra.fade_grain_lod.z;
            fade = extra.fade_grain_lod.xy;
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
            gr0 = sample_grain_moving(d0, gxform, glod, invert_grain);
            gr1 = sample_grain_moving(d0 + vec2<f32>(1.0, 0.0), gxform, glod, invert_grain);
            gr2 = sample_grain_moving(d0 + vec2<f32>(2.0, 0.0), gxform, glod, invert_grain);
            gr3 = sample_grain_moving(d0 + vec2<f32>(3.0, 0.0), gxform, glod, invert_grain);
        }

        var t0 = eval_tip(tip_local(vec2<f32>(wx0, wy), center, ax, ay), lod, edge, no_aa);
        if tilted {
            t0 *= tilt_fade(d0, fade);
        }
        let m0 = select(t0, apply_grain_mode(t0, gr0, gd, grain_mode), has_grain);
        if m0 > 0.0 {
            s0 = step_rule(rule, s0, eff_flow * m0, cap);
            dirty = true;
        }
        var t1 = eval_tip(tip_local(vec2<f32>(wx0 + 1.0, wy), center, ax, ay), lod, edge, no_aa);
        if tilted {
            t1 *= tilt_fade(d0 + vec2<f32>(1.0, 0.0), fade);
        }
        let m1 = select(t1, apply_grain_mode(t1, gr1, gd, grain_mode), has_grain);
        if m1 > 0.0 && valid_n > 1u {
            s1 = step_rule(rule, s1, eff_flow * m1, cap);
            dirty = true;
        }
        var t2 = eval_tip(tip_local(vec2<f32>(wx0 + 2.0, wy), center, ax, ay), lod, edge, no_aa);
        if tilted {
            t2 *= tilt_fade(d0 + vec2<f32>(2.0, 0.0), fade);
        }
        let m2 = select(t2, apply_grain_mode(t2, gr2, gd, grain_mode), has_grain);
        if m2 > 0.0 && valid_n > 2u {
            s2 = step_rule(rule, s2, eff_flow * m2, cap);
            dirty = true;
        }
        var t3 = eval_tip(tip_local(vec2<f32>(wx0 + 3.0, wy), center, ax, ay), lod, edge, no_aa);
        if tilted {
            t3 *= tilt_fade(d0 + vec2<f32>(3.0, 0.0), fade);
        }
        let m3 = select(t3, apply_grain_mode(t3, gr3, gd, grain_mode), has_grain);
        if m3 > 0.0 && valid_n > 3u {
            s3 = step_rule(rule, s3, eff_flow * m3, cap);
            dirty = true;
        }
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
