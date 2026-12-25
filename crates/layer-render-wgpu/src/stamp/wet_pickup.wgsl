struct WetPickupDab {
    center_radii: vec4<f32>,
    rot_fresh_kept: vec4<f32>,
    fg_hold: vec4<f32>,
    tip_fade: vec4<f32>,
}

struct WetPickupUniform {
    grid_origin_dims: vec4<i32>,
    extent_count_flags: vec4<u32>,
    wet_params: vec4<f32>,
    dabs: array<WetPickupDab, 4>,
    second: vec4<f32>,
}

@group(0) @binding(1) var<uniform> pickup: WetPickupUniform;
@group(0) @binding(2) var<storage, read> slot_grid: array<i32>;
@group(0) @binding(3) var<storage, read_write> reservoir_buf: array<vec2<u32>>;
@group(0) @binding(4) var tip_tex: texture_2d_array<f32>;
@group(0) @binding(5) var tip_sampler: sampler;
@group(0) @binding(6) var second_tex: texture_2d_array<f32>;

fn load_raw(slot: u32, lx: u32, ly: u32) -> vec2<u32> {
    return reservoir_buf[slot * 4096u + ly * 64u + lx];
}

fn store_res(slot: u32, lx: u32, ly: u32, v: vec4<f32>, held: bool) {
    reservoir_buf[slot * 4096u + ly * 64u + lx] = pack_res(v, held);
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

const LINEAR_MIX_FEED: f32 = 0.1;

struct Donor {
    paint: vec4<f32>,
    found: bool,
}

fn tip_contact(dab: WetPickupDab, offset: vec2<f32>, no_aa: bool) -> f32 {
    let rot = dab.rot_fresh_kept.xy;
    let u = vec2<f32>(rot.x * offset.x + rot.y * offset.y, rot.x * offset.y - rot.y * offset.x) / dab.center_radii.zw;
    let tilt = clamp(1.0 - dot(offset, dab.tip_fade.zw), 0.0, 1.0);
    return eval_tip(u, dab.tip_fade.x, dab.tip_fade.y, no_aa) * tilt;
}

fn sample_work_touched(dab: WetPickupDab, pos: vec2<f32>, no_aa: bool) -> Donor {
    let f = pos - vec2<f32>(0.5);
    let p0 = vec2<i32>(floor(f));
    let t = f - vec2<f32>(p0);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    for (var i = 0; i < 4; i += 1) {
        let o = vec2<i32>(i & 1, i >> 1);
        let p = p0 + o;
        let centre = vec2<f32>(p) + vec2<f32>(0.5);
        let bilinear = select(1.0 - t.x, t.x, o.x == 1) * select(1.0 - t.y, t.y, o.y == 1);
        let touched = tip_contact(dab, centre - dab.center_radii.xy, no_aa) > 0.0;
        let w = select(0.0, bilinear * brush_selection_at(centre), touched);
        sum += sample_work_px(p.x, p.y) * w;
        weight += w;
    }
    return Donor(select(vec4<f32>(0.0), sum / weight, weight > 1e-6), weight > 1e-6);
}

fn two_color_load(fg: vec3<f32>, u: vec2<f32>, mix_space: u32) -> vec3<f32> {
    let weight = textureSampleLevel(second_tex, tip_sampler, u * 0.5 + vec2<f32>(0.5), 0u, pickup.wet_params.y).r;
    return stamp_mix_color(fg, pickup.second.rgb, clamp(pickup.second.a * weight, 0.0, 1.0), mix_space);
}

@compute @workgroup_size(8, 8)
fn pickup_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u { return; }
    let count = pickup.extent_count_flags.z;
    let flags = pickup.extent_count_flags.w;
    let mix_space = flags & 15u;
    let initialized = (flags & 256u) != 0u;
    let no_aa = (flags & 512u) != 0u;
    let u = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / 64.0 * 2.0 - vec2<f32>(1.0);
    let stored = load_raw(3u, id.x, id.y);
    var res = select(vec4<f32>(0.0), unpack_res(stored), initialized);
    var held = initialized && res_held(stored);

    for (var d = 0u; d < count; d += 1u) {
        let dab = pickup.dabs[d];
        let local = u * dab.center_radii.zw;
        let rot = dab.rot_fresh_kept.xy;
        let offset = vec2<f32>(rot.x * local.x - rot.y * local.y, rot.y * local.x + rot.x * local.y);
        let world = dab.center_radii.xy + offset;
        let feeding = dab.rot_fresh_kept.z > 0.0;
        var fg = dab.fg_hold.rgb;
        if TWO_COLOR && feeding {
            fg = two_color_load(fg, u, mix_space);
        }
        let tilt = clamp(1.0 - dot(offset, dab.tip_fade.zw), 0.0, 1.0);
        let contact = eval_tip(u, dab.tip_fade.x, dab.tip_fade.y, no_aa) * tilt * brush_selection_at(world);
        var donor = Donor(vec4<f32>(0.0), false);
        if contact > 0.0 { donor = sample_work_touched(dab, world, no_aa); }
        let under = donor.paint;
        let supply = dab.rot_fresh_kept.z;
        let reloads = dab.rot_fresh_kept.w < 0.0;
        let kept = select(dab.rot_fresh_kept.w, -1.0 - dab.rot_fresh_kept.w, reloads);
        held = held && !reloads;
        res = select(res, vec4<f32>(0.0), reloads);
        let hold = dab.fg_hold.w;
        let displaced = supply * contact * under.a * hold;
        let fresh = supply - displaced;
        let taken = contact * (1.0 - supply - kept) + displaced;
        let carry = select(1.0, 1.0 - taken / (1.0 - fresh), donor.found && held && fresh < 1.0);
        let feed = select(0.0, supply * (1.0 - hold) / (1.0 - kept), kept < 1.0);
        let linear_shares = min(feed / LINEAR_MIX_FEED, 1.0);

        var picked = select(res, under, donor.found && !held);
        if carry < 1.0 {
            let a_pick = clamp(mix(under.a, res.a, carry), 0.0, 1.0);
            if under.a > 1e-5 && res.a > 1e-5 {
                let t_keep = clamp((carry * res.a) / max(a_pick, 1e-5), 0.0, 1.0);
                picked = vec4<f32>(stamp_carry_color(under.rgb / under.a, res.rgb / res.a, t_keep, mix_space, linear_shares) * a_pick, a_pick);
            } else if res.a > 1e-5 {
                picked = vec4<f32>((res.rgb / res.a) * a_pick, a_pick);
            } else if under.a > 1e-5 {
                picked = vec4<f32>((under.rgb / under.a) * a_pick, a_pick);
            } else {
                picked = vec4<f32>(0.0);
            }
        }

        held = held || donor.found;
        var loaded = picked;
        if feeding {
            held = true;
            let reloaded = clamp(picked.a + fresh * (1.0 - picked.a), 0.0, 1.0);
            var color = fg;
            if picked.a > 1e-5 {
                color = stamp_carry_color(picked.rgb / picked.a, fg, fresh / reloaded, mix_space, 1.0);
            }
            let covered = min(reloaded + displaced * (1.0 - under.a), 1.0);
            loaded = vec4<f32>(color * covered, covered);
        }
        store_res(d, id.x, id.y, loaded, held);
        res = loaded;
    }
    store_res(3u, id.x, id.y, res, held);
}

