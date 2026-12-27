struct Params {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<u32>;
@group(0) @binding(2) var<storage, read_write> out0: array<u32>;
@group(0) @binding(3) var<storage, read_write> out1: array<atomic<u32>>;
@group(0) @binding(4) var src_tex: texture_2d<f32>;

fn tex_rgb255(coord: vec2<i32>) -> vec3<f32> {
    let c = textureLoad(src_tex, coord, 0);
    let lin = working_to_srgb(c.rgb) + vec3<f32>(1.0 - clamp(c.a, 0.0, 1.0));
    return sdr_encode(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0)), 0u) * 255.0;
}

fn pack_rgb8(rgb: vec3<f32>) -> u32 {
    let r = u32(clamp(round(rgb.x), 0.0, 255.0));
    let g = u32(clamp(round(rgb.y), 0.0, 255.0));
    let b = u32(clamp(round(rgb.z), 0.0, 255.0));
    return r | (g << 8u) | (b << 16u);
}

fn mask_bit(plane_off: u32, stride: u32, x: u32, y: u32) -> bool {
    let w = in0[plane_off + (y * stride) + (x >> 5u)];
    return ((w >> (x & 31u)) & 1u) != 0u;
}

@compute @workgroup_size(8, 8, 1)
fn copy_small_rgb(@builtin(global_invocation_id) gid: vec3<u32>) {
    let src_w = p.size.x;
    let src_h = p.size.y;
    let tx0 = p.size.z;
    let ty0 = p.size.w;
    let tw = p.aux.x;
    let th = p.aux.y;
    if gid.x >= tw || gid.y >= th {
        return;
    }
    let gx = tx0 + gid.x;
    let gy = ty0 + gid.y;
    if gx >= src_w || gy >= src_h {
        return;
    }
    out0[(gy * src_w) + gx] = pack_rgb8(tex_rgb255(vec2<i32>(i32(gid.x), i32(gid.y))));
}

@compute @workgroup_size(8, 8, 1)
fn accum_small_rgb(@builtin(global_invocation_id) gid: vec3<u32>) {
    let sw = p.size.x;
    let sh = p.size.y;
    let src_w = p.size.z;
    let src_h = p.size.w;
    let tx0 = p.aux.x & 65535u;
    let ty0 = (p.aux.x >> 16u) & 65535u;
    let tw = p.aux.y & 65535u;
    let th = (p.aux.y >> 16u) & 65535u;
    let dx0 = p.aux.z & 65535u;
    let dy0 = (p.aux.z >> 16u) & 65535u;
    let dx = dx0 + gid.x;
    let dy = dy0 + gid.y;
    if dx >= sw || dy >= sh {
        return;
    }
    let scale_x = f32(src_w) / f32(sw);
    let scale_y = f32(src_h) / f32(sh);
    let sx0 = f32(dx) * scale_x;
    let sx1 = f32(dx + 1u) * scale_x;
    let sy0 = f32(dy) * scale_y;
    let sy1 = f32(dy + 1u) * scale_y;
    let ix_lo = max(u32(floor(sx0)), tx0);
    let ix_hi = min(u32(ceil(sx1)), tx0 + tw);
    let iy_lo = max(u32(floor(sy0)), ty0);
    let iy_hi = min(u32(ceil(sy1)), ty0 + th);
    var sum_rgb = vec3<f32>(0.0);
    var sum_w = 0.0;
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
    if sum_w > 0.0 {
        let base = ((dy * sw) + dx) * 4u;
        out0[base] = bitcast<u32>(bitcast<f32>(out0[base]) + sum_rgb.x);
        out0[base + 1u] = bitcast<u32>(bitcast<f32>(out0[base + 1u]) + sum_rgb.y);
        out0[base + 2u] = bitcast<u32>(bitcast<f32>(out0[base + 2u]) + sum_rgb.z);
        out0[base + 3u] = bitcast<u32>(bitcast<f32>(out0[base + 3u]) + sum_w);
    }
}

@compute @workgroup_size(8, 8, 1)
fn edge_fine_hist_page(@builtin(global_invocation_id) gid: vec3<u32>) {
    let src_w = p.size.x;
    let src_h = p.size.y;
    let stride = p.size.z;
    let plane = p.size.w;
    let tx0 = p.aux.x;
    let ty0 = p.aux.y;
    let tw = p.aux.z;
    let th = p.aux.w;
    if gid.x >= tw || gid.y >= th {
        return;
    }
    let gx = tx0 + gid.x;
    let gy = ty0 + gid.y;
    if gx >= src_w || gy >= src_h {
        return;
    }
    if !mask_bit(plane * 2u, stride, gx, gy) {
        return;
    }
    let is_inside = mask_bit(plane, stride, gx, gy);
    let is_near = mask_bit(0u, stride, gx, gy);
    if !is_inside && is_near {
        return;
    }
    let packed = pack_rgb8(tex_rgb255(vec2<i32>(i32(gid.x), i32(gid.y))));
    let r_bin = (packed & 255u) >> 4u;
    let g_bin = ((packed >> 8u) & 255u) >> 4u;
    let b_bin = ((packed >> 16u) & 255u) >> 4u;
    let bin = (r_bin << 8u) | (g_bin << 4u) | b_bin;
    if is_inside {
        atomicAdd(&out1[bin], 1u);
        atomicAdd(&out1[8192u], 1u);
    } else {
        atomicAdd(&out1[4096u + bin], 1u);
        atomicAdd(&out1[8193u], 1u);
    }
}

@compute @workgroup_size(8, 8, 1)
fn edge_fine_halo_page(@builtin(global_invocation_id) gid: vec3<u32>) {
    let src_w = p.size.x;
    let src_h = p.size.y;
    let tiles_w = p.size.z;
    let tiles_h = p.size.w;
    let tx0 = p.aux.x;
    let ty0 = p.aux.y;
    let tw = p.aux.z;
    let th = p.aux.w;
    if gid.x >= tw || gid.y >= th {
        return;
    }
    let gx = tx0 + gid.x;
    let gy = ty0 + gid.y;
    if gx >= src_w || gy >= src_h {
        return;
    }
    let tx_lo = select((gx - 2u) >> 4u, 0u, gx < 2u);
    let tx_hi = min((gx + 2u) >> 4u, tiles_w - 1u);
    let ty_lo = select((gy - 2u) >> 4u, 0u, gy < 2u);
    let ty_hi = min((gy + 2u) >> 4u, tiles_h - 1u);
    var any_active = false;
    for (var tty = ty_lo; tty <= ty_hi; tty = tty + 1u) {
        for (var ttx = tx_lo; ttx <= tx_hi; ttx = ttx + 1u) {
            if in0[(tty * tiles_w) + ttx] != 0u {
                any_active = true;
            }
        }
    }
    if !any_active {
        return;
    }
    let packed = pack_rgb8(tex_rgb255(vec2<i32>(i32(gid.x), i32(gid.y))));
    for (var tty = ty_lo; tty <= ty_hi; tty = tty + 1u) {
        let hy = (gy + 2u) - (tty * 16u);
        for (var ttx = tx_lo; ttx <= tx_hi; ttx = ttx + 1u) {
            let entry = in0[(tty * tiles_w) + ttx];
            if entry != 0u {
                let slot = entry - 1u;
                let hx = (gx + 2u) - (ttx * 16u);
                out0[(slot * 400u) + (hy * 20u) + hx] = packed;
            }
        }
    }
}
