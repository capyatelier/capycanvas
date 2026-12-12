use super::binning::{
    AccumUniform, CopyParams, PreviewParams, PromoteParams, PromoteReducedParams, ResolveParams,
    WetDepositDabs, WetPickupUniform,
};
use super::pool::StorageMode;
use crate::{Deferred, PipelineDevice, bindings, compose_wgsl, working_color};
use std::num::NonZeroU64;

const ACCUM_COLOR_SDR_IO: &str = r#"
@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;
fn load_color_state(idx: u32) -> vec4<f32> {
    let raw = stroke_buf[idx];
    let rg = unpack2x16unorm(raw.x);
    let ba = unpack2x16unorm(raw.y);
    return vec4<f32>(rg.x, rg.y, ba.x, ba.y);
}
fn store_color_state(idx: u32, v: vec4<f32>) {
    stroke_buf[idx] = vec2<u32>(
        pack2x16unorm(clamp(v.xy, vec2<f32>(0.0), vec2<f32>(1.0))),
        pack2x16unorm(clamp(v.zw, vec2<f32>(0.0), vec2<f32>(1.0))),
    );
}
"#;

const ACCUM_COLOR_HDR16_IO: &str = r#"
@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;
fn load_color_state(idx: u32) -> vec4<f32> {
    let raw = stroke_buf[idx];
    let rg = unpack2x16float(raw.x);
    let b = unpack2x16float(raw.y & 0xffffu).x;
    let a = f32(raw.y >> 16u) / 65535.0;
    return vec4<f32>(rg.x, rg.y, b, a);
}
fn store_color_state(idx: u32, v: vec4<f32>) {
    let b_bits = pack2x16float(vec2<f32>(v.z, 0.0)) & 0xffffu;
    let a_bits = u32(clamp(v.w, 0.0, 1.0) * 65535.0 + 0.5) << 16u;
    stroke_buf[idx] = vec2<u32>(pack2x16float(v.xy), b_bits | a_bits);
}
"#;

const ACCUM_COLOR_F32_IO: &str = r#"
@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec4<f32>>;
fn load_color_state(idx: u32) -> vec4<f32> {
    return stroke_buf[idx];
}
fn store_color_state(idx: u32, v: vec4<f32>) {
    stroke_buf[idx] = v;
}
"#;

const WET_WORK_HDR16_READ_IO: &str = r#"
@group(0) @binding(0) var<storage, read> work_buf: array<vec2<u32>>;
fn load_work_state(idx: u32) -> vec4<f32> {
    let raw = work_buf[idx];
    let rg = unpack2x16float(raw.x);
    let b = unpack2x16float(raw.y & 0xffffu).x;
    let a = f32(raw.y >> 16u) / 65535.0;
    return vec4<f32>(rg.x, rg.y, b, a);
}
"#;

const WET_WORK_F32_READ_IO: &str = r#"
@group(0) @binding(0) var<storage, read> work_buf: array<vec4<f32>>;
fn load_work_state(idx: u32) -> vec4<f32> {
    return work_buf[idx];
}
"#;

const RESOLVE_OUT_RGBA32F: &str = r#"
@group(0) @binding(2) var output_tex: texture_storage_2d<rgba32float, write>;
fn store_resolve_out(coord: vec2<i32>, val: vec4<f32>) {
    textureStore(output_tex, coord, val);
}
"#;

const RESOLVE_OUT_RGBA16F: &str = r#"
@group(0) @binding(2) var output_tex: texture_storage_2d<rgba16float, write>;
fn store_resolve_out(coord: vec2<i32>, val: vec4<f32>) {
    let bits = bitcast<vec4<u32>>(val);
    let rounded = bitcast<vec4<f32>>((bits + vec4<u32>(0xfffu) + ((bits >> vec4<u32>(13u)) & vec4<u32>(1u))) & vec4<u32>(0xffffe000u));
    textureStore(output_tex, coord, rounded);
}
"#;

const RESOLVE_OUT_R32F: &str = r#"
@group(0) @binding(2) var output_tex: texture_storage_2d<r32float, write>;
fn store_resolve_out(coord: vec2<i32>, val: vec4<f32>) {
    textureStore(output_tex, coord, vec4<f32>(val.r, 0.0, 0.0, 1.0));
}
"#;

#[derive(Clone, Copy)]
enum ResolveOut {
    Rgba32Float,
    Rgba16Float,
    Mask,
}

