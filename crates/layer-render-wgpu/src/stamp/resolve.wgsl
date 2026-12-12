override RESOLVE_FAST: bool = false;

struct ResolveParams {
    page_origin_extent: vec4<u32>,
    constant_color: vec4<f32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_edge: vec4<f32>,
    grain_tone: vec4<f32>,
    threshold_color_mode: vec4<f32>,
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
const RESOLVE_WET_MIX: u32 = 4096u;
const RESOLVE_WET_HOLDS_ALPHA: u32 = 8192u;

fn slot_at(tx: u32, ty: u32) -> i32 {
    let idx = ty * 6u + tx;
    return params.slots[idx >> 2u][idx & 3u];
}

fn amount_slot_at(tx: u32, ty: u32) -> i32 {
    let idx = ty * 6u + tx;
    return params.amount_slots[idx >> 2u][idx & 3u];
}

fn preview_slot_at(local_u: vec2<u32>, preview_shift: u32) -> i32 {
    let du = local_u >> vec2<u32>(preview_shift);
    let idx = select((du.y >> 6u) * 2u + (du.x >> 6u), 0u, preview_shift >= 2u);
    return params.preview_slots[idx];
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

fn resolve_grain(world: vec2<f32>, invert: bool) -> f32 {
    let p = world + params.grain_tile.zw;
    let uv = vec2<f32>(dot(params.grain_axes.xz, p), dot(params.grain_axes.yw, p)) / params.grain_tile.xy;
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, params.threshold_color_mode.w).r;
    return adjust_grain(raw, params.grain_tone.x, params.grain_tone.y, invert);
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

fn stroke_coverage_after_grain(local_p: vec2<i32>, mode_flags: u32) -> f32 {
    let world = vec2<f32>(params.page_origin_extent.xy) + vec2<f32>(local_p) + vec2<f32>(0.5);
    var a = read_stroke_sample(local_p, world, mode_flags).a;
    if a <= 0.0 {
        return 0.0;
    }
    if (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u {
        let g = resolve_grain(world, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
        a = apply_grain_mode(a, g, params.grain_edge.x, params.flags.w >> 16u);
    }
    return apply_alpha_threshold(a, params.threshold_color_mode.x, (mode_flags & RESOLVE_NO_AA) != 0u);
}

fn wet_coverage_after_grain(local_p: vec2<i32>, mode_flags: u32) -> f32 {
    let shifted = local_p + vec2<i32>(64, 64);
    if shifted.x < 0 || shifted.y < 0 || shifted.x >= 384 || shifted.y >= 384 {
        return 0.0;
    }
    let aslot = amount_slot_at(u32(shifted.x >> 6), u32(shifted.y >> 6));
    if aslot < 0 {
        return 0.0;
    }
    var a = read_wet_amount(u32(aslot), u32(shifted.x & 63), u32(shifted.y & 63));
    if a <= 0.0 {
        return 0.0;
    }
    if (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u {
        let world = vec2<f32>(params.page_origin_extent.xy) + vec2<f32>(local_p) + vec2<f32>(0.5);
        let g = resolve_grain(world, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
        a = apply_grain_mode(a, g, params.grain_edge.x, params.flags.w >> 16u);
    }
    return apply_alpha_threshold(a, params.threshold_color_mode.x, (mode_flags & RESOLVE_NO_AA) != 0u);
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
    if (mode_flags & RESOLVE_WET_MIX) != 0u {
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
        var a = h_raw;
        if (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u {
            let g = resolve_grain(world, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
            a = apply_grain_mode(a, g, params.grain_edge.x, params.flags.w >> 16u);
        }
        a = apply_alpha_threshold(a, params.threshold_color_mode.x, (mode_flags & RESOLVE_NO_AA) != 0u);
        if a <= 0.0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        var work = read_stroke_texel(u32(slot), local_u.x & 63u, local_u.y & 63u);
        let coverage_scale = clamp(a / max(h_raw, 1e-5), 0.0, 1.0);
        if (mode_flags & RESOLVE_APPLY_EDGES) != 0u {
            let r = clamp(params.grain_edge.w, 1.0, 16.0);
            let ri = i32(round(r));
            let rd = i32(round(r * 0.70710678));
            var outside = 1.0;
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(ri, 0), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(-ri, 0), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(0, ri), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(0, -ri), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(rd, rd), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(-rd, rd), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(rd, -rd), mode_flags));
            outside = min(outside, wet_coverage_after_grain(coord + vec2<i32>(-rd, -rd), mode_flags));
            let band = clamp(a - outside, 0.0, 1.0);
            let gain = select(params.grain_edge.y, 0.0, (mode_flags & RESOLVE_WET_HOLDS_ALPHA) != 0u);
            let added_alpha = gain * band * (1.0 - work.a) * 0.45;
            let work_a = clamp(work.a + added_alpha, 0.0, 1.0);
            let darken = clamp((params.grain_edge.y * 0.18 + params.grain_edge.z * 0.62) * band, 0.0, 0.8);
            var work_rgb = select(vec3<f32>(0.0), work.rgb / work.a, work.a > 1e-6);
            work_rgb = mix(work_rgb, work_rgb * (1.0 - darken), band);
            work = vec4<f32>(work_rgb * work_a, work_a);
        }
        let blend_t = clamp(coverage_scale * params.constant_color.a * brush_selection_at(world), 0.0, 1.0);
        if blend_t <= 0.0 {
            return untouched_value(base, mode_flags, convert_mode);
        }
        let alpha_locked = (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u;
        let is_behind = (mode_flags & RESOLVE_BEHIND) != 0u;
        if is_behind && (alpha_locked || base.a >= 1.0 - 1e-5) {
            return untouched_value(base, mode_flags, convert_mode);
        }
        *touched = true;
        var out_lin = mix(base, work, blend_t);
        if alpha_locked {
            let rgb = select(base.rgb / max(base.a, 1e-6), out_lin.rgb / out_lin.a, out_lin.a > 1e-6);
            out_lin = vec4<f32>(rgb * base.a, base.a);
        }
        let color_mode = params.threshold_color_mode.y;
        let color_threshold = params.threshold_color_mode.z;
        out_lin = layer_color(out_lin, WORKING_LUMA, color_mode, color_threshold);
        let canon = quantize_native_color(out_lin);
        return convert_scene_out(canon, convert_mode);
    }
    let raw = read_stroke_sample(coord, world, mode_flags);
    var a = raw.a;
    if a > 0.0 && (mode_flags & RESOLVE_PER_STROKE_GRAIN) != 0u {
        let g = resolve_grain(world, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
        a = apply_grain_mode(a, g, params.grain_edge.x, params.flags.w >> 16u);
    }
    a = apply_alpha_threshold(a, params.threshold_color_mode.x, (mode_flags & RESOLVE_NO_AA) != 0u);
    if a <= 0.0 {
        return untouched_value(base, mode_flags, convert_mode);
    }

    var pigment = resolve_pigment(raw);
    if (mode_flags & RESOLVE_APPLY_EDGES) != 0u {
        let r = clamp(params.grain_edge.w, 1.0, 16.0);
        let ri = i32(round(r));
        let rd = i32(round(r * 0.70710678));
        var outside = 1.0;
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(ri, 0), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(-ri, 0), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(0, ri), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(0, -ri), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(rd, rd), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(-rd, rd), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(rd, -rd), mode_flags));
        outside = min(outside, stroke_coverage_after_grain(coord + vec2<i32>(-rd, -rd), mode_flags));
        let band = clamp(a - outside, 0.0, 1.0);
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

    let color_mode = params.threshold_color_mode.y;
    let color_threshold = params.threshold_color_mode.z;
    let alpha_locked = (mode_flags & RESOLVE_ALPHA_LOCKED) != 0u;
    let perceptual = (mode_flags & RESOLVE_PERCEPTUAL) != 0u;

    var out_lin = base;
    if (mode_flags & RESOLVE_ERASE) != 0u {
        let erased = select(base * (1.0 - a_eff), base, alpha_locked);
        out_lin = layer_color(erased, WORKING_LUMA, color_mode, color_threshold);
    } else if (mode_flags & RESOLVE_BEHIND) != 0u {
        if !alpha_locked {
            let src = vec4<f32>(pigment * a_eff, a_eff);
            if perceptual {
                let dst_enc = working_encode(base);
                let out_enc = dst_enc + src * (1.0 - dst_enc.a);
                out_lin = layer_color(working_decode(out_enc), WORKING_LUMA, color_mode, color_threshold);
            } else {
                out_lin = layer_color(base + src * (1.0 - base.a), WORKING_LUMA, color_mode, color_threshold);
            }
        }
    } else {
        let src = vec4<f32>(pigment * a_eff, a_eff);
        let blend_code = params.flags.x;
        if perceptual {
            let dst_enc = working_encode(base);
            let out_enc = blend_layer(src, dst_enc, blend_code, alpha_locked);
            out_lin = layer_color(working_decode(out_enc), WORKING_LUMA, color_mode, color_threshold);
        } else {
            out_lin = layer_color(blend_layer(src, base, blend_code, alpha_locked), WORKING_LUMA, color_mode, color_threshold);
        }
    }

    let canon = quantize_native_color(out_lin);
    return convert_scene_out(canon, convert_mode);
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
    let convert_mode = params.flags.z;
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
    let convert_mode = params.flags.z;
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
