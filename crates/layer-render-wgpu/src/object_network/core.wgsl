override QKIND: u32 = 3u;
override ACT: u32 = 0u;
override RES: u32 = 0u;
override CROP_IN: bool = false;
override KSZ: u32 = 3u;
override STRIDE: u32 = 1u;
override HAS_RES: bool = false;

struct Params {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<vec4<F>>;
@group(0) @binding(2) var<storage, read> wbuf: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> in2: array<vec4<F>>;
@group(0) @binding(4) var<storage, read_write> out: array<vec4<F>>;
@group(0) @binding(5) var src_tex: texture_2d<f32>;

fn w_vec4_f32(v2_off: u32, idx4: u32) -> vec4<f32> {
    let base = v2_off + (idx4 * 2u);
    return vec4<f32>(bitcast<vec2<f32>>(wbuf[base]), bitcast<vec2<f32>>(wbuf[base + 1u]));
}

fn w_u32(v2_off: u32, elem: u32) -> u32 {
    let pair = wbuf[v2_off + (elem >> 1u)];
    return select(pair.x, pair.y, (elem & 1u) != 0u);
}

fn erf_approx_v4(x: vec4<f32>) -> vec4<f32> {
    let ax = abs(x);
    let t = vec4<f32>(1.0) / (vec4<f32>(1.0) + (0.3275911 * ax));
    let poly = (((((1.061405429 * t) - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592;
    let y = vec4<f32>(1.0) - (poly * t * exp(-(ax * ax)));
    return select(-y, y, x >= vec4<f32>(0.0));
}

fn gelu_v4(x: vec4<F>) -> vec4<F> {
    let xf = vec4<f32>(x);
    return vec4<F>(0.5 * xf * (vec4<f32>(1.0) + erf_approx_v4(xf * 0.7071067811865475)));
}

fn apply_act_v4(x: vec4<F>) -> vec4<F> {
    if ACT == 1u {
        return gelu_v4(x);
    }
    if ACT == 2u {
        return max(x, vec4<F>(F(0.0)));
    }
    return x;
}

fn unpack_f16_v4(wp: vec2<u32>) -> vec4<ACC> {
    return vec4<ACC>(vec4<f32>(unpack2x16float(wp.x), unpack2x16float(wp.y)));
}

fn mac_4x4_i8(
    a0: vec4<F>, a1: vec4<F>, a2: vec4<F>, a3: vec4<F>,
    wi: u32,
    r0: ptr<function, vec4<ACC>>, r1: ptr<function, vec4<ACC>>,
    r2: ptr<function, vec4<ACC>>, r3: ptr<function, vec4<ACC>>,
) {
    let wp0 = wbuf[wi];
    let wp1 = wbuf[wi + 1u];
    var w = vec4<ACC>(unpack4x8snorm(wp0.x));
    *r0 = fma(vec4<ACC>(ACC(a0.x)), w, *r0);
    *r1 = fma(vec4<ACC>(ACC(a1.x)), w, *r1);
    *r2 = fma(vec4<ACC>(ACC(a2.x)), w, *r2);
    *r3 = fma(vec4<ACC>(ACC(a3.x)), w, *r3);

    w = vec4<ACC>(unpack4x8snorm(wp0.y));
    *r0 = fma(vec4<ACC>(ACC(a0.y)), w, *r0);
    *r1 = fma(vec4<ACC>(ACC(a1.y)), w, *r1);
    *r2 = fma(vec4<ACC>(ACC(a2.y)), w, *r2);
    *r3 = fma(vec4<ACC>(ACC(a3.y)), w, *r3);

    w = vec4<ACC>(unpack4x8snorm(wp1.x));
    *r0 = fma(vec4<ACC>(ACC(a0.z)), w, *r0);
    *r1 = fma(vec4<ACC>(ACC(a1.z)), w, *r1);
    *r2 = fma(vec4<ACC>(ACC(a2.z)), w, *r2);
    *r3 = fma(vec4<ACC>(ACC(a3.z)), w, *r3);

    w = vec4<ACC>(unpack4x8snorm(wp1.y));
    *r0 = fma(vec4<ACC>(ACC(a0.w)), w, *r0);
    *r1 = fma(vec4<ACC>(ACC(a1.w)), w, *r1);
    *r2 = fma(vec4<ACC>(ACC(a2.w)), w, *r2);
    *r3 = fma(vec4<ACC>(ACC(a3.w)), w, *r3);
}

fn mac_4x4(
    a0: vec4<F>, a1: vec4<F>, a2: vec4<F>, a3: vec4<F>,
    wi: u32,
    r0: ptr<function, vec4<ACC>>, r1: ptr<function, vec4<ACC>>,
    r2: ptr<function, vec4<ACC>>, r3: ptr<function, vec4<ACC>>,
) {
    if QKIND == 3u {
        let wp = wbuf[wi];
        var w = vec4<ACC>(unpack4x8snorm(wp.x & 0xf0f0f0f0u));
        *r0 = fma(vec4<ACC>(ACC(a0.x)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.x)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.x)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.x)), w, *r3);

        w = vec4<ACC>(unpack4x8snorm((wp.x << 4u) & 0xf0f0f0f0u));
        *r0 = fma(vec4<ACC>(ACC(a0.y)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.y)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.y)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.y)), w, *r3);

