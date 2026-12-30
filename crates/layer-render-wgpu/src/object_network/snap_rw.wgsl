struct Params {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<u32>;
@group(0) @binding(2) var<storage, read> in1: array<u32>;
@group(0) @binding(3) var<storage, read_write> out0: array<u32>;
@group(0) @binding(4) var<storage, read_write> out1: array<u32>;

const SETTLE_STEP: f32 = 0.2886;

fn packed_sel_at(x: i32, y: i32) -> f32 {
    let rx = i32(in0[0]);
    let ry = i32(in0[1]);
    let rw = i32(in0[2]);
    let rh = i32(in0[3]);
    let inv = (in0[4] != 0u) != ((p.aux.w & 1u) != 0u);
    let fmt = in0[5];
    if fmt == 0u {
        return 0.0;
    }
    let ox = select(bitcast<f32>(in0[6]), p.values.x, (p.aux.w & 2u) != 0u);
    let oy = select(bitcast<f32>(in0[7]), p.values.y, (p.aux.w & 2u) != 0u);
    let qx = i32(floor((f32(x) + 0.5) - ox)) - rx;
    let qy = i32(floor((f32(y) + 0.5) - oy)) - ry;
    var val = 0.0;
    if qx >= 0 && qy >= 0 && qx < rw && qy < rh {
        let size = vec2<u32>(u32(rw), u32(rh));
        let uq = vec2<u32>(u32(qx), u32(qy));
        var slot = 0u;
        if fmt >= 3u { slot = in0[8u + selection_table_index(size, uq)]; }
        var word = 0u;
        if fmt < 3u || slot != 0u { word = in0[8u + selection_word_index(size, fmt, uq, slot)]; }
        val = selection_decode_word(fmt, uq.x, slot, word);
    }
    return select(val, 1.0 - val, inv);
}

fn bit_in1(plane: u32, stride: u32, x: u32, y: u32) -> bool {
    let w = in1[plane + (y * stride) + (x >> 5u)];
    return ((w >> (x & 31u)) & 1u) != 0u;
}

fn area_average_sel(dx: u32, dy: u32, w: u32, h: u32, dw: u32, dh: u32, rx: u32, ry: u32) -> f32 {
    let sx0 = f32(dx) * (f32(w) / f32(dw));
    let sx1 = f32(dx + 1u) * (f32(w) / f32(dw));
    let sy0 = f32(dy) * (f32(h) / f32(dh));
    let sy1 = f32(dy + 1u) * (f32(h) / f32(dh));
    let ix_lo = u32(floor(sx0));
    let ix_hi = min(u32(ceil(sx1)), w);
    let iy_lo = u32(floor(sy0));
    let iy_hi = min(u32(ceil(sy1)), h);
    var s0 = 0.0;
    var sw = 0.0;
    for (var iy = iy_lo; iy < iy_hi; iy = iy + 1u) {
        let wy = min(f32(iy + 1u), sy1) - max(f32(iy), sy0);
        for (var ix = ix_lo; ix < ix_hi; ix = ix + 1u) {
            let wt = max((min(f32(ix + 1u), sx1) - max(f32(ix), sx0)) * wy, 0.0);
            if wt > 0.0 {
                s0 = s0 + (packed_sel_at(i32(ix + rx), i32(iy + ry)) * wt);
                sw = sw + wt;
            }
        }
    }
    return s0 / max(sw, 1e-6);
}

fn valid_word_mask(w: u32, wx: u32) -> u32 {
    let base = wx * 32u;
    if base >= w {
        return 0u;
    }
    let rem = w - base;
    return select((1u << rem) - 1u, 0xffffffffu, rem >= 32u);
}

fn disc_span(dy: i32, r: i32) -> i32 {
    if r <= 0 {
        return 0;
    }
    let fr = f32(r);
    let fd = f32(dy);
    let inside = max(0.0, 1.0 - ((fd * fd) / (fr * fr)));
    return i32(round(fr * sqrt(inside)));
}

fn dilate_word_in_place(w: u32, span: u32) -> u32 {
    if w == 0u || span == 0u {
        return w;
    }
    if span >= 31u {
        return 0xffffffffu;
    }
    var r = w;
    var rem = span;
    var step = 1u;
    while rem > 0u {
        let d = min(step, rem);
        r = r | (r << d);
        rem = rem - d;
        step = step * 2u;
    }
    var l = w;
    rem = span;
    step = 1u;
    while rem > 0u {
        let d = min(step, rem);
        l = l | (l >> d);
        rem = rem - d;
        step = step * 2u;
    }
    return r | l;
}

fn dilate_row(plane: u32, stride: u32, w: u32, y: u32, wx: u32, span: i32, invert: bool, from_out0: bool) -> u32 {
    let row_off = plane + (y * stride);
    let x0 = i32(wx * 32u);
    let lo_pix = max(0, x0 - span);
    let hi_pix = min(i32(w) - 1, (x0 + 31) + span);
    if lo_pix > hi_pix {
        return 0u;
    }
    let kw_lo = u32(lo_pix) >> 5u;
    let kw_hi = u32(hi_pix) >> 5u;
    var acc = 0u;
    for (var kw = kw_lo; kw <= kw_hi; kw = kw + 1u) {
        let vm = valid_word_mask(w, kw);
        let raw = select(in0[row_off + kw], out0[row_off + kw], from_out0);
        let bits = select(raw, ~raw, invert) & vm;
        if bits == 0u {
            continue;
        }
        if kw == wx {
            acc = acc | dilate_word_in_place(bits, u32(span));
        } else if kw < wx {
            let last_b = 31u - countLeadingZeros(bits);
            let reach = (i32((kw * 32u) + last_b) + span) - x0;
            if reach >= 0 {
                let cnt = u32(min(reach + 1, 32));
                acc = acc | select((1u << cnt) - 1u, 0xffffffffu, cnt >= 32u);
            }
        } else {
            let first_b = countTrailingZeros(bits);
            let start = (i32((kw * 32u) + first_b) - span) - x0;
            if start <= 31 {
                let s = u32(max(start, 0));
                acc = acc | (0xffffffffu << s);
            }
        }
        if acc == 0xffffffffu {
            break;
        }
    }
    return acc;
}

fn srgb_to_lin(c: f32) -> f32 {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

fn lab_f(t: f32) -> f32 {
    return select((7.787 * t) + (16.0 / 116.0), pow(t, 1.0 / 3.0), t > 0.008856);
}

fn rgb_packed_to_lab(packed: u32) -> vec3<f32> {
    let r = srgb_to_lin(f32(packed & 255u) / 255.0);
    let g = srgb_to_lin(f32((packed >> 8u) & 255u) / 255.0);
    let b = srgb_to_lin(f32((packed >> 16u) & 255u) / 255.0);
    let x = ((0.412453 * r) + (0.357580 * g) + (0.180423 * b)) / 0.950456;
    let y = (0.212671 * r) + (0.715160 * g) + (0.072169 * b);
    let z = ((0.019334 * r) + (0.119193 * g) + (0.950227 * b)) / 1.088754;
    let fx = lab_f(x);
    let fy = lab_f(y);
    let fz = lab_f(z);
    let l = select(903.3 * y, (116.0 * fy) - 16.0, y > 0.008856);
    return vec3<f32>(l, 500.0 * (fx - fy), 200.0 * (fy - fz));
}

fn reflect101(v: i32, n: i32) -> i32 {
    if n <= 1 {
        return 0;
    }
    var x = v;
    if x < 0 {
        x = -x;
    }
    if x >= n {
        x = ((2 * n) - 2) - x;
    }
    return clamp(x, 0, n - 1);
}

fn sample_bilinear_in0(sw: u32, sh: u32, x: u32, y: u32, w: u32, h: u32) -> f32 {
    let fx = ((f32(x) + 0.5) * (f32(sw) / f32(w))) - 0.5;
    let fy = ((f32(y) + 0.5) * (f32(sh) / f32(h))) - 0.5;
    let ix = i32(floor(fx));
    let iy = i32(floor(fy));
    let tx = fx - f32(ix);
    let ty = fy - f32(iy);
    let x0 = u32(clamp(ix, 0, i32(sw) - 1));
    let x1 = u32(clamp(ix + 1, 0, i32(sw) - 1));
    let y0 = u32(clamp(iy, 0, i32(sh) - 1));
    let y1 = u32(clamp(iy + 1, 0, i32(sh) - 1));
    let v00 = bitcast<f32>(in0[(y0 * sw) + x0]);
    let v10 = bitcast<f32>(in0[(y0 * sw) + x1]);
    let v01 = bitcast<f32>(in0[(y1 * sw) + x0]);
    let v11 = bitcast<f32>(in0[(y1 * sw) + x1]);
    return mix(mix(v00, v10, tx), mix(v01, v11, tx), ty);
}

@compute @workgroup_size(8, 8, 1)
fn finalize_small_rgb(@builtin(global_invocation_id) gid: vec3<u32>) {
    let sw = p.size.x;
    let sh = p.size.y;
    if gid.x >= sw || gid.y >= sh {
        return;
    }
    let idx = (gid.y * sw) + gid.x;
    let base = idx * 4u;
    let inv_w = 1.0 / max(bitcast<f32>(in0[base + 3u]), 1e-6);
    let r = u32(clamp(round(bitcast<f32>(in0[base]) * inv_w), 0.0, 255.0));
    let g = u32(clamp(round(bitcast<f32>(in0[base + 1u]) * inv_w), 0.0, 255.0));
    let b = u32(clamp(round(bitcast<f32>(in0[base + 2u]) * inv_w), 0.0, 255.0));
    out0[idx] = r | (g << 8u) | (b << 16u);
}

@compute @workgroup_size(8, 8, 1)
fn shrink_previous(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dx = gid.x;
    let dy = gid.y;
    let w = p.aux.z & 65535u;
    let h = p.aux.z >> 16u;
    if dx >= w || dy >= h {
        return;
    }
    var cov = 0.0;
    if dx < p.aux.x && dy < p.aux.y {
        cov = area_average_sel(dx, dy, p.size.x, p.size.y, p.aux.x, p.aux.y, p.size.z, p.size.w);
    }
    out0[(dy * w) + dx] = bitcast<u32>(((cov * 2.0) - 1.0) * 8.0);
}

@compute @workgroup_size(8, 8, 1)
fn upsample_area(@builtin(global_invocation_id) gid: vec3<u32>) {
    let vw = p.size.x;
    let vh = p.size.y;
    let ew = p.size.z;
    let eh = p.size.w;
    let stride = p.aux.x;
    let wx = gid.x;
    let dy = gid.y;
    if wx >= stride || dy >= eh {
        return;
    }
    let x0 = wx * 32u;
    var chosen = 0u;
    for (var i = 0u; i < 32u; i = i + 1u) {
        let dx = x0 + i;
        if dx >= ew {
            break;
        }
        let g = sample_bilinear_in0(vw, vh, dx, dy, ew, eh);
        out0[(dy * ew) + dx] = bitcast<u32>(0.075 * clamp(g, -6.0, 6.0));
        if g > 0.0 {
            chosen = chosen | (1u << i);
        }
    }
    out1[(dy * stride) + wx] = chosen;
}

@compute @workgroup_size(8, 8, 1)
fn upsample_marks(@builtin(global_invocation_id) gid: vec3<u32>) {
    let vw = p.size.x;
    let vh = p.size.y;
    let ew = p.size.z;
    let eh = p.size.w;
    let stride = p.aux.x;
    let plane = p.aux.y;
    let wx = gid.x;
    let dy = gid.y;
    if wx >= stride || dy >= eh {
        return;
    }
    let cy = min(u32(floor(((f32(dy) + 0.5) * f32(vh)) / f32(eh))), vh - 1u);
    let x0 = wx * 32u;
    var add_w = 0u;
    var sub_w = 0u;
    for (var i = 0u; i < 32u; i = i + 1u) {
        let dx = x0 + i;
        if dx >= ew {
            break;
        }
        let cx = min(u32(floor(((f32(dx) + 0.5) * f32(vw)) / f32(ew))), vw - 1u);
        let ci = (cy * vw) + cx;
        let m = (in0[ci >> 2u] >> ((ci & 3u) * 8u)) & 3u;
        if (m & 1u) != 0u {
            add_w = add_w | (1u << i);
        }
        if (m & 2u) != 0u {
            sub_w = sub_w | (1u << i);
        }
    }
    let idx = (dy * stride) + wx;
    out0[idx] = add_w;
    out0[plane + idx] = sub_w;
}

@compute @workgroup_size(8, 8, 1)
fn edge_extract_coverage(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = p.size.x;
    let h = p.size.y;
    let tiles_w = p.size.z;
    let stride = p.size.w;
    let plane = p.aux.x;
    let stride4 = p.aux.y;
    let antialias = p.aux.z != 0u;
    let w4 = gid.x;
    let y = gid.y;
    if w4 >= stride4 || y >= h {
        return;
    }
    let x0 = w4 * 4u;
    let ty_off = (y >> 4u) * tiles_w;
    let ly = y & 15u;
    var packed = 0u;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let x = x0 + i;
        if x >= w {
            break;
        }
        let entry = in0[ty_off + (x >> 4u)];
        var val = 0.0;
        if entry != 0u {
            let slot = entry - 1u;
            let p_idx = (ly * 16u) + (x & 15u);
            val = bitcast<f32>(in1[(slot * 1024u) + (p_idx * 4u)]);
        } else {
            let idx = (y * stride) + (x >> 5u);
            let bit = 1u << (x & 31u);
            let on = ((out0[plane + idx] | (out0[idx] & out0[(plane * 2u) + idx])) & bit) != 0u;
            val = select(0.0, 1.0, on);
        }
        if !antialias {
            val = select(0.0, 1.0, val > 0.5);
        }
        packed = packed | (u32(round(clamp(val, 0.0, 1.0) * 255.0)) << (i * 8u));
    }
    out1[8u + (y * stride4) + w4] = packed;
}

@compute @workgroup_size(8, 8, 1)
fn upsample_line_chosen(@builtin(global_invocation_id) gid: vec3<u32>) {
    let sw = p.size.x;
    let sh = p.size.y;
    let w = p.size.z;
    let h = p.size.w;
    let stride = p.aux.x;
    let wx = gid.x;
    let y = gid.y;
    if wx >= stride || y >= h {
        return;
    }
    let x0 = wx * 32u;
    var bits = 0u;
    for (var i = 0u; i < 32u; i = i + 1u) {
        let x = x0 + i;
        if x >= w {
            break;
        }
        if sample_bilinear_in0(sw, sh, x, y, w, h) > 0.5 {
            bits = bits | (1u << i);
        }
    }
    out0[(y * stride) + wx] = bits;
}

@compute @workgroup_size(8, 8, 1)
fn edge_mark_band(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = p.size.x;
    let h = p.size.y;
    let stride = p.size.z;
    let plane = p.size.w;
    let reach = i32(p.aux.x);
    let wx = gid.x;
    let y = gid.y;
    if wx >= stride || y >= h {
        return;
    }
    let vm = valid_word_mask(w, wx);
    var has_one = 0u;
    var has_zero = 0u;
    for (var dy = -reach; dy <= reach; dy = dy + 1) {
        let ny = i32(y) + dy;
        if ny < 0 || ny >= i32(h) {
            continue;
        }
        let span = disc_span(dy, reach);
        if has_one != vm {
            has_one = (has_one | dilate_row(0u, stride, w, u32(ny), wx, span, false, false)) & vm;
        }
        if has_zero != vm {
            has_zero = (has_zero | dilate_row(0u, stride, w, u32(ny), wx, span, true, false)) & vm;
        }
        if has_one == vm && has_zero == vm {
            break;
        }
    }
    let idx = (y * stride) + wx;
    let chosen_w = in0[idx] & vm;
    let add_w = in1[idx] & vm;
    let sub_w = in1[plane + idx] & vm;
    let near_w = has_one & has_zero & (~add_w) & (~sub_w) & vm;
    let inside_w = (chosen_w | add_w) & (~near_w) & (~sub_w) & vm;
    out0[idx] = near_w;
    out0[plane + idx] = inside_w;
}

@compute @workgroup_size(8, 8, 1)
fn edge_mark_ring(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = p.size.x;
    let h = p.size.y;
    let stride = p.size.z;
    let plane = p.size.w;
    let reach = i32(p.aux.x);
    let wx = gid.x;
    let y = gid.y;
    if wx >= stride || y >= h {
        return;
    }
    let vm = valid_word_mask(w, wx);
    var acc = 0u;
    for (var dy = -reach; dy <= reach; dy = dy + 1) {
        let ny = i32(y) + dy;
        if ny < 0 || ny >= i32(h) {
            continue;
        }
        let span = disc_span(dy, reach);
        acc = (acc | dilate_row(0u, stride, w, u32(ny), wx, span, false, true)) & vm;
        if acc == vm {
            break;
        }
    }
    out0[(plane * 2u) + (y * stride) + wx] = acc;
}

@compute @workgroup_size(8, 8, 1)
fn edge_mark_tiles(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = p.size.x;
    let h = p.size.y;
    let stride = p.size.z;
    let tiles_w = p.size.w;
    let tiles_h = p.aux.x;
    let tx = gid.x;
    let ty = gid.y;
    if tx >= tiles_w || ty >= tiles_h {
        return;
    }
    let y0 = select((ty * 16u) - 1u, 0u, ty == 0u);
    let y1 = min(((ty + 1u) * 16u) + 1u, h);
    let x0 = select((tx * 16u) - 1u, 0u, tx == 0u);
    let x1 = min(((tx + 1u) * 16u) + 1u, w);
    var any = false;
    for (var y = y0; y < y1; y = y + 1u) {
        let kw_lo = x0 >> 5u;
        let kw_hi = (x1 - 1u) >> 5u;
        for (var kw = kw_lo; kw <= kw_hi; kw = kw + 1u) {
            let word = in0[(y * stride) + kw];
            if word == 0u {
                continue;
            }
            let b_lo = select(0u, x0 & 31u, kw == kw_lo);
            let b_hi = select(31u, (x1 - 1u) & 31u, kw == kw_hi);
            let cnt = (b_hi - b_lo) + 1u;
            let span_mask = select((1u << cnt) - 1u, 0xffffffffu, cnt >= 32u) << b_lo;
            if (word & span_mask) != 0u {
                any = true;
                break;
            }
        }
        if any {
            break;
        }
    }
    out0[(ty * tiles_w) + tx] = select(0u, 1u, any);
}

@compute @workgroup_size(8, 8, 1)
fn edge_mark_pages(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ew = p.size.x;
    let eh = p.size.y;
    let rw = p.size.z;
    let rh = p.size.w;
    let stride = p.aux.x;
    let plane = p.aux.y;
    let tiles_w = p.aux.z;
    let tiles_h = p.aux.w;
    let pages_w = (rw + 255u) >> 8u;
    let pages_h = (rh + 255u) >> 8u;
    let px = gid.x;
    let py = gid.y;
    if px >= pages_w || py >= pages_h {
        return;
    }
    let tx0 = px * 256u;
    let ty0 = py * 256u;
    let tx1 = min(tx0 + 256u, rw);
    let ty1 = min(ty0 + 256u, rh);
    var dx0 = tx0;
    var dx1 = tx1;
    var dy0 = ty0;
    var dy1 = ty1;
    if ew != rw || eh != rh {
        dx0 = (tx0 * ew) / rw;
        dx1 = min(((tx1 * ew) + rw - 1u) / rw, ew);
        dy0 = (ty0 * eh) / rh;
        dy1 = min(((ty1 * eh) + rh - 1u) / rh, eh);
    }
    var needed = 0u;
    if dx0 < dx1 && dy0 < dy1 {
        let t_x0 = select((dx0 - 2u) >> 4u, 0u, dx0 < 2u);
        let t_x1 = min((dx1 + 1u) >> 4u, tiles_w - 1u);
        let t_y0 = select((dy0 - 2u) >> 4u, 0u, dy0 < 2u);
        let t_y1 = min((dy1 + 1u) >> 4u, tiles_h - 1u);
        for (var ty = t_y0; ty <= t_y1 && needed == 0u; ty = ty + 1u) {
            let row = ty * tiles_w;
            for (var tx = t_x0; tx <= t_x1; tx = tx + 1u) {
                if in1[row + tx] != 0u {
                    needed = 1u;
                    break;
                }
            }
        }
        if needed == 0u {
            let ring = plane * 2u;
            let kw_lo = dx0 >> 5u;
            let kw_hi = (dx1 - 1u) >> 5u;
            for (var y = dy0; y < dy1 && needed == 0u; y = y + 1u) {
                let row = ring + (y * stride);
                for (var kw = kw_lo; kw <= kw_hi; kw = kw + 1u) {
                    let word = in0[row + kw];
                    if word == 0u { continue; }
                    let b_lo = select(0u, dx0 & 31u, kw == kw_lo);
                    let b_hi = select(31u, (dx1 - 1u) & 31u, kw == kw_hi);
                    let cnt = (b_hi - b_lo) + 1u;
                    let mask = select((1u << cnt) - 1u, 0xffffffffu, cnt >= 32u) << b_lo;
                    if (word & mask) != 0u {
                        needed = 1u;
                        break;
                    }
                }
            }
        }
    }
    out0[(py * pages_w) + px] = needed;
}

@compute @workgroup_size(64, 1, 1)
fn edge_count_tile_rows(@builtin(global_invocation_id) gid: vec3<u32>) {
    let tiles_w = p.size.x;
    let tiles_h = p.size.y;
    let ty = gid.x;
    if ty >= tiles_h {
        return;
    }
    let row = ty * tiles_w;
    var count = 0u;
    for (var tx = 0u; tx < tiles_w; tx = tx + 1u) {
        count = count + in0[row + tx];
    }
    out0[ty] = count;
}

@compute @workgroup_size(1, 1, 1)
fn edge_scan_tile_rows() {
    let tiles_h = p.size.x;
    let max_tiles = p.size.y;
    var sum = 0u;
    for (var ty = 0u; ty < tiles_h; ty = ty + 1u) {
        let count = out0[ty];
        out0[ty] = sum;
        sum = sum + count;
    }
    out0[4096u] = min(sum, max_tiles);
    out0[4097u] = 1u;
    out0[4098u] = 1u;
}

@compute @workgroup_size(64, 1, 1)
fn edge_fill_tile_rows(@builtin(global_invocation_id) gid: vec3<u32>) {
    let tiles_w = p.size.x;
    let tiles_h = p.size.y;
    let max_tiles = p.size.z;
    let ty = gid.x;
    if ty >= tiles_h {
        return;
    }
    let row = ty * tiles_w;
    var slot = out0[ty];
    for (var tx = 0u; tx < tiles_w; tx = tx + 1u) {
        if out1[row + tx] == 0u {
            continue;
        }
        if slot < max_tiles {
            out0[4100u + slot] = tx | (ty << 16u);
            out1[row + tx] = slot + 1u;
        } else {
            out1[row + tx] = 0u;
        }
        slot = slot + 1u;
    }
}

@compute @workgroup_size(64, 1, 1)
fn edge_hist_blur(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if idx >= 4096u {
        return;
    }
    let axis = p.size.x;
    let r = (idx >> 8u) & 15u;
    let g = (idx >> 4u) & 15u;
    let b = idx & 15u;
    let kern = array<f32, 5>(0.054488685, 0.24420134, 0.40261995, 0.24420134, 0.054488685);
    var s_in = 0.0;
    var s_out = 0.0;
    let tot_in = in1[8192u];
    let tot_out = in1[8193u];
    let inv_in = 1.0 / f32(max(tot_in, 1u));
    let inv_out = 1.0 / f32(max(tot_out, 1u));
    let c = select(select(b, g, axis == 1u), r, axis == 0u);
    for (var k = 0; k < 5; k = k + 1) {
        let nc = i32(c) + (k - 2);
        if nc < 0 || nc >= 16 {
            continue;
        }
        let nr = select(r, u32(nc), axis == 0u);
        let ng = select(g, u32(nc), axis == 1u);
        let nb = select(b, u32(nc), axis == 2u);
        let ni = (nr << 8u) | (ng << 4u) | nb;
        let wt = kern[k];
        if axis == 0u {
            s_in = s_in + ((f32(in1[ni]) * inv_in) * wt);
            s_out = s_out + ((f32(in1[4096u + ni]) * inv_out) * wt);
        } else {
            s_in = s_in + (bitcast<f32>(in0[ni]) * wt);
            s_out = s_out + (bitcast<f32>(in0[4096u + ni]) * wt);
        }
    }
    if axis < 2u {
        out0[idx] = bitcast<u32>(s_in);
        out0[4096u + idx] = bitcast<u32>(s_out);
    } else {
        var ev = 0.0;
        if min(tot_in, tot_out) > 50u {
            let ratio = log((s_in + 2e-4) / (s_out + 2e-4));
            ev = 0.075 * clamp(ratio, -3.0, 3.0);
        }
        out0[idx] = bitcast<u32>(ev);
    }
}

var<workgroup> sh_lab: array<vec3<f32>, 400>;
var<workgroup> sh_blur: array<vec3<f32>, 324>;

@compute @workgroup_size(16, 16, 1)
fn edge_init_links(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_id) lxy: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    let w = p.size.x;
    let h = p.size.y;
    let is_fine = p.size.z != 0u;
    let slot = wid.x;
    let tile_xy = in1[4100u + slot];
    let tx = tile_xy & 65535u;
    let ty = (tile_xy >> 16u) & 65535u;

    for (var idx = lid; idx < 400u; idx = idx + 256u) {
        let hy = idx / 20u;
        let hx = idx - (hy * 20u);
        let rgx = reflect101((i32(tx * 16u) + i32(hx)) - 2, i32(w));
        let rgy = reflect101((i32(ty * 16u) + i32(hy)) - 2, i32(h));
        var packed = 0u;
        if is_fine {
            let lh_x = u32(clamp((rgx + 2) - i32(tx * 16u), 0, 19));
            let lh_y = u32(clamp((rgy + 2) - i32(ty * 16u), 0, 19));
            packed = in0[(slot * 400u) + (lh_y * 20u) + lh_x];
        } else {
            packed = in0[(u32(rgy) * w) + u32(rgx)];
        }
        sh_lab[idx] = rgb_packed_to_lab(packed);
    }
    workgroupBarrier();

    let k0 = 0.16637851;
    let k1 = 0.66724298;
    for (var idx = lid; idx < 324u; idx = idx + 256u) {
        let by = idx / 18u;
        let bx = idx - (by * 18u);
        let r0 = (by * 20u) + bx;
        let r1 = ((by + 1u) * 20u) + bx;
        let r2 = ((by + 2u) * 20u) + bx;
        let h0 = (k0 * sh_lab[r0]) + (k1 * sh_lab[r0 + 1u]) + (k0 * sh_lab[r0 + 2u]);
        let h1 = (k0 * sh_lab[r1]) + (k1 * sh_lab[r1 + 1u]) + (k0 * sh_lab[r1 + 2u]);
        let h2 = (k0 * sh_lab[r2]) + (k1 * sh_lab[r2 + 1u]) + (k0 * sh_lab[r2 + 2u]);
        sh_blur[idx] = (k0 * h0) + (k1 * h1) + (k0 * h2);
    }
    workgroupBarrier();

    let lx = lxy.x;
    let ly = lxy.y;
    let gx = (tx * 16u) + lx;
    let gy = (ty * 16u) + ly;
    let p_idx = (ly * 16u) + lx;
    let a_base = (slot * 1024u) + (p_idx * 4u);
    let b_base = (slot * 1536u) + (p_idx * 6u);

    out1[b_base] = 0u;
    out1[b_base + 1u] = 0u;
    out1[b_base + 2u] = 0u;
    out1[b_base + 3u] = 0u;

    if gx >= w || gy >= h {
        out0[a_base + 2u] = 0u;
        out1[b_base + 4u] = 0u;
        out1[b_base + 5u] = 0u;
        return;
    }

    var packed = 0u;
    if is_fine {
        packed = in0[(slot * 400u) + ((ly + 2u) * 20u) + (lx + 2u)];
    } else {
        packed = in0[(gy * w) + gx];
    }
    let r_bin = (packed & 255u) >> 4u;
    let g_bin = ((packed >> 8u) & 255u) >> 4u;
    let b_bin = ((packed >> 16u) & 255u) >> 4u;
    let bin = (r_bin << 8u) | (g_bin << 4u) | b_bin;
    out0[a_base + 2u] = in1[bin];

    let c_idx = ((ly + 1u) * 18u) + (lx + 1u);
    let here = sh_blur[c_idx];

    var s0 = 0.0;
    if (gx + 1u) < w {
        let d = here - sh_blur[c_idx + 1u];
        s0 = 1.0 * (0.02 + (1.0 / (1.0 + (dot(d, d) / 81.0))));
    }
    var s1 = 0.0;
    if (gy + 1u) < h {
        let d = here - sh_blur[c_idx + 18u];
        s1 = 1.0 * (0.02 + (1.0 / (1.0 + (dot(d, d) / 81.0))));
    }
    var s2 = 0.0;
    if (gx + 1u) < w && (gy + 1u) < h {
        let d = here - sh_blur[c_idx + 19u];
        s2 = 0.7071 * (0.02 + (1.0 / (1.0 + (dot(d, d) / 81.0))));
    }
    var s3 = 0.0;
    if gx > 0u && (gy + 1u) < h {
        let d = here - sh_blur[c_idx + 17u];
        s3 = 0.7071 * (0.02 + (1.0 / (1.0 + (dot(d, d) / 81.0))));
    }
    out1[b_base + 4u] = pack2x16float(vec2<f32>(s0, s1));
    out1[b_base + 5u] = pack2x16float(vec2<f32>(s2, s3));
}

