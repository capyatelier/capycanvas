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
@group(0) @binding(4) var<storage, read_write> out: array<f32>;
@group(0) @binding(4) var<storage, read_write> out_u32: array<u32>;
@group(0) @binding(5) var src_tex: texture_2d<f32>;

fn w_f32(v2_off: u32, elem: u32) -> f32 {
    let pair = bitcast<vec2<f32>>(wbuf[v2_off + (elem >> 1u)]);
    return select(pair.x, pair.y, (elem & 1u) != 0u);
}

fn tex_rgb255(coord: vec2<i32>) -> vec3<f32> {
    let c = textureLoad(src_tex, coord, 0);
    let lin = working_to_srgb(c.rgb) + vec3<f32>(1.0 - clamp(c.a, 0.0, 1.0));
    return sdr_encode(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0)), 0u) * 255.0;
}

@compute @workgroup_size(8, 8, 1)
fn preprocess_tile(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_size = p.size.x;
    let ww = p.size.y;
    let hh = p.size.z;
    let src_w = p.size.w & 65535u;
    let src_h = (p.size.w >> 16u) & 65535u;
    let tx0 = p.aux.x & 65535u;
    let ty0 = (p.aux.x >> 16u) & 65535u;
    let tw = p.aux.y & 65535u;
    let th = (p.aux.y >> 16u) & 65535u;
    let dx0 = p.aux.z & 65535u;
    let dy0 = (p.aux.z >> 16u) & 65535u;
    let dx = dx0 + gid.x;
    let dy = dy0 + gid.y;
    if dx >= ww || dy >= hh {
        return;
    }
    let scale_x = f32(src_w) / f32(ww);
    let scale_y = f32(src_h) / f32(hh);
    var sum_rgb = vec3<f32>(0.0);
    var sum_w = 0.0;
    if p.aux.w == 0u {
        let sx0 = f32(dx) * scale_x;
        let sx1 = f32(dx + 1u) * scale_x;
        let sy0 = f32(dy) * scale_y;
        let sy1 = f32(dy + 1u) * scale_y;
        let ix_lo = max(u32(floor(sx0)), tx0);
        let ix_hi = min(u32(ceil(sx1)), tx0 + tw);
        let iy_lo = max(u32(floor(sy0)), ty0);
        let iy_hi = min(u32(ceil(sy1)), ty0 + th);
        for (var iy = iy_lo; iy < iy_hi; iy = iy + 1u) {
            let wy = min(f32(iy + 1u), sy1) - max(f32(iy), sy0);
            for (var ix = ix_lo; ix < ix_hi; ix = ix + 1u) {
                let wx = min(f32(ix + 1u), sx1) - max(f32(ix), sx0);
                let wt = max(wx * wy, 0.0);
                if wt > 0.0 {
                    sum_rgb = sum_rgb + (tex_rgb255(vec2<i32>(i32(ix - tx0), i32(iy - ty0))) * wt);
                    sum_w = sum_w + wt;
                }
            }
        }
    } else {
        let fx = ((f32(dx) + 0.5) * scale_x) - 0.5;
        let fy = ((f32(dy) + 0.5) * scale_y) - 0.5;
        let x0i = i32(floor(fx));
        let y0i = i32(floor(fy));
        let tx = fx - f32(x0i);
        let ty = fy - f32(y0i);
        var xs = array<i32, 2>(clamp(x0i, 0, i32(src_w) - 1), clamp(x0i + 1, 0, i32(src_w) - 1));
        var ys = array<i32, 2>(clamp(y0i, 0, i32(src_h) - 1), clamp(y0i + 1, 0, i32(src_h) - 1));
        var wxs = array<f32, 2>(1.0 - tx, tx);
        var wys = array<f32, 2>(1.0 - ty, ty);
        for (var j = 0u; j < 2u; j = j + 1u) {
            let iy = u32(ys[j]);
            if iy >= ty0 && iy < (ty0 + th) {
                for (var i = 0u; i < 2u; i = i + 1u) {
                    let ix = u32(xs[i]);
                    if ix >= tx0 && ix < (tx0 + tw) {
                        let wt = wxs[i] * wys[j];
                        sum_rgb = sum_rgb + (tex_rgb255(vec2<i32>(i32(ix - tx0), i32(iy - ty0))) * wt);
                        sum_w = sum_w + wt;
                    }
                }
            }
        }
    }
    if sum_w > 0.0 {
        let base = ((dy * dst_size) + dx) * 4u;
        out[base] = out[base] + sum_rgb.x;
        out[base + 1u] = out[base + 1u] + sum_rgb.y;
        out[base + 2u] = out[base + 2u] + sum_rgb.z;
        out[base + 3u] = out[base + 3u] + sum_w;
    }
}