        w = vec4<ACC>(unpack4x8snorm(wp.y & 0xf0f0f0f0u));
        *r0 = fma(vec4<ACC>(ACC(a0.z)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.z)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.z)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.z)), w, *r3);

        w = vec4<ACC>(unpack4x8snorm((wp.y << 4u) & 0xf0f0f0f0u));
        *r0 = fma(vec4<ACC>(ACC(a0.w)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.w)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.w)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.w)), w, *r3);
    } else if QKIND == 2u {
        mac_4x4_i8(a0, a1, a2, a3, wi, r0, r1, r2, r3);
    } else {
        let wp0 = wbuf[wi];
        let wp1 = wbuf[wi + 1u];
        let wp2 = wbuf[wi + 2u];
        let wp3 = wbuf[wi + 3u];
        var w = unpack_f16_v4(wp0);
        *r0 = fma(vec4<ACC>(ACC(a0.x)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.x)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.x)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.x)), w, *r3);

        w = unpack_f16_v4(wp1);
        *r0 = fma(vec4<ACC>(ACC(a0.y)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.y)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.y)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.y)), w, *r3);

        w = unpack_f16_v4(wp2);
        *r0 = fma(vec4<ACC>(ACC(a0.z)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.z)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.z)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.z)), w, *r3);

        w = unpack_f16_v4(wp3);
        *r0 = fma(vec4<ACC>(ACC(a0.w)), w, *r0);
        *r1 = fma(vec4<ACC>(ACC(a1.w)), w, *r1);
        *r2 = fma(vec4<ACC>(ACC(a2.w)), w, *r2);
        *r3 = fma(vec4<ACC>(ACC(a3.w)), w, *r3);
    }
}

fn w_step_v2() -> u32 {
    if QKIND == 3u {
        return 1u;
    }
    if QKIND == 2u {
        return 2u;
    }
    return 4u;
}

fn finish_out(val: vec4<ACC>, s: vec4<ACC>, b: vec4<ACC>, idx: u32) -> vec4<F> {
    var v: vec4<F>;
    if QKIND >= 2u {
        v = vec4<F>(fma(val, s, b));
    } else {
        v = vec4<F>(val + b);
    }
    if RES == 1u {
        return apply_act_v4(v + in2[idx]);
    }
    if RES == 2u {
        return apply_act_v4(v) + in2[idx];
    }
    return apply_act_v4(v);
}

fn dense_in_row(m: u32, in_off: u32, out_w: u32, in_w: u32) -> u32 {
    if CROP_IN {
        let y = m / out_w;
        let x = m - (y * out_w);
        return (y * in_w) + x;
    }
    return m + in_off;
}

