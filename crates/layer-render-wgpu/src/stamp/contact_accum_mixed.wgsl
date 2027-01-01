const CONTACT_JOB_FRESH: u32 = 1u;
const CONTACT_JOB_DENSE: u32 = 2u;
const CONTACT_JOB_HAS_BASE: u32 = 4u;
const CONTACT_JOB_BASE_U8: u32 = 8u;

struct ContactSlotJob {
    origin_x: u32,
    origin_y: u32,
    slot_idx: u32,
    flags: u32,
    clip_min: u32,
    clip_max: u32,
    dab_start: u32,
    dab_count: u32,
}

@group(0) @binding(0) var<uniform> style: Style;
@group(2) @binding(0) var<storage, read_write> stroke_buf: array<f32>;
@group(2) @binding(1) var<storage, read> jobs: array<ContactSlotJob>;
@group(2) @binding(2) var<storage, read> dabs: array<Dab>;
@group(2) @binding(3) var base_tex: texture_2d<f32>;

fn mixed_deposit_encoded() -> bool {
    return (u32(style.render_mode.x) & BLEND_PERCEPTUAL) != 0u;
}

fn mixed_deposit_paint(paint: vec4<f32>) -> vec4<f32> {
    if mixed_deposit_encoded() {
        return working_encode(paint);
    }
    return paint;
}

fn mixed_stored_paint(paint: vec4<f32>) -> vec4<f32> {
    if mixed_deposit_encoded() {
        return working_decode(paint);
    }
    return paint;
}

fn mixed_stroke_increment(previous: f32, next: f32) -> f32 {
    let opacity = style.canvas_opacity.z;
    return clamp(working_ratio(opacity * (next - previous), 1.0 - opacity * previous), 0.0, 1.0);
}

fn mixed_source_over(destination: vec4<f32>, source_color: vec3<f32>, source_alpha: f32) -> vec4<f32> {
    let da = destination.a;
    return vec4<f32>(
        destination.rgb * (1.0 - source_alpha) + source_color * source_alpha,
        source_alpha + da * (1.0 - source_alpha),
    );
}

fn mixed_grouped_deposit(result: vec4<f32>, background: vec4<f32>, pigment: vec3<f32>, alpha: f32) -> vec4<f32> {
    let opacity = style.canvas_opacity.z;
    if opacity <= 0.0 {
        return result;
    }
    let source = vec4<f32>(pigment, 1.0);
    return mix(result, background * (1.0 - opacity) + source * opacity, alpha);
}

