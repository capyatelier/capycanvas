override RESOLVE_ROUTE: u32 = 0u;
override RESOLVE_FAST: bool = false;

struct ResolveParams {
    page_origin_extent: vec4<u32>,
    constant_color: vec4<f32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_edge: vec4<f32>,
    grain_tone: vec4<f32>,
    alpha_threshold_grain_lod: vec4<f32>,
    flags: vec4<u32>,
    native_quant: vec4<u32>,
    dirty_origin_size: vec4<u32>,
    out_origin_reduce: vec4<u32>,
    slots: array<vec4<i32>, 9>,
    amount_slots: array<vec4<i32>, 9>,
    preview_slots: vec4<i32>,
}

@group(0) @binding(0) var<uniform> params: ResolveParams;
@group(0) @binding(1) var base_tex: texture_2d<f32>;
@group(0) @binding(4) var grain_tex: texture_2d<f32>;
@group(0) @binding(5) var grain_sampler: sampler;
@group(0) @binding(6) var<storage, read> transfer: array<vec2<f32>>;

const ROUTE_ANY: u32 = 0u;
const ROUTE_PACKED: u32 = 1u;
const ROUTE_ORDERED: u32 = 2u;
const ROUTE_DIRECT: u32 = 3u;
const ROUTE_WET: u32 = 4u;

const RESOLVE_ERASE: u32 = 1u;
const RESOLVE_BEHIND: u32 = 2u;
const RESOLVE_ALPHA_LOCKED: u32 = 4u;
const RESOLVE_PERCEPTUAL: u32 = 8u;
const RESOLVE_PER_STROKE_GRAIN: u32 = 16u;
const RESOLVE_INVERT_GRAIN: u32 = 32u;
const RESOLVE_APPLY_EDGES: u32 = 64u;
const RESOLVE_NO_AA: u32 = 128u;
const RESOLVE_HAS_BASE: u32 = 256u;
const RESOLVE_MASK: u32 = 512u;
const RESOLVE_REDUCE_PERCEPTUAL: u32 = 1024u;
const RESOLVE_PITCH_4: u32 = 2048u;
const RESOLVE_WET_HOLDS_ALPHA: u32 = 8192u;
const RESOLVE_SHARP_GRAIN: u32 = 16384u;
const RESOLVE_ORDERED: u32 = 131072u;
const RESOLVE_HARD_CUT: u32 = 262144u;
const RESOLVE_RECURSIVE: u32 = 524288u;
const RESOLVE_GAMMA_BLEND: u32 = 1048576u;

fn lane_i32(v: vec4<i32>, k: u32) -> i32 {
    return select(select(v.x, v.y, k == 1u), select(v.z, v.w, k == 3u), k >= 2u);
}

fn slot_at(tx: u32, ty: u32) -> i32 {
    let idx = ty * 6u + tx;
    return lane_i32(params.slots[idx >> 2u], idx & 3u);
}

fn amount_slot_at(tx: u32, ty: u32) -> i32 {
    let idx = ty * 6u + tx;
    return lane_i32(params.amount_slots[idx >> 2u], idx & 3u);
}

fn preview_slot_at(local_u: vec2<u32>, preview_shift: u32) -> i32 {
    let du = local_u >> vec2<u32>(preview_shift);
    let idx = select((du.y >> 6u) * 2u + (du.x >> 6u), 0u, preview_shift >= 2u);
    return lane_i32(params.preview_slots, idx);
}

fn read_preview_sample(local_u: vec2<u32>, preview_shift: u32) -> vec4<f32> {
    let pslot = preview_slot_at(local_u, preview_shift);
    if pslot < 0 {
        return vec4<f32>(0.0);
    }
    let du = local_u >> vec2<u32>(preview_shift);
    return read_stroke_texel(u32(pslot) | PREVIEW_SLOT_BIT, du.x & 63u, du.y & 63u);
}

fn combine_preview_sample(c: vec4<f32>, p: vec4<f32>, preview_is_max: bool) -> vec4<f32> {
    if p.a <= 0.0 {
        return c;
    }
    if c.a <= 0.0 {
        return p;
    }
    if preview_is_max {
        return vec4<f32>(c.rgb, max(c.a, p.a));
    }
    let inv = 1.0 - p.a;
    return vec4<f32>(p.rgb + c.rgb * inv, p.a + c.a * inv);
}