@compute @workgroup_size(16, 16, 1)
fn edge_init_state(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_id) lxy: vec3<u32>,
) {
    let w = p.size.x;
    let h = p.size.y;
    let stride = p.size.z;
    let plane = p.size.w;
    let sw = p.aux.x;
    let sh = p.aux.y;
    let is_fine = p.aux.z != 0u;
    let slot = wid.x;
    let tile_xy = out1[4100u + slot];
    let tx = tile_xy & 65535u;
    let ty = (tile_xy >> 16u) & 65535u;
    let lx = lxy.x;
    let ly = lxy.y;
    let gx = (tx * 16u) + lx;
    let gy = (ty * 16u) + ly;
    let a_base = (slot * 1024u) + (((ly * 16u) + lx) * 4u);
    if gx >= w || gy >= h {
        out0[a_base] = 0u;
        out0[a_base + 1u] = 0u;
        out0[a_base + 2u] = 0u;
        out0[a_base + 3u] = 0u;
        return;
    }
    let is_near = bit_in1(0u, stride, gx, gy);
    let is_inside = bit_in1(plane, stride, gx, gy);
    var cert = 0.0;
    if is_fine {
        let lv = sample_bilinear_in0(sw, sh, gx, gy, w, h);
        cert = 0.1 * ((2.0 * lv) - 1.0);
    } else {
        cert = bitcast<f32>(in0[(gy * w) + gx]);
    }
    let ev = cert + bitcast<f32>(out0[a_base + 2u]);
    let start = select(0.0, 1.0, select(is_inside, ev > 0.0, is_near));
    out0[a_base] = bitcast<u32>(start);
    out0[a_base + 1u] = bitcast<u32>(start);
    out0[a_base + 2u] = bitcast<u32>(ev);
    out0[a_base + 3u] = u32(is_near);
}