@compute @workgroup_size(8, 8, 1)
fn dense_4x4(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pos_start = p.size.x;
    let pos_end = p.size.y;
    let n4_cnt = p.size.z & 65535u;
    let k4_cnt = (p.size.z >> 16u) & 65535u;
    let in_off = p.size.w & 65535u;
    let out_off = (p.size.w >> 16u) & 65535u;
    let w_v2 = p.aux.x;
    let s_v2 = p.aux.y;
    let b_v2 = p.aux.z;
    let out_w = p.aux.w & 65535u;
    let in_w = (p.aux.w >> 16u) & 65535u;

    let n4 = gid.x;
    let m0 = pos_start + (gid.y * 4u);
    if n4 >= n4_cnt || m0 >= pos_end {
        return;
    }
    let last_m = pos_end - 1u;
    let m1 = min(m0 + 1u, last_m);
    let m2 = min(m0 + 2u, last_m);
    let m3 = min(m0 + 3u, last_m);

    let p0 = dense_in_row(m0, in_off, out_w, in_w) * k4_cnt;
    let p1 = dense_in_row(m1, in_off, out_w, in_w) * k4_cnt;
    let p2 = dense_in_row(m2, in_off, out_w, in_w) * k4_cnt;
    let p3 = dense_in_row(m3, in_off, out_w, in_w) * k4_cnt;

    var r0 = vec4<ACC>(ACC(0.0));
    var r1 = vec4<ACC>(ACC(0.0));
    var r2 = vec4<ACC>(ACC(0.0));
    var r3 = vec4<ACC>(ACC(0.0));

    let ws = w_step_v2();
    let stride_w = n4_cnt * ws;
    var wi = w_v2 + (n4 * ws);
    for (var k4 = 0u; k4 < k4_cnt; k4 = k4 + 1u) {
        mac_4x4(in0[p0 + k4], in0[p1 + k4], in0[p2 + k4], in0[p3 + k4], wi, &r0, &r1, &r2, &r3);
        wi = wi + stride_w;
    }

    let b = vec4<ACC>(w_vec4_f32(b_v2, n4));
    var s = vec4<ACC>(ACC(1.0));
    if QKIND >= 2u {
        s = vec4<ACC>(w_vec4_f32(s_v2, n4));
    }

    let o0 = ((m0 + out_off) * n4_cnt) + n4;
    out[o0] = finish_out(r0, s, b, o0);
    if (m0 + 1u) < pos_end {
        let o1 = ((m0 + 1u + out_off) * n4_cnt) + n4;
        out[o1] = finish_out(r1, s, b, o1);
    }
    if (m0 + 2u) < pos_end {
        let o2 = ((m0 + 2u + out_off) * n4_cnt) + n4;
        out[o2] = finish_out(r2, s, b, o2);
    }
    if (m0 + 3u) < pos_end {
        let o3 = ((m0 + 3u + out_off) * n4_cnt) + n4;
        out[o3] = finish_out(r3, s, b, o3);
    }
}

@compute @workgroup_size(8, 8, 1)
fn conv_kxk_4x4(@builtin(global_invocation_id) gid: vec3<u32>) {
    let h_in = p.size.x & 65535u;
    let w_in = (p.size.x >> 16u) & 65535u;
    let h_out = p.size.y & 65535u;
    let w_out = (p.size.y >> 16u) & 65535u;
    let k4_cnt = p.size.z & 65535u;
    let n4_cnt = (p.size.z >> 16u) & 65535u;
    let pos_start = p.size.w & 65535u;
    let pos_end = (p.size.w >> 16u) & 65535u;
    let w_v2 = p.aux.x;
    let s_v2 = p.aux.y;
    let b_v2 = p.aux.z;

    let n4 = gid.x;
    let tile_idx = pos_start + gid.y;
    if n4 >= n4_cnt || tile_idx >= pos_end {
        return;
    }
    let bw = (w_out + 1u) / 2u;
    let by = tile_idx / bw;
    let bx = tile_idx - (by * bw);
    let y0 = by * 2u;
    let x0 = bx * 2u;
    if y0 >= h_out || x0 >= w_out {
        return;
    }

    var r0 = vec4<ACC>(ACC(0.0));
    var r1 = vec4<ACC>(ACC(0.0));
    var r2 = vec4<ACC>(ACC(0.0));
    var r3 = vec4<ACC>(ACC(0.0));

    let hi = i32(h_in);
    let wi_lim = i32(w_in);
    let pad = select(0, 1, KSZ == 3u);
    let taps = KSZ * KSZ;
    let ws = w_step_v2();
    let stride_w = n4_cnt * ws;
    let tap_w = k4_cnt * stride_w;

    for (var tap = 0u; tap < taps; tap = tap + 1u) {
        let ky = tap / KSZ;
        let kx = tap - (ky * KSZ);
        let iy0 = i32((y0 * STRIDE) + ky) - pad;
        let iy1 = i32(((y0 + 1u) * STRIDE) + ky) - pad;
        let ix0 = i32((x0 * STRIDE) + kx) - pad;
        let ix1 = i32(((x0 + 1u) * STRIDE) + kx) - pad;
        let y0_ok = iy0 >= 0 && iy0 < hi;
        let y1_ok = iy1 >= 0 && iy1 < hi;
        let x0_ok = ix0 >= 0 && ix0 < wi_lim;
        let x1_ok = ix1 >= 0 && ix1 < wi_lim;
        let cy0 = u32(clamp(iy0, 0, hi - 1));
        let cy1 = u32(clamp(iy1, 0, hi - 1));
        let cx0 = u32(clamp(ix0, 0, wi_lim - 1));
        let cx1 = u32(clamp(ix1, 0, wi_lim - 1));
        let p0 = ((cy0 * w_in) + cx0) * k4_cnt;
        let p1 = ((cy0 * w_in) + cx1) * k4_cnt;
        let p2 = ((cy1 * w_in) + cx0) * k4_cnt;
        let p3 = ((cy1 * w_in) + cx1) * k4_cnt;
        var wi = w_v2 + (tap * tap_w) + (n4 * ws);

        if y0_ok && y1_ok && x0_ok && x1_ok {
            for (var k4 = 0u; k4 < k4_cnt; k4 = k4 + 1u) {
                mac_4x4(in0[p0 + k4], in0[p1 + k4], in0[p2 + k4], in0[p3 + k4], wi, &r0, &r1, &r2, &r3);
                wi = wi + stride_w;
            }
        } else {
            let ok0 = y0_ok && x0_ok;
            let ok1 = y0_ok && x1_ok;
            let ok2 = y1_ok && x0_ok;
            let ok3 = y1_ok && x1_ok;
            let z = vec4<F>(F(0.0));
            for (var k4 = 0u; k4 < k4_cnt; k4 = k4 + 1u) {
                mac_4x4(
                    select(z, in0[p0 + k4], ok0),
                    select(z, in0[p1 + k4], ok1),
                    select(z, in0[p2 + k4], ok2),
                    select(z, in0[p3 + k4], ok3),
                    wi, &r0, &r1, &r2, &r3,
                );
                wi = wi + stride_w;
            }
        }
    }

    let b = vec4<ACC>(w_vec4_f32(b_v2, n4));
    var s = vec4<ACC>(ACC(1.0));
    if QKIND >= 2u {
        s = vec4<ACC>(w_vec4_f32(s_v2, n4));
    }

    let o0 = (((y0 * w_out) + x0) * n4_cnt) + n4;
    out[o0] = apply_act_v4(vec4<F>(select(r0 + b, fma(r0, s, b), QKIND >= 2u)));
    if (x0 + 1u) < w_out {
        let o1 = (((y0 * w_out) + x0 + 1u) * n4_cnt) + n4;
        out[o1] = apply_act_v4(vec4<F>(select(r1 + b, fma(r1, s, b), QKIND >= 2u)));
    }
    if (y0 + 1u) < h_out {
        let o2 = ((((y0 + 1u) * w_out) + x0) * n4_cnt) + n4;
        out[o2] = apply_act_v4(vec4<F>(select(r2 + b, fma(r2, s, b), QKIND >= 2u)));
        if (x0 + 1u) < w_out {
            let o3 = ((((y0 + 1u) * w_out) + x0 + 1u) * n4_cnt) + n4;
            out[o3] = apply_act_v4(vec4<F>(select(r3 + b, fma(r3, s, b), QKIND >= 2u)));
        }
    }
}

