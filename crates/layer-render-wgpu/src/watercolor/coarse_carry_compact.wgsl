fn load_f16_fwd_compact(at: vec2<i32>, use_a: bool) -> vec4<f32> {
    if use_a {
        return textureLoad(f16_a_in, at, 0);
    }
    return textureLoad(f16_state_in, at, 0);
}

fn bilerp_f16_fwd_open_compact(pos: vec2<f32>, anchor: vec2<i32>, inv_dim: vec2<f32>, use_a: bool) -> vec4<f32> {
    let hi = vec2<f32>(max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let sp = round(clamp(pos, vec2<f32>(0.0), hi) * 256.0) * (1.0 / 256.0);
    let i0 = vec2<i32>(floor(sp));
    let b = box_is_open(i0);
    if b.x != 0u {
        let loc = i0 - (i0 / SLOT) * SLOT;
        let f = sp - vec2<f32>(i0);
        let uv = (vec2<f32>(carry_padded(b.y) + loc) + f + vec2<f32>(0.5)) * inv_dim;
        if use_a {
            return textureSampleLevel(f16_a_in, linear_sampler, uv, 0.0);
        }
        return textureSampleLevel(f16_state_in, linear_sampler, uv, 0.0);
    }
    let c0 = min(i0, max(cparams.doc_cells - vec2<i32>(2), vec2<i32>(0)));
    let c1 = min(c0 + vec2<i32>(1), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(c0);
    let mask = quad_mask(c0, c1, anchor);
    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    for (var k = 0u; k < 4u; k += 1u) {
        if (mask & (1u << k)) != 0u {
            let sx = (k & 1u) != 0u;
            let sy = (k & 2u) != 0u;
            let l = lookup_carry(select(c0, c1, vec2<bool>(sx, sy)));
            if l.inside {
                let w = select(1.0 - f.x, f.x, sx) * select(1.0 - f.y, f.y, sy);
                sum += load_f16_fwd_compact(l.at, use_a) * w;
                wt += w;
            }
        }
    }
    if wt > 1e-6 { return sum / wt; }
    let la = lookup_carry(anchor);
    if !la.inside { return vec4<f32>(0.0); }
    return load_f16_fwd_compact(la.at, use_a);
}

@compute @workgroup_size(8, 8)
fn carry_fwd_hw_compact(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    if cparams.selected == 0u && is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let g = fine_slots[index].tile * SLOT + local;
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    var f1 = vec4<f32>(0.0);
    var offs = vec4<f32>(OUTSIDE_SENTINEL, 0.0, 0.0, 0.0);
    if all(g < cparams.doc_cells) {
        let dt = textureLoad(f16_a_in, cat, 0);
        if !any(dt.xy != vec2<f32>(0.0)) || !fine_admitted(g) {
            f1 = textureLoad(f16_state_in, cat, 0);
        } else {
            let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
            let d = clamp_u(dt.xy);
            let tea = clamp_u(dt.zw);
            let x = vec2<f32>(g);
            var d_mid = vec2<f32>(0.0);
            var src_pos = x;
            var src_anchor = g;
            var w_fwd = 0.0;
            var s_fwd = vec3<f32>(0.0);
            var tsrc_pos = x;
            for (var stage = 0u; stage < 3u; stage += 1u) {
                var r_cell = g;
                var r_pos = x;
                var r_goal = x - 0.5 * d;
                if stage == 1u {
                    r_goal = x - d_mid;
                } else if stage == 2u {
                    r_cell = src_anchor;
                    r_pos = src_pos;
                    r_goal = x + clamp_u((src_pos - x) + TEA_K * tea);
                }
                let hit = ray_clamp_from(r_cell, r_pos, r_goal);
                let val = bilerp_f16_fwd_open_compact(hit.pos, hit.anchor, inv_dim, stage == 0u);
                if stage == 0u {
                    d_mid = clamp_u(val.xy);
                } else if stage == 1u {
                    src_pos = hit.pos;
                    src_anchor = hit.anchor;
                    w_fwd = val.x;
                } else {
                    tsrc_pos = hit.pos;
                    s_fwd = val.yzw;
                }
            }
            f1 = vec4<f32>(w_fwd, s_fwd);
            offs = vec4<f32>(src_pos - x, tsrc_pos - x);
        }
    }
    textureStore(f16_b_out, cat, f1);
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(offs));
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                textureStore(f16_b_out, carry_copy_at(index, local, edges, copy), f1);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_mc_hw_compact(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_core(index) { return; }
    if cparams.selected == 0u && is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let g = fine_slots[index].tile * SLOT + local;
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    let offs = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    if any(g >= cparams.doc_cells) || offs.x >= 1e19 {
        textureStore(flux_a_out, at, bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0)));
        return;
    }
    let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
    let x = vec2<f32>(g);
    var hit_pos: array<vec2<f32>, 4>;
    var hit_anchor: array<vec2<i32>, 4>;
    for (var r = 0u; r < 4u; r += 1u) {
        var r_cell = g;
        var r_pos = x;
        var r_goal = x + offs.xy;
        if r == 1u {
            r_cell = hit_anchor[0];
            r_pos = hit_pos[0];
            r_goal = x + offs.zw;
        } else if r == 2u {
            r_goal = x - offs.xy;
        } else if r == 3u {
            r_goal = x - offs.zw;
        }
        let h = ray_clamp_from(r_cell, r_pos, r_goal);
        hit_pos[r] = h.pos;
        hit_anchor[r] = h.anchor;
    }
    let f1 = textureLoad(f16_b_in, cat, 0);
    let orig = textureLoad(f16_state_in, cat, 0);
    var w_rev = 0.0;
    var s_rev = vec3<f32>(0.0);
    var water_ext = Extrema(vec4<f32>(0.0), vec4<f32>(0.0));
    var pigment_ext = Extrema(vec4<f32>(0.0), vec4<f32>(0.0));
    for (var j = 0u; j < 2u; j += 1u) {
        let rv = bilerp_f16_b_open(hit_pos[2u + j], hit_anchor[2u + j], inv_dim);
        let ext = open_donor_extrema(hit_pos[j], hit_anchor[j]);
        if j == 0u {
            w_rev = rv.x;
            water_ext = ext;
        } else {
            s_rev = rv.yzw;
            pigment_ext = ext;
        }
    }
    let transported = limited_transport(textureLoad(state_in, at, 0), orig, f1, vec4<f32>(w_rev, s_rev), water_ext, pigment_ext);
    textureStore(flux_a_out, at, bitcast<vec4<u32>>(transported));
}
