struct CompactDab {
    c_ax: vec4<f32>,
    ay_packed: vec4<u32>,
}

struct DabExtra {
    color: vec4<f32>,
    params: vec4<f32>,
    grain_xform: vec4<f32>,
    fade_grain_lod: vec4<f32>,
    post: vec3<f32>,
    hit_id: u32,
}

struct TileJob {
    origin_x: u32,
    origin_y: u32,
    slot_idx: u32,
    sub_origin: u32,
    dab_start: u32,
    dab_count: u32,
    tile_size: u32,
    flags: u32,
}

struct AccumUniform {
    extent_rule_flags: vec4<u32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_params: vec4<f32>,
    blend_params: vec4<u32>,
    grain_sharp: vec4<u32>,
}

struct WetDepositDabs {
    dabs: array<CompactDab, 4>,
    extras: array<DabExtra, 4>,
    fresh_paint: array<vec4<f32>, 4>,
    second: vec4<f32>,
    second_lod: vec4<f32>,
}

@group(0) @binding(1) var<storage, read> jobs: array<TileJob>;
@group(0) @binding(2) var<storage, read> reservoir_buf: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> amount_buf: array<u32>;
@group(0) @binding(5) var second_tex: texture_2d_array<f32>;
@group(0) @binding(4) var<uniform> wet_dabs: WetDepositDabs;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(1) var grain_tex: texture_2d<f32>;
@group(1) @binding(2) var tip_sampler: sampler;
@group(1) @binding(3) var grain_sampler: sampler;
@group(1) @binding(4) var<uniform> frame: AccumUniform;

const FLAG_HAS_GRAIN: u32 = 1u;
const FLAG_INVERT_GRAIN: u32 = 2u;
const FLAG_HAS_EXTRA: u32 = 4u;
const FLAG_NO_AA: u32 = 8u;
const FLAG_MOVING_GRAIN: u32 = 16u;
const FLAG_TILT_FADE: u32 = 32u;
const FLAG_SHARP_GRAIN: u32 = 256u;

fn grain_sharp(flags: u32) -> bool { return (flags & FLAG_SHARP_GRAIN) != 0u; }

struct Held {
    paint: vec4<f32>,
    found: bool,
}