@compute @workgroup_size(8, 8, 1)
fn downsample_half_tile(@builtin(global_invocation_id) gid: vec3<u32>) {
    let tw = p.size.x;
    let th = p.size.y;
    let htw = p.size.z;
    let hth = p.size.w;
    let row_u32 = p.aux.x;
    if gid.x >= htw || gid.y >= hth {
        return;
    }
    let x0 = i32(gid.x * 2u);
    let x1 = min(x0 + 1, i32(tw) - 1);
    let y0 = i32(gid.y * 2u);
    let y1 = min(y0 + 1, i32(th) - 1);
    let rgb = (tex_rgb255(vec2<i32>(x0, y0))
        + tex_rgb255(vec2<i32>(x1, y0))
        + tex_rgb255(vec2<i32>(x0, y1))
        + tex_rgb255(vec2<i32>(x1, y1))) * (0.25 / 255.0);
    out_u32[(gid.y * row_u32) + gid.x] = pack4x8unorm(vec4<f32>(rgb, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn preprocess_half(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_size = p.size.x;
    let ww = p.size.y;
    let hh = p.size.z;
    let y_start = p.size.w & 65535u;
    let y_end = (p.size.w >> 16u) & 65535u;
    let rx = p.aux.x & 65535u;
    let ry = (p.aux.x >> 16u) & 65535u;
    let rw = p.aux.y & 65535u;
    let rh = (p.aux.y >> 16u) & 65535u;
    let half_w = p.aux.z & 65535u;
    let half_h = (p.aux.z >> 16u) & 65535u;
    let dx = gid.x;
    let dy = y_start + gid.y;
    if dx >= ww || dy >= y_end {
        return;
    }
    let scale_x = f32(rw) / f32(ww);
    let scale_y = f32(rh) / f32(hh);
    let sx0 = (f32(rx) + select(f32(dx) * scale_x, 0.0, dx == 0u)) * 0.5;
    let sx1 = (f32(rx) + select(f32(dx + 1u) * scale_x, f32(rw), (dx + 1u) == ww)) * 0.5;
    let sy0 = (f32(ry) + select(f32(dy) * scale_y, 0.0, dy == 0u)) * 0.5;
    let sy1 = (f32(ry) + select(f32(dy + 1u) * scale_y, f32(rh), (dy + 1u) == hh)) * 0.5;
    let ix_lo = u32(floor(sx0));
    let ix_hi = min(u32(ceil(sx1)), half_w);
    let iy_lo = u32(floor(sy0));
    let iy_hi = min(u32(ceil(sy1)), half_h);
    var sum_rgb = vec3<f32>(0.0);
    var sum_w = 0.0;
    for (var iy = iy_lo; iy < iy_hi; iy = iy + 1u) {
        let wy = min(f32(iy + 1u), sy1) - max(f32(iy), sy0);
        for (var ix = ix_lo; ix < ix_hi; ix = ix + 1u) {
            let wx = min(f32(ix + 1u), sx1) - max(f32(ix), sx0);
            let wt = max(wx * wy, 0.0);
            if wt > 0.0 {
                sum_rgb = sum_rgb + ((textureLoad(src_tex, vec2<i32>(i32(ix), i32(iy)), 0).rgb * 255.0) * wt);
                sum_w = sum_w + wt;
            }
        }
    }
    let base = ((dy * dst_size) + dx) * 4u;
    out[base] = sum_rgb.x;
    out[base + 1u] = sum_rgb.y;
    out[base + 2u] = sum_rgb.z;
    out[base + 3u] = sum_w;
}

fn attn_bias_at(ab_v2: u32, head: u32, n_tok: u32, win: u32, qy: u32, qx: u32, ky: u32, kx: u32) -> f32 {
    let dy = u32(abs(i32(qy) - i32(ky)));
    let dx = u32(abs(i32(qx) - i32(kx)));
    return w_f32(ab_v2, (head * n_tok) + (dy * win) + dx);
}

@compute @workgroup_size(8, 8, 1)
fn win_attn_qk(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w_pad = (p.size.x >> 16u) & 65535u;
    let win = p.size.y & 65535u;
    let heads = (p.size.y >> 16u) & 65535u;
    let hd4 = p.size.z & 65535u;
    let n_tok4 = (p.size.z >> 16u) & 65535u;
    let wh_start = p.size.w & 65535u;
    let wh_cnt = (p.size.w >> 16u) & 65535u;
    let ab_v2 = p.aux.x;

    let n_tok = win * win;
    let q_blks = n_tok4;
    let qb = gid.x;
    let gy = gid.y;
    if qb >= q_blks || gy >= (wh_cnt * n_tok4) {
        return;
    }
    let loc = gy / n_tok4;
    let k4 = gy - (loc * n_tok4);
    let wh = wh_start + loc;
    if queries_unused(qb * 4u, wh, p.size.x, p.size.y) {
        return;
    }
    let win_idx = wh / heads;
    let head = wh - (win_idx * heads);
    let n_wx = w_pad / win;
    let wy0 = (win_idx / n_wx) * win;
    let wx0 = (win_idx - ((win_idx / n_wx) * n_wx)) * win;

    let q0 = qb * 4u;
    let q1 = min(q0 + 1u, n_tok - 1u);
    let q2 = min(q0 + 2u, n_tok - 1u);
    let q3 = min(q0 + 3u, n_tok - 1u);
    let k0 = k4 * 4u;
    let k1 = min(k0 + 1u, n_tok - 1u);
    let k2 = min(k0 + 2u, n_tok - 1u);
    let k3 = min(k0 + 3u, n_tok - 1u);

    let stride_qkv = 3u * heads * hd4;
    let q_off = head * 3u * hd4;
    let k_off = q_off + hd4;

    let qb0 = ((((wy0 + (q0 / win)) * w_pad) + (wx0 + (q0 - ((q0 / win) * win)))) * stride_qkv) + q_off;
    let qb1 = ((((wy0 + (q1 / win)) * w_pad) + (wx0 + (q1 - ((q1 / win) * win)))) * stride_qkv) + q_off;
    let qb2 = ((((wy0 + (q2 / win)) * w_pad) + (wx0 + (q2 - ((q2 / win) * win)))) * stride_qkv) + q_off;
    let qb3 = ((((wy0 + (q3 / win)) * w_pad) + (wx0 + (q3 - ((q3 / win) * win)))) * stride_qkv) + q_off;
    let kb0 = ((((wy0 + (k0 / win)) * w_pad) + (wx0 + (k0 - ((k0 / win) * win)))) * stride_qkv) + k_off;
    let kb1 = ((((wy0 + (k1 / win)) * w_pad) + (wx0 + (k1 - ((k1 / win) * win)))) * stride_qkv) + k_off;
    let kb2 = ((((wy0 + (k2 / win)) * w_pad) + (wx0 + (k2 - ((k2 / win) * win)))) * stride_qkv) + k_off;
    let kb3 = ((((wy0 + (k3 / win)) * w_pad) + (wx0 + (k3 - ((k3 / win) * win)))) * stride_qkv) + k_off;

    var c0 = vec4<F>(F(0.0));
    var c1 = vec4<F>(F(0.0));
    var c2 = vec4<F>(F(0.0));
    var c3 = vec4<F>(F(0.0));
    for (var d4 = 0u; d4 < hd4; d4 = d4 + 1u) {
        let qv0 = in0[qb0 + d4];
        let qv1 = in0[qb1 + d4];
        let qv2 = in0[qb2 + d4];
        let qv3 = in0[qb3 + d4];

        var kv = in0[kb0 + d4];
        c0 = c0 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in0[kb1 + d4];
        c1 = c1 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in0[kb2 + d4];
        c2 = c2 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in0[kb3 + d4];
        c3 = c3 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
    }

    let qy0 = q0 / win; let qx0 = q0 - (qy0 * win);
    let qy1 = q1 / win; let qx1 = q1 - (qy1 * win);
    let qy2 = q2 / win; let qx2 = q2 - (qy2 * win);
    let qy3 = q3 / win; let qx3 = q3 - (qy3 * win);
    let scale = vec4<f32>(inverseSqrt(f32(hd4 * 4u)));
    let sc_base = loc * n_tok * q_blks;

    let ky0 = k0 / win; let kx0 = k0 - (ky0 * win);
    let b0 = vec4<f32>(
        attn_bias_at(ab_v2, head, n_tok, win, qy0, qx0, ky0, kx0),
        attn_bias_at(ab_v2, head, n_tok, win, qy1, qx1, ky0, kx0),
        attn_bias_at(ab_v2, head, n_tok, win, qy2, qx2, ky0, kx0),
        attn_bias_at(ab_v2, head, n_tok, win, qy3, qx3, ky0, kx0),
    );
    let v0 = vec4<f32>(c0) * scale + b0;
    let o0 = (sc_base + (k0 * q_blks) + qb) * 4u;
    out[o0] = v0.x; out[o0 + 1u] = v0.y; out[o0 + 2u] = v0.z; out[o0 + 3u] = v0.w;

    if (k0 + 1u) < n_tok {
        let ky1 = k1 / win; let kx1 = k1 - (ky1 * win);
        let b1 = vec4<f32>(
            attn_bias_at(ab_v2, head, n_tok, win, qy0, qx0, ky1, kx1),
            attn_bias_at(ab_v2, head, n_tok, win, qy1, qx1, ky1, kx1),
            attn_bias_at(ab_v2, head, n_tok, win, qy2, qx2, ky1, kx1),
            attn_bias_at(ab_v2, head, n_tok, win, qy3, qx3, ky1, kx1),
        );
        let v1 = vec4<f32>(c1) * scale + b1;
        let o1 = (sc_base + (k1 * q_blks) + qb) * 4u;
        out[o1] = v1.x; out[o1 + 1u] = v1.y; out[o1 + 2u] = v1.z; out[o1 + 3u] = v1.w;
    }
    if (k0 + 2u) < n_tok {
        let ky2 = k2 / win; let kx2 = k2 - (ky2 * win);
        let b2 = vec4<f32>(
            attn_bias_at(ab_v2, head, n_tok, win, qy0, qx0, ky2, kx2),
            attn_bias_at(ab_v2, head, n_tok, win, qy1, qx1, ky2, kx2),
            attn_bias_at(ab_v2, head, n_tok, win, qy2, qx2, ky2, kx2),
            attn_bias_at(ab_v2, head, n_tok, win, qy3, qx3, ky2, kx2),
        );
        let v2 = vec4<f32>(c2) * scale + b2;
        let o2 = (sc_base + (k2 * q_blks) + qb) * 4u;
        out[o2] = v2.x; out[o2 + 1u] = v2.y; out[o2 + 2u] = v2.z; out[o2 + 3u] = v2.w;
    }
    if (k0 + 3u) < n_tok {
        let ky3 = k3 / win; let kx3 = k3 - (ky3 * win);
        let b3 = vec4<f32>(
            attn_bias_at(ab_v2, head, n_tok, win, qy0, qx0, ky3, kx3),
            attn_bias_at(ab_v2, head, n_tok, win, qy1, qx1, ky3, kx3),
            attn_bias_at(ab_v2, head, n_tok, win, qy2, qx2, ky3, kx3),
            attn_bias_at(ab_v2, head, n_tok, win, qy3, qx3, ky3, kx3),
        );
        let v3 = vec4<f32>(c3) * scale + b3;
        let o3 = (sc_base + (k3 * q_blks) + qb) * 4u;
        out[o3] = v3.x; out[o3 + 1u] = v3.y; out[o3 + 2u] = v3.z; out[o3 + 3u] = v3.w;
    }
}

@compute @workgroup_size(8, 8, 1)
fn dec_attn_qk(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n_q = p.size.x;
    let n_k = p.size.y;
    let heads = p.size.z & 65535u;
    let hd4 = (p.size.z >> 16u) & 65535u;
    let q_blks = (n_q + 3u) / 4u;
    let n_k4 = (n_k + 3u) / 4u;

    let qb = gid.x;
    let gy = gid.y;
    if qb >= q_blks || gy >= (heads * n_k4) {
        return;
    }
    let head = gy / n_k4;
    let k4 = gy - (head * n_k4);
    let q0 = qb * 4u;
    let q1 = min(q0 + 1u, n_q - 1u);
    let q2 = min(q0 + 2u, n_q - 1u);
    let q3 = min(q0 + 3u, n_q - 1u);
    let k0 = k4 * 4u;
    let k1 = min(k0 + 1u, n_k - 1u);
    let k2 = min(k0 + 2u, n_k - 1u);
    let k3 = min(k0 + 3u, n_k - 1u);

    let inner4 = heads * hd4;
    let h_off = head * hd4;
    let qb0 = (q0 * inner4) + h_off;
    let qb1 = (q1 * inner4) + h_off;
    let qb2 = (q2 * inner4) + h_off;
    let qb3 = (q3 * inner4) + h_off;
    let kb0 = (k0 * inner4) + h_off;
    let kb1 = (k1 * inner4) + h_off;
    let kb2 = (k2 * inner4) + h_off;
    let kb3 = (k3 * inner4) + h_off;

    var c0 = vec4<F>(F(0.0));
    var c1 = vec4<F>(F(0.0));
    var c2 = vec4<F>(F(0.0));
    var c3 = vec4<F>(F(0.0));
    for (var d4 = 0u; d4 < hd4; d4 = d4 + 1u) {
        let qv0 = in0[qb0 + d4];
        let qv1 = in0[qb1 + d4];
        let qv2 = in0[qb2 + d4];
        let qv3 = in0[qb3 + d4];

        var kv = in2[kb0 + d4];
        c0 = c0 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in2[kb1 + d4];
        c1 = c1 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in2[kb2 + d4];
        c2 = c2 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
        kv = in2[kb3 + d4];
        c3 = c3 + vec4<F>(dot(qv0, kv), dot(qv1, kv), dot(qv2, kv), dot(qv3, kv));
    }

    let scale = inverseSqrt(f32(hd4 * 4u));
    let sc_base = head * n_k * q_blks;

    let v0 = vec4<f32>(c0) * scale;
    let o0 = (sc_base + (k0 * q_blks) + qb) * 4u;
    out[o0] = v0.x; out[o0 + 1u] = v0.y; out[o0 + 2u] = v0.z; out[o0 + 3u] = v0.w;

    if (k0 + 1u) < n_k {
        let v1 = vec4<f32>(c1) * scale;
        let o1 = (sc_base + (k1 * q_blks) + qb) * 4u;
        out[o1] = v1.x; out[o1 + 1u] = v1.y; out[o1 + 2u] = v1.z; out[o1 + 3u] = v1.w;
    }
    if (k0 + 2u) < n_k {
        let v2 = vec4<f32>(c2) * scale;
        let o2 = (sc_base + (k2 * q_blks) + qb) * 4u;
        out[o2] = v2.x; out[o2 + 1u] = v2.y; out[o2 + 2u] = v2.z; out[o2 + 3u] = v2.w;
    }
    if (k0 + 3u) < n_k {
        let v3 = vec4<f32>(c3) * scale;
        let o3 = (sc_base + (k3 * q_blks) + qb) * 4u;
        out[o3] = v3.x; out[o3 + 1u] = v3.y; out[o3 + 2u] = v3.z; out[o3 + 3u] = v3.w;
    }
}

@compute @workgroup_size(64, 1, 1)
fn attn_softmax(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n_batch = p.size.x;
    let n_q = p.size.y;
    let n_k = p.size.z;
    let q_pad = p.size.w;
    let q = gid.x;
    let loc = gid.y;
    if q >= n_q || loc >= n_batch {
        return;
    }
    if p.aux.y > 0u && queries_unused(q & 0xfffffffcu, p.aux.z + loc, p.aux.x, p.aux.y) {
        return;
    }
    let base = (loc * n_k * q_pad) + q;
    var m_max = -1e30;
    for (var k = 0u; k < n_k; k = k + 1u) {
        m_max = max(m_max, out[base + (k * q_pad)]);
    }
    var l_sum = 0.0;
    for (var k = 0u; k < n_k; k = k + 1u) {
        let idx = base + (k * q_pad);
        let e = exp(out[idx] - m_max);
        out[idx] = e;
        l_sum = l_sum + e;
    }
    let inv_l = 1.0 / l_sum;
    for (var k = 0u; k < n_k; k = k + 1u) {
        let idx = base + (k * q_pad);
        out[idx] = out[idx] * inv_l;
    }
}

@compute @workgroup_size(8, 8, 1)
fn mask_logits(@builtin(global_invocation_id) gid: vec3<u32>) {
    let h = p.size.x;
    let w = p.size.y;
    let ch4 = p.size.z;
    let guesses = p.size.w;
    let x = gid.x;
    let y = gid.y;
    if x >= w || y >= h {
        return;
    }
    let pix = (y * w) + x;
    let x_base = pix * ch4;
    let plane = h * w;
    for (var m = 0u; m < guesses; m = m + 1u) {
        var acc = 0.0;
        let w_base = m * ch4;
        for (var c4 = 0u; c4 < ch4; c4 = c4 + 1u) {
            acc = acc + dot(vec4<f32>(in2[w_base + c4]), vec4<f32>(in0[x_base + c4]));
        }
        out[(m * plane) + pix] = acc;
    }
}

@compute @workgroup_size(64, 1, 1)
fn scores_out(@builtin(global_invocation_id) gid: vec3<u32>) {
    let guesses = p.size.x;
    let i = gid.x;
    if i >= guesses {
        return;
    }
    let v = vec4<f32>(in0[i >> 2u]);
    let lane = i & 3u;
    var val = v.x;
    if lane == 1u { val = v.y; }
    else if lane == 2u { val = v.z; }
    else if lane == 3u { val = v.w; }
    out[i] = val;
}

@compute @workgroup_size(64, 1, 1)
fn outline_pack(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ww = p.size.x;
    let hh = p.size.y;
    let s4 = p.size.z;
    let n_bytes = ww * hh;
    let n_words = (n_bytes + 3u) / 4u;
    let word_idx = gid.x;
    if word_idx >= n_words {
        return;
    }
    var packed = 0u;
    for (var lane = 0u; lane < 4u; lane = lane + 1u) {
        let idx = (word_idx * 4u) + lane;
        if idx < n_bytes {
            let oy = idx / ww;
            let ox = idx - (oy * ww);
            let pos = ((oy >> 2u) * s4) + (ox >> 2u);
            let v = vec4<f32>(in0[(pos * 4u) + (oy & 3u)]);
            let ch = ox & 3u;
            var logit = v.x;
            if ch == 1u { logit = v.y; }
            else if ch == 2u { logit = v.z; }
            else if ch == 3u { logit = v.w; }
            let prob = 1.0 / (1.0 + exp(-clamp(logit, -40.0, 40.0)));
            let byte = u32(clamp(round(prob * 255.0), 0.0, 255.0));
            packed = packed | (byte << (lane * 8u));
        }
    }
    out_u32[word_idx] = packed;
}