const RESOLVE_SCALAR_IO: &str = r#"
const IS_SCALAR: bool = true;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec2<u32>>;
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    let idx = (slot & PREVIEW_SLOT_MASK) * 1024u + ly * 16u + (lx >> 2u);
    var q: vec2<u32>;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        q = preview_buf[idx];
    } else {
        q = stroke_buf[idx];
    }
    let pair = select(q.x, q.y, (lx & 2u) != 0u);
    let vals = unpack2x16unorm(pair);
    return select(vals.x, vals.y, (lx & 1u) != 0u);
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    let base = (slot & PREVIEW_SLOT_MASK) * 1024u + ly * 16u + (lx >> 2u);
    var q0: vec2<u32>;
    var q1: vec2<u32>;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        q0 = preview_buf[base];
        q1 = preview_buf[base + 16u];
    } else {
        q0 = stroke_buf[base];
        q1 = stroke_buf[base + 16u];
    }
    let p0 = select(q0.x, q0.y, (lx & 2u) != 0u);
    let p1 = select(q1.x, q1.y, (lx & 2u) != 0u);
    if (p0 | p1) == 0u {
        return vec4<f32>(0.0);
    }
    let a0 = unpack2x16unorm(p0);
    let a1 = unpack2x16unorm(p1);
    return vec4<f32>(a0.x, a0.y, a1.x, a1.y);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, read_stroke_alpha(slot, lx, ly));
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return params.constant_color.rgb;
}
fn read_wet_amount(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
"#;

const RESOLVE_COLOR_SDR_IO: &str = r#"
const IS_SCALAR: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec2<u32>>;
fn load_color_sdr_word(slot: u32, lx: u32, ly: u32) -> vec2<u32> {
    let idx = (slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        return preview_buf[idx];
    }
    return stroke_buf[idx];
}
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return unpack2x16unorm(load_color_sdr_word(slot, lx, ly).y).y;
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    let raw = load_color_sdr_word(slot, lx, ly);
    let rg = unpack2x16unorm(raw.x);
    let ba = unpack2x16unorm(raw.y);
    return vec4<f32>(rg.x, rg.y, ba.x, ba.y);
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
fn read_wet_amount(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
"#;

const RESOLVE_COLOR_HDR16_IO: &str = r#"
const IS_SCALAR: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec2<u32>>;
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    let idx = (slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx;
    var raw: vec2<u32>;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        raw = preview_buf[idx];
    } else {
        raw = stroke_buf[idx];
    }
    let rg = unpack2x16float(raw.x);
    let b = unpack2x16float(raw.y & 0xffffu).x;
    let a = f32(raw.y >> 16u) / 65535.0;
    return vec4<f32>(rg.x, rg.y, b, a);
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
fn read_wet_amount(slot: u32, lx: u32, ly: u32) -> f32 {
    let q = preview_buf[slot * 1024u + ly * 16u + (lx >> 2u)];
    let word = select(q.x, q.y, (lx & 2u) != 0u);
    let pair = unpack2x16unorm(word);
    return select(pair.x, pair.y, (lx & 1u) != 0u);
}
"#;

const RESOLVE_COLOR_F32_IO: &str = r#"
const IS_SCALAR: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec4<u32>>;
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    let idx = (slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        return bitcast<vec4<f32>>(preview_buf[idx]);
    }
    return stroke_buf[idx];
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
fn read_wet_amount(slot: u32, lx: u32, ly: u32) -> f32 {
    let q = preview_buf[slot * 512u + ly * 8u + (lx >> 3u)];
    let word = q[(lx >> 1u) & 3u];
    let pair = unpack2x16unorm(word);
    return select(pair.x, pair.y, (lx & 1u) != 0u);
}
"#;

const RESOLVE_FULL_SAMPLE: &str = r#"
fn box_slot_empty(start: vec2<u32>, box_size: vec2<u32>) -> bool {
    let end = start + box_size - vec2<u32>(1u);
    return (start.x >> 6u) == (end.x >> 6u)
        && (start.y >> 6u) == (end.y >> 6u)
        && slot_at((start.x >> 6u) + 1u, (start.y >> 6u) + 1u) < 0;
}
fn read_grid_texel(gx: i32, gy: i32) -> vec4<f32> {
    if gx < 0 || gy < 0 || gx >= 384 || gy >= 384 {
        return vec4<f32>(0.0);
    }
    let slot = slot_at(u32(gx >> 6), u32(gy >> 6));
    if slot < 0 {
        return vec4<f32>(0.0);
    }
    return read_stroke_texel(u32(slot), u32(gx & 63), u32(gy & 63));
}
fn read_stroke_sample(local_p: vec2<i32>, world: vec2<f32>, mode_flags: u32) -> vec4<f32> {
    let shifted = local_p + vec2<i32>(64, 64);
    return read_grid_texel(shifted.x, shifted.y);
}
"#;

const RESOLVE_REDUCED_COMMON: &str = r#"
const IS_SCALAR: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec2<u32>>;
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn box_slot_empty(start: vec2<u32>, box_size: vec2<u32>) -> bool {
    let end = start + box_size - vec2<u32>(1u);
    return (start.x >> 6u) == (end.x >> 6u)
        && (start.y >> 6u) == (end.y >> 6u)
        && slot_at((start.x >> 6u) + 1u, (start.y >> 6u) + 1u) < 0
        && (start.x & 63u) >= 2u
        && (end.x & 63u) <= 61u
        && (start.y & 63u) >= 2u
        && (end.y & 63u) <= 61u;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return params.constant_color.rgb;
}
fn read_wet_amount(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
"#;

const RESOLVE_REDUCED_SINGLE_IO: &str = r#"
fn read_reduced_single(cx: i32, cy: i32, per_slot: i32, grid_max: i32) -> f32 {
    if cx < 0 || cy < 0 || cx >= grid_max || cy >= grid_max {
        return 0.0;
    }
    let tx = u32(cx / per_slot);
    let ty = u32(cy / per_slot);
    let slot = slot_at(tx, ty);
    if slot < 0 {
        return 0.0;
    }
    let qx = u32(cx % per_slot);
    let qy = u32(cy % per_slot);
    let su = u32(slot);
    let idx = (su & PREVIEW_SLOT_MASK) * 256u + qy * 8u + (qx >> 2u);
    var q: vec2<u32>;
    if (su & PREVIEW_SLOT_BIT) != 0u {
        q = preview_buf[idx];
    } else {
        q = stroke_buf[idx];
    }
    let pair = select(q.x, q.y, (qx & 2u) != 0u);
    let vals = unpack2x16unorm(pair);
    return select(vals.x, vals.y, (qx & 1u) != 0u);
}
fn read_stroke_sample(local_p: vec2<i32>, world: vec2<f32>, mode_flags: u32) -> vec4<f32> {
    let is_p4 = (mode_flags & RESOLVE_PITCH_4) != 0u;
    let pf = select(2.0, 4.0, is_p4);
    let per_slot = select(32, 16, is_p4);
    let grid_max = per_slot * 6;
    let shifted_f = vec2<f32>(local_p + vec2<i32>(64, 64)) + vec2<f32>(0.5);
    let fc = shifted_f / pf - vec2<f32>(0.5);
    let c0 = vec2<i32>(floor(fc));
    let frac = fc - vec2<f32>(c0);
    let s00 = read_reduced_single(c0.x, c0.y, per_slot, grid_max);
    let s10 = read_reduced_single(c0.x + 1, c0.y, per_slot, grid_max);
    let s01 = read_reduced_single(c0.x, c0.y + 1, per_slot, grid_max);
    let s11 = read_reduced_single(c0.x + 1, c0.y + 1, per_slot, grid_max);
    let a = mix(mix(s00, s10, frac.x), mix(s01, s11, frac.x), frac.y);
    return vec4<f32>(0.0, 0.0, 0.0, clamp(a, 0.0, 1.0));
}
"#;

const RESOLVE_REDUCED_ANCHOR4_IO: &str = r#"
fn read_reduced_anchor4(cx: i32, cy: i32, per_slot: i32, grid_max: i32) -> vec4<f32> {
    if cx < 0 || cy < 0 || cx >= grid_max || cy >= grid_max {
        return vec4<f32>(0.0);
    }
    let tx = u32(cx / per_slot);
    let ty = u32(cy / per_slot);
    let slot = slot_at(tx, ty);
    if slot < 0 {
        return vec4<f32>(0.0);
    }
    let qx = u32(cx % per_slot);
    let qy = u32(cy % per_slot);
    let su = u32(slot);
    let idx = (su & PREVIEW_SLOT_MASK) * 1024u + qy * 32u + qx;
    var raw: vec2<u32>;
    if (su & PREVIEW_SLOT_BIT) != 0u {
        raw = preview_buf[idx];
    } else {
        raw = stroke_buf[idx];
    }
    let p01 = unpack2x16unorm(raw.x);
    let p23 = unpack2x16unorm(raw.y);
    return vec4<f32>(p01.x, p01.y, p23.x, p23.y);
}
fn read_stroke_sample(local_p: vec2<i32>, world: vec2<f32>, mode_flags: u32) -> vec4<f32> {
    let is_p4 = (mode_flags & RESOLVE_PITCH_4) != 0u;
    let pf = select(2.0, 4.0, is_p4);
    let per_slot = select(32, 16, is_p4);
    let grid_max = per_slot * 6;
    let shifted_f = vec2<f32>(local_p + vec2<i32>(64, 64)) + vec2<f32>(0.5);
    let fc = shifted_f / pf - vec2<f32>(0.5);
    let c0 = vec2<i32>(floor(fc));
    let frac = fc - vec2<f32>(c0);
    let a00 = read_reduced_anchor4(c0.x, c0.y, per_slot, grid_max);
    let a10 = read_reduced_anchor4(c0.x + 1, c0.y, per_slot, grid_max);
    let a01 = read_reduced_anchor4(c0.x, c0.y + 1, per_slot, grid_max);
    let a11 = read_reduced_anchor4(c0.x + 1, c0.y + 1, per_slot, grid_max);
    let anchors = mix(mix(a00, a10, frac.x), mix(a01, a11, frac.x), frac.y);
    if all(anchors == vec4<f32>(0.0)) {
        return vec4<f32>(0.0);
    }
    let r = resolve_grain(world, (mode_flags & RESOLVE_INVERT_GRAIN) != 0u);
    let a = eval_cubic_anchors(anchors, r);
    return vec4<f32>(0.0, 0.0, 0.0, a);
}
"#;

const ACCUM_GRAIN_SAMPLE: &str = r#"
fn sample_grain_canvas(world: vec2<f32>, invert: bool) -> f32 {
    let p = world + frame.grain_tile.zw;
    let uv = vec2<f32>(dot(frame.grain_axes.xz, p), dot(frame.grain_axes.yw, p)) / frame.grain_tile.xy;
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, frame.grain_params.y).r;
    return adjust_grain(raw, frame.grain_params.z, frame.grain_params.w, invert);
}
fn sample_grain_moving(dp: vec2<f32>, xform: vec4<f32>, invert: bool) -> f32 {
    let off = vec2<f32>(
        dot(frame.grain_axes.xz, frame.grain_tile.zw),
        dot(frame.grain_axes.yw, frame.grain_tile.zw),
    ) / frame.grain_tile.xy;
    let uv = vec2<f32>(dot(dp, xform.xy), dot(dp, xform.zw)) + off;
    let dims = vec2<f32>(textureDimensions(grain_tex, 0));
    let rate = max(length(xform.xy) * dims.x, length(xform.zw) * dims.y);
    let lod = max(log2(max(rate, 1.0)), 0.0);
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, lod).r;
    return adjust_grain(raw, frame.grain_params.z, frame.grain_params.w, invert);
}
"#;

fn resolve_wgsl(space: layer_core::color::RgbSpace, sampling: &str, mode: StorageMode, out_kind: ResolveOut) -> String {
    let (io, sample) = match mode {
        StorageMode::Scalar => (RESOLVE_SCALAR_IO, RESOLVE_FULL_SAMPLE),
        StorageMode::ColorSdr => (RESOLVE_COLOR_SDR_IO, RESOLVE_FULL_SAMPLE),
        StorageMode::ColorHdr16 => (RESOLVE_COLOR_HDR16_IO, RESOLVE_FULL_SAMPLE),
        StorageMode::ColorF32 => (RESOLVE_COLOR_F32_IO, RESOLVE_FULL_SAMPLE),
        StorageMode::ReducedSingle => (RESOLVE_REDUCED_COMMON, RESOLVE_REDUCED_SINGLE_IO),
        StorageMode::ReducedAnchor4 => (RESOLVE_REDUCED_COMMON, RESOLVE_REDUCED_ANCHOR4_IO),
    };
    let out = match out_kind {
        ResolveOut::Rgba32Float => RESOLVE_OUT_RGBA32F,
        ResolveOut::Rgba16Float => RESOLVE_OUT_RGBA16F,
        ResolveOut::Mask => RESOLVE_OUT_R32F,
    };
    compose_wgsl(&[
        &working_color::source(space),
        sampling,
        include_str!("../native_tiles/validity.wgsl"),
        include_str!("../native_tiles/decode.wgsl"),
        include_str!("../native_tiles/coverage.wgsl"),
        include_str!("../native_tiles/quantize_sdr.wgsl"),
        include_str!("../blend_codes.wgsl"),
        include_str!("../blend_modes.wgsl"),
        include_str!("../selection_clip.wgsl"),
        include_str!("grain.wgsl"),
        out,
        io,
        sample,
        include_str!("resolve.wgsl"),
    ])
    .into_owned()
}

fn accum_wgsl(space: layer_core::color::RgbSpace, mode: StorageMode) -> String {
    match mode {
        StorageMode::Scalar => compose_wgsl(&[
            include_str!("accum_common.wgsl"),
            include_str!("tip.wgsl"),
            include_str!("grain.wgsl"),
            ACCUM_GRAIN_SAMPLE,
            include_str!("accum_scalar.wgsl"),
        ])
        .into_owned(),
        StorageMode::ReducedSingle => compose_wgsl(&[
            include_str!("accum_common.wgsl"),
            include_str!("tip.wgsl"),
            include_str!("accum_reduced_single.wgsl"),
        ])
        .into_owned(),
        StorageMode::ReducedAnchor4 => compose_wgsl(&[
            include_str!("accum_common.wgsl"),
            include_str!("tip.wgsl"),
            include_str!("accum_reduced_anchor4.wgsl"),
        ])
        .into_owned(),
        StorageMode::ColorSdr | StorageMode::ColorHdr16 | StorageMode::ColorF32 => {
            let io = match mode {
                StorageMode::ColorSdr => ACCUM_COLOR_SDR_IO,
                StorageMode::ColorHdr16 => ACCUM_COLOR_HDR16_IO,
                _ => ACCUM_COLOR_F32_IO,
            };
            compose_wgsl(&[
                &working_color::source(space),
                include_str!("../blend_codes.wgsl"),
                include_str!("../blend_modes.wgsl"),
                io,
                include_str!("accum_common.wgsl"),
                include_str!("tip.wgsl"),
                include_str!("grain.wgsl"),
                ACCUM_GRAIN_SAMPLE,
                include_str!("accum_color.wgsl"),
            ])
            .into_owned()
        }
    }
}

fn promote_wgsl() -> String {
    compose_wgsl(&[include_str!("promote.wgsl"), include_str!("promote_store.wgsl")]).into_owned()
}

fn promote_reduced_wgsl() -> String {
    compose_wgsl(&[
        include_str!("grain.wgsl"),
        include_str!("promote_reduced.wgsl"),
        include_str!("promote_store.wgsl"),
    ])
    .into_owned()
}

fn preview_wgsl() -> String {
    compose_wgsl(&[
        include_str!("tip.wgsl"),
        include_str!("grain.wgsl"),
        include_str!("stamp_preview.wgsl"),
    ])
    .into_owned()
}

fn wet_seed_wgsl(is_f32: bool) -> String {
    compose_wgsl(&[
        if is_f32 { ACCUM_COLOR_F32_IO } else { ACCUM_COLOR_HDR16_IO },
        include_str!("wet_seed.wgsl"),
    ])
    .into_owned()
}

const WET_COMMON_WGSL: &str = r#"
const STAMP_MIX_OKLAB: u32 = 1u;
const STAMP_MIX_CLASSIC: u32 = 2u;
const STAMP_MIX_PAINT: u32 = 3u;

fn stamp_mix_color(a: vec3<f32>, b: vec3<f32>, amount: f32, space: u32) -> vec3<f32> {
    if amount <= 0.0 || all(a == b) { return a; }
    if amount >= 1.0 { return b; }
    if space == STAMP_MIX_OKLAB {
        return working_from_oklab(mix(working_to_oklab(a), working_to_oklab(b), amount));
    }
    if space == STAMP_MIX_CLASSIC {
        return sdr_decode(mix(sdr_encode(a, WORKING_SPACE), sdr_encode(b, WORKING_SPACE), amount), WORKING_SPACE);
    }
    if space == STAMP_MIX_PAINT {
        return paint_mix_working(a, b, amount);
    }
    return mix(a, b, amount);
}

fn unpack_res(raw: vec2<u32>) -> vec4<f32> {
    let rg = unpack2x16float(raw.x);
    let b = unpack2x16float(raw.y & 0xffffu).x;
    return vec4<f32>(rg.x, rg.y, b, f32(raw.y >> 17u) / 32767.0);
}

fn res_held(raw: vec2<u32>) -> bool {
    return (raw.y & 0x10000u) != 0u;
}

fn pack_res(v: vec4<f32>, held: bool) -> vec2<u32> {
    let b = pack2x16float(vec2<f32>(v.z, 0.0)) & 0xffffu;
    let a = (u32(clamp(v.w, 0.0, 1.0) * 32767.0 + 0.5) << 17u) | select(0u, 0x10000u, held);
    return vec2<u32>(pack2x16float(v.xy), b | a);
}
"#;

fn wet_pickup_wgsl(space: layer_core::color::RgbSpace, is_f32: bool) -> String {
    compose_wgsl(&[
        &working_color::source(space),
        include_str!("../paint_mix.wgsl"),
        WET_COMMON_WGSL,
        if is_f32 { WET_WORK_F32_READ_IO } else { WET_WORK_HDR16_READ_IO },
        include_str!("../selection_clip.wgsl"),
        include_str!("tip.wgsl"),
        include_str!("wet_pickup.wgsl"),
    ])
    .into_owned()
}

fn wet_deposit_wgsl(space: layer_core::color::RgbSpace, is_f32: bool) -> String {
    compose_wgsl(&[
        &working_color::source(space),
        include_str!("../paint_mix.wgsl"),
        WET_COMMON_WGSL,
        include_str!("../blend_codes.wgsl"),
        include_str!("../blend_modes.wgsl"),
        if is_f32 { ACCUM_COLOR_F32_IO } else { ACCUM_COLOR_HDR16_IO },
        include_str!("tip.wgsl"),
        include_str!("grain.wgsl"),
        include_str!("wet_deposit.wgsl"),
        ACCUM_GRAIN_SAMPLE,
    ])
    .into_owned()
}

#[derive(Clone)]
pub(crate) struct StampPipelines {
    pub accum_data_layout: wgpu::BindGroupLayout,
    pub accum_tex_layout: wgpu::BindGroupLayout,
    pub resolve_layout: wgpu::BindGroupLayout,
    pub resolve_half_layout: wgpu::BindGroupLayout,
    pub resolve_mask_layout: wgpu::BindGroupLayout,
    pub preview_data_layout: wgpu::BindGroupLayout,
    pub preview_tex_layout: wgpu::BindGroupLayout,
    pub promote_layout: wgpu::BindGroupLayout,
    pub promote_reduced_layout: wgpu::BindGroupLayout,
    pub copy_slots_layout: wgpu::BindGroupLayout,
    pub wet_seed_layout: wgpu::BindGroupLayout,
    pub wet_pickup_layout: wgpu::BindGroupLayout,
    pub wet_deposit_data_layout: wgpu::BindGroupLayout,
    pub accum: [Deferred<wgpu::ComputePipeline>; StorageMode::COUNT],
    pub accum_color_fast: Deferred<wgpu::ComputePipeline>,
    pub resolve: [Deferred<wgpu::ComputePipeline>; StorageMode::COUNT],
    pub resolve_half: [Deferred<wgpu::ComputePipeline>; StorageMode::COUNT],
    pub resolve_fast: [Deferred<wgpu::ComputePipeline>; 2],
    pub resolve_fast_half: [Deferred<wgpu::ComputePipeline>; 2],
    pub resolve_mask: Deferred<wgpu::ComputePipeline>,
    pub resolve_mask_f32: Deferred<wgpu::ComputePipeline>,
    pub resolve_mask_reduced_single: Deferred<wgpu::ComputePipeline>,
    pub resolve_mask_reduced_anchor4: Deferred<wgpu::ComputePipeline>,
    pub preview: Deferred<wgpu::ComputePipeline>,
    pub promote: Deferred<wgpu::ComputePipeline>,
    pub promote_reduced: Deferred<wgpu::ComputePipeline>,
    pub copy_slots: Deferred<wgpu::ComputePipeline>,
    pub wet_seed: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_pickup: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_blur_h: Deferred<wgpu::ComputePipeline>,
    pub wet_blur_v: Deferred<wgpu::ComputePipeline>,
    pub wet_deposit: [Deferred<wgpu::ComputePipeline>; 2],
}

impl StampPipelines {
    fn make_resolve_layout(device: &PipelineDevice, label: &str, out_format: wgpu::TextureFormat) -> wgpu::BindGroupLayout {
        bindings::layout(
            device,
            label,
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    true,
                    NonZeroU64::new(std::mem::size_of::<ResolveParams>() as u64),
                ),
                bindings::float_texture(1, wgpu::ShaderStages::COMPUTE, device),
                bindings::storage_texture(2, wgpu::ShaderStages::COMPUTE, out_format, wgpu::StorageTextureAccess::WriteOnly),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::texture(4, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(5, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
                bindings::buffer(
                    6,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: true },
                    false,
                    NonZeroU64::new(crate::native_tiles::transfer::TABLE_BYTES),
                ),
                bindings::buffer(7, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            ],
        )
    }

    pub fn new(device: &PipelineDevice, target_layout: &wgpu::BindGroupLayout) -> Self {
        let accum_data_layout = bindings::layout(
            device,
            "stamp accum data",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            ],
        );
        let accum_tex_layout = bindings::layout(
            device,
            "stamp accum textures",
            &[
                bindings::texture_array(0, wgpu::ShaderStages::COMPUTE, true),
                bindings::texture(1, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(2, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
                bindings::sampler(3, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
                bindings::buffer(
                    4,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<AccumUniform>() as u64),
                ),
            ],
        );
        let resolve_layout = Self::make_resolve_layout(device, "stamp resolve", wgpu::TextureFormat::Rgba32Float);
        let resolve_half_layout = Self::make_resolve_layout(device, "stamp resolve half", wgpu::TextureFormat::Rgba16Float);
        let resolve_mask_layout = Self::make_resolve_layout(device, "stamp resolve mask", device.scalar_format());
        let preview_data_layout = bindings::layout(
            device,
            "stamp preview data",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<PreviewParams>() as u64),
                ),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            ],
        );
        let preview_tex_layout = bindings::layout(
            device,
            "stamp preview textures",
            &[
                bindings::texture_array(0, wgpu::ShaderStages::COMPUTE, true),
                bindings::texture(1, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(2, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
                bindings::sampler(3, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            ],
        );
        let promote_layout = bindings::layout(
            device,
            "stamp promote",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<PromoteParams>() as u64),
                ),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            ],
        );
        let promote_reduced_layout = bindings::layout(
            device,
            "stamp promote reduced",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<PromoteReducedParams>() as u64),
                ),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::texture(4, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(5, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            ],
        );
        let copy_slots_layout = bindings::layout(
            device,
            "stamp copy slots",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<CopyParams>() as u64),
                ),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            ],
        );
        let wet_seed_layout = bindings::layout(
            device,
            "stamp wet seed",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, NonZeroU64::new(16)),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::float_texture(3, wgpu::ShaderStages::COMPUTE, device),
            ],
        );
        let wet_pickup_layout = bindings::layout(
            device,
            "stamp wet pickup",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(
                    1,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<WetPickupUniform>() as u64),
                ),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::texture_array(4, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(5, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            ],
        );
        let wet_deposit_data_layout = bindings::layout(
            device,
            "stamp wet deposit data",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(
                    4,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<WetDepositDabs>() as u64),
                ),
            ],
        );

        let accum_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp accum layout"),
            bind_group_layouts: &[Some(&accum_data_layout), Some(&accum_tex_layout)],
            immediate_size: 0,
        });
        let resolve_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp resolve layout"),
            bind_group_layouts: &[Some(&resolve_layout), Some(target_layout)],
            immediate_size: 0,
        });
        let resolve_half_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp resolve half layout"),
            bind_group_layouts: &[Some(&resolve_half_layout), Some(target_layout)],
            immediate_size: 0,
        });
        let resolve_mask_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp resolve mask layout"),
            bind_group_layouts: &[Some(&resolve_mask_layout), Some(target_layout)],
            immediate_size: 0,
        });
        let preview_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp preview layout"),
            bind_group_layouts: &[Some(&preview_data_layout), Some(&preview_tex_layout)],
            immediate_size: 0,
        });
        let promote_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp promote layout"),
            bind_group_layouts: &[Some(&promote_layout)],
            immediate_size: 0,
        });
        let promote_reduced_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp promote reduced layout"),
            bind_group_layouts: &[Some(&promote_reduced_layout)],
            immediate_size: 0,
        });
        let copy_slots_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp copy slots layout"),
            bind_group_layouts: &[Some(&copy_slots_layout)],
            immediate_size: 0,
        });
        let wet_seed_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp wet seed layout"),
            bind_group_layouts: &[Some(&wet_seed_layout)],
            immediate_size: 0,
        });
        let wet_pickup_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp wet pickup layout"),
            bind_group_layouts: &[Some(&wet_pickup_layout), Some(target_layout)],
            immediate_size: 0,
        });
        let wet_deposit_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp wet deposit layout"),
            bind_group_layouts: &[Some(&wet_deposit_data_layout), Some(&accum_tex_layout)],
            immediate_size: 0,
        });

        let modes = [
            StorageMode::Scalar,
            StorageMode::ColorSdr,
            StorageMode::ColorHdr16,
            StorageMode::ColorF32,
            StorageMode::ReducedSingle,
            StorageMode::ReducedAnchor4,
        ];
        let space = device.working_space();
        let sampling = device.float_sampling_wgsl();
        let accum_shaders = modes.map(|mode| {
            Deferred::wgsl(device, "stamp accum", accum_wgsl(space, mode))
        });
        let accum = std::array::from_fn(|i| {
            let mode = modes[i];
            Deferred::compute(device, format!("stamp accum {mode:?}"), &accum_pl_layout, &accum_shaders[i], "main")
        });
        let accum_color_fast = Deferred::compute_with_constants(
            device,
            "stamp accum color fast",
            &accum_pl_layout,
            &accum_shaders[StorageMode::ColorSdr.index()],
            "main",
            &[("ACCUM_FAST", 1.0)],
        );
        let resolve_shaders = modes.map(|mode| {
            Deferred::wgsl(device, "stamp resolve", resolve_wgsl(space, sampling, mode, ResolveOut::Rgba32Float))
        });
        let resolve = std::array::from_fn(|i| {
            let mode = modes[i];
            Deferred::compute(device, format!("stamp resolve {mode:?}"), &resolve_pl_layout, &resolve_shaders[i], "main")
        });
        let resolve_half_shaders = modes.map(|mode| {
            Deferred::wgsl(device, "stamp resolve half", resolve_wgsl(space, sampling, mode, ResolveOut::Rgba16Float))
        });
        let resolve_half = std::array::from_fn(|i| {
            let mode = modes[i];
            Deferred::compute(device, format!("stamp resolve half {mode:?}"), &resolve_half_pl_layout, &resolve_half_shaders[i], "main")
        });
        let fast_modes = [StorageMode::Scalar, StorageMode::ColorSdr];
        let resolve_fast = fast_modes.map(|mode| {
            Deferred::compute_with_constants(
                device,
                format!("stamp resolve fast {mode:?}"),
                &resolve_pl_layout,
                &resolve_shaders[mode.index()],
                "main",
                &[("RESOLVE_FAST", 1.0)],
            )
        });
        let resolve_fast_half = fast_modes.map(|mode| {
            Deferred::compute_with_constants(
                device,
                format!("stamp resolve fast half {mode:?}"),
                &resolve_half_pl_layout,
                &resolve_half_shaders[mode.index()],
                "main",
                &[("RESOLVE_FAST", 1.0)],
            )
        });
        let mask_shader = Deferred::wgsl(device, "stamp resolve mask", resolve_wgsl(space, sampling, StorageMode::Scalar, ResolveOut::Mask));
        let resolve_mask = Deferred::compute(device, "stamp resolve mask", &resolve_mask_pl_layout, &mask_shader, "main");
        let mask_f32_shader = Deferred::wgsl(device, "stamp resolve mask f32", resolve_wgsl(space, sampling, StorageMode::ColorF32, ResolveOut::Mask));
        let resolve_mask_f32 = Deferred::compute(device, "stamp resolve mask f32", &resolve_mask_pl_layout, &mask_f32_shader, "main");
        let mask_rs_shader = Deferred::wgsl(device, "stamp resolve mask reduced single", resolve_wgsl(space, sampling, StorageMode::ReducedSingle, ResolveOut::Mask));
        let resolve_mask_reduced_single = Deferred::compute(device, "stamp resolve mask reduced single", &resolve_mask_pl_layout, &mask_rs_shader, "main");
        let mask_ra_shader = Deferred::wgsl(device, "stamp resolve mask reduced anchor4", resolve_wgsl(space, sampling, StorageMode::ReducedAnchor4, ResolveOut::Mask));
        let resolve_mask_reduced_anchor4 = Deferred::compute(device, "stamp resolve mask reduced anchor4", &resolve_mask_pl_layout, &mask_ra_shader, "main");
        let preview_shader = Deferred::wgsl(device, "stamp preview", preview_wgsl());
        let preview = Deferred::compute(device, "stamp preview", &preview_pl_layout, &preview_shader, "stamp");
        let promote_shader = Deferred::wgsl(device, "stamp promote", promote_wgsl());
        let promote = Deferred::compute(device, "stamp promote", &promote_pl_layout, &promote_shader, "main");
        let promote_reduced_shader = Deferred::wgsl(device, "stamp promote reduced", promote_reduced_wgsl());
        let promote_reduced = Deferred::compute(device, "stamp promote reduced", &promote_reduced_pl_layout, &promote_reduced_shader, "main");
        let copy_shader = Deferred::wgsl(device, "stamp copy slots", include_str!("copy_slots.wgsl"));
        let copy_slots = Deferred::compute(device, "stamp copy slots", &copy_slots_pl_layout, &copy_shader, "main");
        let wet_seed = [false, true].map(|is_f32| {
            let shader = Deferred::wgsl(device, "stamp wet seed", wet_seed_wgsl(is_f32));
            Deferred::compute(device, "stamp wet seed", &wet_seed_pl_layout, &shader, "main")
        });
        let wet_pickup_shaders = [false, true].map(|is_f32| {
            Deferred::wgsl(device, "stamp wet pickup", wet_pickup_wgsl(space, is_f32))
        });
        let wet_pickup = [0, 1].map(|i| {
            Deferred::compute(device, "stamp wet pickup", &wet_pickup_pl_layout, &wet_pickup_shaders[i], "pickup_main")
        });
        let wet_blur_h = Deferred::compute(device, "stamp wet blur h", &wet_pickup_pl_layout, &wet_pickup_shaders[0], "blur_h");
        let wet_blur_v = Deferred::compute(device, "stamp wet blur v", &wet_pickup_pl_layout, &wet_pickup_shaders[0], "blur_v");
        let wet_deposit = [false, true].map(|is_f32| {
            let shader = Deferred::wgsl(device, "stamp wet deposit", wet_deposit_wgsl(space, is_f32));
            Deferred::compute(device, "stamp wet deposit", &wet_deposit_pl_layout, &shader, "main")
        });

        Self {
            accum_data_layout,
            accum_tex_layout,
            resolve_layout,
            resolve_half_layout,
            resolve_mask_layout,
            preview_data_layout,
            preview_tex_layout,
            promote_layout,
            promote_reduced_layout,
            copy_slots_layout,
            wet_seed_layout,
            wet_pickup_layout,
            wet_deposit_data_layout,
            accum,
            accum_color_fast,
            resolve,
            resolve_half,
            resolve_fast,
            resolve_fast_half,
            resolve_mask,
            resolve_mask_f32,
            resolve_mask_reduced_single,
            resolve_mask_reduced_anchor4,
            preview,
            promote,
            promote_reduced,
            copy_slots,
            wet_seed,
            wet_pickup,
            wet_blur_h,
            wet_blur_v,
            wet_deposit,
        }
    }

    pub fn accum_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        &self.accum[mode.index()]
    }

    pub fn resolve_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        &self.resolve[mode.index()]
    }

    pub fn resolve_half_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        &self.resolve_half[mode.index()]
    }

    pub fn resolve_fast_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        &self.resolve_fast[mode.index()]
    }

    pub fn resolve_fast_half_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        &self.resolve_fast_half[mode.index()]
    }

    pub fn resolve_mask_pipeline(&self, mode: StorageMode) -> &Deferred<wgpu::ComputePipeline> {
        match mode {
            StorageMode::ColorF32 => &self.resolve_mask_f32,
            StorageMode::ReducedSingle => &self.resolve_mask_reduced_single,
            StorageMode::ReducedAnchor4 => &self.resolve_mask_reduced_anchor4,
            _ => &self.resolve_mask,
        }
    }

    pub fn mode_pipelines(
        &self,
        mode: StorageMode,
        include_half: bool,
        include_mask: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let fast = matches!(mode, StorageMode::Scalar | StorageMode::ColorSdr);
        [
            Some(self.accum_pipeline(mode)),
            Some(self.resolve_pipeline(mode)),
            (mode == StorageMode::ColorSdr).then_some(&self.accum_color_fast),
            fast.then(|| self.resolve_fast_pipeline(mode)),
            include_half.then(|| self.resolve_half_pipeline(mode)),
            (include_half && fast).then(|| self.resolve_fast_half_pipeline(mode)),
            include_mask.then(|| self.resolve_mask_pipeline(mode)),
        ]
        .into_iter()
        .flatten()
    }

    pub fn wet_pipelines(
        &self,
        is_float: bool,
        include_blur: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let idx = usize::from(is_float);
        [
            Some(&self.wet_seed[idx]),
            Some(&self.wet_pickup[idx]),
            Some(&self.wet_deposit[idx]),
            include_blur.then_some(&self.wet_blur_h),
            include_blur.then_some(&self.wet_blur_v),
        ]
        .into_iter()
        .flatten()
    }

    pub fn preview_ready(&self, mode: StorageMode, include_half: bool, include_mask: bool) -> bool {
        self.copy_slots.ready()
            && self
                .mode_pipelines(mode, include_half, include_mask)
                .all(Deferred::ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_stamp_wgsl_variants_validate() {
        let modes = [
            StorageMode::Scalar,
            StorageMode::ColorSdr,
            StorageMode::ColorHdr16,
            StorageMode::ColorF32,
            StorageMode::ReducedSingle,
            StorageMode::ReducedAnchor4,
        ];
        for filterable in [false, true] {
            let sampling = crate::pipeline_device::float_sampling_wgsl(filterable);
            for mode in modes {
                for src in [
                    accum_wgsl(layer_core::color::RgbSpace::Srgb, mode),
                    resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, ResolveOut::Rgba32Float),
                    resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, ResolveOut::Rgba16Float),
                ] {
                    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{mode:?} filterable={filterable}: {e}"));
                    naga::valid::Validator::new(
                        naga::valid::ValidationFlags::all(),
                        naga::valid::Capabilities::all(),
                    )
                    .validate(&module)
                    .unwrap_or_else(|e| panic!("{mode:?} filterable={filterable}: {e}"));
                }
            }
            for src in [
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::Scalar, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ColorF32, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ReducedSingle, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ReducedAnchor4, ResolveOut::Mask),
                preview_wgsl(),
                promote_wgsl(),
                promote_reduced_wgsl(),
                include_str!("copy_slots.wgsl").to_owned(),
                wet_seed_wgsl(false),
                wet_seed_wgsl(true),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, false),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, true),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, false),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, true),
            ] {
                let module = naga::front::wgsl::parse_str(&src).unwrap();
                naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&module)
                .unwrap();
            }
        }
    }
}
