const CONTACT_JOB_FRESH: u32 = 1u;
const CONTACT_JOB_DENSE: u32 = 2u;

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

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let dense = (job.flags & CONTACT_JOB_DENSE) != 0u;
    let shift = select(0u, (job.flags >> 8u) & 15u, dense);
    let pitch = select(64u, (job.flags >> 16u) & 0xffffu, dense);
    let chunk_side = min(pitch, 64u);
    let grid = max(chunk_side, 8u) >> 3u;
    let bx = wg.y & (grid - 1u);
    let by = wg.y >> countTrailingZeros(grid);
    let lx = (bx << 3u) + lid.x;
    let ly = (by << 3u) + lid.y;
    if dense && (lx >= chunk_side || ly >= chunk_side) {
        return;
    }
    let base = select(job.slot_idx * 4096u, job.slot_idx, dense);
    let pidx = base + ly * pitch + lx;
    let fresh = (job.flags & CONTACT_JOB_FRESH) != 0u;
    let min_x = job.clip_min & 0xffffu;
    let min_y = job.clip_min >> 16u;
    let max_x = job.clip_max & 0xffffu;
    let max_y = job.clip_max >> 16u;
    if lx < min_x || lx >= max_x || ly < min_y || ly >= max_y {
        if fresh {
            stroke_buf[pidx] = 0.0;
        }
        return;
    }
    var c = 0.0;
    if !fresh {
        c = stroke_buf[pidx];
        if c >= 1.0 {
            return;
        }
    }
    let start_c = c;
    let step = 1u << shift;
    let start = vec2<u32>(job.origin_x + (lx << shift), job.origin_y + (ly << shift));
    let extent = vec2<i32>(style.canvas_opacity.xy);
    let cell = vec2<f32>(clamp(extent - vec2<i32>(start), vec2<i32>(0), vec2<i32>(i32(step))));
    let world = vec2<f32>(start) + 0.5 * cell;
    let selected = brush_selection_at(world);
    if selected <= 0.0 {
        if fresh {
            stroke_buf[pidx] = 0.0;
        }
        return;
    }
    let tooth = contact_paper(world);
    let field = contact_field_with_paper(world, tooth);
    let skip_tag = preview_skip_tag(world, 0u);
    var held = ContactJoin(vec2<f32>(0.0), 0.0);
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
        let requested = contact_selected_alpha(dab, coverage, selected);
        let share = contact_uniform_share(dab, requested, footprint.y, selected);
        c = contact_coverage_advance(c, share);
        if c >= 1.0 {
            c = 1.0;
            break;
        }
    }
    if fresh || c != start_c {
        stroke_buf[pidx] = c;
    }
}
