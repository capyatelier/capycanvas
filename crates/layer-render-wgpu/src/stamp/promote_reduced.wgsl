struct PromoteReducedParams {
    constant_rgb: vec4<f32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_params: vec4<f32>,
    modes_count: vec4<u32>,
    flags: vec4<u32>,
}

struct PromoteReducedSlot {
    origin_dst: vec4<u32>,
    neighbors: array<vec4<i32>, 3>,
}

@group(0) @binding(0) var<uniform> params: PromoteReducedParams;
@group(0) @binding(1) var<storage, read> slots: array<PromoteReducedSlot>;
@group(0) @binding(2) var<storage, read> src_buf: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> dst_buf: array<u32>;
@group(0) @binding(4) var grain_tex: texture_2d<f32>;
@group(0) @binding(5) var grain_sampler: sampler;

fn neighbor_slot(slot_entry: PromoteReducedSlot, tx: u32, ty: u32) -> i32 {
    let idx = ty * 3u + tx;
    let v = slot_entry.neighbors[idx >> 2u];
    let k = idx & 3u;
    return select(select(v.x, v.y, k == 1u), select(v.z, v.w, k == 3u), k >= 2u);
}

fn read_single(slot_entry: PromoteReducedSlot, cx: i32, cy: i32, per_slot: i32) -> f32 {
    let grid_max = per_slot * 3;
    if cx < 0 || cy < 0 || cx >= grid_max || cy >= grid_max {
        return 0.0;
    }
    let tx = u32(cx / per_slot);
    let ty = u32(cy / per_slot);
    let slot = neighbor_slot(slot_entry, tx, ty);
    if slot < 0 {
        return 0.0;
    }
    let qx = u32(cx % per_slot);
    let qy = u32(cy % per_slot);
    let q = src_buf[u32(slot) * 256u + qy * 8u + (qx >> 2u)];
    let pair = select(q.x, q.y, (qx & 2u) != 0u);
    let vals = unpack2x16unorm(pair);
    return select(vals.x, vals.y, (qx & 1u) != 0u);
}

fn read_anchor4(slot_entry: PromoteReducedSlot, cx: i32, cy: i32, per_slot: i32) -> vec4<f32> {
    let grid_max = per_slot * 3;
    if cx < 0 || cy < 0 || cx >= grid_max || cy >= grid_max {
        return vec4<f32>(0.0);
    }
    let tx = u32(cx / per_slot);
    let ty = u32(cy / per_slot);
    let slot = neighbor_slot(slot_entry, tx, ty);
    if slot < 0 {
        return vec4<f32>(0.0);
    }
    let qx = u32(cx % per_slot);
    let qy = u32(cy % per_slot);
    let raw = src_buf[u32(slot) * 1024u + qy * 32u + qx];
    let p01 = unpack2x16unorm(raw.x);
    let p23 = unpack2x16unorm(raw.y);
    return vec4<f32>(p01.x, p01.y, p23.x, p23.y);
}

fn sample_grain(world: vec2<f32>, invert: bool) -> f32 {
    let p = world + params.grain_tile.zw;
    let uv = vec2<f32>(dot(params.grain_axes.xz, p), dot(params.grain_axes.yw, p)) / params.grain_tile.xy;
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, params.grain_params.y).r;
    return adjust_grain(raw, params.grain_params.z, params.grain_params.w, invert);
}

fn reconstruct_pixel(slot_entry: PromoteReducedSlot, lx: u32, ly: u32) -> f32 {
    let is_anchor4 = params.modes_count.x != 0u;
    let pitch = params.modes_count.z;
    let per_slot = i32(64u / pitch);
    let pf = f32(pitch);
    let shifted_f = vec2<f32>(f32(lx + 64u) + 0.5, f32(ly + 64u) + 0.5);
    let fc = shifted_f / pf - vec2<f32>(0.5);
    let c0 = vec2<i32>(floor(fc));
    let frac = fc - vec2<f32>(c0);
    let invert = params.flags.y != 0u;
    let world = vec2<f32>(f32(slot_entry.origin_dst.x + lx) + 0.5, f32(slot_entry.origin_dst.y + ly) + 0.5);

    if is_anchor4 {
        let a00 = read_anchor4(slot_entry, c0.x, c0.y, per_slot);
        let a10 = read_anchor4(slot_entry, c0.x + 1, c0.y, per_slot);
        let a01 = read_anchor4(slot_entry, c0.x, c0.y + 1, per_slot);
        let a11 = read_anchor4(slot_entry, c0.x + 1, c0.y + 1, per_slot);
        let anchors = mix(mix(a00, a10, frac.x), mix(a01, a11, frac.x), frac.y);
        if all(anchors == vec4<f32>(0.0)) {
            return 0.0;
        }
        let g = sample_grain(world, invert);
        return eval_cubic_anchors(anchors, g);
    }

    let s00 = read_single(slot_entry, c0.x, c0.y, per_slot);
    let s10 = read_single(slot_entry, c0.x + 1, c0.y, per_slot);
    let s01 = read_single(slot_entry, c0.x, c0.y + 1, per_slot);
    let s11 = read_single(slot_entry, c0.x + 1, c0.y + 1, per_slot);
    var a = mix(mix(s00, s10, frac.x), mix(s01, s11, frac.x), frac.y);
    if a > 0.0 && params.flags.x != 0u {
        let g = sample_grain(world, invert);
        a = apply_grain_mode(a, g, params.grain_params.x, 0u);
    }
    return clamp(a, 0.0, 1.0);
}

fn write_color(dst_slot: u32, px: u32, dst_mode: u32, a: f32) {
    write_promoted_color(dst_slot, px, dst_mode, vec4<f32>(params.constant_rgb.rgb * a, a));
}

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pair_idx = gid.x;
    let slot_i = gid.y;
    if pair_idx >= 2048u || slot_i >= params.modes_count.w {
        return;
    }
    let slot_entry = slots[slot_i];
    let dst_slot = slot_entry.origin_dst.z;
    let dst_mode = params.modes_count.y;
    let lx0 = (pair_idx & 31u) * 2u;
    let ly = pair_idx >> 5u;
    let a0 = reconstruct_pixel(slot_entry, lx0, ly);
    let a1 = reconstruct_pixel(slot_entry, lx0 + 1u, ly);
    if dst_mode == 0u {
        dst_buf[dst_slot * 2048u + pair_idx] = pack2x16unorm(vec2<f32>(a0, a1));
    } else {
        let px0 = ly * 64u + lx0;
        write_color(dst_slot, px0, dst_mode, a0);
        write_color(dst_slot, px0 + 1u, dst_mode, a1);
    }
}