fn sample_reservoir(slot: u32, loc: vec2<f32>) -> Held {
    let f = clamp((loc * 0.5 + vec2<f32>(0.5)) * 64.0 - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(63.0));
    let p0 = vec2<u32>(floor(f));
    let p1 = min(p0 + vec2<u32>(1u), vec2<u32>(63u));
    let t = f - vec2<f32>(p0);
    let base = slot * 4096u;
    let r00 = reservoir_buf[base + p0.y * 64u + p0.x];
    let r10 = reservoir_buf[base + p0.y * 64u + p1.x];
    let r01 = reservoir_buf[base + p1.y * 64u + p0.x];
    let r11 = reservoir_buf[base + p1.y * 64u + p1.x];
    let held = vec4<f32>((vec4<u32>(r00.y, r10.y, r01.y, r11.y) >> vec4<u32>(16u)) & vec4<u32>(1u));
    let weight = mix(mix(held.x, held.y, t.x), mix(held.z, held.w, t.x), t.y);
    let paint = mix(mix(unpack_res(r00), unpack_res(r10), t.x), mix(unpack_res(r01), unpack_res(r11), t.x), t.y);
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

fn wet_source(held: vec4<f32>, fresh: vec4<f32>) -> vec4<f32> {
    let a = max(held.a, fresh.a);
    if PIGMENT && held.a >= WET_EMPTY_ALPHA {
        return vec4<f32>(paint_mix_working(held.rgb / held.a, fresh.rgb, (a - held.a) / a), a);
    }
    return vec4<f32>((held.rgb + fresh.rgb * (a - held.a)) / max(a, WET_EMPTY_ALPHA), a);
}

fn deposit_wet_pixel(state: vec4<f32>, src: vec4<f32>, w_eff: f32, blend_code: u32, is_behind: u32, mix_space: u32, transparency: u32) -> vec4<f32> {
    let out = deposit_wet_paint(state, src, w_eff, blend_code, is_behind, mix_space, transparency == WET_SMEAR);
    if transparency != WET_KEEP { return out; }
    return vec4<f32>(select(vec3<f32>(0.0), out.rgb / out.a, out.a > 1e-6) * state.a, state.a);
}

fn deposit_wet_paint(state: vec4<f32>, src: vec4<f32>, w_eff: f32, blend_code: u32, is_behind: u32, mix_space: u32, smear: bool) -> vec4<f32> {
    let w = clamp(w_eff * src.a, 0.0, 1.0);
    if w <= 0.0 && !smear { return state; }
    if is_behind != 0u {
        let s = vec4<f32>(src.rgb * w, w);
        if (blend_code & 256u) != 0u {
            let dst_enc = working_encode(state);
            let src_enc = working_encode(s);
            return working_decode(dst_enc + src_enc * (1.0 - dst_enc.a));
        }
        return state + s * (1.0 - state.a);
    }
    if blend_mode(blend_code) != 0u && !smear {
        let s = vec4<f32>(src.rgb * w, w);
        if (blend_code & 256u) != 0u {
            return working_decode(blend_composite(working_encode(s), working_encode(state), blend_code));
        }
        return blend_composite(s, state, blend_code);
    }
    let a_next = mix(state.a, select(max(state.a, src.a), src.a, smear), clamp(w_eff, 0.0, 1.0));
    if state.a <= 1e-5 { return vec4<f32>(src.rgb * a_next, a_next); }
    let t_mix = clamp(w / max(a_next, 1e-5), 0.0, 1.0);
    return vec4<f32>(stamp_mix_color(state.rgb / state.a, src.rgb, t_mix, mix_space) * a_next, a_next);
}

fn eval_wet_mask(world: vec2<f32>, cd: CompactDab, extra: DabExtra, canvas_g: f32, flags: u32, grain_mode: u32) -> vec3<f32> {
    let ax = cd.c_ax.zw;
    let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
    let d = world - cd.c_ax.xy;
    let loc = vec2<f32>(dot(d, ax), dot(d, ay));
    var m = eval_tip(loc, extra.params.x, extra.params.y, (flags & FLAG_NO_AA) != 0u);
    if (flags & FLAG_TILT_FADE) != 0u {
        m *= clamp(1.0 - dot(d, extra.fade_grain_lod.xy), 0.0, 1.0);
    }
    if m > 0.0 && (flags & FLAG_HAS_GRAIN) != 0u {
        let moving = (flags & FLAG_MOVING_GRAIN) != 0u;
        let mg = sample_grain_moving(d, extra.grain_xform, vec2<f32>(0.0), extra.fade_grain_lod.z, flags);
        m = apply_grain_mode(m, select(canvas_g, mg, moving), extra.params.z, grain_mode);
    }
    return vec3<f32>(loc.x, loc.y, m);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>) {
    let job = jobs[wg.x];
    let sub_x = job.sub_origin & 0xffffu;
    let sub_y = job.sub_origin >> 16u;
    let blocks_x = job.tile_size >> 4u;
    let lx = (wg.y % blocks_x) * 16u + lid.x * 2u;
    let ly = (wg.y / blocks_x) * 8u + lid.y;
    let gx0 = job.origin_x + lx;
    let gy = job.origin_y + ly;
    if gy >= frame.extent_rule_flags.y || gx0 >= frame.extent_rule_flags.x { return; }
    let has_p1 = gx0 + 1u < frame.extent_rule_flags.x;
    let sx0 = sub_x + lx;
    let sy = sub_y + ly;
    let pidx0 = job.slot_idx * 4096u + sy * 64u + sx0;
    let aword_idx = job.flags * 2048u + sy * 32u + (sx0 >> 1u);
    let rule = frame.extent_rule_flags.z;
    let flags = frame.extent_rule_flags.w;
    let blend_code = frame.blend_params.x;
    let grain_mode = frame.blend_params.y;
    let is_behind = frame.blend_params.z;
    let mix_space = frame.blend_params.w & 0xffu;
    let transparency = frame.blend_params.w >> 8u;

    let wy = f32(gy) + 0.5;
    let wx0 = f32(gx0) + 0.5;
    var grain = vec2<f32>(1.0);
    if (flags & FLAG_HAS_GRAIN) != 0u && (flags & FLAG_MOVING_GRAIN) == 0u {
        grain.x = sample_grain_canvas(vec2<f32>(wx0, wy), flags);
        if has_p1 { grain.y = sample_grain_canvas(vec2<f32>(wx0 + 1.0, wy), flags); }
    }

    var state = array<vec4<f32>, 2>(vec4<f32>(0.0), vec4<f32>(0.0));
    var loaded = array<bool, 2>(false, false);
    var dirty = array<bool, 2>(false, false);
    var h_pair = vec2<f32>(0.0);
    var h_loaded = false;

    for (var plot_idx = 0u; plot_idx < job.dab_count; plot_idx += 1u) {
        if (job.dab_start & (1u << plot_idx)) == 0u { continue; }
        let cd = wet_dabs.dabs[plot_idx];
        let extra = wet_dabs.extras[plot_idx];
        let cap = extra.color.w;
        for (var lane = 0u; lane < 2u; lane += 1u) {
            if lane == 1u && !has_p1 { break; }
            let g_lane = select(grain.x, grain.y, lane == 1u);
            let lm = eval_wet_mask(vec2<f32>(wx0 + f32(lane), wy), cd, extra, g_lane, flags, grain_mode);
            if lm.z <= 0.0 { continue; }
            if !h_loaded {
                h_pair = unpack2x16unorm(amount_buf[aword_idx]);
                h_loaded = true;
            }
            let h_cur = select(h_pair.x, h_pair.y, lane == 1u);
            let w_raw = clamp(extra.params.w * lm.z, 0.0, 1.0);
            let stepped = step_wet_cap(rule, h_cur, w_raw, cap);
            let sa = stepped.y;
            if sa > 0.0 {
                let held = sample_reservoir(plot_idx, lm.xy);
                var fresh = wet_dabs.fresh_paint[plot_idx];
                if !held.found && fresh.a < WET_EMPTY_ALPHA { continue; }
                if TWO_COLOR && fresh.a > held.paint.a {
                    let weight = textureSampleLevel(second_tex, tip_sampler, lm.xy * 0.5 + vec2<f32>(0.5), 0u, wet_dabs.second_lod.x).r;
                    fresh = vec4<f32>(stamp_mix_color(fresh.rgb, wet_dabs.second.rgb, clamp(wet_dabs.second.a * weight, 0.0, 1.0), mix_space), fresh.a);
                }
                let src = wet_source(held.paint, fresh);
                if src.a < WET_EMPTY_ALPHA && transparency != WET_SMEAR { continue; }
                if !loaded[lane] {
                    state[lane] = load_color_state(pidx0 + lane);
                    loaded[lane] = true;
                }
                state[lane] = deposit_wet_pixel(state[lane], src, sa, blend_code, is_behind, mix_space, transparency);
                let h_next = max(stepped.x, 1.0 / 65535.0);
                if lane == 0u { h_pair.x = h_next; } else { h_pair.y = h_next; }
                dirty[lane] = true;
            }
        }
    }

    if dirty[0] { store_color_state(pidx0, state[0]); }
    if dirty[1] { store_color_state(pidx0 + 1u, state[1]); }
    if dirty[0] || dirty[1] { amount_buf[aword_idx] = pack2x16unorm(h_pair); }
}
