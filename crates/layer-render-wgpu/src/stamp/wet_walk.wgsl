override WALK_CLASSIC: bool = true;

@group(0) @binding(1) var<uniform> walk: WetWalkUniform;
@group(0) @binding(2) var<storage, read> slot_grid: array<i32>;
@group(0) @binding(3) var<storage, read_write> reservoir_buf: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read> walk_weights: array<vec4<u32>>;

var<workgroup> walk_rgba: array<vec4<f32>, 256>;
var<workgroup> walk_w: array<f32, 256>;
var<workgroup> walk_row_rgba: array<vec4<f32>, 16>;
var<workgroup> walk_row_w: array<f32, 16>;

fn walk_sample_work_px(p: vec2<u32>) -> vec4<f32> {
    let sx = i32(p.x >> 6u) - walk.grid_origin_dims.x;
    let sy = i32(p.y >> 6u) - walk.grid_origin_dims.y;
    let gw = walk.grid_origin_dims.z;
    if sx < 0 || sy < 0 || sx >= gw || sy >= walk.grid_origin_dims.w { return vec4<f32>(0.0); }
    let slot = slot_grid[sy * gw + sx];
    return select(vec4<f32>(0.0), load_work_state(u32(max(slot, 0)) * 4096u + (p.y & 63u) * 64u + (p.x & 63u)), slot >= 0);
}

fn walk_load_site(idx: u32, sample_count: u32, gw: u32) -> vec4<f32> {
    if idx >= sample_count { return vec4<f32>(0.0); }
    let p = balanced_site(walk.site_box.x + (idx % gw), walk.site_box.y + (idx / gw), walk.extent_step_count.z);
    if p.x >= walk.extent_step_count.x || p.y >= walk.extent_step_count.y { return vec4<f32>(0.0); }
    if GATHERED_TAPS { return working_encode(load_work_state(idx)); }
    return working_encode(walk_sample_work_px(p));
}

fn walk_accum(paint: vec4<f32>, w: f32, sum_rgba: ptr<function, vec4<f32>>, sum_w: ptr<function, f32>) {
    if w > 0.0 { *sum_rgba += paint * w; *sum_w += w; }
}

fn walk_dep(state: vec4<f32>, src_enc: vec4<f32>, flow: f32, mask: f32, mix_space: u32, paired: bool) -> vec4<f32> {
    let m = clamp(flow * mask, 0.0, 1.0);
    if m <= 0.0 { return state; }
    if WALK_CLASSIC {
        let a_next = mix(state.a, src_enc.a, select(m, m * (2.0 - m), paired));
        if a_next <= 0.0 { return vec4<f32>(0.0); }
        if state.a <= 1e-5 { return vec4<f32>(src_enc.rgb * a_next, a_next); }
        let w = clamp(m * src_enc.a, 0.0, 1.0);
        var t_mix = clamp(w / max(state.a + w, 1e-5), 0.0, 1.0);
        if paired {
            let a1 = mix(state.a, src_enc.a, m);
            let den = (state.a + w) * (a1 + w);
            t_mix = clamp(1.0 - select(1.0, (state.a * a1) / den, den > 1e-10), 0.0, 1.0);
        }
        return vec4<f32>(mix(state.rgb / state.a, src_enc.rgb, t_mix) * a_next, a_next);
    }
    let lin_src = select(vec4<f32>(0.0), vec4<f32>(sdr_decode(src_enc.rgb, WORKING_SPACE), src_enc.a), src_enc.a > 1e-6);
    var lin = deposit_wet_paint(working_decode(state), lin_src, m, 0u, 0u, mix_space, WET_MIX_AS_ONE);
    if paired { lin = deposit_wet_paint(lin, lin_src, m, 0u, 0u, mix_space, WET_MIX_AS_ONE); }
    return working_encode(lin);
}

