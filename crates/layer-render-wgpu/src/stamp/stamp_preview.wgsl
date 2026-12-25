struct PreviewParams {
    bounds: vec4<f32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_tone: vec4<f32>,
    contact_params: vec4<f32>,
    params_f: vec4<f32>,
    params_u: vec4<u32>,
}

struct PreviewDab {
    c_ax: vec4<f32>,
    ay_packed: vec4<u32>,
    extra: vec4<f32>,
    grain_xform: vec4<f32>,
    grain_lod: vec4<f32>,
    post: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: PreviewParams;
@group(0) @binding(1) var<storage, read> dabs: array<PreviewDab>;
@group(0) @binding(2) var<storage, read> extents: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> output: array<u32>;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(1) var grain_tex: texture_2d<f32>;
@group(1) @binding(2) var tip_sampler: sampler;
@group(1) @binding(3) var grain_sampler: sampler;

const PREVIEW_HAS_GRAIN: u32 = 1u;
const PREVIEW_PER_STROKE_GRAIN: u32 = 2u;
const PREVIEW_INVERT_GRAIN: u32 = 4u;
const PREVIEW_NO_AA: u32 = 8u;
const PREVIEW_SHAPE_ONLY: u32 = 16u;
const PREVIEW_MOVING_GRAIN: u32 = 32u;

fn sample_preview_grain_at(uv: vec2<f32>, lod: f32, invert: bool) -> f32 {
    let raw = textureSampleLevel(grain_tex, grain_sampler, uv, lod).r;
    return adjust_grain(raw, params.grain_tone.x, params.grain_tone.y, invert);
}

@compute @workgroup_size(64)
fn stamp(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params.params_u.x;
    let height = params.params_u.y;
    let columns = width / 4u;
    if id.x >= columns || id.y >= height {
        return;
    }
    let count = params.params_u.z;
    let rule = params.params_u.w & 7u;
    let flags = (params.params_u.w >> 3u) & 63u;
    let grain_mode = (params.params_u.w >> 9u) & 63u;
    let tip_flags = (flags & PREVIEW_NO_AA) | (((params.params_u.w >> 15u) & 3u) << 6u);
    let has_grain = (flags & PREVIEW_HAS_GRAIN) != 0u;
    let per_stroke_grain = (flags & PREVIEW_PER_STROKE_GRAIN) != 0u;
    let invert_grain = (flags & PREVIEW_INVERT_GRAIN) != 0u;
    let shape_only = (flags & PREVIEW_SHAPE_ONLY) != 0u;
    let moving_grain = (flags & PREVIEW_MOVING_GRAIN) != 0u;
    let strength = params.params_f.x;
    let stroke_opacity = params.params_f.z;
    let stroke_grain_depth = params.params_f.w;
    let ordered = (tip_flags & 64u) != 0u;
    let is_contact = !ordered && (grain_mode & 31u) == GRAIN_MODE_CONTACT;

    var packed = 0u;
    for (var sample = 0u; sample < 4u; sample += 1u) {
        let pixel = vec2<u32>(id.x * 4u + sample, id.y);
        let world = mix(
            params.bounds.xy,
            params.bounds.zw,
            (vec2<f32>(pixel) + 0.5) / vec2<f32>(f32(width), f32(height)),
        );
        var grain_canvas = 1.0;
        if (has_grain && !moving_grain) || per_stroke_grain {
            grain_canvas = sample_preview_grain_at(
                canvas_grain_uv(world, params.grain_tile, params.grain_axes),
                params.params_f.y,
                invert_grain,
            );
        }
        var paper_q = 0.0;
        let paper_p = params.contact_params.w;
        if !shape_only && has_grain && paper_p > 0.0 {
            paper_q = sample_paper_tooth(vec2<f32>(pixel) + 0.5, paper_p);
        }
        var alpha = 0.0;
        for (var i = 0u; i < count; i += 1u) {
            let ext = extents[i];
            if any(world < ext.xy) || any(world > ext.zw) {
                continue;
            }
            let dab = dabs[i];
            let ax = dab.c_ax.zw;
            let ay = vec2<f32>(bitcast<f32>(dab.ay_packed.x), bitcast<f32>(dab.ay_packed.y));
            let d = world - dab.c_ax.xy;
            let loc = vec2<f32>(dot(d, ax), dot(d, ay));
            let fade = vec2<f32>(dab.extra.w, bitcast<f32>(dab.ay_packed.w));
            var tip = eval_tip_flags(loc, dab.extra.x, dab.extra.y, tip_flags);
            if !ordered { tip *= clamp(1.0 - dot(d, fade), 0.0, 1.0); }
            if tip <= 0.0 {
                continue;
            }
            if shape_only {
                let w = tip * strength;
                if rule == 1u || rule == 2u {
                    alpha = max(alpha, w);
                } else {
                    alpha = alpha + (1.0 - alpha) * w;
                }
            } else {
                var m = tip;
                var top = 1.0;
                if has_grain {
                    var g = grain_canvas;
                    if moving_grain {
                        let uv = dab_grain_uv(d, dab.grain_xform, vec2<f32>(0.0), dab.grain_lod.yz);
                        g = sample_preview_grain_at(uv, dab.grain_lod.x, invert_grain);
                    }
                    let gt = eval_grain_mode(
                        tip, g, dab.extra.z, dab.post.x, dab.post.y, params.contact_params, paper_q, grain_mode, ordered,
                    );
                    m = gt.x;
                    top = gt.y;
                }
                if ordered && m > 0.0 {
                    m = post_ordered_mask(loc.y, m, dab.extra.x, dab.grain_lod.w, dab.post.xyz, false);
                }
                if m <= 0.0 {
                    continue;
                }
                let fc = unpack2x16unorm(dab.ay_packed.z);
                alpha = step_scalar_contact(rule, alpha, fc.x * m, fc.y, top, has_grain && is_contact);
            }
        }
        let is_normal = u32(params.grain_tone.z) == 7u;
        if !is_normal {
            alpha = preview_second(alpha, pixel);
        }
        if !shape_only && per_stroke_grain && alpha > 0.0 {
            alpha = apply_grain_mode(alpha, grain_canvas, stroke_grain_depth, grain_mode);
        }
        if is_normal {
            alpha = preview_second(alpha, pixel);
        }
        let final_a = select(alpha * stroke_opacity, alpha, shape_only);
        packed |= u32(round(clamp(final_a, 0.0, 1.0) * 255.0)) << (sample * 8u);
    }
    output[id.y * columns + id.x] = packed;
}
