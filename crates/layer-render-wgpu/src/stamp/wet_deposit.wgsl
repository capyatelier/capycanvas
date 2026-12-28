struct WetPlot {
    dab: CompactDab,
    extra: DabExtra,
    fresh: vec4<f32>,
    load_axes: vec4<f32>,
}

const WET_PLOTS: u32 = 32u;

struct WetDepositUniform {
    second: vec4<f32>,
    second_lod: vec4<f32>,
    plots: array<WetPlot, WET_PLOTS>,
}

@group(0) @binding(1) var<storage, read> jobs: array<TileJob>;
@group(0) @binding(2) var<storage, read> reservoir_buf: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> amount_buf: array<u32>;
@group(0) @binding(4) var<uniform> wet_dabs: WetDepositUniform;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(2) var tip_sampler: sampler;
@group(1) @binding(4) var<uniform> frame: AccumUniform;

struct Held {
    paint: vec4<f32>,
    found: bool,
}

fn sample_reservoir(slot: u32, loc: vec2<f32>) -> Held {
    let base = slot * 4096u;
    if all(loc == vec2<f32>(-1.0)) {
        let r00 = reservoir_buf[base];
        let held = res_held(r00);
        return Held(select(vec4<f32>(0.0), unpack_res(r00), held), held);
    }
    let f = clamp((loc * 0.5 + vec2<f32>(0.5)) * 64.0 - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(63.0));
    let p0 = vec2<u32>(floor(f));
    let p1 = min(p0 + vec2<u32>(1u), vec2<u32>(63u));
    let t = f - vec2<f32>(p0);
    let row0 = base + p0.y * 64u;
    let row1 = base + p1.y * 64u;
    let r00 = reservoir_buf[row0 + p0.x];
    let r10 = reservoir_buf[row0 + p1.x];
    let r01 = reservoir_buf[row1 + p0.x];
    let r11 = reservoir_buf[row1 + p1.x];
    if ((r00.y | r10.y | r01.y | r11.y) & 0x10000u) == 0u {
        return Held(vec4<f32>(0.0), false);
    }
    let paint = mix(mix(unpack_res(r00), unpack_res(r10), t.x), mix(unpack_res(r01), unpack_res(r11), t.x), t.y);
    if (r00.y & r10.y & r01.y & r11.y & 0x10000u) != 0u {
        return Held(paint, true);
    }
    let held = vec4<f32>((vec4<u32>(r00.y, r10.y, r01.y, r11.y) >> vec4<u32>(16u)) & vec4<u32>(1u));
    let weight = mix(mix(held.x, held.y, t.x), mix(held.z, held.w, t.x), t.y);
    return Held(paint / max(weight, 1e-6), weight > 0.0);
}

fn step_wet_cap(rule: u32, h: f32, w_in: f32, cap: f32) -> vec2<f32> {
    let w = clamp(w_in, 0.0, 1.0);
    if w <= 0.0 {
        return vec2<f32>(h, 0.0);
    }
    switch rule {
        case 1u: {
            if cap <= h {
                return vec2<f32>(h, 0.0);
            }
            let sa = clamp(w * ((cap - h) / max(1.0 - h, 1e-5)), 0.0, 1.0);
            let h_next = select(min(cap, h + w * (cap - h)), cap, w >= 1.0);
            return vec2<f32>(h_next, sa);
        }
        case 2u: {
            if w > h {
                let sa = clamp((w - h) / max(1.0 - h, 1e-5), 0.0, 1.0);
                return vec2<f32>(w, sa);
            }
            return vec2<f32>(h, 0.0);
        }
        case 3u: {
            let rem = 1.0 - h;
            let sa = clamp(w * rem, 0.0, 1.0);
            let h_next = clamp(h + sa * rem, 0.0, 1.0);
            return vec2<f32>(h_next, sa);
        }
        default: {
            let h_next = select(clamp(h + (1.0 - h) * w, 0.0, 1.0), 1.0, w >= 1.0);
            return vec2<f32>(h_next, w);
        }
    }
}

const WET_EMPTY_ALPHA: f32 = 1.5 / 65535.0;
const WET_KEEP: u32 = 1u;
const WET_SMEAR: u32 = 2u;
const WET_MIX_AS_ONE: u32 = 3u;

