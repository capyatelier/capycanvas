override ACCUM_EDGE_DEPTH: bool = false;

@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

fn scalar_hit_lane(
    d: vec2<f32>, ax: vec2<f32>, ay: vec2<f32>, lod: f32, edge: f32,
    gxform: vec4<f32>, fade: vec4<f32>, post: vec3<f32>, canvas_g: f32, paper_q: f32, gd: f32,
    eff_flow: f32, cap: f32, sel: f32, rule: u32, flags: u32, grain_mode: u32,
    joined: bool, before: f32, s: ptr<function, f32>, dirty: ptr<function, bool>,
) {
    let loc = vec2<f32>(dot(d, ax), dot(d, ay));
    var t = 0.0;
    if ACCUM_ORDERED {
        t = eval_tip_ordered(loc, lod, edge, flags);
    } else {
        t = eval_tip(loc, lod, edge, (flags & FLAG_NO_AA) != 0u);
        if (flags & FLAG_TILT_FADE) != 0u { t *= tilt_fade(d, fade.xy); }
    }
    if t <= 0.0 { return; }
    var m = t;
    var top = 1.0;
    if (flags & FLAG_HAS_GRAIN) != 0u {
        var gr = canvas_g;
        if (flags & FLAG_MOVING_GRAIN) != 0u {
            let goff = select(post.xy, fade.xy, ACCUM_ORDERED);
            gr = sample_grain_dab(d, gxform, goff, fade.z, flags);
        }
        let gt = eval_grain_mode(t, gr, gd, fade.w, post.z, frame.contact_params, paper_q, grain_mode, ACCUM_ORDERED);
        m = gt.x;
        top = gt.y;
    }
    if ACCUM_ORDERED && m > 0.0 {
        m = post_ordered_mask(loc.y, m, lod, fade.w, post, false);
    }
    if m * sel <= 0.0 { return; }
    let contact = !ACCUM_ORDERED && (flags & FLAG_HAS_GRAIN) != 0u && (grain_mode & 31u) == GRAIN_MODE_CONTACT;
    var w = eff_flow * sel * m;
    if ACCUM_EDGE_DEPTH {
        let inside = select(m, clamp(3.0 * m - 1.5, 0.0, 1.0), lod >= 0.0);
        w = 1.0 - eff_flow * (1.0 - inside);
    }
    let laid = step_scalar_contact(rule, select(*s, before, joined), w, cap, top, contact);
    let next_s = select(laid, max(*s, laid), joined);
    if next_s != *s {
        *s = next_s;
        *dirty = true;
    }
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
    let has_grain = (flags & FLAG_HAS_GRAIN) != 0u;
    let eager_load = !fresh && (rule == 1u || rule == 3u || rule == 4u || (rule == 0u && (flags & FLAG_FRACTIONAL_CEILING) != 0u));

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
    let has_extra = (flags & FLAG_HAS_EXTRA) != 0u;
    let moving_grain = (flags & FLAG_MOVING_GRAIN) != 0u;
    let ordered = ACCUM_ORDERED;

    var gc0 = 1.0;
    var gc1 = 1.0;
    var gc2 = 1.0;
    var gc3 = 1.0;
    if has_grain && !moving_grain {
        gc0 = sample_grain_canvas(vec2<f32>(wx0, wy), flags);
        if valid_n > 1u { gc1 = sample_grain_canvas(vec2<f32>(wx0 + 1.0, wy), flags); }
        if valid_n > 2u { gc2 = sample_grain_canvas(vec2<f32>(wx0 + 2.0, wy), flags); }
        if valid_n > 3u { gc3 = sample_grain_canvas(vec2<f32>(wx0 + 3.0, wy), flags); }
    }
    var pt0 = 0.0;
    var pt1 = 0.0;
    var pt2 = 0.0;
    var pt3 = 0.0;
    let paper_p = frame.contact_params.w;
    if paper_p > 0.0 {
        pt0 = sample_paper_tooth(vec2<f32>(wx0, wy), paper_p);
        if valid_n > 1u { pt1 = sample_paper_tooth(vec2<f32>(wx0 + 1.0, wy), paper_p); }
        if valid_n > 2u { pt2 = sample_paper_tooth(vec2<f32>(wx0 + 2.0, wy), paper_p); }
        if valid_n > 3u { pt3 = sample_paper_tooth(vec2<f32>(wx0 + 3.0, wy), paper_p); }
    }
    var sel = vec4<f32>(1.0);
    if ordered {
        sel = vec4<f32>(
            brush_selection_at(vec2<f32>(wx0, wy)), brush_selection_at(vec2<f32>(wx0 + 1.0, wy)),
            brush_selection_at(vec2<f32>(wx0 + 2.0, wy)), brush_selection_at(vec2<f32>(wx0 + 3.0, wy)),
        );
    }

    var before = vec4<f32>(0.0);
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
        let joined = joins_contact(cd);
        if !joined { before = vec4<f32>(s0, s1, s2, s3); }
        let d0 = vec2<f32>(wx0, wy) - cd.c_ax.xy;
        scalar_hit_lane(d0, ax, ay, lod, edge, gxform, fade, post, gc0, pt0, gd, eff_flow, cap, sel.x, rule, flags, grain_mode, joined, before.x, &s0, &dirty);
        if valid_n > 1u {
            scalar_hit_lane(d0 + vec2<f32>(1.0, 0.0), ax, ay, lod, edge, gxform, fade, post, gc1, pt1, gd, eff_flow, cap, sel.y, rule, flags, grain_mode, joined, before.y, &s1, &dirty);
        }
        if valid_n > 2u {
            scalar_hit_lane(d0 + vec2<f32>(2.0, 0.0), ax, ay, lod, edge, gxform, fade, post, gc2, pt2, gd, eff_flow, cap, sel.z, rule, flags, grain_mode, joined, before.z, &s2, &dirty);
        }
        if valid_n > 3u {
            scalar_hit_lane(d0 + vec2<f32>(3.0, 0.0), ax, ay, lod, edge, gxform, fade, post, gc3, pt3, gd, eff_flow, cap, sel.w, rule, flags, grain_mode, joined, before.w, &s3, &dirty);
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
