use super::binning::{
    AccumUniform, ContactPromoteParams, CopyParams, FinishSecondParams, PaperToothUniform,
    PromoteParams, PromoteReducedParams, ResolveParams, SwatchReduceParams, WetDepositUniform,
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
const GATHERED_TAPS: bool = false;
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
const GATHERED_TAPS: bool = false;
@group(0) @binding(0) var<storage, read> work_buf: array<vec4<f32>>;
fn load_work_state(idx: u32) -> vec4<f32> {
    return work_buf[idx];
}
"#;

const WET_WORK_GATHERED_READ_IO: &str = r#"
const GATHERED_TAPS: bool = true;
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
const CONTACT_IS_MIXED: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> preview_buf: array<vec2<u32>>;
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    let idx = (slot & PREVIEW_SLOT_MASK) * 1024u + ly * 16u + (lx >> 2u);
    var q: vec2<u32>;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        q = preview_buf[idx];
    } else {
        q = stroke_buf[idx];
    }
    return select(q.x, q.y, (lx & 2u) != 0u);
}
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return read_field(slot, lx, ly);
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
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return params.constant_color.rgb;
}
"#;

const RESOLVE_COLOR_SDR_IO: &str = r#"
const IS_SCALAR: bool = false;
const CONTACT_IS_MIXED: bool = false;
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
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
"#;

const RESOLVE_COLOR_HDR16_IO: &str = r#"
const IS_SCALAR: bool = false;
const CONTACT_IS_MIXED: bool = false;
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
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
"#;

const RESOLVE_COLOR_F32_IO: &str = r#"
const IS_SCALAR: bool = false;
const CONTACT_IS_MIXED: bool = false;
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
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return working_unassociate(raw);
}
"#;

const RESOLVE_CONTACT_F32_IO: &str = r#"
const IS_SCALAR: bool = true;
const CONTACT_IS_MIXED: bool = false;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<f32>;
@group(0) @binding(7) var<storage, read> preview_buf: array<f32>;
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    return 0u;
}
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    let idx = (slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx;
    if (slot & PREVIEW_SLOT_BIT) != 0u {
        return preview_buf[idx];
    }
    return stroke_buf[idx];
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, read_stroke_alpha(slot, lx, ly));
}
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return preview_buf[idx];
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return params.constant_color.rgb;
}
"#;

const RESOLVE_CONTACT_MIXED_IO: &str = r#"
const IS_SCALAR: bool = false;
const CONTACT_IS_MIXED: bool = true;
const PREVIEW_SLOT_BIT: u32 = 0x40000000u;
const PREVIEW_SLOT_MASK: u32 = 0x3fffffffu;
@group(0) @binding(3) var<storage, read> stroke_buf: array<f32>;
@group(0) @binding(7) var<storage, read> preview_buf: array<f32>;
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    return 0u;
}
fn read_stroke_alpha(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_stroke_alpha_2x2(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_stroke_texel(slot: u32, lx: u32, ly: u32) -> vec4<f32> {
    let base = ((slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx) * 5u;
    return vec4<f32>(
        stroke_buf[base],
        stroke_buf[base + 1u],
        stroke_buf[base + 2u],
        stroke_buf[base + 3u],
    );
}
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    let base = ((slot & PREVIEW_SLOT_MASK) * 4096u + ly * 64u + lx) * 5u;
    return stroke_buf[base + 4u];
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    let base = idx * 5u;
    return vec4<f32>(
        preview_buf[base],
        preview_buf[base + 1u],
        preview_buf[base + 2u],
        preview_buf[base + 3u],
    );
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return preview_buf[idx * 5u + 4u];
}
fn resolve_pigment(raw: vec4<f32>) -> vec3<f32> {
    return params.constant_color.rgb;
}
"#;

macro_rules! resolve_grid {
    () => {
        r#"
fn box_slot_empty(start: vec2<u32>, box_size: vec2<u32>) -> bool {
    let end = start + box_size - vec2<u32>(1u);
    let tx = (start.x >> 6u) + 1u;
    let ty = (start.y >> 6u) + 1u;
    if (start.x >> 6u) != (end.x >> 6u) || (start.y >> 6u) != (end.y >> 6u) {
        return false;
    }
    if slot_at(tx, ty) >= 0 {
        return false;
    }
    if RESOLVE_ROUTE == ROUTE_CONTACT {
        return params.preview_slots.x < 0;
    }
    let preview_shift = (params.out_origin_reduce.z >> 4u) & 0xfu;
    if preview_shift > 0u && preview_slot_at(start, preview_shift) >= 0 {
        return false;
    }
    if RESOLVE_SECOND {
        if bitcast<u32>(params.second_params.y) == JOIN_NORMAL && second_slot_at(tx, ty) >= 0 {
            return false;
        }
    }
    return true;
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
"#
    };
}

const RESOLVE_FULL_SAMPLE: &str = concat!(
    resolve_grid!(),
    r#"fn read_stroke_sample(local_p: vec2<i32>, world: vec2<f32>, mode_flags: u32) -> vec4<f32> {
    let shifted = local_p + vec2<i32>(64, 64);
    return read_grid_texel(shifted.x, shifted.y);
}
"#
);

const FIELD_READ_PAIRS: &str = r#"
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    let q = preview_buf[slot * 1024u + ly * 16u + (lx >> 2u)];
    return select(q.x, q.y, (lx & 2u) != 0u);
}
"#;

const FIELD_READ_WIDE: &str = r#"
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    let q = preview_buf[slot * 512u + ly * 8u + (lx >> 3u)];
    let k = (lx >> 1u) & 3u;
    return select(select(q.x, q.y, k == 1u), select(q.z, q.w, k == 3u), k >= 2u);
}
"#;

pub(crate) const SECOND_MODES: [StorageMode; 4] =
    [StorageMode::Scalar, StorageMode::ColorSdr, StorageMode::ColorHdr16, StorageMode::ColorF32];

const RESOLVE_REDUCED_COMMON: &str = r#"
const IS_SCALAR: bool = false;
const CONTACT_IS_MIXED: bool = false;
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
fn read_contact_mixed_cov(slot: u32, lx: u32, ly: u32) -> f32 {
    return 0.0;
}
fn read_contact_tip(idx: u32) -> f32 {
    return 0.0;
}
fn read_contact_mixed_tip(idx: u32) -> vec4<f32> {
    return vec4<f32>(0.0);
}
fn read_contact_mixed_tip_cov(idx: u32) -> f32 {
    return 0.0;
}
fn read_field_word(slot: u32, lx: u32, ly: u32) -> u32 {
    return 0u;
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
    let r = resolve_grain(world, mode_flags);
    let a = eval_cubic_anchors(anchors, r);
    return vec4<f32>(0.0, 0.0, 0.0, a);
}
"#;

const DIRECT_PACK_WGSL: &str = r#"
fn quantize_rgba8_c15(v: vec4<f32>) -> vec4<u32> {
    return vec4<u32>(floor(clamp(v, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0 + 0.5));
}
fn pack_direct_rgb(q: vec3<u32>) -> f32 { return f32(q.x | (q.y << 8u) | (q.z << 16u)); }
fn unpack_direct_rgba(rgb_f: f32, a_f: f32) -> vec4<f32> {
    let c = u32(rgb_f);
    return vec4<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u), f32(u32(a_f) & 255u)) / 255.0;
}
fn direct_dither(a: u32, b: u32, c: u32) -> f32 {
    var h = a * 747796405u + b * 2891336453u + c * 277803737u;
    h = ((h ^ (h >> 16u)) * 2246822519u);
    h = ((h ^ (h >> 13u)) * 3266489917u);
    return (f32((h ^ (h >> 16u)) >> 8u) * (1.0 / 16777216.0) - 0.5) * (1.0 / 255.0);
}
"#;

const ACCUM_RECORDS_WGSL: &str = r#"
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
    contact_params: vec4<f32>,
    tip_second_color: vec4<f32>,
}

const FLAG_HAS_GRAIN: u32 = 1u;
const FLAG_INVERT_GRAIN: u32 = 2u;
const FLAG_HAS_EXTRA: u32 = 4u;
const FLAG_NO_AA: u32 = 8u;
const FLAG_MOVING_GRAIN: u32 = 16u;
const FLAG_TILT_FADE: u32 = 32u;
const FLAG_ORDERED_TIP: u32 = 64u;
const FLAG_CLASSIC_LOD: u32 = 128u;
const FLAG_SHARP_GRAIN: u32 = 256u;
const FLAG_DIRECT_FEEDBACK: u32 = 512u;
const FLAG_DIRECT_SEPARATE: u32 = 1024u;
const FLAG_ALPHA_LOCKED: u32 = 2048u;
const FLAG_FRACTIONAL_CEILING: u32 = 4096u;
const FLAG_PERCEPTUAL: u32 = 8192u;
const FLAG_SECOND_TAIL: u32 = 16384u;
"#;

const PAPER_TOOTH_OFF_WGSL: &str = r#"
fn sample_paper_tooth(pos: vec2<f32>, p: f32) -> f32 { return 0.0; }
fn contact_offset(g: f32, contrast: f32, q: f32) -> f32 { return contrast * (g - 0.5); }
fn contact_black_gap(g: f32) -> bool { return false; }
"#;

const PAPER_TOOTH_ON_WGSL: &str = r#"
struct PaperToothUniform { u_row: vec4<f32>, v_row: vec3<f32>, flags: u32 }
@group(1) @binding(5) var paper_tooth_tex: texture_2d<f32>;
@group(1) @binding(6) var paper_tooth_sampler: sampler;
@group(1) @binding(7) var<uniform> paper_tooth_frame: PaperToothUniform;
fn sample_paper_tooth(pos: vec2<f32>, p: f32) -> f32 {
    let uv = vec2<f32>(dot(pos, paper_tooth_frame.u_row.xy) + paper_tooth_frame.u_row.z, dot(pos, paper_tooth_frame.v_row.xy) + paper_tooth_frame.v_row.z);
    return p * (textureSampleLevel(paper_tooth_tex, paper_tooth_sampler, uv, paper_tooth_frame.u_row.w).r - 0.5);
}
fn contact_offset(g: f32, contrast: f32, q: f32) -> f32 { return clamp(contrast * (g - 0.5) + q, -0.5, 0.5); }
fn contact_black_gap(g: f32) -> bool { return (paper_tooth_frame.flags & 1u) != 0u && g <= 0.0; }
"#;

fn paper_tooth_wgsl(paper: bool) -> &'static str {
    if paper { PAPER_TOOTH_ON_WGSL } else { PAPER_TOOTH_OFF_WGSL }
}

const ACCUM_JOINS: &str = r#"
override ACCUM_COPIES: bool = false;
fn joins_contact(dab: CompactDab) -> bool {
    return ACCUM_COPIES && (dab.ay_packed.x & 1u) != 0u;
}
"#;
const ACCUM_GRAIN_OVERRIDES: &str = r#"
override ACCUM_ORDERED: bool = false;
override ACCUM_SHARP: bool = false;
@group(1) @binding(1) var grain_tex: texture_2d<f32>;
@group(1) @binding(3) var grain_sampler: sampler;
fn grain_sharp(flags: u32) -> bool { return ACCUM_SHARP; }
"#;

const ACCUM_GRAIN_SAMPLE: &str = r#"
fn sample_grain_at(uv: vec2<f32>, lod: f32, flags: u32) -> f32 {
    let sharp = grain_sharp(flags);
    let raw = sample_grain_raw(uv, lod, sharp, frame.grain_sharp.xy, frame.grain_sharp.z);
    return adjust_grain(raw, frame.grain_params.z, frame.grain_params.w, (flags & FLAG_INVERT_GRAIN) != 0u);
}
fn sample_grain_canvas(world: vec2<f32>, flags: u32) -> f32 {
    return sample_grain_at(canvas_grain_uv(world, frame.grain_tile, frame.grain_axes), frame.grain_params.y, flags);
}
fn sample_grain_dab_texel(dp: vec2<f32>, xform: vec4<f32>, extra_off: vec2<f32>, lod: f32, flags: u32) -> vec4<f32> {
    let off = vec2<f32>(
        dot(frame.grain_axes.xz, frame.grain_tile.zw),
        dot(frame.grain_axes.yw, frame.grain_tile.zw),
    ) / frame.grain_tile.xy;
    return sample_grain_texel(
        dab_grain_uv(dp, xform, off, extra_off),
        lod,
        grain_sharp(flags),
        frame.grain_sharp.xy,
        frame.grain_sharp.z,
    );
}
fn sample_grain_dab(dp: vec2<f32>, xform: vec4<f32>, extra_off: vec2<f32>, lod: f32, flags: u32) -> f32 {
    let raw = sample_grain_dab_texel(dp, xform, extra_off, lod, flags).r;
    return adjust_grain(raw, frame.grain_params.z, frame.grain_params.w, (flags & FLAG_INVERT_GRAIN) != 0u);
}
"#;

fn resolve_wgsl(space: layer_core::color::RgbSpace, sampling: &str, mode: StorageMode, out_kind: ResolveOut) -> String {
    let sample = match mode {
        StorageMode::ReducedSingle => RESOLVE_REDUCED_SINGLE_IO,
        StorageMode::ReducedAnchor4 => RESOLVE_REDUCED_ANCHOR4_IO,
        _ => RESOLVE_FULL_SAMPLE,
    };
    let [io, field] = resolve_io(mode);
    compose_resolve(space, sampling, out_kind, &[io, field, sample])
}

