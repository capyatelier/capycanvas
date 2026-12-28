struct WetPickupDab {
    center_radii: vec4<f32>,
    rot_fresh_kept: vec4<f32>,
    fg_hold: vec4<f32>,
    tip_fade: vec4<f32>,
    evened: vec4<f32>,
    load_pose: vec4<f32>,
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

fn first_slot() -> u32 { return pickup.extent_count_flags.w >> 16u; }

fn load_raw(slot: u32, lx: u32, ly: u32) -> vec2<u32> {
    return reservoir_buf[(first_slot() + slot) * 4096u + ly * 64u + lx];
}

fn spread_rounding(v: vec4<f32>, texel: vec2<u32>, phase: f32) -> vec4<f32> {
    if phase == 0.0 { return v; }
    let noise = fract(52.9829189 * fract(dot(vec2<f32>(texel), vec2<f32>(0.06711056, 0.00583715))) + phase);
    let half_float = (bitcast<vec3<u32>>(v.rgb) + vec3<u32>(u32(noise * 8192.0))) & vec3<u32>(0xffffe000u);
    return vec4<f32>(bitcast<vec3<f32>>(half_float), floor(v.a * 32767.0 + noise) / 32767.0);
}

fn store_res(slot: u32, lx: u32, ly: u32, v: vec4<f32>, held: bool) {
    reservoir_buf[(first_slot() + slot) * 4096u + ly * 64u + lx] = pack_res(spread_rounding(v, vec2<u32>(lx, ly), pickup.dabs[0].evened.y), held);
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

fn turned(turn: vec2<f32>, v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(turn.x * v.x - turn.y * v.y, turn.y * v.x + turn.x * v.y);
}

fn tip_local(dab: WetPickupDab, offset: vec2<f32>) -> vec2<f32> {
    return turned(vec2<f32>(1.0, -1.0) * dab.rot_fresh_kept.xy, offset) / dab.center_radii.zw;
}

fn tip_contact(dab: WetPickupDab, offset: vec2<f32>, no_aa: bool) -> f32 {
    let tilt = clamp(1.0 - dot(offset, dab.tip_fade.zw), 0.0, 1.0);
    return eval_tip(tip_local(dab, offset), dab.tip_fade.x, dab.tip_fade.y, no_aa) * tilt;
}

fn sample_work_touched(dab: WetPickupDab, pos: vec2<f32>, no_aa: bool, tap_base: u32, one_load: bool) -> Donor {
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
        let touched = one_load || tip_contact(dab, centre - dab.center_radii.xy, no_aa) > 0.0;
        let w = select(0.0, bilinear * brush_selection_at(centre), touched);
        var tap = vec4<f32>(0.0);
        if GATHERED_TAPS {
            tap = load_work_state(tap_base + u32(i));
        } else {
            tap = sample_work_px(p.x, p.y);
        }
        if one_load { tap = working_encode(tap); }
        sum += tap * w;
        weight += w;
    }
    return Donor(select(vec4<f32>(0.0), sum / weight, weight > 1e-6), weight > 1e-6);
}

fn one_load_cell_weight(dab: WetPickupDab, cell: vec2<u32>, u: vec2<f32>, offset: vec2<f32>, no_aa: bool) -> f32 {
    if clamp(1.0 - dot(offset, dab.tip_fade.zw), 0.0, 1.0) <= 0.0 {
        return 0.0;
    }
    if dab.tip_fade.x < 0.0 {
        return select(0.0, 1.0, eval_tip(u, dab.tip_fade.x, dab.tip_fade.y, no_aa) > 0.0);
    }
    let dims = textureDimensions(tip_tex, 0);
    let df = vec2<f32>(dims);
    let dmax = vec2<i32>(dims) - vec2<i32>(1);
    let layer = i32(tip_layer(dab.tip_fade.y));
    let disk_clip = dab.tip_fade.y < 0.0;
    let nx = clamp((dims.x + 63u) / 64u, 1u, 4u);
    let ny = clamp((dims.y + 63u) / 64u, 1u, 4u);
    let total = nx * ny;
    let cf = vec2<f32>(cell);
    let phase_x = select(0.5, fract(cf.x * 0.75487766 + cf.y * 0.56984029), dims.x > 256u);
    let phase_y = select(0.5, fract(cf.x * 0.56984029 + cf.y * 0.75487766), dims.y > 256u);
    var hits = 0.0;
    for (var i = 0u; i < total; i += 1u) {
        let sx = f32(i % nx);
        let sy = f32(i / nx);
        let uv = vec2<f32>(
            (cf.x + (sx + phase_x) / f32(nx)) / 64.0,
            (cf.y + (sy + phase_y) / f32(ny)) / 64.0,
        );
        let local = uv * 2.0 - vec2<f32>(1.0);
        if !disk_clip || dot(local, local) < 1.0 {
            let tc = clamp(vec2<i32>(floor(uv * df)), vec2<i32>(0), dmax);
            let v = textureLoad(tip_tex, tc, layer, 0).r;
            if select(v > 0.0, v >= 0.5, no_aa) { hits += 1.0; }
        }
    }
    return hits / f32(total);
}

fn reload_ratio(fresh: f32, alpha: f32) -> vec2<f32> {
    let reloaded = clamp(alpha + fresh * (1.0 - alpha), 0.0, 1.0);
    return vec2<f32>(reloaded, select(1.0, fresh / reloaded, reloaded > 1e-6));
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
    if pickup.wet_params.z > 0.5 {
        let dab = pickup.dabs[0];
        let offset = turned(dab.load_pose.xy, u * dab.load_pose.zw);
        let world = dab.center_radii.xy + offset;
        let cell_w = one_load_cell_weight(dab, id.xy, u, offset, no_aa);
        var donor = Donor(vec4<f32>(0.0), false);
        if cell_w > 0.0 && brush_selection_at(world) > 0.0 {
            donor = sample_work_touched(dab, world, no_aa, (id.y * 64u + id.x) * 4u, true);
        }
        store_res(0u, id.x, id.y, donor.paint, donor.found);
        store_res(1u, id.x, id.y, vec4<f32>(cell_w, 0.0, 0.0, 0.0), donor.found);
        return;
    }
    var res = vec4<f32>(0.0);
    var held = false;
    if initialized {
        let stored = load_raw(3u, id.x, id.y);
        res = unpack_res(stored);
        held = res_held(stored);
    }

    for (var d = 0u; d < count; d += 1u) {
        let dab = pickup.dabs[d];
        let offset = turned(dab.load_pose.xy, u * dab.load_pose.zw);
        let world = dab.center_radii.xy + offset;
        let contact = tip_contact(dab, offset, no_aa) * brush_selection_at(world);
        var donor = Donor(vec4<f32>(0.0), false);
        let tap_base = (d * 4096u + id.y * 64u + id.x) * 4u;
        if contact > 0.0 { donor = sample_work_touched(dab, world, no_aa, tap_base, false); }
        let feeding = dab.rot_fresh_kept.z > 0.0;
        var fg = dab.fg_hold.rgb;
        if TWO_COLOR && feeding {
            fg = two_color_load(fg, tip_local(dab, offset), mix_space);
        }
        let under = donor.paint;
        let supply = dab.rot_fresh_kept.z;
        let kept = dab.rot_fresh_kept.w;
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
            let load = reload_ratio(fresh, picked.a);
            var color = fg;
            if picked.a > 1e-5 {
                color = stamp_carry_color(picked.rgb / picked.a, fg, load.y, mix_space, 1.0);
            }
            let covered = min(load.x + displaced * (1.0 - under.a), 1.0);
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

struct LoadSum {
    paint: vec4<f32>,
    lo: vec4<f32>,
    residual: vec4<f32>,
    hi: f32,
    weight: f32,
}

fn add_paint(sum: ptr<function, LoadSum>, paint: vec4<f32>, w: f32) {
    (*sum).paint += paint * w;
    (*sum).weight += w;
    if PIGMENT && w > 0.0 && working_has_color(paint.a) {
        let sp = paint_working_to_ks(paint.rgb / paint.a);
        let share = w * paint.a;
        let k = share * share * sp.strength;
        (*sum).lo += sp.lo * k;
        (*sum).hi += sp.hi * k;
        (*sum).residual += vec4<f32>(sp.residual * k, k);
    }
}

fn mean_paint(sum: LoadSum) -> Blurred {
    if sum.weight <= 0.0 { return Blurred(vec4<f32>(0.0), false); }
    let average = sum.paint / sum.weight;
    let k = sum.residual.w;
    if !PIGMENT || k <= 0.0 { return Blurred(average, true); }
    return Blurred(vec4<f32>(paint_ks_to_working(sum.lo / k, sum.hi / k, sum.residual.xyz / k) * average.a, average.a), true);
}

fn blur_axis(id: vec3<u32>, horiz: bool) -> Blurred {
    let shares = pickup.dabs[id.z].evened.zw;
    let sigma = max(pickup.wet_params.x * select(shares.y, shares.x, horiz), 0.25);
    let rad = min(10, max(1, i32(ceil(sigma * 2.2))));
    let inv2s2 = 0.5 / (sigma * sigma);
    let src_slot = select(id.z + 4u, id.z, horiz);
    var sum = LoadSum();
    for (var j = -rad; j <= rad; j += 1) {
        let sx = select(id.x, u32(clamp(i32(id.x) + j, 0, 63)), horiz);
        let sy = select(u32(clamp(i32(id.y) + j, 0, 63)), id.y, horiz);
        let raw = load_raw(src_slot, sx, sy);
        add_paint(&sum, unpack_res(raw), select(0.0, exp(-f32(j * j) * inv2s2), res_held(raw)));
    }
    return mean_paint(sum);
}

const TIP_TAPS: u32 = 64u;
const GOLDEN_ANGLE: f32 = 2.39996323;

var<workgroup> tip_taps: array<LoadSum, TIP_TAPS>;
var<workgroup> tip_mean: Blurred;

fn tap_tip(slot: u32, tap: u32) -> LoadSum {
    let dab = pickup.dabs[slot];
    let no_aa = (pickup.extent_count_flags.w & 512u) != 0u;
    let turn = f32(tap) * GOLDEN_ANGLE;
    let u = vec2<f32>(cos(turn), sin(turn)) * sqrt((f32(tap) + 0.5) / f32(TIP_TAPS));
    let offset = turned(dab.rot_fresh_kept.xy, u * dab.center_radii.zw);
    let load = turned(vec2<f32>(1.0, -1.0) * dab.load_pose.xy, offset) / dab.load_pose.zw;
    let texel = vec2<u32>((load * 0.5 + vec2<f32>(0.5)) * 64.0);
    let raw = load_raw(slot, texel.x, texel.y);
    var sum = LoadSum();
    add_paint(&sum, unpack_res(raw), select(0.0, eval_tip(u, dab.tip_fade.x, dab.tip_fade.y, no_aa), res_held(raw)));
    return sum;
}

fn sum_taps() -> LoadSum {
    var sum = LoadSum();
    for (var tap = 0u; tap < TIP_TAPS; tap += 1u) {
        let one = tip_taps[tap];
        sum = LoadSum(sum.paint + one.paint, sum.lo + one.lo, sum.residual + one.residual, sum.hi + one.hi, sum.weight + one.weight);
    }
    return sum;
}

fn even_out(paint: vec4<f32>, mean: vec4<f32>, evened: f32) -> vec4<f32> {
    if paint.a <= 1e-5 || mean.a <= 1e-5 { return mix(paint, mean, evened); }
    let alpha = mix(paint.a, mean.a, evened);
    let share = clamp(evened * mean.a / alpha, 0.0, 1.0);
    return vec4<f32>(stamp_mix_color(paint.rgb / paint.a, mean.rgb / mean.a, share, pickup.extent_count_flags.w & 15u) * alpha, alpha);
}

@compute @workgroup_size(8, 8)
fn blur_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u || id.z >= pickup.extent_count_flags.z { return; }
    let out = blur_axis(id, true);
    store_res(id.z + 4u, id.x, id.y, out.paint, out.held);
}

@compute @workgroup_size(8, 8)
fn average_h(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
    @builtin(local_invocation_index) tap: u32,
) {
    if pickup.wet_params.z > 0.5 {
        let block_pass = groups.x > 1u;
        let raw = load_raw(select(4u, 0u, block_pass), id.x, id.y);
        var w = 0.0;
        if res_held(raw) {
            w = unpack_res(load_raw(select(5u, 1u, block_pass), id.x, id.y)).x;
        }
        var one = LoadSum();
        one.paint = unpack_res(raw) * w;
        one.weight = w;
        tip_taps[tap] = one;
        workgroupBarrier();
        if tap == 0u {
            let sum = sum_taps();
            let mean = mean_paint(sum);
            if block_pass {
                store_res(4u, wg.x, wg.y, mean.paint, mean.held);
                store_res(5u, wg.x, wg.y, vec4<f32>(sum.weight / f32(TIP_TAPS), 0.0, 0.0, 0.0), mean.held);
            } else {
                let dab = pickup.dabs[0];
                let brush = sdr_encode(dab.fg_hold.rgb, WORKING_SPACE);
                let n = select(brush, mean.paint.rgb / mean.paint.a, mean.held && mean.paint.a > 1e-5);
                let m = select(0.0, mean.paint.a, mean.held);
                let initialized = (pickup.extent_count_flags.w & 256u) != 0u;
                let stored = load_raw(3u, 0u, 0u);
                let prev_held = initialized && res_held(stored);
                let prev = select(vec4<f32>(n, m), unpack_res(stored), prev_held);
                let f = reload_ratio(dab.rot_fresh_kept.z, prev.a).y;
                let paint = mix(prev.rgb, brush, f);
                let t = dab.fg_hold.w + (1.0 - dab.fg_hold.w) * prev.a;
                let out = select(vec4<f32>(0.0), vec4<f32>(sdr_decode(paint, WORKING_SPACE) * t, t), t > 1e-6);
                store_res(0u, 0u, 0u, out, true);
                let next = select(prev, mix(vec4<f32>(n, m), prev, dab.rot_fresh_kept.w), mean.held && prev_held);
                store_res(3u, 0u, 0u, next, prev_held || mean.held);
            }
        }
        return;
    }
    tip_taps[tap] = tap_tip(id.z, tap);
    workgroupBarrier();
    if tap == 0u { tip_mean = mean_paint(sum_taps()); }
    workgroupBarrier();
    var out = blur_axis(id, true);
    if out.held && tip_mean.held { out.paint = even_out(out.paint, tip_mean.paint, pickup.dabs[id.z].evened.x); }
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