fn pool_a_base_at(gx: u32, gy: u32, slot: u32, tx: u32, ty: u32, tiles_w: u32) -> u32 {
    let ntx = gx >> 4u;
    let nty = gy >> 4u;
    let nlx = gx & 15u;
    let nly = gy & 15u;
    var nslot = slot;
    if ntx != tx || nty != ty {
        let entry = in1[(nty * tiles_w) + ntx];
        if entry == 0u {
            return 0xffffffffu;
        }
        nslot = entry - 1u;
    }
    return (nslot * 1024u) + (((nly * 16u) + nlx) * 4u);
}

fn pool_b_base_at(gx: u32, gy: u32, slot: u32, tx: u32, ty: u32, tiles_w: u32) -> u32 {
    let ntx = gx >> 4u;
    let nty = gy >> 4u;
    let nlx = gx & 15u;
    let nly = gy & 15u;
    var nslot = slot;
    if ntx != tx || nty != ty {
        let entry = in1[(nty * tiles_w) + ntx];
        if entry == 0u {
            return 0xffffffffu;
        }
        nslot = entry - 1u;
    }
    return (nslot * 1536u) + (((nly * 16u) + nlx) * 6u);
}

@compute @workgroup_size(16, 16, 1)
fn edge_dual_step(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_id) lxy: vec3<u32>,
) {
    let w = p.size.x;
    let h = p.size.y;
    let tiles_w = p.size.z;
    let slot = wid.x;
    let tile_xy = in0[4100u + slot];
    let tx = tile_xy & 65535u;
    let ty = (tile_xy >> 16u) & 65535u;
    let lx = lxy.x;
    let ly = lxy.y;
    let gx = (tx * 16u) + lx;
    let gy = (ty * 16u) + ly;
    if gx >= w || gy >= h {
        return;
    }
    let p_idx = (ly * 16u) + lx;
    let a_base = (slot * 1024u) + (p_idx * 4u);
    let b_base = (slot * 1536u) + (p_idx * 6u);
    let ahead_a = bitcast<f32>(out0[a_base + 1u]);
    let free_a = out0[a_base + 3u] != 0u;
    let s01 = unpack2x16float(out1[b_base + 4u]);
    let s23 = unpack2x16float(out1[b_base + 5u]);

    if (gx + 1u) < w {
        let nb = pool_a_base_at(gx + 1u, gy, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu && (free_a || out0[nb + 3u] != 0u) {
            let f = bitcast<f32>(out1[b_base]) + (SETTLE_STEP * (bitcast<f32>(out0[nb + 1u]) - ahead_a));
            out1[b_base] = bitcast<u32>(clamp(f, -s01.x, s01.x));
        }
    }
    if (gy + 1u) < h {
        let nb = pool_a_base_at(gx, gy + 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu && (free_a || out0[nb + 3u] != 0u) {
            let f = bitcast<f32>(out1[b_base + 1u]) + (SETTLE_STEP * (bitcast<f32>(out0[nb + 1u]) - ahead_a));
            out1[b_base + 1u] = bitcast<u32>(clamp(f, -s01.y, s01.y));
        }
    }
    if (gx + 1u) < w && (gy + 1u) < h {
        let nb = pool_a_base_at(gx + 1u, gy + 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu && (free_a || out0[nb + 3u] != 0u) {
            let f = bitcast<f32>(out1[b_base + 2u]) + (SETTLE_STEP * (bitcast<f32>(out0[nb + 1u]) - ahead_a));
            out1[b_base + 2u] = bitcast<u32>(clamp(f, -s23.x, s23.x));
        }
    }
    if gx > 0u && (gy + 1u) < h {
        let nb = pool_a_base_at(gx - 1u, gy + 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu && (free_a || out0[nb + 3u] != 0u) {
            let f = bitcast<f32>(out1[b_base + 3u]) + (SETTLE_STEP * (bitcast<f32>(out0[nb + 1u]) - ahead_a));
            out1[b_base + 3u] = bitcast<u32>(clamp(f, -s23.y, s23.y));
        }
    }
}

@compute @workgroup_size(16, 16, 1)
fn edge_primal_step(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_id) lxy: vec3<u32>,
) {
    let w = p.size.x;
    let h = p.size.y;
    let tiles_w = p.size.z;
    let slot = wid.x;
    let tile_xy = in0[4100u + slot];
    let tx = tile_xy & 65535u;
    let ty = (tile_xy >> 16u) & 65535u;
    let lx = lxy.x;
    let ly = lxy.y;
    let gx = (tx * 16u) + lx;
    let gy = (ty * 16u) + ly;
    if gx >= w || gy >= h {
        return;
    }
    let p_idx = (ly * 16u) + lx;
    let a_base = (slot * 1024u) + (p_idx * 4u);
    if out0[a_base + 3u] == 0u {
        return;
    }
    let b_base = (slot * 1536u) + (p_idx * 6u);
    var change = bitcast<f32>(out0[a_base + 2u]);
    change = change + bitcast<f32>(out1[b_base]);
    change = change + bitcast<f32>(out1[b_base + 1u]);
    change = change + bitcast<f32>(out1[b_base + 2u]);
    change = change + bitcast<f32>(out1[b_base + 3u]);

    if gx > 0u {
        let nb = pool_b_base_at(gx - 1u, gy, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu {
            change = change - bitcast<f32>(out1[nb]);
        }
    }
    if gy > 0u {
        let nb = pool_b_base_at(gx, gy - 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu {
            change = change - bitcast<f32>(out1[nb + 1u]);
        }
    }
    if gx > 0u && gy > 0u {
        let nb = pool_b_base_at(gx - 1u, gy - 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu {
            change = change - bitcast<f32>(out1[nb + 2u]);
        }
    }
    if (gx + 1u) < w && gy > 0u {
        let nb = pool_b_base_at(gx + 1u, gy - 1u, slot, tx, ty, tiles_w);
        if nb != 0xffffffffu {
            change = change - bitcast<f32>(out1[nb + 3u]);
        }
    }

    let sel = bitcast<f32>(out0[a_base]);
    let settled = clamp(sel + (SETTLE_STEP * change), 0.0, 1.0);
    out0[a_base + 1u] = bitcast<u32>((2.0 * settled) - sel);
    out0[a_base] = bitcast<u32>(settled);
}

@compute @workgroup_size(8, 8, 1)
fn edge_extract_coarse(@builtin(global_invocation_id) gid: vec3<u32>) {
    let sw = p.size.x;
    let sh = p.size.y;
    let tiles_w = p.size.z;
    let stride = p.size.w;
    let plane = p.aux.x;
    let x = gid.x;
    let y = gid.y;
    if x >= sw || y >= sh {
        return;
    }
    let entry = in0[((y >> 4u) * tiles_w) + (x >> 4u)];
    var val = 0.0;
    if entry != 0u {
        let slot = entry - 1u;
        let p_idx = ((y & 15u) * 16u) + (x & 15u);
        val = bitcast<f32>(in1[(slot * 1024u) + (p_idx * 4u)]);
    } else {
        let w = out1[plane + (y * stride) + (x >> 5u)];
        val = select(0.0, 1.0, ((w >> (x & 31u)) & 1u) != 0u);
    }
    out0[(y * sw) + x] = bitcast<u32>(val);
}