fn load_dw_w(w_v2: u32, tap: u32, c4_cnt: u32, c4: u32) -> vec4<ACC> {
    let idx = (tap * c4_cnt) + c4;
    if QKIND == 1u {
        return unpack_f16_v4(wbuf[w_v2 + idx]);
    }
    return vec4<ACC>(unpack4x8snorm(w_u32(w_v2, idx)));
}

@compute @workgroup_size(8, 8, 1)
fn dw_conv3x3_4x4(@builtin(global_invocation_id) gid: vec3<u32>) {
    let h_in = p.size.x & 65535u;
    let w_in = (p.size.x >> 16u) & 65535u;
    let h_out = p.size.y & 65535u;
    let w_out = (p.size.y >> 16u) & 65535u;
    let c4_cnt = p.size.z & 65535u;
    let top_halo = (p.size.z >> 16u) & 65535u;
    let pos_start = p.size.w & 65535u;
    let pos_end = (p.size.w >> 16u) & 65535u;
    let w_v2 = p.aux.x;
    let s_v2 = p.aux.y;
    let b_v2 = p.aux.z;

    let c4 = gid.x;
    let tile_idx = pos_start + gid.y;
    if c4 >= c4_cnt || tile_idx >= pos_end {
        return;
    }
    let bw = (w_out + 1u) / 2u;
    let by = tile_idx / bw;
    let bx = tile_idx - (by * bw);
    let y0 = by * 2u;
    let x0 = bx * 2u;
    if y0 >= h_out || x0 >= w_out {
        return;
    }

    var r0 = vec4<ACC>(ACC(0.0));
    var r1 = vec4<ACC>(ACC(0.0));
    var r2 = vec4<ACC>(ACC(0.0));
    var r3 = vec4<ACC>(ACC(0.0));

    let hi = i32(h_in);
    let wi_lim = i32(w_in);
    let base_y0 = i32((y0 * STRIDE) + top_halo) - 1;
    let base_y1 = i32(((y0 + 1u) * STRIDE) + top_halo) - 1;
    let base_x0 = i32(x0 * STRIDE) - 1;
    let base_x1 = i32((x0 + 1u) * STRIDE) - 1;
    let interior = base_y0 >= 0 && (base_y1 + 2) < hi && base_x0 >= 0 && (base_x1 + 2) < wi_lim;

    if interior {
        for (var tap = 0u; tap < 9u; tap = tap + 1u) {
            let ky = tap / 3u;
            let kx = tap - (ky * 3u);
            let w = load_dw_w(w_v2, tap, c4_cnt, c4);
            let ry0 = (u32(base_y0) + ky) * w_in;
            let ry1 = (u32(base_y1) + ky) * w_in;
            let rx0 = u32(base_x0) + kx;
            let rx1 = u32(base_x1) + kx;
            r0 = fma(vec4<ACC>(in0[((ry0 + rx0) * c4_cnt) + c4]), w, r0);
            r1 = fma(vec4<ACC>(in0[((ry0 + rx1) * c4_cnt) + c4]), w, r1);
            r2 = fma(vec4<ACC>(in0[((ry1 + rx0) * c4_cnt) + c4]), w, r2);
            r3 = fma(vec4<ACC>(in0[((ry1 + rx1) * c4_cnt) + c4]), w, r3);
        }
    } else {
        let z = vec4<ACC>(ACC(0.0));
        for (var tap = 0u; tap < 9u; tap = tap + 1u) {
            let ky = i32(tap / 3u);
            let kx = i32(tap - ((tap / 3u) * 3u));
            let w = load_dw_w(w_v2, tap, c4_cnt, c4);
            let iy0 = base_y0 + ky;
            let iy1 = base_y1 + ky;
            let ix0 = base_x0 + kx;
            let ix1 = base_x1 + kx;
            let y0_ok = iy0 >= 0 && iy0 < hi;
            let y1_ok = iy1 >= 0 && iy1 < hi;
            let x0_ok = ix0 >= 0 && ix0 < wi_lim;
            let x1_ok = ix1 >= 0 && ix1 < wi_lim;
            let cy0 = u32(clamp(iy0, 0, hi - 1)) * w_in;
            let cy1 = u32(clamp(iy1, 0, hi - 1)) * w_in;
            let cx0 = u32(clamp(ix0, 0, wi_lim - 1));
            let cx1 = u32(clamp(ix1, 0, wi_lim - 1));
            let a0 = select(z, vec4<ACC>(in0[((cy0 + cx0) * c4_cnt) + c4]), y0_ok && x0_ok);
            let a1 = select(z, vec4<ACC>(in0[((cy0 + cx1) * c4_cnt) + c4]), y0_ok && x1_ok);
            let a2 = select(z, vec4<ACC>(in0[((cy1 + cx0) * c4_cnt) + c4]), y1_ok && x0_ok);
            let a3 = select(z, vec4<ACC>(in0[((cy1 + cx1) * c4_cnt) + c4]), y1_ok && x1_ok);
            r0 = fma(a0, w, r0);
            r1 = fma(a1, w, r1);
            r2 = fma(a2, w, r2);
            r3 = fma(a3, w, r3);
        }
    }

    let b = vec4<ACC>(w_vec4_f32(b_v2, c4));
    var s = vec4<ACC>(ACC(1.0));
    if QKIND >= 2u {
        s = vec4<ACC>(w_vec4_f32(s_v2, c4));
    }

    out[(((y0 * w_out) + x0) * c4_cnt) + c4] = apply_act_v4(vec4<F>(select(r0 + b, fma(r0, s, b), QKIND >= 2u)));
    if (x0 + 1u) < w_out {
        out[(((y0 * w_out) + x0 + 1u) * c4_cnt) + c4] = apply_act_v4(vec4<F>(select(r1 + b, fma(r1, s, b), QKIND >= 2u)));
    }
    if (y0 + 1u) < h_out {
        out[((((y0 + 1u) * w_out) + x0) * c4_cnt) + c4] = apply_act_v4(vec4<F>(select(r2 + b, fma(r2, s, b), QKIND >= 2u)));
        if (x0 + 1u) < w_out {
            out[((((y0 + 1u) * w_out) + x0 + 1u) * c4_cnt) + c4] = apply_act_v4(vec4<F>(select(r3 + b, fma(r3, s, b), QKIND >= 2u)));
        }
    }
}