fn wet_source(held: vec4<f32>, fresh: vec4<f32>) -> vec4<f32> {
    let a = max(held.a, fresh.a);
    if PIGMENT && held.a >= WET_EMPTY_ALPHA {
        if fresh.a <= held.a {
            return vec4<f32>(held.rgb / held.a, held.a);
        }
        return vec4<f32>(paint_mix_working(held.rgb / held.a, fresh.rgb, (a - held.a) / a), a);
    }
    return vec4<f32>((held.rgb + fresh.rgb * (a - held.a)) / max(a, WET_EMPTY_ALPHA), a);
}

fn deposit_wet_pixel(state: vec4<f32>, src: vec4<f32>, w_eff: f32, blend_code: u32, is_behind: u32, mix_space: u32, transparency: u32) -> vec4<f32> {
    let out = deposit_wet_paint(state, src, w_eff, blend_code, is_behind, mix_space, transparency);
    if transparency != WET_KEEP { return out; }
    return vec4<f32>(select(vec3<f32>(0.0), out.rgb / out.a, out.a > 1e-6) * state.a, state.a);
}

fn deposit_wet_paint(state: vec4<f32>, src: vec4<f32>, w_eff: f32, blend_code: u32, is_behind: u32, mix_space: u32, transparency: u32) -> vec4<f32> {
    let w = clamp(w_eff * src.a, 0.0, 1.0);
    let one_load = transparency == WET_MIX_AS_ONE;
    let thin = transparency == WET_SMEAR || one_load;
    if w <= 0.0 && !thin { return state; }
    if is_behind != 0u {
        let s = vec4<f32>(src.rgb * w, w);
        if (blend_code & 256u) != 0u {
            let dst_enc = working_encode(state);
            let src_enc = working_encode(s);
            return working_decode(dst_enc + src_enc * (1.0 - dst_enc.a));
        }
        return state + s * (1.0 - state.a);
    }
    let a_next = mix(state.a, select(max(state.a, src.a), src.a, thin), clamp(w_eff, 0.0, 1.0));
    if a_next <= 0.0 { return vec4<f32>(0.0); }
    if state.a <= 1e-5 { return vec4<f32>(src.rgb * a_next, a_next); }
    let t_mix = clamp(w / max(select(a_next, state.a + w, one_load), 1e-5), 0.0, 1.0);
    return vec4<f32>(stamp_mix_color(state.rgb / state.a, src.rgb, t_mix, mix_space) * a_next, a_next);
}

fn wet_load_h(aword_idx: u32, lane: u32, h_pair: ptr<function, vec2<f32>>, h_loaded: ptr<function, bool>, h: ptr<function, f32>) {
    if !(*h_loaded) {
        *h_pair = unpack2x16unorm(amount_buf[aword_idx]);
        *h_loaded = true;
        *h = select((*h_pair).x, (*h_pair).y, lane != 0u);
    }
}

struct Laid {
    plot: u32,
    strength: f32,
    top: f32,
    loc: vec2<f32>,
}