fn load_contact_base(p: vec2<i32>, base_u8: bool) -> vec4<f32> {
    let raw = textureLoad(base_tex, p, 0);
    if !base_u8 {
        return raw;
    }
    if raw.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let rgb = sdr_decode(clamp(raw.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), WORKING_SPACE);
    return vec4<f32>(rgb * raw.a, raw.a);
}

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let dense = (job.flags & CONTACT_JOB_DENSE) != 0u;
    let fresh = (job.flags & CONTACT_JOB_FRESH) != 0u;
    let has_base = (job.flags & CONTACT_JOB_HAS_BASE) != 0u;
    let base_u8 = (job.flags & CONTACT_JOB_BASE_U8) != 0u;
    let bx = wg.y & 7u;
    let by = wg.y >> 3u;
    let lx = (bx << 3u) + lid.x;
    let ly = (by << 3u) + lid.y;
    let pitch = select(64u, 256u, dense);
    let base = select(job.slot_idx * 4096u, job.slot_idx, dense);
    let pidx = (base + ly * pitch + lx) * 5u;
    let min_x = job.clip_min & 0xffffu;
    let min_y = job.clip_min >> 16u;
    let max_x = job.clip_max & 0xffffu;
    let max_y = job.clip_max >> 16u;
    let world_u = vec2<u32>(job.origin_x + lx, job.origin_y + ly);
    let extent_u = vec2<u32>(style.canvas_opacity.xy);
    let in_extent = world_u.x < extent_u.x && world_u.y < extent_u.y;
    let page_p = vec2<i32>(i32((job.origin_x & 255u) + lx), i32((job.origin_y & 255u) + ly));
    let grouped = style.canvas_opacity.z < 1.0;

    if lx < min_x || lx >= max_x || ly < min_y || ly >= max_y || !in_extent {
        if fresh {
            var b = vec4<f32>(0.0);
            if has_base && in_extent {
                b = load_contact_base(page_p, base_u8);
            }
            stroke_buf[pidx] = b.r;
            stroke_buf[pidx + 1u] = b.g;
            stroke_buf[pidx + 2u] = b.b;
            stroke_buf[pidx + 3u] = b.a;
            stroke_buf[pidx + 4u] = 0.0;
        }
        return;
    }

    var result = vec4<f32>(0.0);
    var c = 0.0;
    var base_loaded = false;
    var base_linear = vec4<f32>(0.0);
    if fresh {
        if has_base {
            base_linear = load_contact_base(page_p, base_u8);
            base_loaded = true;
        }
        result = base_linear;
        c = 0.0;
    } else {
        result = vec4<f32>(
            stroke_buf[pidx],
            stroke_buf[pidx + 1u],
            stroke_buf[pidx + 2u],
            stroke_buf[pidx + 3u],
        );
        c = stroke_buf[pidx + 4u];
        if !grouped && c >= 1.0 {
            return;
        }
    }

    let world = vec2<f32>(f32(world_u.x) + 0.5, f32(world_u.y) + 0.5);
    let selected = brush_selection_at(world);
    if selected <= 0.0 {
        if fresh {
            stroke_buf[pidx] = result.r;
            stroke_buf[pidx + 1u] = result.g;
            stroke_buf[pidx + 2u] = result.b;
            stroke_buf[pidx + 3u] = result.a;
            stroke_buf[pidx + 4u] = 0.0;
        }
        return;
    }

    var background = vec4<f32>(0.0);
    if grouped && has_base {
        if !base_loaded {
            base_linear = load_contact_base(page_p, base_u8);
        }
        background = mixed_deposit_paint(base_linear);
    }

    let start_c = c;
    let start_result = result;
    let tooth = contact_paper(world);
    let field = contact_field_with_paper(world, tooth);
    let skip_tag = preview_skip_tag(world, 0u);
    var held = ContactJoin(vec2<f32>(0.0), 0.0);
    var deposited = false;

    for (var offset = 0u; offset < job.dab_count; offset += 1u) {
        let dab = dabs[job.dab_start + offset];
        let skipped = preview_skips(dab, world, skip_tag);
        if skipped && !CONTACT_COPIES {
            continue;
        }
        held = contact_join_footprint(dab, world, field, 0.0, true, selected, skipped, offset, held);
        if contact_join_continues(job.dab_start, offset, job.dab_count) {
            continue;
        }
        let footprint = held.footprint;
        let coverage = footprint.x;
        if coverage <= 0.0 {
            continue;
        }
        let uniform_changing = dab.texture_sign.x == 3.0;
        let requested = contact_selected_alpha(dab, coverage, selected);
        let q = contact_uniform_share(dab, requested, footprint.y, selected);
        var source_alpha = q;
        if grouped {
            c = contact_coverage_advance(c, source_alpha);
        } else {
            let next_c = contact_coverage_advance(c, q);
            source_alpha = mixed_stroke_increment(c, next_c);
            c = next_c;
        }
        if source_alpha > 0.0 {
            if uniform_changing && deposited {
                result = mixed_stored_paint(result);
                deposited = false;
            }
            if !deposited {
                deposited = true;
                result = mixed_deposit_paint(result);
            }
            if grouped {
                result = mixed_grouped_deposit(result, background, dab.color.rgb, source_alpha);
            } else {
                result = mixed_source_over(result, dab.color.rgb, source_alpha);
            }
            if uniform_changing {
                result = mixed_stored_paint(result);
                deposited = false;
            }
        }
        if !grouped && c >= 1.0 {
            c = 1.0;
            break;
        }
    }
    if deposited {
        result = mixed_stored_paint(result);
    }
    if fresh || c != start_c || any(result != start_result) {
        stroke_buf[pidx] = result.r;
        stroke_buf[pidx + 1u] = result.g;
        stroke_buf[pidx + 2u] = result.b;
        stroke_buf[pidx + 3u] = result.a;
        stroke_buf[pidx + 4u] = c;
    }
}