@compute @workgroup_size(8, 8, 1)
fn conv_t2x2_4x4(@builtin(global_invocation_id) gid: vec3<u32>) {
    let h_in = p.size.x & 65535u;
    let w_in = (p.size.x >> 16u) & 65535u;
    let k4_cnt = p.size.y & 65535u;
    let n4_cnt = (p.size.y >> 16u) & 65535u;
    let pos_start = p.size.z;
    let pos_end = p.size.w;
    let w_v2 = p.aux.x;
    let s_v2 = p.aux.y;
    let b_v2 = p.aux.z;

    let sp = gid.x / n4_cnt;
    let n4 = gid.x - (sp * n4_cnt);
    let m0 = pos_start + (gid.y * 4u);
    if sp >= 4u || m0 >= pos_end {
        return;
    }
    let last_m = pos_end - 1u;
    let m1 = min(m0 + 1u, last_m);
    let m2 = min(m0 + 2u, last_m);
    let m3 = min(m0 + 3u, last_m);

    let p0 = m0 * k4_cnt;
    let p1 = m1 * k4_cnt;
    let p2 = m2 * k4_cnt;
    let p3 = m3 * k4_cnt;

    var r0 = vec4<ACC>(ACC(0.0));
    var r1 = vec4<ACC>(ACC(0.0));
    var r2 = vec4<ACC>(ACC(0.0));
    var r3 = vec4<ACC>(ACC(0.0));

    let stride_w = n4_cnt * 2u;
    var wi = w_v2 + (((sp * k4_cnt * n4_cnt) + n4) * 2u);
    for (var k4 = 0u; k4 < k4_cnt; k4 = k4 + 1u) {
        mac_4x4_i8(in0[p0 + k4], in0[p1 + k4], in0[p2 + k4], in0[p3 + k4], wi, &r0, &r1, &r2, &r3);
        wi = wi + stride_w;
    }

    let b = vec4<ACC>(w_vec4_f32(b_v2, n4));
    let s = vec4<ACC>(w_vec4_f32(s_v2, (sp * n4_cnt) + n4));

    let dy = sp >> 1u;
    let dx = sp & 1u;
    let w_out = w_in * 2u;

    let y0 = m0 / w_in;
    let x0 = m0 - (y0 * w_in);
    let o0 = (((((y0 * 2u) + dy) * w_out) + (x0 * 2u) + dx) * n4_cnt) + n4;
    out[o0] = apply_act_v4(vec4<F>(fma(r0, s, b)) + in2[o0]);

    if (m0 + 1u) < pos_end {
        let y1 = m1 / w_in;
        let x1 = m1 - (y1 * w_in);
        let o1 = (((((y1 * 2u) + dy) * w_out) + (x1 * 2u) + dx) * n4_cnt) + n4;
        out[o1] = apply_act_v4(vec4<F>(fma(r1, s, b)) + in2[o1]);
    }
    if (m0 + 2u) < pos_end {
        let y2 = m2 / w_in;
        let x2 = m2 - (y2 * w_in);
        let o2 = (((((y2 * 2u) + dy) * w_out) + (x2 * 2u) + dx) * n4_cnt) + n4;
        out[o2] = apply_act_v4(vec4<F>(fma(r2, s, b)) + in2[o2]);
    }
    if (m0 + 3u) < pos_end {
        let y3 = m3 / w_in;
        let x3 = m3 - (y3 * w_in);
        let o3 = (((((y3 * 2u) + dy) * w_out) + (x3 * 2u) + dx) * n4_cnt) + n4;
        out[o3] = apply_act_v4(vec4<F>(fma(r3, s, b)) + in2[o3]);
    }
}