fn resolve_io(mode: StorageMode) -> [&'static str; 2] {
    match mode {
        StorageMode::Scalar => [RESOLVE_SCALAR_IO, ""],
        StorageMode::ColorSdr => [RESOLVE_COLOR_SDR_IO, FIELD_READ_PAIRS],
        StorageMode::ColorHdr16 => [RESOLVE_COLOR_HDR16_IO, FIELD_READ_PAIRS],
        StorageMode::ColorF32 => [RESOLVE_COLOR_F32_IO, FIELD_READ_WIDE],
        StorageMode::ReducedSingle | StorageMode::ReducedAnchor4 => [RESOLVE_REDUCED_COMMON, ""],
        StorageMode::ContactF32 => [RESOLVE_CONTACT_F32_IO, ""],
        StorageMode::ContactMixed => [RESOLVE_CONTACT_MIXED_IO, ""],
    }
}

fn finish_second_wgsl() -> String {
    compose_wgsl(&[
        include_str!("../paper_sample.wgsl"),
        PAPER_TOOTH_OFF_WGSL,
        include_str!("grain.wgsl"),
        include_str!("finish_second.wgsl"),
    ])
    .into_owned()
}

fn compose_resolve(space: layer_core::color::RgbSpace, sampling: &str, out_kind: ResolveOut, storage: &[&str]) -> String {
    let out = match out_kind {
        ResolveOut::Rgba32Float => RESOLVE_OUT_RGBA32F,
        ResolveOut::Rgba16Float => RESOLVE_OUT_RGBA16F,
        ResolveOut::Mask => RESOLVE_OUT_R32F,
    };
    let working = working_color::source(space);
    let mut parts = vec![
        working.as_str(),
        sampling,
        include_str!("../native_tiles/validity.wgsl"),
        include_str!("../native_tiles/decode.wgsl"),
        include_str!("../native_tiles/coverage.wgsl"),
        include_str!("../native_tiles/quantize_sdr.wgsl"),
        include_str!("../blend_codes.wgsl"),
        include_str!("../blend_modes.wgsl"),
        include_str!("../selection_clip.wgsl"),
        include_str!("../paper_sample.wgsl"),
        PAPER_TOOTH_OFF_WGSL,
        include_str!("grain.wgsl"),
        include_str!("second_tip.wgsl"),
        DIRECT_PACK_WGSL,
        out,
    ];
    parts.extend_from_slice(storage);
    parts.push(include_str!("resolve.wgsl"));
    compose_wgsl(&parts).into_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResolveRoute {
    Plain,
    PlainEdged,
    Wet,
    WetEdged,
    OrderedPacked,
    OrderedDirect,
    OrderedSeparate,
    Fast,
    Contact,
}

pub(crate) fn least_share_shift(route: ResolveRoute) -> u32 {
    if route == ResolveRoute::Fast { 3 } else { 2 }
}

pub(crate) const ACCUM_ORDERED: usize = 1;
pub(crate) const ACCUM_SHARP: usize = 2;
pub(crate) const ACCUM_DIRECT: usize = 4;
pub(crate) const ACCUM_COPIES: usize = 8;
pub(crate) const ACCUM_VARIANTS: usize = 16;
pub(crate) const RESOLVE_PLAIN: u32 = 1 << ACCUM_VARIANTS;
pub(crate) const RESOLVE_DIRECT: u32 = RESOLVE_PLAIN << 1;
pub(crate) const RESOLVE_ORDERED: u32 = RESOLVE_DIRECT << 1;
pub(crate) const RESOLVE_FAST_BIT: u32 = RESOLVE_ORDERED << 1;
pub(crate) const RESOLVE_PACKED: u32 = RESOLVE_FAST_BIT << 1;
pub(crate) const RESOLVE_WET: u32 = RESOLVE_PACKED << 1;
pub(crate) const RESOLVE_PLAIN_EDGED: u32 = RESOLVE_WET << 1;
pub(crate) const RESOLVE_WET_EDGED: u32 = RESOLVE_PLAIN_EDGED << 1;
pub(crate) const WET_MODES: [StorageMode; 2] = [StorageMode::ColorHdr16, StorageMode::ColorF32];
const RESOLVE_WET_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 4.0)];
const RESOLVE_WET_EDGED_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 4.0), ("RESOLVE_WET_EDGE", 1.0)];
const RESOLVE_WET_SECOND_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 4.0), ("RESOLVE_SECOND", 1.0)];
const RESOLVE_WET_EDGED_SECOND_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 4.0), ("RESOLVE_WET_EDGE", 1.0), ("RESOLVE_SECOND", 1.0)];
const RESOLVE_PLAIN_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 5.0)];
const RESOLVE_PLAIN_EDGED_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 5.0), ("RESOLVE_WET_EDGE", 1.0)];
const RESOLVE_EDGED_ONLY: &[(&str, f64)] = &[("RESOLVE_WET_EDGE", 1.0)];
const RESOLVE_PLAIN_SECOND_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 5.0), ("RESOLVE_SECOND", 1.0)];
const RESOLVE_PLAIN_EDGED_SECOND_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 5.0), ("RESOLVE_WET_EDGE", 1.0), ("RESOLVE_SECOND", 1.0)];
const RESOLVE_ORDERED_SECOND_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 2.0), ("RESOLVE_SECOND", 1.0)];
const RESOLVE_CONTACT_ONLY: &[(&str, f64)] = &[("RESOLVE_ROUTE", 6.0)];
const CONTACT_ACCUM_CONSTANTS: [&[(&str, f64)]; 4] = [
    &[("CONTACT_COPIES", 0.0), ("CONTACT_HARD", 0.0)],
    &[("CONTACT_COPIES", 1.0), ("CONTACT_HARD", 0.0)],
    &[("CONTACT_COPIES", 0.0), ("CONTACT_HARD", 1.0)],
    &[("CONTACT_COPIES", 1.0), ("CONTACT_HARD", 1.0)],
];
const EDGE_DEPTH_ONLY: &[(&str, f64)] = &[("ACCUM_EDGE_DEPTH", 1.0)];
const FAST_MODES: [StorageMode; 2] = [StorageMode::Scalar, StorageMode::ColorSdr];

fn accum_mode_used(mode: StorageMode) -> usize {
    match mode {
        StorageMode::Scalar => ACCUM_ORDERED | ACCUM_SHARP | ACCUM_COPIES,
        StorageMode::ReducedSingle | StorageMode::ReducedAnchor4 => ACCUM_COPIES,
        _ => ACCUM_VARIANTS - 1,
    }
}

fn accum_constants(used: usize, variant: usize, fast: bool) -> Vec<(&'static str, f64)> {
    let mut constants = Vec::new();
    for (bit, name) in [
        (ACCUM_ORDERED, "ACCUM_ORDERED"),
        (ACCUM_SHARP, "ACCUM_SHARP"),
        (ACCUM_DIRECT, "ACCUM_DIRECT"),
        (ACCUM_COPIES, "ACCUM_COPIES"),
    ] {
        if used & bit != 0 && variant & bit != 0 {
            constants.push((name, 1.0));
        }
    }
    if fast {
        constants.push(("ACCUM_FAST", 1.0));
    }
    constants
}

fn accum_variants(
    device: &PipelineDevice, label: String, layout: &wgpu::PipelineLayout,
    shader: &Deferred<wgpu::ShaderModule>, used: usize, fast: bool,
) -> [Deferred<wgpu::ComputePipeline>; ACCUM_VARIANTS] {
    let built: Vec<_> = (0..=used).map(|v| {
        let constants = accum_constants(used, v, fast);
        Deferred::specialized(device, format!("{label} {v}"), layout, shader, "main", constants)
    }).collect();
    std::array::from_fn(|v| built[v & used].clone())
}

const TIP_WGSL: &str = concat!(include_str!("../round_fade.wgsl"), include_str!("tip.wgsl"));

fn accum_wgsl(space: layer_core::color::RgbSpace, mode: StorageMode, paper: bool) -> String {
    let sel_g2 = include_str!("../selection_clip.wgsl").replace("@group(1)", "@group(2)");
    let common = [ACCUM_RECORDS_WGSL, include_str!("accum_common.wgsl"), TIP_WGSL, ACCUM_JOINS];
    let pt = paper_tooth_wgsl(paper);
    match mode {
        StorageMode::Scalar => compose_wgsl(&[
            &sel_g2, common[0], common[1], common[3], ACCUM_GRAIN_OVERRIDES, common[2], include_str!("../paper_sample.wgsl"),
            pt, include_str!("grain.wgsl"), ACCUM_GRAIN_SAMPLE, include_str!("accum_scalar.wgsl"),
        ]).into_owned(),
        StorageMode::ReducedSingle => {
            compose_wgsl(&[common[0], common[1], common[3], common[2], include_str!("accum_reduced_single.wgsl")]).into_owned()
        }
        StorageMode::ReducedAnchor4 => {
            compose_wgsl(&[common[0], common[1], common[3], common[2], include_str!("accum_reduced_anchor4.wgsl")]).into_owned()
        }
        StorageMode::ColorSdr | StorageMode::ColorHdr16 | StorageMode::ColorF32 => {
            let io = match mode {
                StorageMode::ColorSdr => ACCUM_COLOR_SDR_IO,
                StorageMode::ColorHdr16 => ACCUM_COLOR_HDR16_IO,
                _ => ACCUM_COLOR_F32_IO,
            };
            compose_wgsl(&[
                &working_color::source(space), include_str!("../blend_codes.wgsl"),
                include_str!("../blend_modes.wgsl"), &sel_g2, io, common[0], common[1], common[3], ACCUM_GRAIN_OVERRIDES,
                common[2], include_str!("../paper_sample.wgsl"), pt, include_str!("grain.wgsl"),
                DIRECT_PACK_WGSL, ACCUM_GRAIN_SAMPLE, include_str!("accum_color.wgsl"),
            ]).into_owned()
        }
        StorageMode::ContactF32 | StorageMode::ContactMixed => unreachable!("contact storage uses contact_accum_wgsl"),
    }
}

pub(crate) fn contact_accum_wgsl(space: layer_core::color::RgbSpace) -> String {
    let working = working_color::source(space);
    compose_wgsl(&[
        working.as_str(),
        include_str!("../brush_types.wgsl"),
        include_str!("../brush_textures.wgsl"),
        include_str!("../selection_clip.wgsl"),
        include_str!("../brush_math.wgsl"),
        include_str!("../paper_sample.wgsl"),
        include_str!("../round_fade.wgsl"),
        include_str!("../analytic_coverage.wgsl"),
        include_str!("../brush_coverage.wgsl"),
        include_str!("../contact_field.wgsl"),
        include_str!("../contact.wgsl"),
        include_str!("../relief_absent.wgsl"),
        include_str!("../brush_footprint.wgsl"),
        include_str!("../brush_alpha.wgsl"),
        include_str!("../preview.wgsl"),
        include_str!("../contact_step.wgsl"),
        include_str!("contact_accum.wgsl"),
    ])
    .replace("override CONTACT_FLAGS: u32 = 4294967295u;", "const CONTACT_FLAGS: u32 = 4294967295u;")
    .replace("override CONTACT_ABSENT: u32 = 0u;", "const CONTACT_ABSENT: u32 = 64u;")
    .replace("override FOOTPRINT_GRAIN: bool = true;", "const FOOTPRINT_GRAIN: bool = true;")
}

pub(crate) fn contact_accum_mixed_wgsl(space: layer_core::color::RgbSpace) -> String {
    let working = working_color::source(space);
    compose_wgsl(&[
        working.as_str(),
        include_str!("../blend_codes.wgsl"),
        include_str!("../brush_types.wgsl"),
        include_str!("../brush_textures.wgsl"),
        include_str!("../selection_clip.wgsl"),
        include_str!("../brush_math.wgsl"),
        include_str!("../paper_sample.wgsl"),
        include_str!("../round_fade.wgsl"),
        include_str!("../analytic_coverage.wgsl"),
        include_str!("../brush_coverage.wgsl"),
        include_str!("../contact_field.wgsl"),
        include_str!("../contact.wgsl"),
        include_str!("../relief_absent.wgsl"),
        include_str!("../brush_footprint.wgsl"),
        include_str!("../brush_alpha.wgsl"),
        include_str!("../preview.wgsl"),
        include_str!("../contact_step.wgsl"),
        include_str!("contact_accum_mixed.wgsl"),
    ])
    .replace("override CONTACT_FLAGS: u32 = 4294967295u;", "const CONTACT_FLAGS: u32 = 4294967295u;")
    .replace("override CONTACT_ABSENT: u32 = 0u;", "const CONTACT_ABSENT: u32 = 64u;")
    .replace("override FOOTPRINT_GRAIN: bool = true;", "const FOOTPRINT_GRAIN: bool = true;")
}

pub(crate) fn contact_promote_wgsl(space: layer_core::color::RgbSpace) -> String {
    let working = working_color::source(space);
    compose_wgsl(&[working.as_str(), include_str!("contact_promote.wgsl")]).into_owned()
}

fn promote_wgsl() -> String {
    compose_wgsl(&[include_str!("promote.wgsl"), include_str!("promote_store.wgsl")]).into_owned()
}