fn resolve_grain(world: vec2<f32>, mode_flags: u32) -> f32 {
    let uv = canvas_grain_uv(world, params.grain_tile, params.grain_axes);
    let sharp = (mode_flags & RESOLVE_SHARP_GRAIN) != 0u;
    let raw = sample_grain_raw(uv, params.alpha_threshold_grain_lod.y, sharp, vec2<u32>(params.grain_tone.zw), 15u);
    return adjust_grain(raw, params.grain_tone.x, params.grain_tone.y, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
}

fn apply_alpha_threshold(a: f32, thresh: f32, no_aa: bool) -> f32 {
    let clamped = clamp(a, 0.0, 1.0);
    if thresh <= 0.0 {
        return clamped;
    }
    if no_aa {
        return select(0.0, clamped, clamped >= thresh);
    }
    let width = min(0.04, max(thresh * 0.5, 1e-4));
    let low = max(thresh - width, 0.0);
    let high = min(thresh + width, 1.0);
    return clamp(clamped * smoothstep(low, high, clamped), 0.0, 1.0);
}

fn stroke_outline(local_p: vec2<i32>, mode_flags: u32) -> f32 {
    let world = vec2<f32>(params.page_origin_extent.xy) + vec2<f32>(local_p) + vec2<f32>(0.5);
    return apply_alpha_threshold(read_stroke_sample(local_p, world, mode_flags).a, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u);
}

fn wet_outline(local_p: vec2<i32>, mode_flags: u32) -> f32 {
    let shifted = local_p + vec2<i32>(64, 64);
    if any(shifted < vec2<i32>(0)) || any(shifted >= vec2<i32>(384)) {
        return 0.0;
    }
    let aslot = amount_slot_at(u32(shifted.x >> 6), u32(shifted.y >> 6));
    if aslot < 0 {
        return 0.0;
    }
    let a = read_wet_amount(u32(aslot), u32(shifted.x & 63), u32(shifted.y & 63));
    return apply_alpha_threshold(a, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u);
}

const EDGE_BASES = array<vec2<f32>, 3>(vec2<f32>(1.0, 0.167), vec2<f32>(0.833, 0.333), vec2<f32>(0.667, 0.5));
fn edge_profile(coord: vec2<i32>, mode_flags: u32, wet: bool, centre: f32) -> f32 {
    if centre <= 0.0 { return 0.0; }
    let r = clamp(params.grain_edge.w, 1.0, 16.0);
    var bases = EDGE_BASES;
    var outside = 0.0;
    for (var i = 0u; i < 24u; i += 1u) {
        let base = bases[i / 8u] * r;
        let turned = select(base, base.yx, (i & 4u) != 0u);
        let signs = vec2<f32>(select(1.0, -1.0, (i & 1u) != 0u), select(1.0, -1.0, (i & 2u) != 0u));
        let p = coord + vec2<i32>(round(turned) * signs);
        var c = 0.0;
        if wet { c = wet_outline(p, mode_flags); } else { c = stroke_outline(p, mode_flags); }
        outside += 1.0 - smoothstep(0.5 * centre, centre, c);
    }
    return min(outside / 12.0, 1.0);
}

fn quantize_native_color(raw_val: vec4<f32>) -> vec4<f32> {
    let native_flags = params.native_quant.w;
    if (native_flags & 2u) == 0u {
        return raw_val;
    }
    let maximum = params.native_quant.x;
    let scale = params.native_quant.y;
    let curve = params.native_quant.z;
    let value = publishable(raw_val);
    if maximum == 0u {
        if scale == 32u {
            if (bitcast<u32>(value.a) & 0x7f800000u) == 0u {
                return vec4<f32>(0.0);
            }
            let finite = 3.402823466e38;
            let limit = finite * value.a;
            let straight = vec4<f32>(
                clamp(clamp(value.rgb, vec3<f32>(-limit), vec3<f32>(limit)) / value.a, vec3<f32>(-finite), vec3<f32>(finite)),
                value.a,
            );
            return native_associated(straight, true);
        }
        let alpha_bits = half_bits(value.a);
        if (alpha_bits & 32767u) == 0u {
            return vec4<f32>(0.0);
        }
        let limit = 65504.0 * value.a;
        let rgb = clamp(clamp(value.rgb, vec3<f32>(-limit), vec3<f32>(limit)) / value.a, vec3<f32>(-65504.0), vec3<f32>(65504.0));
        let bits = vec4<u32>(half_bits(rgb.r), half_bits(rgb.g), half_bits(rgb.b), alpha_bits);
        return native_associated(native_float(bits, false), true);
    }
    let alpha = quantize_coverage(value.a, maximum);
    if alpha == 0u {
        return vec4<f32>(0.0);
    }
    let straight = (native_flags & 1u) != 0u;
    let limit = select(1.0, value.a, straight);
    var rgb = clamp(value.rgb, vec3<f32>(0.0), vec3<f32>(limit));
    if straight {
        rgb /= value.a;
    }
    let result = vec4<u32>(
        quantize_sdr(rgb.r, maximum, scale, curve),
        quantize_sdr(rgb.g, maximum, scale, curve),
        quantize_sdr(rgb.b, maximum, scale, curve),
        alpha,
    );
    return native_associated(native_color(result, maximum, scale), straight);
}

fn quantize_native_mask(cov: f32) -> f32 {
    let v = unit_scalar(cov);
    let native_flags = params.native_quant.w;
    let maximum = params.native_quant.x;
    if (native_flags & 2u) == 0u || maximum == 0u {
        return v;
    }
    let code = quantize_coverage(v, maximum);
    return coverage_value(code, f32(maximum), 1.0 / f32(maximum));
}

fn convert_scene_out(linear_val: vec4<f32>, convert_mode: u32) -> vec4<f32> {
    if convert_mode == 1u {
        return working_encode(linear_val);
    }
    return linear_val;
}

fn untouched_value(base: vec4<f32>, mode_flags: u32, convert_mode: u32) -> vec4<f32> {
    if (mode_flags & RESOLVE_MASK) != 0u {
        let cov = select(params.constant_color.r, base.r, (mode_flags & RESOLVE_HAS_BASE) != 0u);
        return vec4<f32>(cov, cov, cov, cov);
    }
    return convert_scene_out(base, convert_mode);
}

fn enough_paint(laid: f32) -> f32 { return min(laid / 0.015686275, 1.0); }

fn apply_per_stroke_grain(a: f32, laid: f32, world: vec2<f32>, mode_flags: u32) -> f32 {
    if (mode_flags & RESOLVE_PER_STROKE_GRAIN) == 0u { return a; }
    let g = resolve_grain(world, mode_flags);
    let gm = params.flags.w >> 16u;
    let x = apply_grain_mode(a, g, params.grain_edge.x, gm);
    return select(x, laid + enough_paint(laid) * (x - laid), (gm & 32u) != 0u && x > laid);
}

fn finalize_color_out(out_lin: vec4<f32>, convert_mode: u32) -> vec4<f32> {
    return convert_scene_out(quantize_native_color(out_lin), convert_mode);
}

fn pool_ordered(a: f32, e: f32) -> f32 {
    if a <= 0.0 || e <= 0.0 { return a; }
    let x = 4.5 * a;
    let x2 = x * x;
    let p = select(
        (1.0 - abs(sin(x) / x)) / max(a, 1e-6),
        4.5 * x * (1.0 / 6.0 - x2 / 120.0 + x2 * x2 / 5040.0),
        x < 0.5,
    );
    return clamp(a * mix(1.0, p, e), 0.0, 1.0);
}

fn ordered_burn(pooled: f32, shown: f32, mode_flags: u32) -> f32 {
    if pooled <= 0.0 { return 0.0; }
    let gap = select(1.0 - shown, abs(pooled - shown), (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u);
    return clamp(params.grain_edge.z * gap, 0.0, 1.0);
}

fn add_coat(under: vec4<f32>, laid: f32, wanted: f32, mode_flags: u32) -> vec4<f32> {
    let color = vec4<f32>(params.constant_color.rgb, 1.0);
    let paint = select(color, working_decode(color), (mode_flags & RESOLVE_PERCEPTUAL) != 0u);
    return mix(under, paint, clamp((wanted - laid) / max(1.0 - laid, 1e-5), 0.0, 1.0));
}

fn ordered_blend_composite(src: vec4<f32>, dst: vec4<f32>, code: u32, gamma: bool) -> vec4<f32> {
    let mode = blend_mode(code);
    if mode == 30u { return dst + src * (1.0 - dst.a); }
    if mode == 29u { return min(dst, src + dst * (1.0 - src.a)); }
    let s = clamp(src.a, 0.0, 1.0);
    let b = clamp(dst.a, 0.0, 1.0);
    let x = select(vec3<f32>(0.0), clamp(dst.rgb / dst.a, vec3<f32>(0.0), vec3<f32>(1.0)), dst.a > 0.0);
    let y = select(vec3<f32>(0.0), clamp(src.rgb / src.a, vec3<f32>(0.0), vec3<f32>(1.0)), src.a > 0.0);
    let l = clamp(blend(y, x, code), vec3<f32>(0.0), vec3<f32>(1.0));
    if gamma && s > 0.0 {
        let full = (1.0 - b) * y + b * l;
        let m = mix(vec4<f32>(x * x * b, b), vec4<f32>(full * full, 1.0), s);
        let u = select(vec3<f32>(0.0), clamp(m.rgb / m.a, vec3<f32>(0.0), vec3<f32>(1.0)), m.a > 1e-6);
        return vec4<f32>(sqrt(u) * m.a, m.a);
    }
    return vec4<f32>(s * (1.0 - b) * y + s * b * l + (1.0 - s) * dst.rgb, s + b * (1.0 - s));
}

fn apply_burnt_edge(col: vec4<f32>, dst: vec4<f32>, edge_code: u32, burn_w: f32) -> vec4<f32> {
    if burn_w <= 0.0 || col.a <= 0.0 { return col; }
    let eb = ordered_blend_composite(col, dst, edge_code, false);
    let e_rgb = select(vec3<f32>(0.0), clamp(eb.rgb / eb.a, vec3<f32>(0.0), vec3<f32>(1.0)), eb.a > 1e-6);
    return vec4<f32>(mix(col.rgb, e_rgb * col.a, burn_w), col.a);
}

fn resolve_pixel(local_u: vec2<u32>, mode_flags: u32, convert_mode: u32, touched: ptr<function, bool>) -> vec4<f32> {
    let coord = vec2<i32>(local_u);
    var base = vec4<f32>(0.0);
    if (mode_flags & RESOLVE_HAS_BASE) != 0u {
        base = textureLoad(base_tex, coord, 0);
    }
    let world_u = params.page_origin_extent.xy + local_u;
    if any(world_u >= params.page_origin_extent.zw) {
        return untouched_value(base, mode_flags, convert_mode);
    }
    let world = vec2<f32>(world_u) + vec2<f32>(0.5);
    let edge_code = params.flags.z >> 8u;
    if RESOLVE_ROUTE == ROUTE_PACKED || RESOLVE_ROUTE == ROUTE_DIRECT {
        let slot = slot_at((local_u.x >> 6u) + 1u, (local_u.y >> 6u) + 1u);
        if slot < 0 { return untouched_value(base, mode_flags, convert_mode); }
        let st = read_stroke_texel(u32(slot), local_u.x & 63u, local_u.y & 63u);
        if st.w < 256.0 { return untouched_value(base, mode_flags, convert_mode); }
        let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;
        var out_col = unpack_direct_rgba(st.x, st.w);
        if RESOLVE_ROUTE == ROUTE_DIRECT {
            let laid = clamp(st.z, 0.0, 1.0);
            if laid <= 0.0 { return untouched_value(base, mode_flags, convert_mode); }
            let pooled = pool_ordered(laid, params.grain_edge.y);
            let a = apply_per_stroke_grain(pooled, laid, world, mode_flags);
            let dst = select(base, working_encode(base), perceptual);
            let has_fixed = (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u;
            let burn_w = clamp(params.grain_edge.z * abs(select(1.0, laid, has_fixed) - a), 0.0, 1.0);
            let own = apply_burnt_edge(out_col, dst, edge_code, burn_w);
            var res = clamp(dst + (own - dst) * a, vec4<f32>(0.0), vec4<f32>(1.0));
            res = vec4<f32>(min(res.rgb, vec3<f32>(res.a)), res.a);
            if (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u { res *= dst.a / max(res.a, 1e-6); }
            res = mix(dst, res, brush_selection_at(world));
            let q = quantize_rgba8_c15(res + vec4<f32>(direct_dither(world_u.x, world_u.y, 0u)));
            out_col = vec4<f32>(q) * (1.0 / 255.0);
        }
        *touched = true;
        return finalize_color_out(select(out_col, working_decode(out_col), perceptual), convert_mode);
    }
    if RESOLVE_ROUTE == ROUTE_ORDERED || (RESOLVE_ROUTE == ROUTE_ANY && (mode_flags & RESOLVE_ORDERED) != 0u) {
        let raw = read_stroke_sample(coord, world, mode_flags);
        if raw.a <= 0.0 { return untouched_value(base, mode_flags, convert_mode); }
        let is_mask = (mode_flags & RESOLVE_MASK) != 0u;
        let erase = (mode_flags & RESOLVE_ERASE) != 0u;
        let hard_cut = (mode_flags & RESOLVE_HARD_CUT) != 0u;
        let laid = clamp(raw.a, 0.0, 1.0);
        let pooled = pool_ordered(laid, params.grain_edge.y);
        let shown = apply_per_stroke_grain(pooled, laid, world, mode_flags);
        let pigment = resolve_pigment(raw);
        let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;
        let dst = select(base, working_encode(base), perceptual);
        let cut = params.alpha_threshold_grain_lod.x;
        var src = vec4<f32>(pigment * shown, shown);
        if !is_mask && !erase && hard_cut && (mode_flags & RESOLVE_RECURSIVE) != 0u {
            let first = vec4<f32>(pigment * laid, laid);
            let m = first + dst * (1.0 - first.a);
            let keep_m = m.a > cut;
            let tgt = select(
                vec4<f32>(0.0),
                vec4<f32>(clamp(m.rgb / select(1.0, m.a, m.a > 0.0), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0),
                keep_m,
            );
            let weight = select(first.a, 1.0, keep_m);
            var u = select(
                vec4<f32>(0.0),
                clamp((tgt - dst) / select(1.0, weight, weight > 0.0) + dst, vec4<f32>(0.0), vec4<f32>(1.0)),
                weight > 0.0,
            );
            u = vec4<f32>(min(u.rgb, vec3<f32>(u.a)), u.a);
            src = u * select(0.0, 1.0, shown > cut);
        } else if hard_cut {
            let k = select(0.0, 1.0, shown > cut);
            src = vec4<f32>(pigment * k, k);
        } else if cut > 0.0 {
            let k = apply_alpha_threshold(shown, cut, (mode_flags & RESOLVE_NO_AA) != 0u);
            src = vec4<f32>(pigment * k, k);
        }
        let op = clamp(params.constant_color.a, 0.0, 1.0);
        src = vec4<f32>(src.rgb * op, clamp(src.a * op, 0.0, 1.0));
        let burn_w = select(0.0, ordered_burn(pooled, shown, mode_flags), !is_mask && !erase);
        if src.a <= 0.0 && burn_w <= 0.0 { return untouched_value(base, mode_flags, convert_mode); }
        *touched = true;
        if is_mask {
            let d = select(params.constant_color.r, base.r, (mode_flags & RESOLVE_HAS_BASE) != 0u);
            let raw_cov = select(clamp(d + (1.0 - d) * src.a, 0.0, 1.0), d * (1.0 - src.a), erase);
            let cov = quantize_native_mask(raw_cov);
            return vec4<f32>(cov, cov, cov, cov);
        }
        if erase { return finalize_color_out(base * (1.0 - src.a), convert_mode); }
        let gamma = (mode_flags & RESOLVE_GAMMA_BLEND) != 0u;
        var r = ordered_blend_composite(src, dst, params.flags.x, gamma);
        r = apply_burnt_edge(r, dst, edge_code, burn_w);
        if (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u { r *= dst.a / max(r.a, 1e-6); }
        return finalize_color_out(select(r, working_decode(r), perceptual), convert_mode);
    }
    if RESOLVE_ROUTE == ROUTE_WET {
        let tx = (local_u.x >> 6u) + 1u;
        let ty = (local_u.y >> 6u) + 1u;
        let slot = slot_at(tx, ty);
        let aslot = amount_slot_at(tx, ty);
        if slot < 0 || aslot < 0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        let h_raw = read_wet_amount(u32(aslot), local_u.x & 63u, local_u.y & 63u);
        if h_raw <= 0.0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        let ordered = (mode_flags & RESOLVE_ORDERED) != 0u;
        let load = select(1.0, params.alpha_threshold_grain_lod.z, ordered);
        let pooled = select(h_raw, pool_ordered(h_raw * load, params.grain_edge.y) / load, ordered);
        let extra = max(pooled, 1.0);
        var a = pooled / extra;
        if ordered {
            a = apply_per_stroke_grain(a, h_raw, world, mode_flags);
        } else if (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u {
            let g = resolve_grain(world, mode_flags);
            a = apply_grain_mode(a, g, params.grain_edge.x, params.flags.w >> 16u);
        }
        let selected = brush_selection_at(world);
        let burn_w = select(
            0.0, ordered_burn(pooled * load, a * extra * load, mode_flags) * enough_paint(h_raw * load) * selected, ordered,
        );
        a = apply_alpha_threshold(a, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u);
        if a <= 0.0 && burn_w <= 0.0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        var work = read_stroke_texel(u32(slot), local_u.x & 63u, local_u.y & 63u);
        let coverage_scale = clamp(a * extra / max(h_raw, 1e-5), 0.0, 1.0);
        if ordered {
            work = add_coat(work, h_raw * load, a * extra * load, mode_flags);
        }
        if (mode_flags & RESOLVE_APPLY_EDGES) != 0u {
            let band = a * edge_profile(coord, mode_flags, true, apply_alpha_threshold(h_raw, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u));
            let gain = select(params.grain_edge.y, 0.0, (mode_flags & RESOLVE_WET_HOLDS_ALPHA) != 0u);
            let added_alpha = gain * band * (1.0 - work.a) * 0.45;
            let work_a = clamp(work.a + added_alpha, 0.0, 1.0);
            let darken = clamp((params.grain_edge.y * 0.18 + params.grain_edge.z * 0.62) * band, 0.0, 0.8);
            var work_rgb = select(vec3<f32>(0.0), work.rgb / work.a, work.a > 1e-6);
            work_rgb = mix(work_rgb, work_rgb * (1.0 - darken), band);
            work = vec4<f32>(work_rgb * work_a, work_a);
        }
        let blend_t = clamp(coverage_scale * params.constant_color.a * selected, 0.0, 1.0);
        if blend_t <= 0.0 && burn_w <= 0.0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        let alpha_locked = (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u;
        let is_behind = (mode_flags & RESOLVE_BEHIND) != 0u;
        if is_behind && (alpha_locked || base.a >= 1.0 - 1e-5) {
            return untouched_value(base, mode_flags, convert_mode);
        }
        *touched = true;
        var out_lin = mix(base, work, blend_t);
        if burn_w > 0.0 {
            let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;
            let burnt = apply_burnt_edge(
                select(out_lin, working_encode(out_lin), perceptual), select(base, working_encode(base), perceptual), edge_code, burn_w,
            );
            out_lin = select(burnt, working_decode(burnt), perceptual);
        }
        if alpha_locked {
            let rgb = select(base.rgb / max(base.a, 1e-6), out_lin.rgb / out_lin.a, out_lin.a > 1e-6);
            out_lin = vec4<f32>(rgb * base.a, base.a);
        }
        return finalize_color_out(out_lin, convert_mode);
    }
    let raw = read_stroke_sample(coord, world, mode_flags);
    var a = raw.a;
    if a > 0.0 {
        a = apply_per_stroke_grain(a, a, world, mode_flags);
    }
    a = apply_alpha_threshold(a, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u);
    if a <= 0.0 {
        return untouched_value(base, mode_flags, convert_mode);
    }

    var pigment = resolve_pigment(raw);
    if (mode_flags & RESOLVE_APPLY_EDGES) != 0u {
        let band = a * edge_profile(coord, mode_flags, false, apply_alpha_threshold(raw.a, params.alpha_threshold_grain_lod.x, (mode_flags & RESOLVE_NO_AA) != 0u));
        let added_alpha = params.grain_edge.y * band * (1.0 - a) * 0.45;
        a = clamp(a + added_alpha, 0.0, 1.0);
        let darken = clamp((params.grain_edge.y * 0.18 + params.grain_edge.z * 0.62) * band, 0.0, 0.8);
        pigment = mix(pigment, pigment * (1.0 - darken), band);
    }

    let a_eff = clamp(a * params.constant_color.a * brush_selection_at(world), 0.0, 1.0);
    if a_eff <= 0.0 {
        return untouched_value(base, mode_flags, convert_mode);
    }
    *touched = true;

    if (mode_flags & RESOLVE_MASK) != 0u {
        let d = select(params.constant_color.r, base.r, (mode_flags & RESOLVE_HAS_BASE) != 0u);
        let raw_cov = select(clamp(d + (1.0 - d) * a_eff, 0.0, 1.0), d * (1.0 - a_eff), (mode_flags & RESOLVE_ERASE) != 0u);
        let cov = quantize_native_mask(raw_cov);
        return vec4<f32>(cov, cov, cov, cov);
    }

    let alpha_locked = (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u;
    let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;

    var out_lin = base;
    if (mode_flags & RESOLVE_ERASE) != 0u {
        out_lin = select(base * (1.0 - a_eff), base, alpha_locked);
    } else if (mode_flags & RESOLVE_BEHIND) != 0u {
        if !alpha_locked {
            let src = vec4<f32>(pigment * a_eff, a_eff);
            let dst = select(base, working_encode(base), perceptual);
            let mixed = dst + src * (1.0 - dst.a);
            out_lin = select(mixed, working_decode(mixed), perceptual);
        }
    } else {
        let src = vec4<f32>(pigment * a_eff, a_eff);
        let dst = select(base, working_encode(base), perceptual);
        let mixed = blend_layer(src, dst, params.flags.x, alpha_locked);
        out_lin = select(mixed, working_decode(mixed), perceptual);
    }
    return finalize_color_out(out_lin, convert_mode);
}

fn reduce_base_linear(start: vec2<u32>, side: u32, dims: vec2<f32>) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    for (var y = 1u; y < side; y = y + 2u) {
        for (var x = 1u; x < side; x = x + 2u) {
            let p = vec2<f32>(start + vec2<u32>(x, y));
            sum = sum + sample_float(base_tex, grain_sampler, p / dims, 0.0);
        }
    }
    return sum * (4.0 / f32(side * side));
}

fn quant_cov(v: f32, native_sdr: bool, maximum: u32, inv_max: f32) -> f32 {
    let clamped = unit_scalar(v);
    if !native_sdr {
        return clamped;
    }
    let code = quantize_coverage(clamped, maximum);
    return select(f32(code) * inv_max, 1.0, code == maximum);
}

fn quant_rgb_enc(c_enc: vec3<f32>, maximum: u32, inv_max: f32) -> vec3<f32> {
    let rc = quantize_coverage(unit_scalar(c_enc.r), maximum);
    let gc = quantize_coverage(unit_scalar(c_enc.g), maximum);
    let bc = quantize_coverage(unit_scalar(c_enc.b), maximum);
    return vec3<f32>(
        select(f32(rc) * inv_max, 1.0, rc == maximum),
        select(f32(gc) * inv_max, 1.0, gc == maximum),
        select(f32(bc) * inv_max, 1.0, bc == maximum),
    );
}

fn quant_rgb_lin(c_enc: vec3<f32>, maximum: u32, scale: u32) -> vec3<f32> {
    let rc = quantize_coverage(unit_scalar(c_enc.r), maximum);
    let gc = quantize_coverage(unit_scalar(c_enc.g), maximum);
    let bc = quantize_coverage(unit_scalar(c_enc.b), maximum);
    return vec3<f32>(
        transfer[rc * scale].x,
        transfer[gc * scale].x,
        transfer[bc * scale].x,
    );
}

fn finalize_pigment_color(
    pigment: vec3<f32>,
    perceptual: bool,
    want_perceptual: bool,
    native_sdr: bool,
    maximum: u32,
    scale: u32,
    inv_max: f32,
) -> vec3<f32> {
    if native_sdr {
        var c_enc = pigment;
        if !perceptual {
            c_enc = sdr_encode(clamp(pigment, vec3<f32>(0.0), vec3<f32>(1.0)), WORKING_SPACE);
        }
        if want_perceptual {
            return quant_rgb_enc(c_enc, maximum, inv_max);
        }
        return quant_rgb_lin(c_enc, maximum, scale);
    }
    if perceptual == want_perceptual {
        return pigment;
    }
    if want_perceptual {
        return sdr_encode(pigment, WORKING_SPACE);
    }
    return sdr_decode(pigment, WORKING_SPACE);
}

fn finalize_empty_base(
    raw: vec4<f32>,
    op: f32,
    perceptual: bool,
    want_perceptual: bool,
    native_sdr: bool,
    maximum: u32,
    scale: u32,
    inv_max: f32,
    c_const: vec3<f32>,
) -> vec4<f32> {
    if raw.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let a_q = quant_cov(raw.a * op, native_sdr, maximum, inv_max);
    if a_q <= 0.0 {
        return vec4<f32>(0.0);
    }
    if IS_SCALAR {
        return vec4<f32>(c_const * a_q, a_q);
    }
    let pigment = working_unassociate(raw);
    let c_out = finalize_pigment_color(pigment, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max);
    return vec4<f32>(c_out * a_q, a_q);
}

fn average_base_box(start: vec2<u32>, box_size: vec2<u32>, want_perceptual: bool) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    for (var sy = 0u; sy < box_size.y; sy += 1u) {
        for (var sx = 0u; sx < box_size.x; sx += 1u) {
            let b = textureLoad(base_tex, vec2<i32>(start + vec2<u32>(sx, sy)), 0);
            sum += convert_scene_out(b, u32(want_perceptual));
        }
    }
    return sum / f32(box_size.x * box_size.y);
}

fn blend_fast_over_base(
    base: vec4<f32>,
    raw: vec4<f32>,
    erase: bool,
    perceptual: bool,
    want_perceptual: bool,
    native_sdr: bool,
    maximum: u32,
    scale: u32,
    inv_max: f32,
    c_const: vec3<f32>,
) -> vec4<f32> {
    let op = params.constant_color.a;
    let a_eff = clamp(raw.a * op, 0.0, 1.0);
    if erase {
        if base.a <= 0.0 || a_eff >= 1.0 {
            return vec4<f32>(0.0);
        }
        if a_eff <= 0.0 {
            return convert_scene_out(base, u32(want_perceptual));
        }
        let a_q = quant_cov(base.a * (1.0 - a_eff), native_sdr, maximum, inv_max);
        if a_q <= 0.0 {
            return vec4<f32>(0.0);
        }
        let c_out = finalize_pigment_color(working_unassociate(base), false, want_perceptual, native_sdr, maximum, scale, inv_max);
        return vec4<f32>(c_out * a_q, a_q);
    }
    if a_eff <= 0.0 {
        return convert_scene_out(base, u32(want_perceptual));
    }
    if base.a <= 0.0 {
        return finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
    }
    let pigment = resolve_pigment(raw);
    let src_rgb = pigment * a_eff;
    let multiply = (params.flags.x & 0xffu) == 1u;
    let dst_straight = working_unassociate(base);
    let dst_c = select(dst_straight, sdr_encode(dst_straight, WORKING_SPACE), perceptual);
    let dst_rgb = select(base.rgb, dst_c * base.a, perceptual);
    let out_a = a_eff + base.a * (1.0 - a_eff);
    let out_rgb = select(
        src_rgb + dst_rgb * (1.0 - a_eff),
        src_rgb * (1.0 - base.a) + dst_rgb * (1.0 - a_eff) + (a_eff * base.a) * (pigment * dst_c),
        multiply,
    );
    let a_q = quant_cov(out_a, native_sdr, maximum, inv_max);
    if a_q <= 0.0 {
        return vec4<f32>(0.0);
    }
    let c_out = finalize_pigment_color(out_rgb / out_a, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max);
    return vec4<f32>(c_out * a_q, a_q);
}

fn resolve_fast_pixel_with_base(
    local_u: vec2<u32>,
    slot: u32,
    erase: bool,
    perceptual: bool,
    want_perceptual: bool,
    native_sdr: bool,
    maximum: u32,
    scale: u32,
    inv_max: f32,
    c_const: vec3<f32>,
) -> vec4<f32> {
    let op = params.constant_color.a;
    if erase {
        let raw_a = read_stroke_alpha(slot, local_u.x & 63u, local_u.y & 63u);
        if raw_a * op >= 1.0 {
            return vec4<f32>(0.0);
        }
        let base = textureLoad(base_tex, vec2<i32>(local_u), 0);
        return blend_fast_over_base(base, vec4<f32>(0.0, 0.0, 0.0, raw_a), true, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
    }
    let raw = read_stroke_texel(slot, local_u.x & 63u, local_u.y & 63u);
    let a_eff = clamp(raw.a * op, 0.0, 1.0);
    let multiply = (params.flags.x & 0xffu) == 1u;
    if !multiply && a_eff >= 1.0 {
        return finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
    }
    let base = textureLoad(base_tex, vec2<i32>(local_u), 0);
    return blend_fast_over_base(base, raw, false, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
}

var<workgroup> shared_c_const: vec3<f32>;

fn resolve_fast_main(id_xy: vec2<u32>, lid: u32) {
    let packed_reduce = params.out_origin_reduce.z;
    let reduce_shift = packed_reduce & 0xfu;
    let preview_shift = (packed_reduce >> 4u) & 0xfu;
    let preview_is_max = ((packed_reduce >> 8u) & 1u) != 0u;
    let mode_flags = params.flags.y;
    let convert_mode = params.flags.z & 255u;
    let has_base = (mode_flags & RESOLVE_HAS_BASE) != 0u;
    let erase = (mode_flags & RESOLVE_ERASE) != 0u;
    let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;
    let perceptual_reduce = (mode_flags & RESOLVE_REDUCE_PERCEPTUAL) != 0u;
    let want_perceptual = select(perceptual_reduce, convert_mode == 1u, reduce_shift == 0u);
    let native_sdr = (params.native_quant.w & 2u) != 0u && params.native_quant.x > 0u;
    let maximum = params.native_quant.x;
    let scale = params.native_quant.y;
    let inv_max = 1.0 / f32(max(maximum, 1u));
    if IS_SCALAR && !erase {
        if lid == 0u {
            shared_c_const = finalize_pigment_color(
                params.constant_color.rgb,
                perceptual,
                want_perceptual,
                native_sdr,
                maximum,
                scale,
                inv_max,
            );
        }
        workgroupBarrier();
    }
    let c_const = select(vec3<f32>(0.0), shared_c_const, IS_SCALAR && !erase);

    let out_size = params.dirty_origin_size.zw;
    if any(id_xy >= out_size) {
        return;
    }
    let slot_mask = params.flags.w & 0xffffu;
    if slot_mask != 0xffffu {
        let texel = params.dirty_origin_size.xy + id_xy;
        let start = texel << vec2<u32>(reduce_shift);
        let local_slot = ((start.y >> 6u) & 3u) * 4u + ((start.x >> 6u) & 3u);
        if (slot_mask & (1u << local_slot)) == 0u {
            return;
        }
    }
    let out_coord = vec2<i32>(params.out_origin_reduce.xy + id_xy);
    let op = params.constant_color.a;

    if reduce_shift == 0u {
        let local_u = params.dirty_origin_size.xy + id_xy;
        let world_u = params.page_origin_extent.xy + local_u;
        let in_bounds = !any(world_u >= params.page_origin_extent.zw);
        var slot = -1;
        var pslot = -1;
        if in_bounds {
            slot = slot_at((local_u.x >> 6u) + 1u, (local_u.y >> 6u) + 1u);
            if preview_shift > 0u {
                pslot = preview_slot_at(local_u, preview_shift);
            }
        }
        if slot < 0 && pslot < 0 {
            if has_base {
                let b = textureLoad(base_tex, vec2<i32>(local_u), 0);
                store_resolve_out(out_coord, convert_scene_out(b, u32(want_perceptual)));
            } else {
                store_resolve_out(out_coord, vec4<f32>(0.0));
            }
            return;
        }
        if pslot < 0 {
            if !has_base {
                let raw = read_stroke_texel(u32(slot), local_u.x & 63u, local_u.y & 63u);
                store_resolve_out(out_coord, finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
                return;
            }
            store_resolve_out(
                out_coord,
                resolve_fast_pixel_with_base(local_u, u32(slot), erase, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const),
            );
            return;
        }
        var raw_c = vec4<f32>(0.0);
        if slot >= 0 {
            raw_c = read_stroke_texel(u32(slot), local_u.x & 63u, local_u.y & 63u);
        }
        let du = local_u >> vec2<u32>(preview_shift);
        let raw_p = read_stroke_texel(u32(pslot) | PREVIEW_SLOT_BIT, du.x & 63u, du.y & 63u);
        let raw = combine_preview_sample(raw_c, raw_p, preview_is_max);
        if !has_base {
            store_resolve_out(out_coord, finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
            return;
        }
        let base = textureLoad(base_tex, vec2<i32>(local_u), 0);
        store_resolve_out(out_coord, blend_fast_over_base(base, raw, erase, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
        return;
    }

    let texel = params.dirty_origin_size.xy + id_xy;
    let start = texel << vec2<u32>(reduce_shift);
    let valid_packed = params.out_origin_reduce.w;
    let valid_size = vec2<u32>(valid_packed & 0xffffu, valid_packed >> 16u);
    let side = 1u << reduce_shift;
    let box_size = min(vec2<u32>(side), valid_size - start);

    let slot = slot_at((start.x >> 6u) + 1u, (start.y >> 6u) + 1u);
    let single_preview = preview_shift > 0u && reduce_shift <= preview_shift;
    var pslot = -1;
    if single_preview {
        pslot = preview_slot_at(start, preview_shift);
    }
    let has_multi_preview = preview_shift > 0u && !single_preview && any(params.preview_slots >= vec4<i32>(0));
    if slot < 0 && pslot < 0 && !has_multi_preview {
        if has_base {
            store_resolve_out(out_coord, average_base_box(start, box_size, want_perceptual));
        } else {
            store_resolve_out(out_coord, vec4<f32>(0.0));
        }
        return;
    }
    if slot < 0 && pslot >= 0 {
        let du = start >> vec2<u32>(preview_shift);
        let raw_p = read_stroke_texel(u32(pslot) | PREVIEW_SLOT_BIT, du.x & 63u, du.y & 63u);
        if !has_base {
            store_resolve_out(out_coord, finalize_empty_base(raw_p, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
            return;
        }
        let a_eff = clamp(raw_p.a * op, 0.0, 1.0);
        let multiply = (params.flags.x & 0xffu) == 1u;
        if erase && a_eff >= 1.0 {
            store_resolve_out(out_coord, vec4<f32>(0.0));
            return;
        }
        if !erase && !multiply && a_eff >= 1.0 {
            store_resolve_out(out_coord, finalize_empty_base(raw_p, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
            return;
        }
        if a_eff <= 0.0 {
            store_resolve_out(out_coord, average_base_box(start, box_size, want_perceptual));
            return;
        }
        let base_avg = average_base_box(start, box_size, false);
        store_resolve_out(out_coord, blend_fast_over_base(base_avg, raw_p, erase, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const));
        return;
    }
    if !has_base && IS_SCALAR && !has_multi_preview {
        if reduce_shift == 1u && all(box_size == vec2<u32>(2u)) {
            var a01_23 = read_stroke_alpha_2x2(u32(slot), start.x & 63u, start.y & 63u);
            if pslot >= 0 {
                let du = start >> vec2<u32>(preview_shift);
                let ap = read_stroke_alpha(u32(pslot) | PREVIEW_SLOT_BIT, du.x & 63u, du.y & 63u);
                if ap > 0.0 {
                    a01_23 = select(
                        a01_23 + (vec4<f32>(1.0) - a01_23) * ap,
                        max(a01_23, vec4<f32>(ap)),
                        preview_is_max,
                    );
                }
            }
            if all(a01_23 <= vec4<f32>(0.0)) {
                store_resolve_out(out_coord, vec4<f32>(0.0));
                return;
            }
            let sum_a = quant_cov(a01_23.x * op, native_sdr, maximum, inv_max)
                + quant_cov(a01_23.y * op, native_sdr, maximum, inv_max)
                + quant_cov(a01_23.z * op, native_sdr, maximum, inv_max)
                + quant_cov(a01_23.w * op, native_sdr, maximum, inv_max);
            let a_avg = sum_a * 0.25;
            store_resolve_out(out_coord, select(vec4<f32>(0.0), vec4<f32>(c_const * a_avg, a_avg), sum_a > 0.0));
            return;
        }
        var ap_single = 0.0;
        if pslot >= 0 {
            ap_single = read_stroke_alpha(u32(pslot) | PREVIEW_SLOT_BIT, (start.x >> preview_shift) & 63u, (start.y >> preview_shift) & 63u);
        }
        var sum_a = 0.0;
        for (var sy = 0u; sy < box_size.y; sy += 1u) {
            for (var sx = 0u; sx < box_size.x; sx += 1u) {
                let p = start + vec2<u32>(sx, sy);
                var ac = read_stroke_alpha(u32(slot), p.x & 63u, p.y & 63u);
                if ap_single > 0.0 {
                    ac = select(ac + (1.0 - ac) * ap_single, max(ac, ap_single), preview_is_max);
                }
                sum_a += quant_cov(ac * op, native_sdr, maximum, inv_max);
            }
        }
        let a_avg = sum_a / f32(box_size.x * box_size.y);
        store_resolve_out(out_coord, select(vec4<f32>(0.0), vec4<f32>(c_const * a_avg, a_avg), sum_a > 0.0));
        return;
    }
    var raw_p_single = vec4<f32>(0.0);
    if pslot >= 0 {
        raw_p_single = read_stroke_texel(u32(pslot) | PREVIEW_SLOT_BIT, (start.x >> preview_shift) & 63u, (start.y >> preview_shift) & 63u);
    }
    var sum = vec4<f32>(0.0);
    for (var sy = 0u; sy < box_size.y; sy += 1u) {
        for (var sx = 0u; sx < box_size.x; sx += 1u) {
            let p = start + vec2<u32>(sx, sy);
            if pslot < 0 && !has_multi_preview {
                if !has_base {
                    let raw = read_stroke_texel(u32(slot), p.x & 63u, p.y & 63u);
                    sum += finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
                } else {
                    sum += resolve_fast_pixel_with_base(p, u32(slot), erase, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
                }
            } else {
                var raw_c = vec4<f32>(0.0);
                if slot >= 0 {
                    raw_c = read_stroke_texel(u32(slot), p.x & 63u, p.y & 63u);
                }
                var raw_p = raw_p_single;
                if has_multi_preview {
                    raw_p = read_preview_sample(p, preview_shift);
                }
                let raw = combine_preview_sample(raw_c, raw_p, preview_is_max);
                if !has_base {
                    sum += finalize_empty_base(raw, op, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
                } else {
                    let base = textureLoad(base_tex, vec2<i32>(p), 0);
                    sum += blend_fast_over_base(base, raw, erase, perceptual, want_perceptual, native_sdr, maximum, scale, inv_max, c_const);
                }
            }
        }
    }
    store_resolve_out(out_coord, sum / f32(box_size.x * box_size.y));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    if RESOLVE_FAST {
        resolve_fast_main(id.xy, lid);
        return;
    }
    let out_size = params.dirty_origin_size.zw;
    if any(id.xy >= out_size) {
        return;
    }
    let mode_flags = params.flags.y;
    let convert_mode = params.flags.z & 255u;
    let reduce_shift = params.out_origin_reduce.z & 0xfu;
    let out_coord = vec2<i32>(params.out_origin_reduce.xy + id.xy);
    if reduce_shift == 0u {
        let local_u = params.dirty_origin_size.xy + id.xy;
        let slot_mask = params.flags.w & 0xffffu;
        if slot_mask != 0xffffu {
            let local_slot = ((local_u.y >> 6u) & 3u) * 4u + ((local_u.x >> 6u) & 3u);
            if (slot_mask & (1u << local_slot)) == 0u {
                return;
            }
        }
        var touched = false;
        store_resolve_out(out_coord, resolve_pixel(local_u, mode_flags, convert_mode, &touched));
        return;
    }
    let texel = params.dirty_origin_size.xy + id.xy;
    let start = texel << vec2<u32>(reduce_shift);
    let local_slot = ((start.y >> 6u) & 3u) * 4u + ((start.x >> 6u) & 3u);
    if (params.flags.w & (1u << local_slot)) == 0u {
        return;
    }
    let valid_packed = params.out_origin_reduce.w;
    let valid_size = vec2<u32>(valid_packed & 0xffffu, valid_packed >> 16u);
    let side = 1u << reduce_shift;
    let box_size = min(vec2<u32>(side), valid_size - start);
    let perceptual_reduce = (mode_flags & RESOLVE_REDUCE_PERCEPTUAL) != 0u;
    let dim_u = textureDimensions(base_tex);
    let linear_fast = !perceptual_reduce
        && (mode_flags & RESOLVE_HAS_BASE) != 0u
        && (mode_flags & RESOLVE_MASK) == 0u
        && all(box_size == vec2<u32>(side))
        && all((dim_u & (dim_u - vec2<u32>(1u))) == vec2<u32>(0u));
    if box_slot_empty(start, box_size) && (mode_flags & RESOLVE_MASK) == 0u {
        if (mode_flags & RESOLVE_HAS_BASE) == 0u {
            store_resolve_out(out_coord, vec4<f32>(0.0));
            return;
        }
        if linear_fast {
            store_resolve_out(out_coord, reduce_base_linear(start, side, vec2<f32>(dim_u)));
            return;
        }
        store_resolve_out(out_coord, average_base_box(start, box_size, perceptual_reduce));
        return;
    }
    var sum = vec4<f32>(0.0);
    var any_touched = false;
    for (var sy = 0u; sy < box_size.y; sy = sy + 1u) {
        for (var sx = 0u; sx < box_size.x; sx = sx + 1u) {
            var v = resolve_pixel(start + vec2<u32>(sx, sy), mode_flags, 0u, &any_touched);
            if perceptual_reduce {
                v = working_encode(v);
            }
            sum = sum + v;
        }
    }
    if !any_touched && linear_fast {
        store_resolve_out(out_coord, reduce_base_linear(start, side, vec2<f32>(dim_u)));
        return;
    }
    store_resolve_out(out_coord, sum / f32(box_size.x * box_size.y));
}