@compute @workgroup_size(64, 1, 1)
fn layer_norm(@builtin(global_invocation_id) gid: vec3<u32>) {
    let h_in = p.size.x & 65535u;
    let w_in = (p.size.x >> 16u) & 65535u;
    let h_out = p.size.y & 65535u;
    let w_out = (p.size.y >> 16u) & 65535u;
    let c4_cnt = p.size.z;
    let pos_start = p.size.w & 65535u;
    let pos_end = (p.size.w >> 16u) & 65535u;
    let w_v2 = p.aux.x;
    let b_v2 = p.aux.y;
    let eps = p.values.x;

    let pos = pos_start + gid.x;
    if pos >= pos_end {
        return;
    }
    let oy = pos / w_out;
    let ox = pos - (oy * w_out);
    if oy >= h_out {
        return;
    }
    let out_base = pos * c4_cnt;
    if ox >= w_in || oy >= h_in {
        for (var c4 = 0u; c4 < c4_cnt; c4 = c4 + 1u) {
            out[out_base + c4] = apply_act_v4(vec4<F>(w_vec4_f32(b_v2, c4)));
        }
        return;
    }
    let in_base = ((oy * w_in) + ox) * c4_cnt;
    let inv_ch = 1.0 / f32(c4_cnt * 4u);

    var s = vec4<f32>(0.0);
    for (var c4 = 0u; c4 < c4_cnt; c4 = c4 + 1u) {
        var v = vec4<f32>(in0[in_base + c4]);
        if HAS_RES {
            v = v + vec4<f32>(in2[in_base + c4]);
        }
        s = s + v;
    }
    let mean = (s.x + s.y + s.z + s.w) * inv_ch;
    let vmean = vec4<f32>(mean);

    var sq = vec4<f32>(0.0);
    for (var c4 = 0u; c4 < c4_cnt; c4 = c4 + 1u) {
        var v = vec4<f32>(in0[in_base + c4]);
        if HAS_RES {
            v = v + vec4<f32>(in2[in_base + c4]);
        }
        let d = v - vmean;
        sq = fma(d, d, sq);
    }
    let inv_std = inverseSqrt(((sq.x + sq.y + sq.z + sq.w) * inv_ch) + eps);
    let vinv = vec4<f32>(inv_std);

    for (var c4 = 0u; c4 < c4_cnt; c4 = c4 + 1u) {
        var v = vec4<f32>(in0[in_base + c4]);
        if HAS_RES {
            v = v + vec4<f32>(in2[in_base + c4]);
        }
        let y = fma((v - vmean) * vinv, w_vec4_f32(w_v2, c4), w_vec4_f32(b_v2, c4));
        out[out_base + c4] = apply_act_v4(vec4<F>(y));
    }
}