fn promote_reduced_wgsl() -> String {
    compose_wgsl(&[
        include_str!("../paper_sample.wgsl"),
        PAPER_TOOTH_OFF_WGSL,
        include_str!("grain.wgsl"),
        include_str!("promote_reduced.wgsl"),
        include_str!("promote_store.wgsl"),
    ])
    .into_owned()
}

const PREVIEW_PLAIN: &str = r#"
fn preview_second(alpha: f32, pixel: vec2<u32>) -> f32 {
    return alpha;
}
"#;

const PREVIEW_SECOND: &str = r#"
@group(0) @binding(4) var<storage, read> second_strip: array<u32>;
fn preview_second(alpha: f32, pixel: vec2<u32>) -> f32 {
    let word = second_strip[pixel.y * (params.params_u.x / 4u) + (pixel.x >> 2u)];
    let s = f32((word >> ((pixel.x & 3u) * 8u)) & 255u) / 255.0;
    return second_coverage(alpha, s, u32(params.grain_tone.z), params.grain_tone.w);
}
"#;

fn preview_wgsl(second: bool, paper: bool) -> String {
    let hook: &[&str] = if second { &[include_str!("second_tip.wgsl"), PREVIEW_SECOND] } else { &[PREVIEW_PLAIN] };
    let mut parts = vec![
        TIP_WGSL, include_str!("../paper_sample.wgsl"), paper_tooth_wgsl(paper), include_str!("grain.wgsl"),
    ];
    parts.extend_from_slice(hook);
    parts.push(include_str!("stamp_preview.wgsl"));
    compose_wgsl(&parts).into_owned()
}

fn wet_seed_wgsl(space: layer_core::color::RgbSpace, is_f32: bool) -> String {
    compose_wgsl(&[
        &working_color::source(space),
        DIRECT_PACK_WGSL,
        if is_f32 { ACCUM_COLOR_F32_IO } else { ACCUM_COLOR_HDR16_IO },
        include_str!("wet_seed.wgsl"),
    ])
    .into_owned()
}

const WET_COMMON_WGSL: &str = r#"
const STAMP_MIX_OKLAB: u32 = 1u;
const STAMP_MIX_CLASSIC: u32 = 2u;

fn stamp_mix_color(a: vec3<f32>, b: vec3<f32>, amount: f32, space: u32) -> vec3<f32> {
    if amount <= 0.0 || all(a == b) { return a; }
    if amount >= 1.0 { return b; }
    if PIGMENT { return paint_mix_working(a, b, amount); }
    if space == STAMP_MIX_OKLAB {
        return working_from_oklab(mix(working_to_oklab(a), working_to_oklab(b), amount));
    }
    if space == STAMP_MIX_CLASSIC {
        return sdr_decode(mix(sdr_encode(a, WORKING_SPACE), sdr_encode(b, WORKING_SPACE), amount), WORKING_SPACE);
    }
    return mix(a, b, amount);
}

fn stamp_carry_color(a: vec3<f32>, b: vec3<f32>, amount: f32, space: u32, linear_shares: f32) -> vec3<f32> {
    if PIGMENT { return paint_mix_by_share(a, b, amount, linear_shares); }
    return stamp_mix_color(a, b, amount, space);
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

fn reload_ratio(fresh: f32, alpha: f32) -> vec2<f32> {
    let reloaded = clamp(alpha + fresh * (1.0 - alpha), 0.0, 1.0);
    return vec2<f32>(reloaded, select(1.0, fresh / reloaded, reloaded > 1e-6));
}
"#;

const WET_DEPOSIT_MATH_WGSL: &str = r#"
const WET_EMPTY_ALPHA: f32 = 1.5 / 65535.0;
const WET_KEEP: u32 = 1u;
const WET_SMEAR: u32 = 2u;
const WET_MIX_AS_ONE: u32 = 3u;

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
"#;

const WET_WALK_COMMON_WGSL: &str = r#"
struct WetWalkDab {
    center_radii: vec4<f32>,
    rot_fresh_kept: vec4<f32>,
    fg_hold: vec4<f32>,
    tip_fade: vec4<f32>,
    flow: f32,
    step: u32,
    sub_r: u32,
    fold: u32,
}

struct WetWalkUniform {
    grid_origin_dims: vec4<i32>,
    site_box: vec4<u32>,
    extent_step_count: vec4<u32>,
    flags: vec4<u32>,
    dabs: array<WetWalkDab, 32>,
}

fn balanced_site(cx: u32, cy: u32, stride: u32) -> vec2<u32> {
    var x = cx;
    var y = cy;
    var s = stride;
    while s > 1u {
        let a = (y ^ (x >> 1u) ^ (y >> 1u) ^ (y >> 3u) ^ (x >> 7u) ^ (y >> 7u) ^ (x >> 15u)) & 1u;
        let b = (x ^ y ^ (x >> 1u) ^ (x >> 3u) ^ (y >> 3u) ^ (x >> 7u) ^ (y >> 15u)) & 1u;
        x = (x << 1u) | a;
        y = (y << 1u) | b;
        s >>= 1u;
    }
    return vec2<u32>(x, y);
}
"#;

fn two_color_wgsl(two_color: bool) -> &'static str {
    if two_color { "const TWO_COLOR: bool = true;\n" } else { "const TWO_COLOR: bool = false;\n" }
}

fn pigment_wgsl(pigment: bool) -> &'static str {
    if pigment { "const PIGMENT: bool = true;\n" } else { "const PIGMENT: bool = false;\n" }
}

fn wet_pickup_wgsl(space: layer_core::color::RgbSpace, two_color: bool, pigment: bool, read_io: &'static str) -> String {
    compose_wgsl(&[
        two_color_wgsl(two_color),
        pigment_wgsl(pigment),
        &working_color::source(space),
        include_str!("../paint_mix.wgsl"),
        WET_COMMON_WGSL,
        read_io,
        include_str!("../selection_clip.wgsl"),
        TIP_WGSL,
        include_str!("wet_pickup.wgsl"),
    ])
    .into_owned()
}

fn wet_pickup_gather_wgsl(is_f32: bool) -> String {
    compose_wgsl(&[
        if is_f32 { WET_WORK_F32_READ_IO } else { WET_WORK_HDR16_READ_IO },
        include_str!("wet_pickup_gather.wgsl"),
    ])
    .into_owned()
}

fn wet_walk_weigh_wgsl() -> String {
    compose_wgsl(&[
        WET_WALK_COMMON_WGSL,
        include_str!("../selection_clip.wgsl"),
        TIP_WGSL,
        include_str!("wet_walk_weigh.wgsl"),
    ])
    .into_owned()
}

fn wet_walk_wgsl(space: layer_core::color::RgbSpace, pigment: bool, read_io: &'static str) -> String {
    compose_wgsl(&[
        pigment_wgsl(pigment),
        &working_color::source(space),
        include_str!("../paint_mix.wgsl"),
        WET_COMMON_WGSL,
        WET_DEPOSIT_MATH_WGSL,
        WET_WALK_COMMON_WGSL,
        read_io,
        include_str!("wet_walk.wgsl"),
    ])
    .into_owned()
}

fn wet_walk_gather_wgsl(is_f32: bool) -> String {
    compose_wgsl(&[
        WET_WALK_COMMON_WGSL,
        if is_f32 { WET_WORK_F32_READ_IO } else { WET_WORK_HDR16_READ_IO },
        include_str!("wet_walk_gather.wgsl"),
    ])
    .into_owned()
}

const WET_DEPOSIT_GRAIN_GENERIC: &str = r#"
@group(0) @binding(5) var second_tex: texture_2d_array<f32>;
@group(1) @binding(1) var grain_tex: texture_2d<f32>;
@group(1) @binding(3) var grain_sampler: sampler;

fn grain_sharp(flags: u32) -> bool { return (flags & FLAG_SHARP_GRAIN) != 0u; }

fn wet_grain(
    m: f32, world: vec2<f32>, d: vec2<f32>, plot_idx: u32, flags: u32,
    canvas_g: ptr<function, f32>, paper_q: ptr<function, f32>, paper_loaded: ptr<function, bool>,
) -> vec2<f32> {
    if (flags & FLAG_HAS_GRAIN) == 0u { return vec2<f32>(m, 1.0); }
    let grain_mode = frame.blend_params.y;
    let ordered_grain = (grain_mode & 32u) != 0u;
    var g = 1.0;
    if (flags & FLAG_MOVING_GRAIN) != 0u {
        let goff = select(wet_dabs.plots[plot_idx].extra.post.xy, wet_dabs.plots[plot_idx].extra.fade_grain_lod.xy, ordered_grain);
        g = sample_grain_dab(d, wet_dabs.plots[plot_idx].extra.grain_xform, goff, wet_dabs.plots[plot_idx].extra.fade_grain_lod.z, flags);
    } else {
        if *canvas_g < 0.0 {
            *canvas_g = sample_grain_canvas(world, flags);
        }
        g = *canvas_g;
    }
    if !(*paper_loaded) {
        let paper_p = frame.contact_params.w;
        if paper_p > 0.0 {
            *paper_q = sample_paper_tooth(world, paper_p);
        }
        *paper_loaded = true;
    }
    return eval_grain_mode(
        m, g, wet_dabs.plots[plot_idx].extra.params.z,
        wet_dabs.plots[plot_idx].extra.fade_grain_lod.w, wet_dabs.plots[plot_idx].extra.post.z,
        frame.contact_params, *paper_q, grain_mode, ordered_grain,
    );
}

fn wet_step(h: f32, w: f32, cap: f32, top: f32, flags: u32) -> vec2<f32> {
    let rule = frame.extent_rule_flags.z;
    let grain_mode = frame.blend_params.y;
    let contact_grain = (grain_mode & 32u) == 0u && (flags & FLAG_HAS_GRAIN) != 0u && (grain_mode & 31u) == GRAIN_MODE_CONTACT;
    if contact_grain && is_contact_cap_rule(rule) && (top < 1.0 || rule == 4u) {
        return step_fractional_cap(h, w, cap * top);
    }
    return step_wet_cap(rule, h, w, cap);
}

fn wet_mix_second(fresh: vec4<f32>, held_a: f32, loc: vec2<f32>, mix_space: u32, plot_idx: u32) -> vec4<f32> {
    if TWO_COLOR && fresh.a > held_a {
        let sec = select(wet_dabs.second.rgb, wet_dabs.plots[plot_idx].extra.color.rgb, wet_dabs.second_lod.y != 0.0);
        let weight = textureSampleLevel(second_tex, tip_sampler, loc * 0.5 + vec2<f32>(0.5), 0u, wet_dabs.second_lod.x).r;
        return vec4<f32>(stamp_mix_color(fresh.rgb, sec, clamp(wet_dabs.second.a * weight, 0.0, 1.0), mix_space), fresh.a);
    }
    return fresh;
}
"#;

const WET_DEPOSIT_GRAIN_PLAIN: &str = r#"
fn wet_grain(
    m: f32, world: vec2<f32>, d: vec2<f32>, plot_idx: u32, flags: u32,
    canvas_g: ptr<function, f32>, paper_q: ptr<function, f32>, paper_loaded: ptr<function, bool>,
) -> vec2<f32> {
    return vec2<f32>(m, 1.0);
}

fn wet_step(h: f32, w: f32, cap: f32, top: f32, flags: u32) -> vec2<f32> {
    return step_wet_cap(frame.extent_rule_flags.z, h, w, cap);
}

fn wet_mix_second(fresh: vec4<f32>, held_a: f32, loc: vec2<f32>, mix_space: u32, plot_idx: u32) -> vec4<f32> {
    return fresh;
}
"#;

fn wet_deposit_wgsl(space: layer_core::color::RgbSpace, variant: usize, paper: bool) -> String {
    let base = super::wet_base_from_deposit(variant);
    let color = working_color::source(space);
    let mut parts = vec![
        if super::wet_grained_deposit(variant) == base { "const WET_COPIES: bool = false;\n" } else { "const WET_COPIES: bool = true;\n" },
        two_color_wgsl(base & 2 != 0),
        pigment_wgsl(base >= 4),
        color.as_str(),
        include_str!("../paint_mix.wgsl"),
        WET_COMMON_WGSL,
        WET_DEPOSIT_MATH_WGSL,
        if base & 1 == 1 { ACCUM_COLOR_F32_IO } else { ACCUM_COLOR_HDR16_IO },
        TIP_WGSL,
    ];
    if variant >= super::WET_DEPOSIT_PLAIN_PAINT {
        parts.extend([ACCUM_RECORDS_WGSL, include_str!("wet_deposit.wgsl"), WET_DEPOSIT_GRAIN_PLAIN]);
    } else {
        parts.extend([
            include_str!("../paper_sample.wgsl"),
            paper_tooth_wgsl(paper),
            include_str!("grain.wgsl"),
            ACCUM_RECORDS_WGSL,
            include_str!("wet_deposit.wgsl"),
            ACCUM_GRAIN_SAMPLE,
            WET_DEPOSIT_GRAIN_GENERIC,
        ]);
    }
    compose_wgsl(&parts).into_owned()
}

