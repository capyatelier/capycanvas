struct WetPickupDab {
    center_radii: vec4<f32>,
    rot_fresh_empty: vec4<f32>,
    fg_color: vec4<f32>,
}

struct WetPickupUniform {
    grid_origin_dims: vec4<i32>,
    extent_count_flags: vec4<u32>,
    wet_params: vec4<f32>,
    dabs: array<WetPickupDab, 4>,
}

@group(0) @binding(1) var<uniform> pickup: WetPickupUniform;
@group(0) @binding(2) var<storage, read> slot_grid: array<i32>;
@group(0) @binding(3) var<storage, read_write> reservoir_buf: array<vec2<u32>>;

fn load_res(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return unpack_res(reservoir_buf[slot * 4096u + ly * 64u + lx]);
}

fn store_res(slot: u32, lx: u32, ly: u32, v: vec4<f32>) {
    reservoir_buf[slot * 4096u + ly * 64u + lx] = pack_res(v);
}

fn sample_work_px(px: i32, py: i32) -> vec4<f32> {
    let ex = i32(pickup.extent_count_flags.x);
    let ey = i32(pickup.extent_count_flags.y);
    if px < 0 || py < 0 || px >= ex || py >= ey {
        return vec4<f32>(0.0);
    }
    let sx = (px >> 6) - pickup.grid_origin_dims.x;
    let sy = (py >> 6) - pickup.grid_origin_dims.y;
    let gw = pickup.grid_origin_dims.z;
    if sx < 0 || sy < 0 || sx >= gw || sy >= pickup.grid_origin_dims.w {
        return vec4<f32>(0.0);
    }
    let slot = slot_grid[sy * gw + sx];
    if slot < 0 {
        return vec4<f32>(0.0);
    }
    return load_work_state(u32(slot) * 4096u + u32(py & 63) * 64u + u32(px & 63));
}

fn sample_work_bilinear(pos: vec2<f32>) -> vec4<f32> {
    let f = pos - vec2<f32>(0.5);
    let p0 = vec2<i32>(floor(f));
    let t = f - vec2<f32>(p0);
    let c0 = mix(sample_work_px(p0.x, p0.y), sample_work_px(p0.x + 1, p0.y), t.x);
    let c1 = mix(sample_work_px(p0.x, p0.y + 1), sample_work_px(p0.x + 1, p0.y + 1), t.x);
    return mix(c0, c1, t.y);
}

@compute @workgroup_size(8, 8)
fn pickup_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u { return; }
    let count = pickup.extent_count_flags.z;
    let flags = pickup.extent_count_flags.w;
    let mix_space = flags & 15u;
    let initialized = (flags & 256u) != 0u;
    let carry = pickup.wet_params.x;
    let u = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / 64.0 * 2.0 - vec2<f32>(1.0);
    var res = select(vec4<f32>(0.0), load_res(3u, id.x, id.y), initialized);

    for (var d = 0u; d < count; d += 1u) {
        let dab = pickup.dabs[d];
        let local = u * dab.center_radii.zw;
        let rot = dab.rot_fresh_empty.xy;
        let world = dab.center_radii.xy + vec2<f32>(rot.x * local.x - rot.y * local.y, rot.y * local.x + rot.x * local.y);
        let under = sample_work_bilinear(world);
        let fresh = dab.rot_fresh_empty.z;
        let empty_alpha = dab.rot_fresh_empty.w;
        let fg = dab.fg_color.rgb;

        var picked = under;
        if (initialized || d > 0u) && carry > 0.0 {
            let a_pick = clamp(mix(under.a, res.a, carry), 0.0, 1.0);
            if under.a > 1e-5 && res.a > 1e-5 {
                let t_keep = clamp((carry * res.a) / max(a_pick, 1e-5), 0.0, 1.0);
                picked = vec4<f32>(stamp_mix_color(under.rgb / under.a, res.rgb / res.a, t_keep, mix_space) * a_pick, a_pick);
            } else if res.a > 1e-5 {
                picked = vec4<f32>((res.rgb / res.a) * a_pick, a_pick);
            } else if under.a > 1e-5 {
                picked = vec4<f32>((under.rgb / under.a) * a_pick, a_pick);
            } else {
                picked = vec4<f32>(0.0);
            }
        }

        var loaded = picked;
        if fresh > 0.0 {
            if picked.a <= 1e-5 {
                loaded = vec4<f32>(fg * empty_alpha, empty_alpha);
            } else {
                let out_a = clamp(max(picked.a, empty_alpha), 0.0, 1.0);
                loaded = vec4<f32>(stamp_mix_color(picked.rgb / picked.a, fg, fresh, mix_space) * out_a, out_a);
            }
        }
        store_res(d, id.x, id.y, loaded);
        res = loaded;
    }
    store_res(3u, id.x, id.y, res);
}

fn blur_axis(id: vec3<u32>, horiz: bool) -> vec4<f32> {
    let sigma = max(pickup.wet_params.y, 0.25);
    let rad = min(10, max(1, i32(ceil(sigma * 2.2))));
    let inv2s2 = 0.5 / (sigma * sigma);
    let src_slot = select(id.z + 4u, id.z, horiz);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var j = -rad; j <= rad; j += 1) {
        let sx = select(id.x, u32(clamp(i32(id.x) + j, 0, 63)), horiz);
        let sy = select(u32(clamp(i32(id.y) + j, 0, 63)), id.y, horiz);
        let w = exp(-f32(j * j) * inv2s2);
        sum += load_res(src_slot, sx, sy) * w;
        wsum += w;
    }
    return sum / wsum;
}

@compute @workgroup_size(8, 8)
fn blur_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u || id.z >= pickup.extent_count_flags.z { return; }
    store_res(id.z + 4u, id.x, id.y, blur_axis(id, true));
}

@compute @workgroup_size(8, 8)
fn blur_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = pickup.extent_count_flags.z;
    if id.x >= 64u || id.y >= 64u || id.z >= count { return; }
    let out = blur_axis(id, false);
    store_res(id.z, id.x, id.y, out);
    if id.z + 1u == count {
        store_res(3u, id.x, id.y, out);
    }
}