@compute @workgroup_size(256)
fn walk_main(@builtin(local_invocation_index) lid: u32) {
    let gw = walk.site_box.z;
    let sample_count = gw * walk.site_box.w;
    let slots = min((sample_count + 255u) / 256u, 8u);
    let dab_count = walk.extent_step_count.w;
    let flags = walk.flags.x;
    let mix_space = flags & 15u;
    let first_slot = flags >> 16u;

    var s0 = walk_load_site(lid, sample_count, gw);
    var s1 = vec4<f32>(0.0); if slots > 1u { s1 = walk_load_site(lid + 256u, sample_count, gw); }
    var s2 = vec4<f32>(0.0); if slots > 2u { s2 = walk_load_site(lid + 512u, sample_count, gw); }
    var s3 = vec4<f32>(0.0); if slots > 3u { s3 = walk_load_site(lid + 768u, sample_count, gw); }
    var s4 = vec4<f32>(0.0); if slots > 4u { s4 = walk_load_site(lid + 1024u, sample_count, gw); }
    var s5 = vec4<f32>(0.0); if slots > 5u { s5 = walk_load_site(lid + 1280u, sample_count, gw); }
    var s6 = vec4<f32>(0.0); if slots > 6u { s6 = walk_load_site(lid + 1536u, sample_count, gw); }
    var s7 = vec4<f32>(0.0); if slots > 7u { s7 = walk_load_site(lid + 1792u, sample_count, gw); }

    var hist_paint = vec4<f32>(0.0);
    var hist_held = false;
    if (flags & 256u) != 0u {
        let stored = reservoir_buf[(first_slot + 3u) * 4096u];
        hist_paint = unpack_res(stored);
        hist_held = res_held(stored);
    }

    for (var d = 0u; d < dab_count; d += 1u) {
        let dab = walk.dabs[d];
        let wbase = (d * 256u + lid) * 2u;
        let w0 = walk_weights[wbase];
        let u0 = unpack2x16unorm(w0.x);
        let u1 = unpack2x16unorm(w0.y);
        let u2 = unpack2x16unorm(w0.z);
        let u3 = unpack2x16unorm(w0.w);
        var sum_rgba = vec4<f32>(0.0);
        var sum_w = 0.0;
        walk_accum(s0, u0.x, &sum_rgba, &sum_w);
        if slots > 1u { walk_accum(s1, u1.x, &sum_rgba, &sum_w); }
        if slots > 2u { walk_accum(s2, u2.x, &sum_rgba, &sum_w); }
        if slots > 3u { walk_accum(s3, u3.x, &sum_rgba, &sum_w); }
        var u4 = vec2<f32>(0.0);
        var u5 = vec2<f32>(0.0);
        var u6 = vec2<f32>(0.0);
        var u7 = vec2<f32>(0.0);
        if slots > 4u {
            let w1 = walk_weights[wbase + 1u];
            u4 = unpack2x16unorm(w1.x);
            u5 = unpack2x16unorm(w1.y);
            u6 = unpack2x16unorm(w1.z);
            u7 = unpack2x16unorm(w1.w);
            walk_accum(s4, u4.x, &sum_rgba, &sum_w);
            if slots > 5u { walk_accum(s5, u5.x, &sum_rgba, &sum_w); }
            if slots > 6u { walk_accum(s6, u6.x, &sum_rgba, &sum_w); }
            if slots > 7u { walk_accum(s7, u7.x, &sum_rgba, &sum_w); }
        }
        walk_rgba[lid] = sum_rgba;
        walk_w[lid] = sum_w;
        workgroupBarrier();
        if lid < 16u {
            var r_rgba = vec4<f32>(0.0);
            var r_w = 0.0;
            for (var i = 0u; i < 16u; i += 1u) { r_rgba += walk_rgba[lid * 16u + i]; r_w += walk_w[lid * 16u + i]; }
            walk_row_rgba[lid] = r_rgba;
            walk_row_w[lid] = r_w;
        }
        workgroupBarrier();
        var t_rgba = vec4<f32>(0.0);
        var t_w = 0.0;
        for (var i = 0u; i < 16u; i += 1u) { t_rgba += walk_row_rgba[i]; t_w += walk_row_w[i]; }
        let held = t_w > 1e-6;
        let mean = select(vec4<f32>(0.0), t_rgba / max(t_w, 1e-6), held);
        let brush = dab.fg_hold.rgb;
        let n = select(brush, mean.rgb / mean.a, held && mean.a > 1e-5);
        let m = select(0.0, mean.a, held);
        let prev = select(vec4<f32>(n, m), hist_paint, hist_held);
        let paint = mix(prev.rgb, brush, reload_ratio(dab.rot_fresh_kept.z, prev.a).y);
        let t = dab.fg_hold.w + (1.0 - dab.fg_hold.w) * prev.a;
        hist_paint = select(prev, mix(vec4<f32>(n, m), prev, dab.rot_fresh_kept.w), held && hist_held);
        hist_held = hist_held || held;
        if lid == 0u {
            let decoded = sdr_decode(paint, WORKING_SPACE);
            reservoir_buf[first_slot * 4096u + d] = pack_res(select(vec4<f32>(0.0), vec4<f32>(decoded * t, t), t > 1e-6), true);
        }
        if d + 1u < dab_count {
            let src_enc = select(vec4<f32>(0.0), vec4<f32>(paint, t), t > 1e-6);
            let flow = dab.flow;
            let paired = dab.fold > 1u;
            s0 = walk_dep(s0, src_enc, flow, u0.y, mix_space, paired);
            if slots > 1u { s1 = walk_dep(s1, src_enc, flow, u1.y, mix_space, paired); }
            if slots > 2u { s2 = walk_dep(s2, src_enc, flow, u2.y, mix_space, paired); }
            if slots > 3u { s3 = walk_dep(s3, src_enc, flow, u3.y, mix_space, paired); }
            if slots > 4u {
                s4 = walk_dep(s4, src_enc, flow, u4.y, mix_space, paired);
                if slots > 5u { s5 = walk_dep(s5, src_enc, flow, u5.y, mix_space, paired); }
                if slots > 6u { s6 = walk_dep(s6, src_enc, flow, u6.y, mix_space, paired); }
                if slots > 7u { s7 = walk_dep(s7, src_enc, flow, u7.y, mix_space, paired); }
            }
        }
    }
    if lid == 0u { reservoir_buf[(first_slot + 3u) * 4096u] = pack_res(hist_paint, hist_held); }
}