@compute @workgroup_size(8, 8, 1)
fn win_attn_pv(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w_pad = (p.size.x >> 16u) & 65535u;
    let win = p.size.y & 65535u;
    let heads = (p.size.y >> 16u) & 65535u;
    let hd4 = p.size.z & 65535u;
    let q_blks = (p.size.z >> 16u) & 65535u;
    let wh_start = p.size.w & 65535u;
    let wh_cnt = (p.size.w >> 16u) & 65535u;

    let n_tok = win * win;
    let d4 = gid.x;
    let gy = gid.y;
    if d4 >= hd4 || gy >= (wh_cnt * q_blks) {
        return;
    }
    let loc = gy / q_blks;
    let qb = gy - (loc * q_blks);
    let wh = wh_start + loc;
    let win_idx = wh / heads;
    let head = wh - (win_idx * heads);
    let n_wx = w_pad / win;
    let wy0 = (win_idx / n_wx) * win;
    let wx0 = (win_idx - ((win_idx / n_wx) * n_wx)) * win;

    let sc_base = (loc * n_tok * q_blks) + qb;
    let stride_qkv = 3u * heads * hd4;
    let v_off = (((head * 3u) + 2u) * hd4) + d4;
    let row_step = w_pad * stride_qkv;
    var row_base = (((wy0 * w_pad) + wx0) * stride_qkv) + v_off;

    var r0 = vec4<f32>(0.0);
    var r1 = vec4<f32>(0.0);
    var r2 = vec4<f32>(0.0);
    var r3 = vec4<f32>(0.0);
    var sc_idx = sc_base;
    for (var ky = 0u; ky < win; ky = ky + 1u) {
        var v_idx = row_base;
        for (var kx = 0u; kx < win; kx = kx + 1u) {
            let v = vec4<f32>(in0[v_idx]);
            let pw = w_vec4_f32(0u, sc_idx);
            r0 = fma(vec4<f32>(pw.x), v, r0);
            r1 = fma(vec4<f32>(pw.y), v, r1);
            r2 = fma(vec4<f32>(pw.z), v, r2);
            r3 = fma(vec4<f32>(pw.w), v, r3);
            v_idx = v_idx + stride_qkv;
            sc_idx = sc_idx + q_blks;
        }
        row_base = row_base + row_step;
    }

    let q0 = qb * 4u;
    let ch4 = heads * hd4;
    let out_off = (head * hd4) + d4;
    let qy0 = q0 / win; let qx0 = q0 - (qy0 * win);
    out[((((wy0 + qy0) * w_pad) + (wx0 + qx0)) * ch4) + out_off] = vec4<F>(r0);
    if (q0 + 1u) < n_tok {
        let q1 = q0 + 1u;
        let qy1 = q1 / win; let qx1 = q1 - (qy1 * win);
        out[((((wy0 + qy1) * w_pad) + (wx0 + qx1)) * ch4) + out_off] = vec4<F>(r1);
    }
    if (q0 + 2u) < n_tok {
        let q2 = q0 + 2u;
        let qy2 = q2 / win; let qx2 = q2 - (qy2 * win);
        out[((((wy0 + qy2) * w_pad) + (wx0 + qx2)) * ch4) + out_off] = vec4<F>(r2);
    }
    if (q0 + 3u) < n_tok {
        let q3 = q0 + 3u;
        let qy3 = q3 / win; let qx3 = q3 - (qy3 * win);
        out[((((wy0 + qy3) * w_pad) + (wx0 + qx3)) * ch4) + out_off] = vec4<F>(r3);
    }
}