fn nearness(laid: Laid) -> f32 {
    return laid.strength * laid.top / (1.0 + 0.01 * length(laid.loc));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>) {
    let job = jobs[wg.x];
    let mask = job.dab_start;
    if mask == 0u { return; }
    let sub_x = job.sub_origin & 0xffffu;
    let sub_y = job.sub_origin >> 16u;
    let blocks_x = job.tile_size >> 4u;
    let lx = (wg.y % blocks_x) * 16u + lid.x * 2u;
    let ly = (wg.y / blocks_x) * 8u + lid.y;
    let gx0 = job.origin_x + lx;
    let gy = job.origin_y + ly;
    if gy >= frame.extent_rule_flags.y || gx0 >= frame.extent_rule_flags.x { return; }
    let lane_count = select(1u, 2u, gx0 + 1u < frame.extent_rule_flags.x);
    let sx0 = sub_x + lx;
    let sy = sub_y + ly;
    let pidx0 = job.slot_idx * 4096u + sy * 64u + sx0;
    let aword_idx = job.flags * 2048u + sy * 32u + (sx0 >> 1u);
    let wy = f32(gy) + 0.5;
    let wx0 = f32(gx0) + 0.5;
    let flags = frame.extent_rule_flags.w;
    let no_aa = (flags & FLAG_NO_AA) != 0u;
    var h_pair = vec2<f32>(0.0);
    var h_loaded = false;
    var any_dirty = false;

    for (var lane = 0u; lane < lane_count; lane += 1u) {
        let world = vec2<f32>(wx0 + f32(lane), wy);
        var state = vec4<f32>(0.0);
        var dirty = false;
        var canvas_g = -1.0;
        var paper_q = 0.0;
        var paper_loaded = false;
        var h = select(h_pair.x, h_pair.y, lane != 0u);
        var rem = mask;

        var nearest = Laid();
        while rem != 0u {
            let candidate = countTrailingZeros(rem);
            rem &= rem - 1u;
            let c_ax = wet_dabs.plots[candidate].dab.c_ax;
            let ay = wet_dabs.plots[candidate].dab.ay_packed.xy;
            let d = world - c_ax.xy;
            var laid = Laid(candidate, 0.0, 0.0, vec2<f32>(dot(d, c_ax.zw), dot(d, vec2<f32>(bitcast<f32>(ay.x), bitcast<f32>(ay.y)))));
            let tip_pe = wet_dabs.plots[candidate].extra.params.xy;
            var m = eval_tip(laid.loc, tip_pe.x, tip_pe.y, no_aa);
            if (flags & FLAG_TILT_FADE) != 0u {
                m *= clamp(1.0 - dot(d, wet_dabs.plots[candidate].extra.fade_grain_lod.xy), 0.0, 1.0);
            }
            if !WET_COPIES && m <= 0.0 { continue; }
            if m > 0.0 {
                let grained = wet_grain(m, world, d, candidate, flags, &canvas_g, &paper_q, &paper_loaded);
                laid.strength = clamp(wet_dabs.plots[candidate].extra.params.w * grained.x, 0.0, 1.0);
                laid.top = grained.y;
            }
            if WET_COPIES {
                if nearness(laid) > nearness(nearest) { nearest = laid; }
                if rem != 0u && wet_dabs.plots[countTrailingZeros(rem)].dab.ay_packed.w == wet_dabs.plots[candidate].dab.ay_packed.w { continue; }
                laid = nearest;
                nearest = Laid();
            }
            if laid.strength <= 0.0 { continue; }
            let plot_idx = laid.plot;
            wet_load_h(aword_idx, lane, &h_pair, &h_loaded, &h);
            let stepped = wet_step(h, laid.strength, wet_dabs.plots[plot_idx].extra.color.w, laid.top, flags);
            let sa = stepped.y;
            if sa <= 0.0 { continue; }
            let mix_space = frame.blend_params.w & 0xffu;
            let transparency = frame.blend_params.w >> 8u;
            let away = world - wet_dabs.plots[plot_idx].dab.c_ax.xy;
            let load_axes = wet_dabs.plots[plot_idx].load_axes;
            let load_loc = select(vec2<f32>(dot(away, load_axes.xy), dot(away, load_axes.zw)), vec2<f32>(-1.0), transparency == WET_MIX_AS_ONE);
            let held = sample_reservoir(select(plot_idx, wet_dabs.plots[plot_idx].dab.ay_packed.z, WET_COPIES), load_loc);
            var fresh = wet_dabs.plots[plot_idx].fresh;
            if !held.found && fresh.a < WET_EMPTY_ALPHA { continue; }
            fresh = wet_mix_second(fresh, held.paint.a, laid.loc, mix_space);
            let src = wet_source(held.paint, fresh);
            if src.a < WET_EMPTY_ALPHA && transparency != WET_SMEAR && transparency != WET_MIX_AS_ONE { continue; }
            if !dirty {
                state = load_color_state(pidx0 + lane);
                dirty = true;
            }
            h = max(stepped.x, 1.0 / 65535.0);
            state = deposit_wet_pixel(state, src, sa, frame.blend_params.x, frame.blend_params.z, mix_space, transparency);
        }

        if dirty {
            store_color_state(pidx0 + lane, state);
            if lane == 0u { h_pair.x = h; } else { h_pair.y = h; }
            any_dirty = true;
        }
    }

    if any_dirty { amount_buf[aword_idx] = pack2x16unorm(h_pair); }
}