struct Blurred {
    paint: vec4<f32>,
    held: bool,
}

fn blur_axis(id: vec3<u32>, horiz: bool) -> Blurred {
    let sigma = max(pickup.wet_params.x, 0.25);
    let rad = min(10, max(1, i32(ceil(sigma * 2.2))));
    let inv2s2 = 0.5 / (sigma * sigma);
    let src_slot = select(id.z + 4u, id.z, horiz);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    var lo = vec4<f32>(0.0);
    var hi = 0.0;
    var residual = vec4<f32>(0.0);
    for (var j = -rad; j <= rad; j += 1) {
        let sx = select(id.x, u32(clamp(i32(id.x) + j, 0, 63)), horiz);
        let sy = select(u32(clamp(i32(id.y) + j, 0, 63)), id.y, horiz);
        let raw = load_raw(src_slot, sx, sy);
        let w = select(0.0, exp(-f32(j * j) * inv2s2), res_held(raw));
        let paint = unpack_res(raw);
        sum += paint * w;
        wsum += w;
        if PIGMENT && w > 0.0 && working_has_color(paint.a) {
            let sp = paint_working_to_ks(paint.rgb / paint.a);
            let share = w * paint.a;
            let k = share * share * sp.strength;
            lo += sp.lo * k;
            hi += sp.hi * k;
            residual += vec4<f32>(sp.residual * k, k);
        }
    }
    if wsum <= 0.0 { return Blurred(vec4<f32>(0.0), false); }
    let average = sum / wsum;
    if !PIGMENT || residual.w <= 0.0 { return Blurred(average, true); }
    return Blurred(vec4<f32>(paint_ks_to_working(lo / residual.w, hi / residual.w, residual.xyz / residual.w) * average.a, average.a), true);
}

@compute @workgroup_size(8, 8)
fn blur_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u || id.z >= pickup.extent_count_flags.z { return; }
    let out = blur_axis(id, true);
    store_res(id.z + 4u, id.x, id.y, out.paint, out.held);
}

@compute @workgroup_size(8, 8)
fn blur_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = pickup.extent_count_flags.z;
    if id.x >= 64u || id.y >= 64u || id.z >= count { return; }
    let out = blur_axis(id, false);
    store_res(id.z, id.x, id.y, out.paint, out.held);
    if id.z + 1u == count {
        store_res(3u, id.x, id.y, out.paint, out.held);
    }
}