@compute @workgroup_size(8, 8, 1)
fn dec_attn_pv(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n_q = p.size.x;
    let n_k = p.size.y;
    let heads = p.size.z & 65535u;
    let hd4 = (p.size.z >> 16u) & 65535u;
    let q_blks = p.size.w;

    let d4 = gid.x;
    let gy = gid.y;
    if d4 >= hd4 || gy >= (heads * q_blks) {
        return;
    }
    let head = gy / q_blks;
    let qb = gy - (head * q_blks);
    let inner4 = heads * hd4;
    let v_off = (head * hd4) + d4;

    var r0 = vec4<f32>(0.0);
    var r1 = vec4<f32>(0.0);
    var r2 = vec4<f32>(0.0);
    var r3 = vec4<f32>(0.0);
    var sc_idx = (head * n_k * q_blks) + qb;
    var v_idx = v_off;
    for (var k = 0u; k < n_k; k = k + 1u) {
        let v = vec4<f32>(in0[v_idx]);
        let pw = w_vec4_f32(0u, sc_idx);
        r0 = fma(vec4<f32>(pw.x), v, r0);
        r1 = fma(vec4<f32>(pw.y), v, r1);
        r2 = fma(vec4<f32>(pw.z), v, r2);
        r3 = fma(vec4<f32>(pw.w), v, r3);
        v_idx = v_idx + inner4;
        sc_idx = sc_idx + q_blks;
    }

    let q0 = qb * 4u;
    out[(q0 * inner4) + v_off] = vec4<F>(r0);
    if (q0 + 1u) < n_q {
        out[((q0 + 1u) * inner4) + v_off] = vec4<F>(r1);
    }
    if (q0 + 2u) < n_q {
        out[((q0 + 2u) * inner4) + v_off] = vec4<F>(r2);
    }
    if (q0 + 3u) < n_q {
        out[((q0 + 3u) * inner4) + v_off] = vec4<F>(r3);
    }
}

@compute @workgroup_size(64, 1, 1)
fn elementwise_add(@builtin(global_invocation_id) gid: vec3<u32>) {
    let count4 = p.size.x;
    let i = gid.x;
    if i < count4 {
        out[i] = in0[i] + in2[i];
    }
}

@compute @workgroup_size(64, 1, 1)
fn select_mask_hint(@builtin(global_invocation_id) gid: vec3<u32>) {
    let total = p.size.x;
    let d4 = p.size.y;
    let nm_v2 = p.aux.x;
    let c4 = gid.x;
    let idx = gid.y;
    if idx >= total || c4 >= d4 {
        return;
    }
    let pos = (idx * d4) + c4;
    let has_pos = in2[0].x > F(0.5);
    out[pos] = select(vec4<F>(w_vec4_f32(nm_v2, c4)), in0[pos], has_pos);
}

@compute @workgroup_size(32, 2, 1)
fn prompt_pe_grid(@builtin(global_invocation_id) gid: vec3<u32>) {
    let d4 = p.size.x;
    let n = p.size.y;
    let g_v2 = p.aux.x;
    let half_d4 = d4 / 2u;
    let c4 = gid.x;
    let idx = gid.y;
    if c4 >= half_d4 || idx >= (n * n) {
        return;
    }
    let tau = 6.283185307179586;
    let y = idx / n;
    let x = idx - (y * n);
    let cx = ((2.0 * ((f32(x) + 0.5) / f32(n))) - 1.0) * tau;
    let cy = ((2.0 * ((f32(y) + 0.5) / f32(n))) - 1.0) * tau;
    let gx = w_vec4_f32(g_v2, c4);
    let gy = w_vec4_f32(g_v2, half_d4 + c4);
    let ang = (cx * gx) + (cy * gy);
    let base = idx * d4;
    out[base + c4] = vec4<F>(sin(ang));
    out[base + half_d4 + c4] = vec4<F>(cos(ang));
}

@compute @workgroup_size(64, 1, 1)
fn prompt_no_mask(@builtin(global_invocation_id) gid: vec3<u32>) {
    let total = p.size.x;
    let d4 = p.size.y;
    let nm_v2 = p.aux.x;
    let c4 = gid.x;
    let idx = gid.y;
    if idx >= total || c4 >= d4 {
        return;
    }
    out[(idx * d4) + c4] = vec4<F>(w_vec4_f32(nm_v2, c4));
}