#[derive(Clone)]
pub(crate) struct ResolvePipelines {
    pub plain: [[Deferred<wgpu::ComputePipeline>; StorageMode::STAMP_MODES.len()]; 2],
    pub plain_edged: [[Deferred<wgpu::ComputePipeline>; SECOND_MODES.len()]; 2],
    pub direct: [[Deferred<wgpu::ComputePipeline>; 2]; 2],
    pub ordered: [[Deferred<wgpu::ComputePipeline>; SECOND_MODES.len()]; 2],
    pub wet: [[[Deferred<wgpu::ComputePipeline>; WET_MODES.len()]; 2]; 2],
    pub fast: [[Deferred<wgpu::ComputePipeline>; FAST_MODES.len()]; 2],
    pub contact: [[Deferred<wgpu::ComputePipeline>; 2]; 2],
    pub plain_second: [[[Deferred<wgpu::ComputePipeline>; SECOND_MODES.len()]; 2]; 2],
    pub ordered_second: [[Deferred<wgpu::ComputePipeline>; SECOND_MODES.len()]; 2],
    pub wet_second: [[[Deferred<wgpu::ComputePipeline>; WET_MODES.len()]; 2]; 2],
}

impl ResolvePipelines {
    fn new(
        device: &PipelineDevice, entry: &'static str, tag: &str,
        layouts: [&wgpu::PipelineLayout; 2], shaders: [&[Deferred<wgpu::ShaderModule>; StorageMode::COUNT]; 2],
    ) -> Self {
        let make = |half: usize, mode: StorageMode, label: &str, constants: &'static [(&'static str, f64)]| {
            let suffix = if half == 1 { " half" } else { "" };
            Deferred::compute_with_constants(device, format!("stamp {tag} {label}{suffix} {mode:?}"), layouts[half], &shaders[half][mode.index()], entry, constants)
        };
        let f32_m = StorageMode::ColorF32;
        Self {
            plain: [0, 1].map(|h| StorageMode::STAMP_MODES.map(|m| make(h, m, "plain", RESOLVE_PLAIN_ONLY))),
            plain_edged: [0, 1].map(|h| SECOND_MODES.map(|m| make(h, m, "edged", RESOLVE_PLAIN_EDGED_ONLY))),
            direct: [0, 1].map(|h| [("packed", &[("RESOLVE_ROUTE", 1.0)][..]), ("direct", &[("RESOLVE_ROUTE", 3.0)][..])].map(|(l, c)| make(h, f32_m, l, c))),
            ordered: [0, 1].map(|h| SECOND_MODES.map(|m| make(h, m, "ordered", &[("RESOLVE_ROUTE", 2.0)]))),
            wet: [(RESOLVE_WET_ONLY, "wet"), (RESOLVE_WET_EDGED_ONLY, "wet edged")].map(|(c, l)| [0, 1].map(|h| WET_MODES.map(|m| make(h, m, l, c)))),
            fast: [0, 1].map(|h| FAST_MODES.map(|m| make(h, m, "fast", &[("RESOLVE_FAST", 1.0)]))),
            contact: [StorageMode::ContactF32, StorageMode::ContactMixed]
                .map(|m| [0, 1].map(|h| make(h, m, "contact", RESOLVE_CONTACT_ONLY))),
            plain_second: [(RESOLVE_PLAIN_SECOND_ONLY, "plain second"), (RESOLVE_PLAIN_EDGED_SECOND_ONLY, "plain edged second")].map(|(c, l)| [0, 1].map(|h| SECOND_MODES.map(|m| make(h, m, l, c)))),
            ordered_second: [0, 1].map(|h| SECOND_MODES.map(|m| make(h, m, "ordered second", RESOLVE_ORDERED_SECOND_ONLY))),
            wet_second: [(RESOLVE_WET_SECOND_ONLY, "wet second"), (RESOLVE_WET_EDGED_SECOND_ONLY, "wet edged second")].map(|(c, l)| [0, 1].map(|h| WET_MODES.map(|m| make(h, m, l, c)))),
        }
    }

    pub fn get(&self, mode: StorageMode, half: bool, route: ResolveRoute, second: bool) -> &Deferred<wgpu::ComputePipeline> {
        let h = usize::from(half);
        let pos = |list: &[StorageMode]| list.iter().position(|&m| m == mode).expect("resolve storage");
        if second {
            return match route {
                ResolveRoute::Plain | ResolveRoute::PlainEdged => &self.plain_second[usize::from(route == ResolveRoute::PlainEdged)][h][pos(&SECOND_MODES)],
                ResolveRoute::OrderedSeparate => &self.ordered_second[h][pos(&SECOND_MODES)],
                ResolveRoute::Wet | ResolveRoute::WetEdged => &self.wet_second[usize::from(route == ResolveRoute::WetEdged)][h][pos(&WET_MODES)],
                _ => unreachable!("second brush resolves via plain, ordered, or wet route: {route:?}"),
            };
        }
        match route {
            ResolveRoute::Plain => { debug_assert!(!mode.is_contact()); &self.plain[h][mode.index()] }
            ResolveRoute::PlainEdged => &self.plain_edged[h][pos(&SECOND_MODES)],
            ResolveRoute::Wet | ResolveRoute::WetEdged => &self.wet[usize::from(route == ResolveRoute::WetEdged)][h][pos(&WET_MODES)],
            ResolveRoute::OrderedPacked | ResolveRoute::OrderedDirect => { debug_assert_eq!(mode, StorageMode::ColorF32); &self.direct[h][usize::from(route == ResolveRoute::OrderedDirect)] }
            ResolveRoute::OrderedSeparate => &self.ordered[h][pos(&SECOND_MODES)],
            ResolveRoute::Fast => &self.fast[h][pos(&FAST_MODES)],
            ResolveRoute::Contact => {
                debug_assert!(mode.is_contact());
                &self.contact[usize::from(mode.is_contact_mixed())][h]
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct StampPipelines {
    pub accum_data_layout: crate::bindings::Layout,
    pub contact_accum_data_layout: crate::bindings::Layout,
    pub contact_accum_mixed_data_layout: crate::bindings::Layout,
    pub contact_promote_layout: crate::bindings::Layout,
    pub accum_tex_layout: crate::bindings::Layout,
    pub accum_tex_paper_layout: crate::bindings::Layout,
    pub resolve_layout: crate::bindings::Layout,
    pub resolve_half_layout: crate::bindings::Layout,
    pub resolve_mask_layout: crate::bindings::Layout,
    pub preview_data_layout: crate::bindings::Layout,
    pub preview_second_data_layout: crate::bindings::Layout,
    pub preview_tex_layout: crate::bindings::Layout,
    pub preview_tex_paper_layout: crate::bindings::Layout,
    pub promote_layout: crate::bindings::Layout,
    pub promote_reduced_layout: crate::bindings::Layout,
    pub copy_slots_layout: crate::bindings::Layout,
    pub finish_second_layout: crate::bindings::Layout,
    pub swatch_reduce_layout: crate::bindings::Layout,
    pub wet_seed_layout: crate::bindings::Layout,
    pub wet_pickup_layout: crate::bindings::Layout,
    pub wet_pickup_gather_layout: crate::bindings::Layout,
    pub wet_walk_weigh_layout: crate::bindings::Layout,
    pub wet_walk_layout: crate::bindings::Layout,
    pub wet_deposit_data_layout: crate::bindings::Layout,
    pub accum: [[Deferred<wgpu::ComputePipeline>; ACCUM_VARIANTS]; StorageMode::STAMP_MODES.len()],
    pub contact_accum: [Deferred<wgpu::ComputePipeline>; 4],
    pub contact_accum_mixed: [Deferred<wgpu::ComputePipeline>; 4],
    pub contact_promote: Deferred<wgpu::ComputePipeline>,
    pub accum_paper: [[Deferred<wgpu::ComputePipeline>; ACCUM_VARIANTS]; SECOND_MODES.len()],
    pub accum_color_fast: [Deferred<wgpu::ComputePipeline>; ACCUM_VARIANTS],
    pub accum_edge_depth: Deferred<wgpu::ComputePipeline>,
    pub resolve_sets: [ResolvePipelines; 2],
    pub finish_second: Deferred<wgpu::ComputePipeline>,
    pub swatch_reduce: Deferred<wgpu::ComputePipeline>,
    pub resolve_mask: [Deferred<wgpu::ComputePipeline>; 2],
    pub resolve_mask_f32: [Deferred<wgpu::ComputePipeline>; 2],
    pub resolve_mask_reduced_single: Deferred<wgpu::ComputePipeline>,
    pub resolve_mask_reduced_anchor4: Deferred<wgpu::ComputePipeline>,
    pub preview: Deferred<wgpu::ComputePipeline>,
    pub preview_second: Deferred<wgpu::ComputePipeline>,
    pub preview_paper: Deferred<wgpu::ComputePipeline>,
    pub preview_second_paper: Deferred<wgpu::ComputePipeline>,
    pub promote: Deferred<wgpu::ComputePipeline>,
    pub promote_reduced: Deferred<wgpu::ComputePipeline>,
    pub copy_slots: Deferred<wgpu::ComputePipeline>,
    pub wet_seed: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_pickup: [Deferred<wgpu::ComputePipeline>; 8],
    pub wet_pickup_gather: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_pickup_gathered: [Deferred<wgpu::ComputePipeline>; 4],
    pub wet_walk_weigh: Deferred<wgpu::ComputePipeline>,
    pub wet_walk: [Deferred<wgpu::ComputePipeline>; 6],
    pub wet_walk_gather: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_walk_gathered: [Deferred<wgpu::ComputePipeline>; 3],
    pub wet_blur_h: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_average_h: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_blur_v: [Deferred<wgpu::ComputePipeline>; 2],
    pub wet_deposit: [Deferred<wgpu::ComputePipeline>; super::WET_DEPOSIT_COUNT],
    pub wet_deposit_paper: [Deferred<wgpu::ComputePipeline>; super::WET_DEPOSIT_PLAIN_PAINT],
}

impl StampPipelines {
    fn make_resolve_layout(device: &PipelineDevice, label: &str, out_format: wgpu::TextureFormat) -> crate::bindings::Layout {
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

    pub fn new(
        device: &PipelineDevice,
        style_layout: &wgpu::BindGroupLayout,
        target_layout: &wgpu::BindGroupLayout,
        advanced_texture_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let accum_data_layout = bindings::layout(
            device,
            "stamp accum data",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            ],
        );
        let contact_accum_data_layout = bindings::layout(
            device,
            "contact accum data",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            ],
        );
        let contact_accum_mixed_data_layout = bindings::layout(
            device,
            "contact accum mixed data",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::float_texture(3, wgpu::ShaderStages::COMPUTE, device),
            ],
        );
        let contact_promote_layout = bindings::layout(
            device,
            "contact promote",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<ContactPromoteParams>() as u64),
                ),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::float_texture(4, wgpu::ShaderStages::COMPUTE, device),
            ],
        );
        let paper_entries = [
            bindings::texture(5, wgpu::ShaderStages::COMPUTE, true),
            bindings::sampler(6, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            bindings::buffer(7, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, NonZeroU64::new(std::mem::size_of::<PaperToothUniform>() as u64)),
        ];
        let with_paper = |label, base: &[wgpu::BindGroupLayoutEntry]| {
            let entries: Vec<_> = base.iter().copied().chain(paper_entries).collect();
            bindings::layout(device, label, &entries)
        };
        let accum_tex_entries = [
            bindings::texture_array(0, wgpu::ShaderStages::COMPUTE, true),
            bindings::texture(1, wgpu::ShaderStages::COMPUTE, true),
            bindings::sampler(2, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            bindings::sampler(3, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            bindings::buffer(4, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, NonZeroU64::new(std::mem::size_of::<AccumUniform>() as u64)),
        ];
        let accum_tex_layout = bindings::layout(device, "stamp accum textures", &accum_tex_entries);
        let accum_tex_paper_layout = with_paper("stamp accum paper textures", &accum_tex_entries);
        let resolve_layout = Self::make_resolve_layout(device, "stamp resolve", wgpu::TextureFormat::Rgba32Float);
        let resolve_half_layout = Self::make_resolve_layout(device, "stamp resolve half", wgpu::TextureFormat::Rgba16Float);
        let resolve_mask_layout = Self::make_resolve_layout(device, "stamp resolve mask", device.scalar_format());
        let preview_data_entries = [
            bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None),
            bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            bindings::buffer(4, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
        ];
        let preview_data_layout = bindings::layout(device, "stamp preview data", &preview_data_entries[..4]);
        let preview_second_data_layout = bindings::layout(device, "stamp preview second data", &preview_data_entries);
        let preview_tex_entries = [
            bindings::texture_array(0, wgpu::ShaderStages::COMPUTE, true),
            bindings::texture(1, wgpu::ShaderStages::COMPUTE, true),
            bindings::sampler(2, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            bindings::sampler(3, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
        ];
        let preview_tex_layout = bindings::layout(device, "stamp preview textures", &preview_tex_entries);
        let preview_tex_paper_layout = with_paper("stamp preview paper textures", &preview_tex_entries);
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
        let finish_second_layout = bindings::layout(
            device,
            "stamp finish second",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(
                    2,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<FinishSecondParams>() as u64),
                ),
                bindings::texture(3, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(4, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            ],
        );
        let swatch_reduce_layout = bindings::layout(
            device,
            "stamp swatch reduce",
            &[
                bindings::buffer(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                    false,
                    NonZeroU64::new(std::mem::size_of::<SwatchReduceParams>() as u64),
                ),
                bindings::texture(1, wgpu::ShaderStages::COMPUTE, false),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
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
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::texture_array(4, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(5, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
                bindings::texture_array(6, wgpu::ShaderStages::COMPUTE, true),
            ],
        );
        let wet_pickup_gather_layout = bindings::layout(
            device,
            "stamp wet pickup gather",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            ],
        );
        let wet_walk_weigh_layout = bindings::layout(
            device,
            "stamp wet walk weigh",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::texture_array(2, wgpu::ShaderStages::COMPUTE, true),
                bindings::sampler(3, wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
            ],
        );
        let wet_walk_layout = bindings::layout(
            device,
            "stamp wet walk",
            &[
                bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None),
                bindings::buffer(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
                bindings::buffer(3, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
                bindings::buffer(4, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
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
                    NonZeroU64::new(std::mem::size_of::<WetDepositUniform>() as u64),
                ),
                bindings::texture_array(5, wgpu::ShaderStages::COMPUTE, true),
            ],
        );

        let pl = |label, bind_group_layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts, immediate_size: 0 })
        };
        let accum_pl_layout = pl("stamp accum layout", &[Some(&accum_data_layout), Some(&accum_tex_layout), Some(target_layout)]);
        let contact_accum_pl_layout = pl(
            "contact accum layout",
            &[Some(style_layout), Some(target_layout), Some(&contact_accum_data_layout), Some(advanced_texture_layout)],
        );
        let contact_accum_mixed_pl_layout = pl(
            "contact accum mixed layout",
            &[Some(style_layout), Some(target_layout), Some(&contact_accum_mixed_data_layout), Some(advanced_texture_layout)],
        );
        let contact_promote_pl_layout = pl("contact promote layout", &[Some(&contact_promote_layout)]);
        let accum_paper_pl_layout = pl("stamp accum paper layout", &[Some(&accum_data_layout), Some(&accum_tex_paper_layout), Some(target_layout)]);
        let resolve_pl_layout = pl("stamp resolve layout", &[Some(&resolve_layout), Some(target_layout)]);
        let resolve_half_pl_layout = pl("stamp resolve half layout", &[Some(&resolve_half_layout), Some(target_layout)]);
        let resolve_mask_pl_layout = pl("stamp resolve mask layout", &[Some(&resolve_mask_layout), Some(target_layout)]);
        let preview_pl_layout = pl("stamp preview layout", &[Some(&preview_data_layout), Some(&preview_tex_layout)]);
        let preview_second_pl_layout = pl("stamp preview second layout", &[Some(&preview_second_data_layout), Some(&preview_tex_layout)]);
        let preview_paper_pl_layout = pl("stamp preview paper layout", &[Some(&preview_data_layout), Some(&preview_tex_paper_layout)]);
        let preview_second_paper_pl_layout = pl("stamp preview second paper layout", &[Some(&preview_second_data_layout), Some(&preview_tex_paper_layout)]);
        let promote_pl_layout = pl("stamp promote layout", &[Some(&promote_layout)]);
        let promote_reduced_pl_layout = pl("stamp promote reduced layout", &[Some(&promote_reduced_layout)]);
        let copy_slots_pl_layout = pl("stamp copy slots layout", &[Some(&copy_slots_layout)]);
        let finish_second_pl_layout = pl("stamp finish second layout", &[Some(&finish_second_layout)]);
        let swatch_reduce_pl_layout = pl("stamp swatch reduce layout", &[Some(&swatch_reduce_layout)]);
        let wet_seed_pl_layout = pl("stamp wet seed layout", &[Some(&wet_seed_layout)]);
        let wet_pickup_pl_layout = pl("stamp wet pickup layout", &[Some(&wet_pickup_layout), Some(target_layout)]);
        let wet_pickup_gather_pl_layout = pl("stamp wet pickup gather layout", &[Some(&wet_pickup_gather_layout)]);
        let wet_walk_weigh_pl_layout = pl("stamp wet walk weigh layout", &[Some(&wet_walk_weigh_layout), Some(target_layout)]);
        let wet_walk_pl_layout = pl("stamp wet walk layout", &[Some(&wet_walk_layout)]);
        let wet_deposit_pl_layout = pl("stamp wet deposit layout", &[Some(&wet_deposit_data_layout), Some(&accum_tex_layout)]);
        let wet_deposit_paper_pl_layout = pl("stamp wet deposit paper layout", &[Some(&wet_deposit_data_layout), Some(&accum_tex_paper_layout)]);

        let modes = StorageMode::STAMP_MODES;
        let space = device.working_space();
        let sampling = device.float_sampling_wgsl();
        let accum_shaders = modes.map(|mode| {
            Deferred::wgsl(device, "stamp accum", accum_wgsl(space, mode, false))
        });
        let accum = std::array::from_fn(|i| {
            let used = accum_mode_used(modes[i]);
            accum_variants(device, format!("stamp accum {:?}", modes[i]), &accum_pl_layout, &accum_shaders[i], used, false)
        });
        let contact_accum_shader = Deferred::wgsl(device, "contact accum", contact_accum_wgsl(space));
        let contact_accum = std::array::from_fn(|i| {
            Deferred::compute_with_constants(
                device,
                format!("contact accum {i}"),
                &contact_accum_pl_layout,
                &contact_accum_shader,
                "main",
                CONTACT_ACCUM_CONSTANTS[i],
            )
        });
        let contact_accum_mixed_shader = Deferred::wgsl(device, "contact accum mixed", contact_accum_mixed_wgsl(space));
        let contact_accum_mixed = std::array::from_fn(|i| {
            Deferred::compute_with_constants(
                device,
                format!("contact accum mixed {i}"),
                &contact_accum_mixed_pl_layout,
                &contact_accum_mixed_shader,
                "main",
                CONTACT_ACCUM_CONSTANTS[i],
            )
        });
        let contact_promote_shader = Deferred::wgsl(device, "contact promote", contact_promote_wgsl(space));
        let contact_promote = Deferred::compute(
            device,
            "contact promote",
            &contact_promote_pl_layout,
            &contact_promote_shader,
            "main",
        );
        let accum_paper = std::array::from_fn(|i| {
            let mode = SECOND_MODES[i];
            let shader = Deferred::wgsl(device, "stamp accum paper", accum_wgsl(space, mode, true));
            accum_variants(device, format!("stamp accum paper {mode:?}"), &accum_paper_pl_layout, &shader, ACCUM_SHARP | ACCUM_COPIES, false)
        });
        let accum_color_fast = accum_variants(
            device, "stamp accum color fast".into(), &accum_pl_layout,
            &accum_shaders[StorageMode::ColorSdr.index()], ACCUM_ORDERED | ACCUM_COPIES, true,
        );
        let accum_edge_depth = Deferred::compute_with_constants(
            device, "stamp accum edge depth", &accum_pl_layout, &accum_shaders[StorageMode::Scalar.index()], "main", EDGE_DEPTH_ONLY,
        );
        let resolve_shaders = StorageMode::ALL.map(|mode| {
            Deferred::wgsl(device, "stamp resolve", resolve_wgsl(space, sampling, mode, ResolveOut::Rgba32Float))
        });
        let resolve_half_shaders = StorageMode::ALL.map(|mode| {
            Deferred::wgsl(device, "stamp resolve half", resolve_wgsl(space, sampling, mode, ResolveOut::Rgba16Float))
        });
        let resolve_sets = [
            ResolvePipelines::new(device, "main", "resolve", [&resolve_pl_layout, &resolve_half_pl_layout], [&resolve_shaders, &resolve_half_shaders]),
            ResolvePipelines::new(device, "reduce_box", "reduce box", [&resolve_pl_layout, &resolve_half_pl_layout], [&resolve_shaders, &resolve_half_shaders]),
        ];
        let specialized = |mode: StorageMode, label: &str, layout, shader, constants: &'static [(&'static str, f64)]| {
            Deferred::compute_with_constants(device, format!("stamp resolve {label} {mode:?}"), layout, shader, "main", constants)
        };
        let finish_second_shader = Deferred::wgsl(device, "stamp finish second", finish_second_wgsl());
        let finish_second = Deferred::compute(device, "stamp finish second", &finish_second_pl_layout, &finish_second_shader, "main");
        let swatch_reduce_shader = Deferred::wgsl(device, "stamp swatch reduce", include_str!("swatch_reduce.wgsl"));
        let swatch_reduce = Deferred::compute(device, "stamp swatch reduce", &swatch_reduce_pl_layout, &swatch_reduce_shader, "main");
        let mask_shader = Deferred::wgsl(device, "stamp resolve mask", resolve_wgsl(space, sampling, StorageMode::Scalar, ResolveOut::Mask));
        let resolve_mask = [
            Deferred::compute(device, "stamp resolve mask", &resolve_mask_pl_layout, &mask_shader, "main"),
            specialized(StorageMode::Scalar, "mask edged", &resolve_mask_pl_layout, &mask_shader, RESOLVE_EDGED_ONLY),
        ];
        let mask_f32_shader = Deferred::wgsl(device, "stamp resolve mask f32", resolve_wgsl(space, sampling, StorageMode::ColorF32, ResolveOut::Mask));
        let resolve_mask_f32 = [
            Deferred::compute(device, "stamp resolve mask f32", &resolve_mask_pl_layout, &mask_f32_shader, "main"),
            specialized(StorageMode::ColorF32, "mask edged", &resolve_mask_pl_layout, &mask_f32_shader, RESOLVE_EDGED_ONLY),
        ];
        let mask_rs_shader = Deferred::wgsl(device, "stamp resolve mask reduced single", resolve_wgsl(space, sampling, StorageMode::ReducedSingle, ResolveOut::Mask));
        let resolve_mask_reduced_single = Deferred::compute(device, "stamp resolve mask reduced single", &resolve_mask_pl_layout, &mask_rs_shader, "main");
        let mask_ra_shader = Deferred::wgsl(device, "stamp resolve mask reduced anchor4", resolve_wgsl(space, sampling, StorageMode::ReducedAnchor4, ResolveOut::Mask));
        let resolve_mask_reduced_anchor4 = Deferred::compute(device, "stamp resolve mask reduced anchor4", &resolve_mask_pl_layout, &mask_ra_shader, "main");
        let preview_shader = Deferred::wgsl(device, "stamp preview", preview_wgsl(false, false));
        let preview = Deferred::compute(device, "stamp preview", &preview_pl_layout, &preview_shader, "stamp");
        let preview_second_shader = Deferred::wgsl(device, "stamp preview second", preview_wgsl(true, false));
        let preview_second =
            Deferred::compute(device, "stamp preview second", &preview_second_pl_layout, &preview_second_shader, "stamp");
        let preview_paper_shader = Deferred::wgsl(device, "stamp preview paper", preview_wgsl(false, true));
        let preview_paper = Deferred::compute(device, "stamp preview paper", &preview_paper_pl_layout, &preview_paper_shader, "stamp");
        let preview_second_paper_shader = Deferred::wgsl(device, "stamp preview second paper", preview_wgsl(true, true));
        let preview_second_paper =
            Deferred::compute(device, "stamp preview second paper", &preview_second_paper_pl_layout, &preview_second_paper_shader, "stamp");
        let promote_shader = Deferred::wgsl(device, "stamp promote", promote_wgsl());
        let promote = Deferred::compute(device, "stamp promote", &promote_pl_layout, &promote_shader, "main");
        let promote_reduced_shader = Deferred::wgsl(device, "stamp promote reduced", promote_reduced_wgsl());
        let promote_reduced = Deferred::compute(device, "stamp promote reduced", &promote_reduced_pl_layout, &promote_reduced_shader, "main");
        let copy_shader = Deferred::wgsl(device, "stamp copy slots", include_str!("copy_slots.wgsl"));
        let copy_slots = Deferred::compute(device, "stamp copy slots", &copy_slots_pl_layout, &copy_shader, "main");
        let wet_seed = [false, true].map(|is_f32| {
            let shader = Deferred::wgsl(device, "stamp wet seed", wet_seed_wgsl(space, is_f32));
            Deferred::compute(device, "stamp wet seed", &wet_seed_pl_layout, &shader, "main")
        });
        let wet_pickup_shaders = std::array::from_fn::<_, 8, _>(|i| {
            let io = if i & 1 == 1 { WET_WORK_F32_READ_IO } else { WET_WORK_HDR16_READ_IO };
            Deferred::wgsl(device, "stamp wet pickup", wet_pickup_wgsl(space, i & 2 != 0, i >= 4, io))
        });
        let wet_pickup = std::array::from_fn(|i| {
            Deferred::compute(device, "stamp wet pickup", &wet_pickup_pl_layout, &wet_pickup_shaders[i], "pickup_main")
        });
        let wet_pickup_gather = [false, true].map(|is_f32| {
            let shader = Deferred::wgsl(device, "stamp wet pickup gather", wet_pickup_gather_wgsl(is_f32));
            Deferred::compute(device, "stamp wet pickup gather", &wet_pickup_gather_pl_layout, &shader, "gather_main")
        });
        let wet_pickup_gathered = std::array::from_fn(|i| {
            let shader = Deferred::wgsl(device, "stamp wet pickup gathered", wet_pickup_wgsl(space, i & 1 != 0, i >= 2, WET_WORK_GATHERED_READ_IO));
            Deferred::compute(device, "stamp wet pickup gathered", &wet_pickup_pl_layout, &shader, "pickup_main")
        });
        let wet_walk_weigh_shader = Deferred::wgsl(device, "stamp wet walk weigh", wet_walk_weigh_wgsl());
        let wet_walk_weigh = Deferred::compute(device, "stamp wet walk weigh", &wet_walk_weigh_pl_layout, &wet_walk_weigh_shader, "weigh_main");
        let wet_walk_shaders = std::array::from_fn::<_, 4, _>(|i| {
            let io = if i & 1 == 1 { WET_WORK_F32_READ_IO } else { WET_WORK_HDR16_READ_IO };
            Deferred::wgsl(device, "stamp wet walk", wet_walk_wgsl(space, i >= 2, io))
        });
        let wet_walk = std::array::from_fn(|i| {
            let shader = &wet_walk_shaders[if i >= 4 { 2 + (i & 1) } else { i & 1 }];
            let constants: &[(&str, f64)] = if i < 2 { &[("WALK_CLASSIC", 1.0)] } else { &[("WALK_CLASSIC", 0.0)] };
            Deferred::compute_with_constants(device, "stamp wet walk", &wet_walk_pl_layout, shader, "walk_main", constants)
        });
        let wet_walk_gather = [false, true].map(|is_f32| {
            let shader = Deferred::wgsl(device, "stamp wet walk gather", wet_walk_gather_wgsl(is_f32));
            Deferred::compute(device, "stamp wet walk gather", &wet_pickup_gather_pl_layout, &shader, "walk_gather_main")
        });
        let wet_walk_gathered_shaders = [false, true].map(|pigment| {
            Deferred::wgsl(device, "stamp wet walk gathered", wet_walk_wgsl(space, pigment, WET_WORK_GATHERED_READ_IO))
        });
        let wet_walk_gathered = std::array::from_fn(|i| {
            let shader = &wet_walk_gathered_shaders[usize::from(i == 2)];
            let constants: &[(&str, f64)] = if i == 0 { &[("WALK_CLASSIC", 1.0)] } else { &[("WALK_CLASSIC", 0.0)] };
            Deferred::compute_with_constants(device, "stamp wet walk gathered", &wet_walk_pl_layout, shader, "walk_main", constants)
        });
        let wet_blur_h = [0, 4].map(|i| Deferred::compute(device, "stamp wet blur h", &wet_pickup_pl_layout, &wet_pickup_shaders[i], "blur_h"));
        let wet_average_h = [0, 4].map(|i| Deferred::compute(device, "stamp wet average h", &wet_pickup_pl_layout, &wet_pickup_shaders[i], "average_h"));
        let wet_blur_v = [0, 4].map(|i| Deferred::compute(device, "stamp wet blur v", &wet_pickup_pl_layout, &wet_pickup_shaders[i], "blur_v"));
        let wet_deposit = std::array::from_fn(|i| {
            let shader = Deferred::wgsl(device, "stamp wet deposit", wet_deposit_wgsl(space, i, false));
            Deferred::compute(device, "stamp wet deposit", &wet_deposit_pl_layout, &shader, "main")
        });
        let wet_deposit_paper = std::array::from_fn(|i| {
            let shader = Deferred::wgsl(device, "stamp wet deposit paper", wet_deposit_wgsl(space, i, true));
            Deferred::compute(device, "stamp wet deposit paper", &wet_deposit_paper_pl_layout, &shader, "main")
        });

        Self {
            accum_data_layout,
            contact_accum_data_layout,
            contact_accum_mixed_data_layout,
            contact_promote_layout,
            accum_tex_layout,
            accum_tex_paper_layout,
            resolve_layout,
            resolve_half_layout,
            resolve_mask_layout,
            preview_data_layout,
            preview_second_data_layout,
            preview_tex_layout,
            preview_tex_paper_layout,
            promote_layout,
            promote_reduced_layout,
            copy_slots_layout,
            finish_second_layout,
            swatch_reduce_layout,
            wet_seed_layout,
            wet_pickup_layout,
            wet_pickup_gather_layout,
            wet_walk_weigh_layout,
            wet_walk_layout,
            wet_deposit_data_layout,
            accum,
            contact_accum,
            contact_accum_mixed,
            contact_promote,
            accum_paper,
            accum_color_fast,
            accum_edge_depth,
            resolve_sets,
            finish_second,
            swatch_reduce,
            resolve_mask,
            resolve_mask_f32,
            resolve_mask_reduced_single,
            resolve_mask_reduced_anchor4,
            preview,
            preview_second,
            preview_paper,
            preview_second_paper,
            promote,
            promote_reduced,
            copy_slots,
            wet_seed,
            wet_pickup,
            wet_pickup_gather,
            wet_pickup_gathered,
            wet_walk_weigh,
            wet_walk,
            wet_walk_gather,
            wet_walk_gathered,
            wet_blur_h,
            wet_average_h,
            wet_blur_v,
            wet_deposit,
            wet_deposit_paper,
        }
    }

    fn paper_mode_index(mode: StorageMode) -> Option<usize> { SECOND_MODES.iter().position(|&m| m == mode) }

    pub fn accum_pipeline(&self, mode: StorageMode, variant: usize) -> &Deferred<wgpu::ComputePipeline> {
        debug_assert!(!mode.is_contact());
        &self.accum[mode.index()][variant]
    }

    pub fn contact_accum_pipeline(&self, copies: bool, hard: bool) -> &Deferred<wgpu::ComputePipeline> {
        &self.contact_accum[usize::from(copies) | (usize::from(hard) << 1)]
    }

    pub fn contact_accum_mixed_pipeline(&self, copies: bool, hard: bool) -> &Deferred<wgpu::ComputePipeline> {
        &self.contact_accum_mixed[usize::from(copies) | (usize::from(hard) << 1)]
    }

    pub fn contact_resolve_pipelines(&self, include_half: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.contact_mode_resolve_pipelines(StorageMode::ContactF32, include_half)
    }

    pub fn contact_mixed_resolve_pipelines(&self, include_half: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.contact_mode_resolve_pipelines(StorageMode::ContactMixed, include_half)
    }

    fn contact_mode_resolve_pipelines(&self, mode: StorageMode, include_half: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        [Some(false), include_half.then_some(true)]
            .into_iter()
            .flatten()
            .flat_map(move |half| {
                [
                    self.color_resolve_entry(mode, half, ResolveRoute::Contact, false, false),
                    self.color_resolve_entry(mode, half, ResolveRoute::Contact, false, true),
                ]
            })
    }

    pub fn contact_pipelines(&self, copies: bool, hard: bool, include_half: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        std::iter::once(self.contact_accum_pipeline(copies, hard))
            .chain(self.contact_resolve_pipelines(include_half))
    }

    pub fn contact_mixed_pipelines(&self, copies: bool, hard: bool, include_half: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        [
            self.contact_accum_mixed_pipeline(copies, hard),
            &self.contact_promote,
        ]
        .into_iter()
        .chain(self.contact_mixed_resolve_pipelines(include_half))
    }

    pub fn accum_pipeline_for(&self, mode: StorageMode, variant: usize, paper: bool) -> &Deferred<wgpu::ComputePipeline> {
        if paper { &self.accum_paper[Self::paper_mode_index(mode).expect("paper tooth uses native storage")][variant] }
        else { self.accum_pipeline(mode, variant) }
    }

    pub fn accum_pipelines(&self, mode: StorageMode, variants: u32) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        (!mode.is_contact()).then_some(0..ACCUM_VARIANTS).into_iter().flatten()
            .filter(move |v| variants & (1 << v) != 0).map(move |v| self.accum_pipeline(mode, v))
    }

    pub fn accum_paper_pipelines(&self, mode: StorageMode, variants: u32) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        Self::paper_mode_index(mode).into_iter().flat_map(move |i| (0..ACCUM_VARIANTS).filter(move |v| variants & (1 << v) != 0).map(move |v| &self.accum_paper[i][v]))
    }

    pub fn preview_pipeline(&self, second: bool, paper: bool) -> &Deferred<wgpu::ComputePipeline> {
        match (second, paper) {
            (false, false) => &self.preview, (true, false) => &self.preview_second,
            (false, true) => &self.preview_paper, (true, true) => &self.preview_second_paper,
        }
    }

    #[cfg(test)]
    pub fn color_resolve(&self, mode: StorageMode, half: bool, route: ResolveRoute) -> &Deferred<wgpu::ComputePipeline> {
        self.resolve_sets[0].get(mode, half, route, false)
    }

    pub fn color_resolve_with_second(&self, mode: StorageMode, half: bool, route: ResolveRoute, second: bool) -> &Deferred<wgpu::ComputePipeline> {
        self.resolve_sets[0].get(mode, half, route, second)
    }

    pub fn color_resolve_entry(&self, mode: StorageMode, half: bool, route: ResolveRoute, second: bool, reduce_box: bool) -> &Deferred<wgpu::ComputePipeline> {
        self.resolve_sets[usize::from(reduce_box)].get(mode, half, route, second)
    }

    pub fn color_resolves(&self, mode: StorageMode, include_half: bool, route: ResolveRoute, second: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        [Some(false), include_half.then_some(true)].into_iter().flatten().map(move |half| self.color_resolve_entry(mode, half, route, second, false))
            .chain([self.color_resolve_entry(mode, false, route, second, true)])
    }

    pub fn second_accum_pipelines(
        &self,
        variants: u32,
        second_paper: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let plain_variants = if second_paper { 0 } else { variants };
        let paper_variants = if second_paper { variants } else { 0 };
        self.accum_pipelines(StorageMode::Scalar, plain_variants)
            .chain(self.accum_paper_pipelines(StorageMode::Scalar, paper_variants))
    }

    pub fn second_pipelines(
        &self,
        mode: StorageMode,
        variants: u32,
        include_half: bool,
        route: ResolveRoute,
        second_paper: bool,
        needs_finish: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.second_accum_pipelines(variants, second_paper)
            .chain([Some(&self.copy_slots), needs_finish.then_some(&self.finish_second)].into_iter().flatten())
            .chain(self.color_resolves(mode, include_half, route, true))
    }

    pub fn second_ready(
        &self,
        mode: StorageMode,
        variants: u32,
        include_half: bool,
        route: ResolveRoute,
        second_paper: bool,
        needs_finish: bool,
    ) -> bool {
        self.second_pipelines(mode, variants, include_half, route, second_paper, needs_finish).all(Deferred::ready)
    }

    pub fn edge_depth_pipelines(&self) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        [&self.accum_edge_depth, &self.copy_slots].into_iter()
    }

    pub fn resolve_mask_pipeline(&self, mode: StorageMode, edged: bool) -> &Deferred<wgpu::ComputePipeline> {
        match mode {
            StorageMode::ColorF32 => &self.resolve_mask_f32[usize::from(edged)],
            StorageMode::ReducedSingle => &self.resolve_mask_reduced_single,
            StorageMode::ReducedAnchor4 => &self.resolve_mask_reduced_anchor4,
            _ => &self.resolve_mask[usize::from(edged)],
        }
    }

    pub fn mode_pipelines(
        &self,
        mode: StorageMode,
        variants: u32,
        include_half: bool,
        include_mask: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.mode_pipelines_for(mode, variants, include_half, include_mask, false)
    }

    pub fn mode_pipelines_for(
        &self,
        mode: StorageMode,
        variants: u32,
        include_half: bool,
        include_mask: bool,
        paper: bool,
    ) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let plain = variants & RESOLVE_PLAIN != 0;
        let plain_edged = SECOND_MODES.contains(&mode) && variants & RESOLVE_PLAIN_EDGED != 0;
        let wet = WET_MODES.contains(&mode) && variants & RESOLVE_WET != 0;
        let wet_edged = WET_MODES.contains(&mode) && variants & RESOLVE_WET_EDGED != 0;
        let packed = mode == StorageMode::ColorF32 && variants & RESOLVE_PACKED != 0;
        let direct = mode == StorageMode::ColorF32 && variants & RESOLVE_DIRECT != 0;
        let ordered = !mode.is_reduced() && variants & RESOLVE_ORDERED != 0;
        let fast = matches!(mode, StorageMode::Scalar | StorageMode::ColorSdr) && variants & RESOLVE_FAST_BIT != 0;
        let plain_variants = if paper { 0 } else { variants };
        let paper_variants = if paper { variants } else { 0 };
        let fast_variants = if !paper && mode == StorageMode::ColorSdr { variants } else { 0 };
        let fast_accum = (0..ACCUM_VARIANTS).filter(move |v| fast_variants & (1 << v) != 0).map(|v| &self.accum_color_fast[v]);
        let routes = [
            (plain, ResolveRoute::Plain),
            (plain_edged, ResolveRoute::PlainEdged),
            (wet, ResolveRoute::Wet),
            (wet_edged, ResolveRoute::WetEdged),
            (packed, ResolveRoute::OrderedPacked),
            (direct, ResolveRoute::OrderedDirect),
            (ordered, ResolveRoute::OrderedSeparate),
            (fast, ResolveRoute::Fast),
        ];
        self.accum_pipelines(mode, plain_variants)
            .chain(self.accum_paper_pipelines(mode, paper_variants))
            .chain(fast_accum)
            .chain(routes.into_iter().filter(|(on, _)| *on).flat_map(move |(_, route)| {
                self.color_resolves(mode, include_half, route, false)
            }))
            .chain([
                (mode == StorageMode::ColorF32).then_some(&self.wet_seed[1]),
                include_mask.then(|| self.resolve_mask_pipeline(mode, variants & RESOLVE_PLAIN_EDGED != 0)),
            ]
            .into_iter()
            .flatten())
    }

    pub fn wet_pipelines(&self, variant: usize, spread: u8, paper: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let base = super::wet_base_from_deposit(variant);
        let one = spread & super::LOAD_ONE != 0;
        let grid = !one || spread & super::LOAD_GRID != 0;
        let pigment = base >= 4;
        [
            Some(&self.wet_seed[base & 1]),
            grid.then_some(&self.wet_pickup[base]),
            one.then_some(&self.wet_walk_weigh),
            one.then_some(&self.wet_walk[if pigment { 4 + (base & 1) } else { base & 1 }]),
            (one && !pigment).then_some(&self.wet_walk[2 + (base & 1)]),
            Some(if paper { &self.wet_deposit_paper[super::wet_grained_deposit(variant)] } else { &self.wet_deposit[variant] }),
            (spread & super::LOAD_BLURRED != 0).then_some(&self.wet_blur_h[base >> 2]),
            (spread & super::LOAD_AVERAGED != 0).then_some(&self.wet_average_h[base >> 2]),
            (spread & (super::LOAD_BLURRED | super::LOAD_AVERAGED) != 0).then_some(&self.wet_blur_v[base >> 2]),
        ]
        .into_iter()
        .flatten()
    }

    pub fn wet_stroke_pipelines(&self, variant: usize, spread: u8, include_half: bool, paper: bool, edged: bool) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        let base = super::wet_base_from_deposit(variant);
        let mode = if base & 1 != 0 { StorageMode::ColorF32 } else { StorageMode::ColorHdr16 };
        let route = if edged { ResolveRoute::WetEdged } else { ResolveRoute::Wet };
        self.wet_pipelines(variant, spread, paper)
            .chain(std::iter::once(&self.copy_slots))
            .chain(self.color_resolves(mode, include_half, route, false))
    }

    pub fn wet_stroke_ready(&self, variant: usize, spread: u8, include_half: bool, paper: bool, edged: bool) -> bool {
        self.wet_stroke_pipelines(variant, spread, include_half, paper, edged).all(Deferred::ready)
    }

    pub fn preview_ready(&self, mode: StorageMode, variants: u32, include_half: bool, include_mask: bool, paper: bool) -> bool {
        self.copy_slots.ready()
            && self
                .mode_pipelines_for(mode, variants, include_half, include_mask, paper)
                .all(Deferred::ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wet_deposits_keep_to_the_two_nested_loops_intels_windows_compiler_finishes() {
        for variant in 0..crate::stamp::WET_DEPOSIT_COUNT {
            for paper in [false, true] {
                let module = naga::front::wgsl::parse_str(&wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, variant, paper)).unwrap();
                let depth = crate::shader_limits::tests::loop_depth(&module, &module.entry_points[0].function.body);
                assert_eq!(depth, 2, "variant {variant} paper={paper}");
            }
        }
        let sampling = crate::pipeline_device::float_sampling_wgsl(true);
        for out in [ResolveOut::Rgba32Float, ResolveOut::Rgba16Float, ResolveOut::Mask] {
            for mode in StorageMode::ALL {
                let module = naga::front::wgsl::parse_str(&resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, out)).unwrap();
                for ep in &module.entry_points {
                    let depth = crate::shader_limits::tests::loop_depth(&module, &ep.function.body);
                    assert!(depth <= 3, "resolve {mode:?} {} depth={depth}", ep.name);
                }
            }
        }
        let finish_mod = naga::front::wgsl::parse_str(&finish_second_wgsl()).unwrap();
        assert_eq!(crate::shader_limits::tests::loop_depth(&finish_mod, &finish_mod.entry_points[0].function.body), 0);
        for (second, paper) in [(false, false), (true, false), (false, true), (true, true)] {
            let prev_mod = naga::front::wgsl::parse_str(&preview_wgsl(second, paper)).unwrap();
            let depth = crate::shader_limits::tests::loop_depth(&prev_mod, &prev_mod.entry_points[0].function.body);
            assert!(depth <= 2, "preview second={second} paper={paper} depth={depth}");
        }
        let weigh_mod = naga::front::wgsl::parse_str(&wet_walk_weigh_wgsl()).unwrap();
        assert!(crate::shader_limits::tests::loop_depth(&weigh_mod, &weigh_mod.entry_points[0].function.body) <= 2);
        for read_io in [WET_WORK_HDR16_READ_IO, WET_WORK_F32_READ_IO, WET_WORK_GATHERED_READ_IO] {
            for pigment in [false, true] {
                let walk_mod = naga::front::wgsl::parse_str(&wet_walk_wgsl(layer_core::color::RgbSpace::Srgb, pigment, read_io)).unwrap();
                let depth = crate::shader_limits::tests::loop_depth(&walk_mod, &walk_mod.entry_points[0].function.body);
                assert!(depth <= 2, "wet_walk pigment={pigment} depth={depth}");
                assert!(walk_mod.global_variables.iter().all(|(_, g)| g.space != naga::AddressSpace::Private));
            }
        }
    }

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
                    accum_wgsl(layer_core::color::RgbSpace::Srgb, mode, false),
                    resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, ResolveOut::Rgba32Float),
                    resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, ResolveOut::Rgba16Float),
                ]
                .into_iter()
                .chain(SECOND_MODES.contains(&mode).then(|| accum_wgsl(layer_core::color::RgbSpace::Srgb, mode, true))) {
                    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{mode:?} filterable={filterable}: {e}"));
                    let info = naga::valid::Validator::new(
                        naga::valid::ValidationFlags::all(),
                        naga::valid::Capabilities::all(),
                    )
                    .validate(&module)
                    .unwrap_or_else(|e| panic!("{mode:?} filterable={filterable}: {e}"));
                    let hits = crate::shader_limits::tests::dynamic_buffer_vector_accesses(&module, &info, true);
                    assert!(hits.is_empty(), "{mode:?} filterable={filterable}: dynamic vector access {hits:?}");
                    if mode == StorageMode::ColorF32 && !filterable {
                        for ep in &module.entry_points {
                            assert_eq!(
                                crate::shader_limits::tests::spirv_dynamic_buffer_vector_chains(&module, &info, &ep.name),
                                0,
                                "{mode:?} {}: emitted dynamic buffer-vector OpAccessChain in SPIR-V",
                                ep.name
                            );
                        }
                    }
                }
            }
            for src in [
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::Scalar, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ColorF32, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ReducedSingle, ResolveOut::Mask),
                resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ReducedAnchor4, ResolveOut::Mask),
                preview_wgsl(false, false),
                preview_wgsl(true, false),
                preview_wgsl(false, true),
                preview_wgsl(true, true),
                finish_second_wgsl(),
                promote_wgsl(),
                promote_reduced_wgsl(),
                include_str!("copy_slots.wgsl").to_owned(),
                wet_seed_wgsl(layer_core::color::RgbSpace::Srgb, false),
                wet_seed_wgsl(layer_core::color::RgbSpace::Srgb, true),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, false, false, WET_WORK_HDR16_READ_IO),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, true, true, WET_WORK_F32_READ_IO),
                wet_pickup_gather_wgsl(false),
                wet_pickup_gather_wgsl(true),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, false, false, WET_WORK_GATHERED_READ_IO),
                wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, true, true, WET_WORK_GATHERED_READ_IO),
                wet_walk_weigh_wgsl(),
                wet_walk_wgsl(layer_core::color::RgbSpace::Srgb, false, WET_WORK_HDR16_READ_IO),
                wet_walk_wgsl(layer_core::color::RgbSpace::Srgb, true, WET_WORK_F32_READ_IO),
                wet_walk_wgsl(layer_core::color::RgbSpace::Srgb, false, WET_WORK_GATHERED_READ_IO),
                wet_walk_wgsl(layer_core::color::RgbSpace::Srgb, true, WET_WORK_GATHERED_READ_IO),
                wet_walk_gather_wgsl(false),
                wet_walk_gather_wgsl(true),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, 0, false),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, 7, false),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, crate::stamp::WET_DEPOSIT_PLAIN_PAINT, false),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, 0, true),
                wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, 7, true),
            ] {
                let module = naga::front::wgsl::parse_str(&src).unwrap();
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&module)
                .unwrap();
                let hits = crate::shader_limits::tests::dynamic_buffer_vector_accesses(&module, &info, true);
                assert!(hits.is_empty(), "stamp shader uses dynamic vector access: {hits:?}");
            }
        }
    }

    #[test]
    fn wet_deposit_uses_scalar_locals_without_function_arrays() {
        for space in [layer_core::color::RgbSpace::Srgb, layer_core::color::RgbSpace::DisplayP3] {
            for (paper, count) in [(false, crate::stamp::WET_DEPOSIT_COUNT), (true, crate::stamp::WET_DEPOSIT_PLAIN_PAINT)] {
                for variant in 0..count {
                    let src = wet_deposit_wgsl(space, variant, paper);
                    let module = naga::front::wgsl::parse_str(&src).unwrap();
                    naga::valid::Validator::new(
                        naga::valid::ValidationFlags::all(),
                        naga::valid::Capabilities::all(),
                    )
                    .validate(&module)
                    .unwrap();
                    let entry = module
                        .entry_points
                        .iter()
                        .find(|ep| ep.name == "main")
                        .expect("wet_deposit main entry point");
                    let array_locals: Vec<_> = entry
                        .function
                        .local_variables
                        .iter()
                        .filter(|(_, lv)| matches!(module.types[lv.ty].inner, naga::TypeInner::Array { .. }))
                        .map(|(_, lv)| lv.name.clone())
                        .collect();
                    assert!(
                        array_locals.is_empty(),
                        "wet_deposit variant {variant} paper={paper} ({space:?}) must not keep array locals: {array_locals:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn stamp_pipeline_constants_only_target_entry_point_overrides() {
        use std::collections::BTreeSet;

        let check_entry = |label: &str, src: &str, entry: &str, constants: &[(&str, f64)]| {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{label}: parse failed: {e}"));
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{label}: validate failed: {e}"));
            let declared: BTreeSet<String> = module
                .overrides
                .iter()
                .filter_map(|(_, o)| o.name.clone())
                .collect();
            let mut reachable = module.clone();
            reachable.entry_points.retain(|ep| ep.name == entry);
            assert_eq!(reachable.entry_points.len(), 1, "{label}: missing {entry}");
            naga::compact::compact(&mut reachable, naga::compact::KeepUnused::No);
            let live: BTreeSet<String> = reachable
                .overrides
                .iter()
                .filter_map(|(_, o)| o.name.clone())
                .collect();
            assert_eq!(
                declared, live,
                "{label}: shader declares overrides unreachable from {entry} (declared={declared:?}, reachable={live:?})"
            );
            for &(name, _) in constants {
                assert!(
                    live.contains(name),
                    "{label}: pipeline supplies override `{name}` not reachable from {entry} (reachable={live:?})"
                );
            }
            let map: naga::back::PipelineConstants = constants
                .iter()
                .map(|&(name, value)| (name.to_owned(), value))
                .collect();
            naga::back::pipeline_constants::process_overrides(
                &module,
                &info,
                Some((naga::ShaderStage::Compute, entry)),
                &map,
            )
            .unwrap_or_else(|e| panic!("{label}: process_overrides failed for {entry} {constants:?}: {e:?}"));
        };
        let check = |label: &str, src: &str, constants: &[(&str, f64)]| check_entry(label, src, "main", constants);
        let check_resolve = |label: &str, src: &str, constants: &[(&str, f64)]| {
            check_entry(label, src, "main", constants);
            check_entry(label, src, "reduce_box", constants);
        };

        for mode in [
            StorageMode::Scalar,
            StorageMode::ColorSdr,
            StorageMode::ColorHdr16,
            StorageMode::ColorF32,
            StorageMode::ReducedSingle,
            StorageMode::ReducedAnchor4,
        ] {
            let src = accum_wgsl(layer_core::color::RgbSpace::Srgb, mode, false);
            let used = accum_mode_used(mode);
            for variant in 0..=used {
                let constants = accum_constants(used, variant, false);
                if mode.is_reduced() {
                    assert!(
                        constants.iter().all(|&(name, _)| name == "ACCUM_COPIES"),
                        "{mode:?} {variant} must supply only what it declares: {constants:?}"
                    );
                }
                if mode == StorageMode::Scalar {
                    assert!(
                        !constants.iter().any(|&(name, _)| name == "ACCUM_DIRECT"),
                        "Scalar {variant} must not supply ACCUM_DIRECT: {constants:?}"
                    );
                }
                check(&format!("stamp accum {mode:?} {variant}"), &src, &constants);
            }
            if SECOND_MODES.contains(&mode) {
                let paper_src = accum_wgsl(layer_core::color::RgbSpace::Srgb, mode, true);
                for variant in [0, ACCUM_SHARP, ACCUM_COPIES, ACCUM_SHARP | ACCUM_COPIES] {
                    let constants = accum_constants(ACCUM_SHARP | ACCUM_COPIES, variant, false);
                    check(&format!("stamp accum paper {mode:?} {variant}"), &paper_src, &constants);
                }
            }
        }
        check("stamp accum edge depth", &accum_wgsl(layer_core::color::RgbSpace::Srgb, StorageMode::Scalar, false), EDGE_DEPTH_ONLY);
        let color_sdr = accum_wgsl(layer_core::color::RgbSpace::Srgb, StorageMode::ColorSdr, false);
        for variant in [0, ACCUM_ORDERED, ACCUM_COPIES, ACCUM_ORDERED | ACCUM_COPIES] {
            let constants = accum_constants(ACCUM_ORDERED | ACCUM_COPIES, variant, true);
            check(&format!("stamp accum color fast {variant}"), &color_sdr, &constants);
        }
        let sampling = crate::pipeline_device::float_sampling_wgsl(true);
        for out in [ResolveOut::Rgba32Float, ResolveOut::Rgba16Float] {
            for mode in [
                StorageMode::Scalar,
                StorageMode::ColorSdr,
                StorageMode::ColorHdr16,
                StorageMode::ColorF32,
                StorageMode::ReducedSingle,
                StorageMode::ReducedAnchor4,
            ] {
                let src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, out);
                check_resolve(&format!("stamp resolve {mode:?}"), &src, RESOLVE_PLAIN_ONLY);
            }
            let f32_src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::ColorF32, out);
            check_resolve("stamp resolve packed", &f32_src, &[("RESOLVE_ROUTE", 1.0)]);
            check_resolve("stamp resolve direct", &f32_src, &[("RESOLVE_ROUTE", 3.0)]);
            for mode in SECOND_MODES {
                let src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, out);
                check_resolve(&format!("stamp resolve edged {mode:?}"), &src, RESOLVE_PLAIN_EDGED_ONLY);
                check_resolve(&format!("stamp resolve ordered {mode:?}"), &src, &[("RESOLVE_ROUTE", 2.0)]);
                check_resolve(&format!("stamp resolve plain second {mode:?}"), &src, RESOLVE_PLAIN_SECOND_ONLY);
                check_resolve(&format!("stamp resolve plain edged second {mode:?}"), &src, RESOLVE_PLAIN_EDGED_SECOND_ONLY);
                check_resolve(&format!("stamp resolve ordered second {mode:?}"), &src, RESOLVE_ORDERED_SECOND_ONLY);
            }
            for mode in WET_MODES {
                let src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, out);
                check_resolve(&format!("stamp resolve wet {mode:?}"), &src, RESOLVE_WET_ONLY);
                check_resolve(&format!("stamp resolve wet edged {mode:?}"), &src, RESOLVE_WET_EDGED_ONLY);
                check_resolve(&format!("stamp resolve wet second {mode:?}"), &src, RESOLVE_WET_SECOND_ONLY);
                check_resolve(&format!("stamp resolve wet edged second {mode:?}"), &src, RESOLVE_WET_EDGED_SECOND_ONLY);
            }
            for mode in FAST_MODES {
                let src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, out);
                check_resolve(&format!("stamp resolve fast {mode:?}"), &src, &[("RESOLVE_FAST", 1.0)]);
            }
            for contact_mode in [StorageMode::ContactF32, StorageMode::ContactMixed] {
                let contact_src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, contact_mode, out);
                check_resolve(&format!("stamp resolve contact {contact_mode:?}"), &contact_src, RESOLVE_CONTACT_ONLY);
            }
        }
        for (label, src) in [
            ("contact accum", contact_accum_wgsl(layer_core::color::RgbSpace::Srgb)),
            ("contact accum mixed", contact_accum_mixed_wgsl(layer_core::color::RgbSpace::Srgb)),
        ] {
            for (i, constants) in CONTACT_ACCUM_CONSTANTS.iter().enumerate() {
                check(&format!("{label} {i}"), &src, constants);
            }
        }
        check("contact promote", &contact_promote_wgsl(layer_core::color::RgbSpace::Srgb), &[]);
        for mode in [StorageMode::Scalar, StorageMode::ColorF32] {
            let src = resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, mode, ResolveOut::Mask);
            check(&format!("stamp resolve mask {mode:?}"), &src, &[]);
            check(&format!("stamp resolve mask edged {mode:?}"), &src, RESOLVE_EDGED_ONLY);
        }
        check("stamp swatch reduce", include_str!("swatch_reduce.wgsl"), &[]);
    }

    #[test]
    fn plain_paint_wet_deposit_omits_grain_contact_and_second_tip() {
        let src = wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, crate::stamp::WET_DEPOSIT_PLAIN_PAINT, false);
        let mut module = naga::front::wgsl::parse_str(&src).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
        module.entry_points.retain(|ep| ep.name == "main");
        naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
        let forbidden_fns = ["eval_grain_mode", "apply_grain_contact", "contact_top", "step_fractional_cap", "is_contact_cap_rule", "sample_grain_canvas", "sample_grain_dab", "sample_paper_tooth"];
        for (_, f) in module.functions.iter() {
            if let Some(name) = f.name.as_deref() {
                assert!(!forbidden_fns.contains(&name), "plain paint wet_deposit reaches forbidden helper {name}");
            }
        }
        let forbidden_globals = ["grain_tex", "grain_sampler", "second_tex", "paper_tooth_tex", "paper_tooth_sampler", "paper_tooth_frame"];
        for (_, g) in module.global_variables.iter() {
            if let Some(name) = g.name.as_deref() {
                assert!(!forbidden_globals.contains(&name), "plain paint wet_deposit binds unused global {name}");
            }
        }
    }

    #[test]
    fn wet_pickup_main_uses_no_workgroup_memory() {
        for read_io in [WET_WORK_HDR16_READ_IO, WET_WORK_F32_READ_IO, WET_WORK_GATHERED_READ_IO] {
            for (two_color, pigment) in [(false, false), (true, false), (false, true), (true, true)] {
                let src = wet_pickup_wgsl(layer_core::color::RgbSpace::Srgb, two_color, pigment, read_io);
                let mut module = naga::front::wgsl::parse_str(&src).unwrap();
                naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&module)
                .unwrap();
                module.entry_points.retain(|ep| ep.name == "pickup_main");
                naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
                for (_, g) in module.global_variables.iter() {
                    assert_ne!(
                        g.space,
                        naga::AddressSpace::WorkGroup,
                        "pickup_main must not allocate workgroup memory: {:?}",
                        g.name
                    );
                }
            }
        }
    }

    #[test]
    fn plain_wgsl_omits_paper_tooth_resources() {
        let sampling = crate::pipeline_device::float_sampling_wgsl(true);
        let mut plain_sources = vec![
            preview_wgsl(false, false),
            preview_wgsl(true, false),
            promote_reduced_wgsl(),
            resolve_wgsl(layer_core::color::RgbSpace::Srgb, sampling, StorageMode::Scalar, ResolveOut::Rgba16Float),
        ];
        for mode in [
            StorageMode::Scalar, StorageMode::ColorSdr, StorageMode::ColorHdr16,
            StorageMode::ColorF32, StorageMode::ReducedSingle, StorageMode::ReducedAnchor4,
        ] {
            plain_sources.push(accum_wgsl(layer_core::color::RgbSpace::Srgb, mode, false));
        }
        for variant in 0..crate::stamp::WET_DEPOSIT_COUNT {
            plain_sources.push(wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, variant, false));
        }
        for src in &plain_sources {
            for forbidden in ["paper_tooth_tex", "paper_tooth_sampler", "paper_tooth_frame", "@group(1) @binding(5)"] {
                assert!(!src.contains(forbidden), "plain WGSL must not contain {forbidden}");
            }
        }
        for src in [
            accum_wgsl(layer_core::color::RgbSpace::Srgb, StorageMode::Scalar, true),
            wet_deposit_wgsl(layer_core::color::RgbSpace::Srgb, 0, true),
            preview_wgsl(false, true),
        ] {
            for required in ["paper_tooth_tex", "paper_tooth_sampler", "paper_tooth_frame"] {
                assert!(src.contains(required), "paper WGSL must contain {required}");
            }
        }
    }

    #[test]
    fn contact_f32_wgsl_validates_within_storage_buffer_limit() {
        let count_resources = |module: &naga::Module, info: &naga::valid::ModuleInfo, ep_idx: usize| {
            let ep_info = info.get_entry_point(ep_idx);
            let mut storage = 0usize;
            let mut sampled_textures = 0usize;
            for (handle, gv) in module.global_variables.iter() {
                if ep_info[handle].is_empty() {
                    continue;
                }
                if matches!(gv.space, naga::AddressSpace::Storage { .. }) {
                    storage += 1;
                }
                if matches!(
                    module.types[gv.ty].inner,
                    naga::TypeInner::Image { class: naga::ImageClass::Sampled { .. }, .. }
                ) {
                    sampled_textures += 1;
                }
            }
            (storage, sampled_textures)
        };
        for space in [layer_core::color::RgbSpace::Srgb, layer_core::color::RgbSpace::DisplayP3] {
            for (label, accum_src) in [
                ("contact_accum", contact_accum_wgsl(space)),
                ("contact_accum_mixed", contact_accum_mixed_wgsl(space)),
            ] {
                let module = naga::front::wgsl::parse_str(&accum_src).unwrap();
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::empty(),
                )
                .validate(&module)
                .unwrap();
                assert!(crate::shader_limits::tests::dynamic_buffer_vector_accesses(&module, &info, true).is_empty());
                assert_eq!(crate::shader_limits::tests::spirv_dynamic_buffer_vector_chains(&module, &info, "main"), 0);
                assert!(crate::shader_limits::tests::loop_depth(&module, &module.entry_points[0].function.body) <= 3);
                let (storage, textures) = count_resources(&module, &info, 0);
                assert!(storage <= 4, "{label} ({space:?}) uses {storage} storage buffers");
                assert!(textures <= 16, "{label} ({space:?}) uses {textures} sampled textures");
                let total_storage = module
                    .global_variables
                    .iter()
                    .filter(|(_, gv)| matches!(gv.space, naga::AddressSpace::Storage { .. }))
                    .count();
                assert!(total_storage <= 4, "{label} ({space:?}) declares {total_storage} storage buffers");
                for constants in CONTACT_ACCUM_CONSTANTS {
                    let map: naga::back::PipelineConstants = constants.iter().map(|&(k, v)| (k.to_owned(), v)).collect();
                    naga::back::pipeline_constants::process_overrides(
                        &module,
                        &info,
                        Some((naga::ShaderStage::Compute, "main")),
                        &map,
                    )
                    .unwrap();
                }
            }
            let promote_src = contact_promote_wgsl(space);
            let pmod = naga::front::wgsl::parse_str(&promote_src).unwrap();
            let pinfo = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&pmod)
            .unwrap();
            assert!(crate::shader_limits::tests::dynamic_buffer_vector_accesses(&pmod, &pinfo, true).is_empty());
            assert_eq!(crate::shader_limits::tests::spirv_dynamic_buffer_vector_chains(&pmod, &pinfo, "main"), 0);
            assert_eq!(crate::shader_limits::tests::loop_depth(&pmod, &pmod.entry_points[0].function.body), 0);
            let (p_storage, p_textures) = count_resources(&pmod, &pinfo, 0);
            assert!(p_storage <= 4, "contact_promote ({space:?}) uses {p_storage} storage buffers");
            assert!(p_textures <= 16, "contact_promote ({space:?}) uses {p_textures} sampled textures");
            for filterable in [false, true] {
                let sampling = crate::pipeline_device::float_sampling_wgsl(filterable);
                for out in [ResolveOut::Rgba32Float, ResolveOut::Rgba16Float] {
                    for contact_mode in [StorageMode::ContactF32, StorageMode::ContactMixed] {
                        let resolve_src = resolve_wgsl(space, sampling, contact_mode, out);
                        let rmod = naga::front::wgsl::parse_str(&resolve_src).unwrap();
                        let rinfo = naga::valid::Validator::new(
                            naga::valid::ValidationFlags::all(),
                            naga::valid::Capabilities::empty(),
                        )
                        .validate(&rmod)
                        .unwrap();
                        assert!(crate::shader_limits::tests::dynamic_buffer_vector_accesses(&rmod, &rinfo, true).is_empty());
                        let total_resolve_storage = rmod
                            .global_variables
                            .iter()
                            .filter(|(_, gv)| matches!(gv.space, naga::AddressSpace::Storage { .. }))
                            .count();
                        assert!(total_resolve_storage <= 4, "contact resolve {contact_mode:?} declares {total_resolve_storage} storage buffers");
                        for (ep_idx, ep) in rmod.entry_points.iter().enumerate() {
                            let (ep_storage, ep_textures) = count_resources(&rmod, &rinfo, ep_idx);
                            assert!(ep_storage <= 4, "contact resolve {contact_mode:?} {} uses {ep_storage} storage buffers", ep.name);
                            assert!(ep_textures <= 16, "contact resolve {contact_mode:?} {} uses {ep_textures} sampled textures", ep.name);
                            assert!(crate::shader_limits::tests::loop_depth(&rmod, &ep.function.body) <= 3);
                            let map: naga::back::PipelineConstants =
                                RESOLVE_CONTACT_ONLY.iter().map(|&(k, v)| (k.to_owned(), v)).collect();
                            naga::back::pipeline_constants::process_overrides(
                                &rmod,
                                &rinfo,
                                Some((naga::ShaderStage::Compute, &ep.name)),
                                &map,
                            )
                            .unwrap();
                            if !filterable {
                                assert_eq!(
                                    crate::shader_limits::tests::spirv_dynamic_buffer_vector_chains(&rmod, &rinfo, &ep.name),
                                    0
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
