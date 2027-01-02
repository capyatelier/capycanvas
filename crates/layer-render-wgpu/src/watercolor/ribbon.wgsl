const RIBBON_MAX_CELLS: u32 = 1536u;
const RIBBON_MAX_GEOM: u32 = 4096u;
const RIBBON_MAX_SPANS: u32 = 48u;
const RIBBON_MAX_TILES: u32 = 16u;

struct RibbonSpanMeta {
    dab_info: vec4<u32>,
    body_box: vec4<i32>,
    block_box: vec4<i32>,
    support_tiles: vec4<u32>,
}

struct RibbonMeta {
    info: vec4<u32>,
    bbox: vec4<i32>,
    block_grid: vec4<i32>,
    tile_grid: vec4<i32>,
    tile_slots: array<vec4<u32>, 4>,
    spans: array<RibbonSpanMeta, RIBBON_MAX_SPANS>,
    dabs: array<Dab, RIBBON_MAX_SPANS>,
}

struct RibbonLive {
    state: vec4<f32>,
    pops: vec4<f32>,
    dep: vec4<f32>,
    aux: vec4<u32>,
}

struct RibbonStatic {
    meta0: vec4<u32>,
    meta1: vec4<u32>,
}

struct RibbonCells {
    resume_span: u32,
    pad0: u32,
    free_water: vec2<u32>,
    any_water: vec2<u32>,
    pad1: vec2<u32>,
    tile_reach_dirty: array<u32, RIBBON_MAX_TILES>,
    tile_topo_dirty: array<u32, RIBBON_MAX_TILES>,
    tile_dry_wake: array<u32, RIBBON_MAX_TILES>,
    dirty: array<u32, RIBBON_MAX_CELLS>,
    live: array<RibbonLive, RIBBON_MAX_CELLS>,
    stat: array<RibbonStatic, RIBBON_MAX_CELLS>,
}

struct RibbonGeom {
    v0: vec4<f32>,
    v1: vec4<f32>,
    v2: vec4<u32>,
}

struct RibbonTmp {
    state_tmp: vec4<f32>,
    dep_tmp: vec4<f32>,
    flux_b: vec4<u32>,
    disp: vec4<f32>,
}

@group(0) @binding(67) var<storage, read_write> ribbon_cells_rw: RibbonCells;
@group(0) @binding(68) var<storage, read> ribbon_cells_ro: RibbonCells;
@group(0) @binding(69) var<storage, read_write> ribbon_geom_rw: array<RibbonGeom>;
@group(0) @binding(70) var<storage, read> ribbon_geom_ro: array<RibbonGeom>;
@group(0) @binding(71) var<storage, read_write> ribbon_tmp_rw: array<RibbonTmp>;
@group(0) @binding(72) var<uniform> ribbon_meta: RibbonMeta;

var<workgroup> wg_limbs: array<u32, 130>;
var<workgroup> wg_brush: BrushRecord;
var<workgroup> wg_dab: Dab;
var<workgroup> wg_span: RibbonSpanMeta;
var<workgroup> wg_cur_masks: vec4<u32>;
var<workgroup> wg_ribbon_flags: atomic<u32>;
var<workgroup> wg_ribbon_rel_max: atomic<u32>;
var<workgroup> wg_block_masks: array<vec2<u32>, 3>;
var<workgroup> wg_shear_scale: array<vec4<f32>, 2>;
var<workgroup> wg_brush_sat: f32;
var<workgroup> wg_u_scalar: u32;
var<workgroup> wg_u_water: vec4<u32>;
var<workgroup> wg_tile_sb: array<vec3<f32>, 4>;
var<workgroup> wg_tile_sa: array<vec3<f32>, 4>;

fn ribbon_vec4_u32_at(v: vec4<u32>, k: u32) -> u32 {
    return select(select(v.x, v.y, k == 1u), select(v.z, v.w, k == 3u), k >= 2u);
}

fn ribbon_tile_slot(tile_idx: u32) -> u32 {
    return ribbon_vec4_u32_at(ribbon_meta.tile_slots[tile_idx >> 2u], tile_idx & 3u);
}

fn ribbon_lookup_tile_idx(tile: vec2<i32>) -> u32 {
    let rel = tile - ribbon_meta.tile_grid.xy;
    if rel.x < 0 || rel.y < 0 || rel.x >= ribbon_meta.tile_grid.z || rel.y >= ribbon_meta.tile_grid.w {
        return 0xffu;
    }
    return u32(rel.y * ribbon_meta.tile_grid.z + rel.x);
}

fn ribbon_cell_index(global: vec2<i32>) -> i32 {
    let rel = global - ribbon_meta.bbox.xy;
    if rel.x < 0 || rel.y < 0 || rel.x >= ribbon_meta.bbox.z || rel.y >= ribbon_meta.bbox.w {
        return -1;
    }
    return rel.y * ribbon_meta.bbox.z + rel.x;
}

fn ribbon_block_bit(b: u32, m: vec2<u32>) -> bool {
    let word = select(m.x, m.y, (b & 32u) != 0u);
    return ((word >> (b & 31u)) & 1u) != 0u;
}

fn ribbon_block_set(b: u32, m: vec2<u32>) -> vec2<u32> {
    let hi = (b & 32u) != 0u;
    let bit = 1u << (b & 31u);
    return vec2<u32>(m.x | select(bit, 0u, hi), m.y | select(0u, bit, hi));
}

fn ribbon_block_of_global(global: vec2<i32>) -> i32 {
    let blk = (global >> vec2<u32>(3u)) - ribbon_meta.block_grid.xy;
    if blk.x < 0 || blk.y < 0 || blk.x >= ribbon_meta.block_grid.z || blk.y >= ribbon_meta.block_grid.w {
        return -1;
    }
    return blk.y * ribbon_meta.block_grid.z + blk.x;
}

fn ribbon_geom_index(global: vec2<i32>) -> i32 {
    let bb = wg_span.body_box;
    let rel = global - ribbon_meta.bbox.xy - bb.xy;
    if rel.x < 0 || rel.y < 0 || rel.x >= bb.z || rel.y >= bb.w {
        return -1;
    }
    return i32(wg_span.dab_info.x) + rel.y * bb.z + rel.x;
}

fn ribbon_within_dab(i: u32, pos: vec2<f32>, suction: bool) -> bool {
    if ribbon_meta.dabs[i].rate.z <= 0.0 { return false; }
    let p = ribbon_meta.dabs[i].pos;
    let r = pos - p.xy;
    if suction && length(r) <= p.w { return true; }
    let sweep = vec2<f32>(ribbon_meta.dabs[i].motion.w, ribbon_meta.dabs[i].abs_col.w);
    let t = clamp(-dot(r, sweep) / max(dot(sweep, sweep), 1e-20), 0.0, 1.0);
    return length(r + t * sweep) <= p.z;
}

fn ribbon_within_dab_wg(pos: vec2<f32>, suction: bool) -> bool {
    if wg_dab.rate.z <= 0.0 { return false; }
    let p = wg_dab.pos;
    let r = pos - p.xy;
    if suction && length(r) <= p.w { return true; }
    let sweep = vec2<f32>(wg_dab.motion.w, wg_dab.abs_col.w);
    let t = clamp(-dot(r, sweep) / max(dot(sweep, sweep), 1e-20), 0.0, 1.0);
    return length(r + t * sweep) <= p.z;
}

fn ribbon_dab_distance_buf(bslot: u32, i: u32, pos: vec2<f32>, scale: f32) -> f32 {
    let kind = u32(round(brush_records[bslot].aux_p.z));
    let g = ribbon_meta.dabs[i].geom;
    return tip_distance(kind, pos - ribbon_meta.dabs[i].pos.xy, ribbon_meta.dabs[i].chisel.xy, g.x * scale, g.y * scale, g.z);
}

fn ribbon_eval_shape_buf(bslot: u32, i: u32, pos: vec2<f32>, bump: f32) -> vec2<f32> {
    let sharp = select(brush_records[bslot].phys.w, -ribbon_meta.dabs[i].chisel.w, ribbon_meta.dabs[i].chisel.w < 0.0);
    let g = ribbon_meta.dabs[i].geom;
    if brush_records[bslot].aux_p.z == 0.0 {
        return round_teardrop(pos - ribbon_meta.dabs[i].pos.xy, ribbon_meta.dabs[i].dir.xy, g.x, g.y, g.z, g.w, bump, sharp);
    }
    let a = clamp((1.0 - ribbon_dab_distance_buf(bslot, i, pos, 1.0) + bump) * sharp, 0.0, 1.0) * min(4.0 * g.w, 1.0);
    return vec2<f32>(a);
}

fn ribbon_dab_distance_wg(pos: vec2<f32>, scale: f32) -> f32 {
    let kind = u32(round(wg_brush.aux_p.z));
    let g = wg_dab.geom;
    return tip_distance(kind, pos - wg_dab.pos.xy, wg_dab.chisel.xy, g.x * scale, g.y * scale, g.z);
}

fn ribbon_share(selected: f32, pos: vec2<f32>) -> f32 {
    if selected <= 0.0 || wg_brush.guide.w == 0.0 { return selected; }
    return selected * copy_share(wg_brush.guide, u32(round(wg_brush.aux_p.z)), wg_dab, pos);
}

fn add_wg_limb(entry: u32, value: f32) {
    let bits = bitcast<u32>(value);
    let exponent = (bits >> 23u) & 255u;
    let mantissa = (bits & 0x7fffffu) | select(0u, 0x800000u, exponent != 0u);
    if mantissa == 0u || exponent == 255u { return; }
    let shift = max(exponent, 1u) - 1u;
    let offset = shift & 31u;
    let negative = (bits >> 31u) != 0u;
    var limb = shift >> 5u;
    var part = mantissa << offset;
    var rest = select(0u, mantissa >> ((32u - offset) & 31u), offset != 0u);
    loop {
        var carry = 0u;
        let at = entry * SUM_LIMBS + limb;
        if part != 0u {
            let prev = wg_limbs[at];
            if negative {
                wg_limbs[at] = prev - part;
                carry = u32(prev < part);
            } else {
                wg_limbs[at] = prev + part;
                carry = u32(prev > 0xffffffffu - part);
            }
        }
        part = rest + carry;
        rest = 0u;
        limb += 1u;
        if part == 0u || limb == SUM_LIMBS { break; }
    }
}

fn take_wg_limb(entry: u32) -> f32 {
    let base = entry * SUM_LIMBS;
    let sign = wg_limbs[base + SUM_LIMBS - 1u] & 0x80000000u;
    var lower_nonzero = false;
    var top = 0u;
    for (var i = 0u; i < SUM_LIMBS; i += 1u) {
        let raw = wg_limbs[base + i];
        let v = select(raw, select(0u - raw, ~raw, lower_nonzero), sign != 0u);
        wg_limbs[base + i] = v;
        if v != 0u { top = i; }
        lower_nonzero = lower_nonzero || raw != 0u;
    }
    var out = 0.0;
    if top == 0u && wg_limbs[base] < 0x800000u {
        out = bitcast<f32>(sign | wg_limbs[base]);
    } else {
        let highest_bit = top * 32u + 31u - countLeadingZeros(wg_limbs[base + top]);
        if highest_bit > 276u {
            out = bitcast<f32>(sign | 0x7f800000u);
        } else {
            let discarded = highest_bit - 23u;
            let index = discarded >> 5u;
            let offset = discarded & 31u;
            var significand = wg_limbs[base + index] >> offset;
            if offset != 0u { significand |= wg_limbs[base + index + 1u] << (32u - offset); }
            var round_up = false;
            if discarded != 0u {
                let guard_bit = discarded - 1u;
                let guard_index = guard_bit >> 5u;
                let guard_mask = 1u << (guard_bit & 31u);
                var sticky = wg_limbs[base + guard_index] & (guard_mask - 1u);
                for (var i = 0u; i < guard_index; i += 1u) { sticky |= wg_limbs[base + i]; }
                round_up = (wg_limbs[base + guard_index] & guard_mask) != 0u
                    && (sticky != 0u || (significand & 1u) != 0u);
            }
            let exponent = (highest_bit - 22u) << 23u;
            out = bitcast<f32>(sign | (exponent + (significand & 0x7fffffu) + u32(round_up)));
        }
    }
    for (var i = 0u; i < SUM_LIMBS; i += 1u) {
        wg_limbs[base + i] = 0u;
    }
    return out;
}

fn ribbon_tree8_f32() -> f32 {
    let s0 = wg_dw[0] + wg_dw[4];
    let s1 = wg_dw[1] + wg_dw[5];
    let s2 = wg_dw[2] + wg_dw[6];
    let s3 = wg_dw[3] + wg_dw[7];
    return (s0 + s2) + (s1 + s3);
}

fn ribbon_tree8_dp() -> vec3<f32> {
    let s0 = wg_dp[0] + wg_dp[4];
    let s1 = wg_dp[1] + wg_dp[5];
    let s2 = wg_dp[2] + wg_dp[6];
    let s3 = wg_dp[3] + wg_dp[7];
    return (s0 + s2) + (s1 + s3);
}

fn ribbon_tree8_dpt() -> vec3<f32> {
    let s0 = wg_dpt[0] + wg_dpt[4];
    let s1 = wg_dpt[1] + wg_dpt[5];
    let s2 = wg_dpt[2] + wg_dpt[6];
    let s3 = wg_dpt[3] + wg_dpt[7];
    return (s0 + s2) + (s1 + s3);
}

fn ribbon_swept_body(bslot: u32, i: u32, pixel: vec2<f32>, bump: f32, sweep: vec2<f32>, half_width: f32, is_midpoint: bool) -> vec3<f32> {
    let distance = length(sweep);
    if is_midpoint || distance <= 0.5 * max(half_width, 0.25) {
        let mid = ribbon_eval_shape_buf(bslot, i, pixel + 0.5 * sweep, bump);
        return vec3<f32>(mid, mid.x);
    }
    let centre = ribbon_meta.dabs[i].pos.xy;
    let bound = length(vec2<f32>(half_width + 0.3 / SCALE, ribbon_meta.dabs[i].geom.y));
    let radius = max(0.5, bound) * (1.1 + abs(bump)) + 0.5;
    let direction = sweep / distance;
    let relative = centre - pixel;
    let along = dot(relative, direction);
    let across = dot(relative, vec2<f32>(-direction.y, direction.x));
    if abs(across) >= radius { return vec3<f32>(0.0); }
    let span = sqrt(max(radius * radius - across * across, 0.0));
    let lo = max(0.0, along - span);
    let hi = min(distance, along + span);
    if hi <= lo { return vec3<f32>(0.0); }
    let count = max(1u, u32(ceil((hi - lo) / max(0.5 * half_width, 0.25))));
    let step = (hi - lo) / f32(count);
    var sum = vec2<f32>(0.0);
    var peak = 0.0;
    for (var k = 0u; k < count; k++) {
        let a = ribbon_eval_shape_buf(bslot, i, pixel + (lo + (f32(k) + 0.5) * step) * direction, bump);
        sum += a;
        peak = max(peak, a.x);
    }
    return vec3<f32>(sum * (step / distance), peak);
}

fn ribbon_swept_tip(bslot: u32, i: u32, pixel: vec2<f32>, bump: f32, sweep: vec2<f32>, half_width: f32) -> f32 {
    let distance = length(sweep);
    let press_k = min(4.0 * ribbon_meta.dabs[i].geom.w, 1.0);
    if distance <= 0.5 * max(half_width, 0.25) {
        return clamp((1.0 - ribbon_dab_distance_buf(bslot, i, pixel + 0.5 * sweep, 1.0) + bump) * 4.0, 0.0, 1.0) * press_k;
    }
    let centre = ribbon_meta.dabs[i].pos.xy;
    let bound = length(vec2<f32>(half_width + 0.3 / SCALE, ribbon_meta.dabs[i].geom.y));
    let radius = max(0.5, bound) * (1.1 + abs(bump)) + 0.5;
    let direction = sweep / distance;
    let relative = centre - pixel;
    let along = dot(relative, direction);
    let across = dot(relative, vec2<f32>(-direction.y, direction.x));
    if abs(across) >= radius { return 0.0; }
    let span = sqrt(max(radius * radius - across * across, 0.0));
    let lo = max(0.0, along - span);
    let hi = min(distance, along + span);
    if hi <= lo { return 0.0; }
    let count = max(1u, u32(ceil((hi - lo) / max(0.5 * half_width, 0.25))));
    let step = (hi - lo) / f32(count);
    var sum = 0.0;
    for (var k = 0u; k < count; k++) {
        let pos = pixel + (lo + (f32(k) + 0.5) * step) * direction;
        sum += clamp((1.0 - ribbon_dab_distance_buf(bslot, i, pos, 1.0) + bump) * 4.0, 0.0, 1.0) * press_k;
    }
    return sum * (step / distance);
}

fn ribbon_tight_body_hit(bslot: u32, i: u32, sweep: vec2<f32>, centre: vec2<f32>) -> bool {
    let kind = u32(round(brush_records[bslot].aux_p.z));
    let g = ribbon_meta.dabs[i].geom;
    let r0 = centre - ribbon_meta.dabs[i].pos.xy;
    let m = 1.0 + 0.075 + 0.5 * abs(brush_records[bslot].char_p.z * (1.5 - 0.5 * g.w)) + 1e-4;
    if kind == 0u {
        let a0 = ribbon_meta.dabs[i].dir.xy;
        let a1 = ribbon_meta.dabs[i].chisel.xy;
        let rb_safe = max(g.x, 1e-4);
        let rb085_safe = max(0.85 * g.x, 1e-4);
        let lp_safe = max(g.y, 1e-4);
        let h0 = 4.0 * (abs(a0.x) + abs(a0.y));
        if round_teardrop_box_hit(r0, a0, h0, dot(sweep, a0), -sweep.x * a0.y + sweep.y * a0.x, g.x, rb_safe, rb085_safe, lp_safe, g.z, m) {
            return true;
        }
        if any(a0 != a1) {
            let h1 = 4.0 * (abs(a1.x) + abs(a1.y));
            return round_teardrop_box_hit(r0, a1, h1, dot(sweep, a1), -sweep.x * a1.y + sweep.y * a1.x, g.x, rb_safe, rb085_safe, lp_safe, g.z, m);
        }
        return false;
    }
    let a0 = ribbon_meta.dabs[i].chisel.xy;
    let h0 = 4.0 * (abs(a0.x) + abs(a0.y));
    let u_sw = dot(sweep, a0);
    let t_sw = -sweep.x * a0.y + sweep.y * a0.x;
    let u0 = dot(r0, a0);
    let t0 = -r0.x * a0.y + r0.y * a0.x;
    let u_lo = u0 - h0 + min(0.0, u_sw);
    let u_hi = u0 + h0 + max(0.0, u_sw);
    let t_lo = t0 - h0 + min(0.0, t_sw);
    let t_hi = t0 + h0 + max(0.0, t_sw);
    let uv = vec2<f32>(max(0.0, max(u_lo, -u_hi)), max(0.0, max(t_lo, -t_hi))) / max(vec2<f32>(g.y, g.x), vec2<f32>(0.25 / SCALE));
    var d_min = sqrt(dot(uv, uv));
    if kind == 1u {
        let sq = uv * uv;
        d_min = sqrt(sqrt(dot(sq, sq)));
    } else if kind == 4u {
        let sum = dot(uv * uv, sqrt(uv));
        d_min = select(0.0, pow(sum, 0.4), sum > 0.0);
    }
    return d_min < m;
}

@compute @workgroup_size(8, 8)
fn ribbon_gather(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if group.x == 0u && group.y == 0u {
        if lane < RIBBON_MAX_TILES {
            ribbon_cells_rw.tile_reach_dirty[lane] = 0u;
            ribbon_cells_rw.tile_topo_dirty[lane] = 0u;
            ribbon_cells_rw.tile_dry_wake[lane] = 0u;
        }
        let total_cells = u32(ribbon_meta.bbox.z * ribbon_meta.bbox.w);
        for (var c = lane; c < total_cells; c += 64u) {
            ribbon_cells_rw.dirty[c] = 0u;
        }
        let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
        if lane == 0u {
            ribbon_cells_rw.resume_span = 0u;
            let stride = flag_stride_ro();
            var free_m = vec2<u32>(0u);
            var any_m = vec2<u32>(0u);
            for (var b = 0u; b < blocks; b += 1u) {
                let bx = ribbon_meta.block_grid.x + i32(b % u32(ribbon_meta.block_grid.z));
                let by = ribbon_meta.block_grid.y + i32(b / u32(ribbon_meta.block_grid.z));
                let g = vec2<i32>(bx * 8, by * 8);
                let tile = g / SLOT;
                let tidx = ribbon_lookup_tile_idx(tile);
                if tidx != 0xffu {
                    let slot = ribbon_tile_slot(tidx);
                    if slot != MISSING {
                        let local = g - tile * SLOT;
                        let blk = (u32(local.y >> 3) << 3u) | u32(local.x >> 3);
                        let word = blk >> 5u;
                        let bit = 1u << (blk & 31u);
                        if (tile_flags_ro[(4u + word) * stride + slot] & bit) != 0u {
                            free_m = ribbon_block_set(b, free_m);
                        }
                        if (tile_flags_ro[(6u + word) * stride + slot] & bit) != 0u {
                            any_m = ribbon_block_set(b, any_m);
                        }
                    }
                }
            }
            ribbon_cells_rw.free_water = free_m;
            ribbon_cells_rw.any_water = any_m;
        }
    }
    let rx = i32(id.x);
    let ry = i32(id.y);
    if rx >= ribbon_meta.bbox.z || ry >= ribbon_meta.bbox.w { return; }
    let c = u32(ry * ribbon_meta.bbox.z + rx);
    let global = ribbon_meta.bbox.xy + vec2<i32>(rx, ry);
    let tile = global / SLOT;
    let tidx = ribbon_lookup_tile_idx(tile);
    var slot = MISSING;
    if tidx != 0xffu && global.x >= 0 && global.y >= 0 {
        slot = ribbon_tile_slot(tidx);
    }
    if slot == MISSING {
        ribbon_cells_rw.live[c] = RibbonLive(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<u32>(0u));
        ribbon_cells_rw.stat[c] = RibbonStatic(vec4<u32>(0u), vec4<u32>(0u, MISSING, 0xffu, 0u));
        return;
    }
    let local = global - tile * SLOT;
    let at = padded(slot) + local;
    let lxy = textureLoad(link, at, 0).xy;
    let st = textureLoad(state_in, at, 0);
    let pops = textureLoad(pops_in, at, 0);
    let dep = textureLoad(dep_in, at, 0);
    let word = textureLoad(words_in, at, 0).x;
    let dcov = textureLoad(dry_cov_in, at, 0).xy;
    let hold_v = textureLoad(hold_in, at, 0).x;
    let bslot = ribbon_meta.info.x;
    let pos = vec2<f32>(global);
    let bxy = (pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);
    let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
    let sel_frac = eval_sel_frac(global);
    let sel_mask = eval_sel_mask(global);
    let slot_local = (slot << 12u) | (u32(local.y) << 6u) | u32(local.x);
    ribbon_cells_rw.live[c] = RibbonLive(st, pops, dep, vec4<u32>(word, dcov.x, dcov.y, bitcast<u32>(hold_v)));
    ribbon_cells_rw.stat[c] = RibbonStatic(
        vec4<u32>(lxy.x, lxy.y, bitcast<u32>(blot), bitcast<u32>(sel_frac)),
        vec4<u32>(sel_mask, slot_local, tidx, 0u),
    );
}

@compute @workgroup_size(8, 8)
fn ribbon_precompute_contact(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let i = group.z;
    if i >= ribbon_meta.info.y { return; }
    let bslot = ribbon_meta.info.x;
    if group.x == 0u && group.y == 0u {
        let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
        let bw = u32(ribbon_meta.block_grid.z);
        var is_body = false;
        var is_halo = false;
        if lane < blocks && ribbon_meta.dabs[i].rate.z > 0.0 {
            let bx = i32(lane % bw);
            let by = i32(lane / bw);
            let bbox_blk = ribbon_meta.spans[i].block_box;
            if bx >= bbox_blk.x && bx <= bbox_blk.z && by >= bbox_blk.y && by <= bbox_blk.w {
                let sweep = vec2<f32>(ribbon_meta.dabs[i].motion.w, ribbon_meta.dabs[i].abs_col.w);
                let centre = vec2<f32>((ribbon_meta.block_grid.xy + vec2<i32>(bx, by)) * 8) + 3.5;
                let hit = group_contact(centre, ribbon_meta.dabs[i].pos, sweep);
                let suction = brush_records[bslot].open_wp.x < 0.5 * brush_records[bslot].tip_cap.w;
                is_body = hit.x && ribbon_tight_body_hit(bslot, i, sweep, centre);
                is_halo = !is_body && select(hit.x, hit.y, suction);
            }
        }
        wg_dw[lane] = bitcast<f32>(u32(is_body) | (u32(is_halo) << 1u));
        workgroupBarrier();
        if lane == 0u {
            var bm = vec2<u32>(0u);
            var hm = vec2<u32>(0u);
            for (var b = 0u; b < blocks; b += 1u) {
                let f = bitcast<u32>(wg_dw[b]);
                if (f & 1u) != 0u { bm = ribbon_block_set(b, bm); }
                if (f & 2u) != 0u { hm = ribbon_block_set(b, hm); }
            }
            ribbon_geom_rw[RIBBON_MAX_GEOM + i].v2 = vec4<u32>(bm.x, bm.y, hm.x, hm.y);
        }
        workgroupBarrier();
    }
    let bb = ribbon_meta.spans[i].body_box;
    let lx = i32(id.x);
    let ly = i32(id.y);
    if lx >= bb.z || ly >= bb.w { return; }
    let geom_idx = ribbon_meta.spans[i].dab_info.x + u32(ly * bb.z + lx);
    let rx = bb.x + lx;
    let ry = bb.y + ly;
    let c = u32(ry * ribbon_meta.bbox.z + rx);
    let meta0 = ribbon_cells_ro.stat[c].meta0;
    let lword = meta0.x;
    var sel_frac = bitcast<f32>(meta0.w);
    let global = ribbon_meta.bbox.xy + vec2<i32>(rx, ry);
    let cell_pos = vec2<f32>(global);
    if sel_frac > 0.0 && brush_records[bslot].guide.w != 0.0 {
        sel_frac *= copy_share(brush_records[bslot].guide, u32(round(brush_records[bslot].aux_p.z)), ribbon_meta.dabs[i], cell_pos);
    }
    if ribbon_cells_ro.stat[c].meta1.y == MISSING || (lword & LINK_ADMITTED) == 0u || sel_frac <= 0.0 || !ribbon_within_dab(i, cell_pos, false) {
        ribbon_geom_rw[geom_idx].v2.z = 0u;
        return;
    }
    let blot = bitcast<f32>(meta0.z);
    let flags = ribbon_meta.spans[i].dab_info.z;
    let is_midpoint = (flags & 4u) != 0u;
    let p_cell = height_of(lword);
    let press = ribbon_meta.dabs[i].geom.w;
    let bump = 0.15 * (p_cell - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
    let sweep = vec2<f32>(ribbon_meta.dabs[i].motion.w, ribbon_meta.dabs[i].abs_col.w);
    let half_width = ribbon_meta.dabs[i].geom.x;
    {
        let sample_weight = select(1.0 - smoothstep(1.5, 3.0, half_width), 0.0, is_midpoint);
        var shape = ribbon_swept_body(bslot, i, cell_pos, bump, sweep, half_width, is_midpoint).xy;
        var pixels = 0u;
        var tooth_mask = 1.0;
        var tooth_cov = 0.0;
        if !(sample_weight == 0.0 && all(shape == vec2<f32>(0.0))) {
            let opening = brush_records[bslot].open_wp;
            let load = opening.x / max(brush_records[bslot].tip_cap.w, 1e-6);
            let fast = 1.0 - min(1.0, ribbon_meta.dabs[i].rate.w / max(abs(ribbon_meta.dabs[i].rate.x), 1e-9));
            let has_ink = dot(brush_records[bslot].open_stock.xyz * ribbon_meta.dabs[i].abs_col.xyz + opening.yzw, vec3<f32>(1.0)) > 1e-9;
            if has_ink && (load < 0.4 || fast > 0.0) {
                let dry = 1.0 - smoothstep(0.15, 0.4, load);
                let rxc = cell_pos - ribbon_meta.dabs[i].pos.xy;
                let axis = ribbon_meta.dabs[i].dir.zw;
                let rb_s = max(half_width, 1.0 / SCALE);
                let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
                let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * ((4.0 * SCALE) / 128.0);
                let along = (ribbon_meta.dabs[i].motion.y + dot(rxc, axis)) / (2.0 * rb_s);
                let dry_var = vnoise((clamp(lat, -1.0, 1.0) * 0.5 + 0.5) * strands, 0.08 * along * strands + brush_records[bslot].aux_p.x, 0.0);
                let thr = 0.45 + 0.27 * dry - 0.2 * press;
                let height = f32(lword >> LINK_TOOTH_SHIFT) / 255.0 + 0.3 * (dry_var - 0.5);
                let transfer = smoothstep(thr - DRY_TOOTH_FEATHER, thr + DRY_TOOTH_FEATHER, height);
                let shoulder = 0.5 + (height - thr) / (2.0 * DRY_TOOTH_FEATHER);
                tooth_mask = 1.0 - max(dry, 0.2 * fast) * (1.0 - transfer);
                tooth_cov = select(0.0, clamp(mix(DRY_EDGE.x, DRY_EDGE.y, shoulder), 0.0, 1.0), load < 0.4);
            }
            if sample_weight > 0.0 {
                let compact_tip = 1.0 - smoothstep(3.0, 4.0, ribbon_meta.dabs[i].chisel.z);
                let thin_contact = 1.0 - smoothstep(1.5, 2.0, 2.0 * half_width);
                let native_weight = min(sample_weight, max(compact_tip, thin_contact));
                let unselected = brush_selection.info.y == 0u;
                let base = global * i32(CELL_PX);
                let full = unselected && in_document(base) && in_document(base + i32(CELL_PX) - 1);
                let full_sub = vec2<u32>(3u, 3u * u32(SUB_PX * SUB_PX));
                var sum = vec2<f32>(0.0);
                var selected = 0.0;
                for (var bit = 0u; bit < 16u; bit++) {
                    var sub = full_sub;
                    if !full { sub = eval_sel_subcell(base, vec2<i32>(i32(bit & 3u), i32(bit >> 2u)), unselected); }
                    if sub.x == 0u { continue; }
                    let offset = (vec2<f32>(f32(bit & 3u), f32(bit >> 2u)) - 1.5) * 0.25;
                    let contact = ribbon_swept_body(bslot, i, cell_pos + offset, bump, sweep, half_width, is_midpoint);
                    let weight = f32(sub.y);
                    sum += contact.xy * weight;
                    selected += weight;
                    pixels |= u32(round(contact.z * native_weight * f32(sub.x))) << (2u * bit);
                }
                shape = mix(shape, sum / max(selected, 1.0), sample_weight);
            }
        }
        ribbon_geom_rw[geom_idx].v0 = vec4<f32>(shape, 0.0, tooth_mask);
        ribbon_geom_rw[geom_idx].v1.x = tooth_cov;
        ribbon_geom_rw[geom_idx].v2.x = pixels;
    }
    ribbon_geom_rw[geom_idx].v0.z = ribbon_swept_tip(bslot, i, cell_pos, 0.15 * (p_cell - 0.5), sweep, half_width) * sel_frac;
    {
        let rxc = cell_pos - ribbon_meta.dabs[i].pos.xy;
        let axis = ribbon_meta.dabs[i].dir.zw;
        let rb_s = max(half_width, 1.0 / SCALE);
        let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
        let u_loc = dot(rxc, axis);
        let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * ((4.0 * SCALE) / 128.0);
        let along = (ribbon_meta.dabs[i].motion.y + u_loc) / (2.0 * rb_s);
        let nib = u_loc / max(ribbon_meta.dabs[i].geom.y + 0.85 * rb_s, 1.0 / SCALE);
        let cseed = brush_records[bslot].dyn_p.z;
        let strand_y = clamp(lat, -1.0, 1.0) - 0.5 * ribbon_meta.dabs[i].motion.z * nib * nib + 0.25 * (vnoise(0.3 * along, 0.37 * cseed, 0.0) - 0.5);
        let bristle = vnoise((strand_y * 0.5 + 0.5) * strands, 0.08 * along * strands + cseed, 0.0);
        ribbon_geom_rw[geom_idx].v1.y = 2.0 * (0.6 * bristle + 0.4 * blot) - 1.0;

        var a_sel_unswept = 0.0;
        if (flags & 1u) != 0u && ribbon_meta.dabs[i].motion.x > 1e-3 {
            a_sel_unswept = ribbon_eval_shape_buf(bslot, i, cell_pos, bump).x * sel_frac;
        }
        ribbon_geom_rw[geom_idx].v1.z = a_sel_unswept;

        var ridge_env = 0.0;
        var ridge_side = 0.0;
        if (flags & 2u) != 0u && ribbon_meta.dabs[i].motion.x > 1e-3 && brush_records[bslot].dyn_p.x > 0.0 {
            let uu = clamp(abs(lat) / 1.15, 0.0, 1.0);
            let mid = 0.5 * (0.85 * rb_s - ribbon_meta.dabs[i].geom.y);
            let half_e = max(0.5 * (0.85 * rb_s + ribbon_meta.dabs[i].geom.y), 1e-6);
            let env = clamp(1.0 - ((u_loc - mid) / half_e) * ((u_loc - mid) / half_e), 0.0, 1.0);
            if env > 0.0 && uu > 0.0 && uu < 1.0 {
                let sgn = select(-1.0, 1.0, lat >= 0.0) * brush_records[bslot].tr_45_b.z;
                ridge_env = env;
                ridge_side = sgn * 6.75 * uu * uu * (1.0 - uu)
                    * (0.4 + 1.2 * vnoise(2.0 * lat + 5.0, 1.5 * along + brush_records[bslot].dyn_p.w, 0.0))
                    * (1.0 + 0.35 * lat * ribbon_meta.dabs[i].motion.z);
            }
        }
        ribbon_geom_rw[geom_idx].v1.w = ridge_env;
        ribbon_geom_rw[geom_idx].v2.y = bitcast<u32>(ridge_side);
        ribbon_geom_rw[geom_idx].v2.z = 1u;
    }
}

fn ribbon_water_exchange(cell_pos: vec2<f32>, p_cell: f32, blot: f32, w: f32, c_h: f32,
    sel_frac: f32, shape: vec2<f32>, profile: f32) -> f32 {
    if all(shape == vec2<f32>(0.0)) && w <= c_h { return 0.0; }
    let load = wg_brush.open_wp.x / max(wg_brush.tip_cap.w, 1e-6);
    let press = wg_dab.geom.w;
    let full_sat = load * 2.0 * (0.45 + 0.55 * press);
    let delta = full_sat * (0.55 + 0.45 * profile) - w / c_h;
    let a_sel = shape.x * sel_frac;
    let rate = wg_dab.rate;
    var q = min(c_h * full_sat - w, 0.0) * exchange_fraction(rate.z * a_sel * wg_brush.phys.y, rate.w);
    if delta > 0.0 {
        q = c_h * delta * exchange_fraction(rate.z * shape.y * sel_frac, abs(rate.x));
    }
    let film_h = max(w - c_h, 0.0);
    if full_sat < w / c_h {
        let sub_t = clamp((w / c_h - full_sat) / 0.5, 0.0, 1.0);
        q -= film_h * exchange_fraction(0.5 * a_sel * sub_t, rate.w);
        if load * 2.0 < 1.0 && film_h > 0.0 {
            let bump = 0.15 * (p_cell - 0.5) + wg_brush.char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
            let lin = clamp(1.0 - ribbon_dab_distance_wg(cell_pos, 2.1) + bump, 0.0, 1.0);
            let st = smoothstep(0.0, 1.0, lin);
            q -= film_h * exchange_fraction(clamp(st * sqrt(st) - shape.x, 0.0, 1.0) * sel_frac * sub_t, rate.w);
        }
    }
    if rate.x < 0.0 && q < 0.0 {
        q *= smoothstep(0.3, 0.7, press / max(rate.y, 1e-6));
    }
    return max(q, -0.5 * w);
}

fn ribbon_streak_f(bristle_term: f32, w_h: f32, c_h: f32) -> f32 {
    let film_h = max(w_h - c_h, 0.0);
    let g_char = (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h)) * (0.35 + 0.65 * smoothstep(0.0, 0.5, w_h / c_h));
    return 1.0 + 0.25 * wg_brush.char_p.x * g_char * bristle_term;
}

fn ribbon_hair_drag(cell_pos: vec2<f32>, a_sel: f32, w_h: f32, c_h: f32, brush_sat: f32) -> vec2<f32> {
    let speed = wg_dab.motion.x;
    let shear_k = wg_brush.dyn_p.y;
    if speed <= 1e-3 || shear_k <= 0.0 || a_sel <= 0.0 { return vec2<f32>(0.0); }
    let rxc = cell_pos - wg_dab.pos.xy;
    let axis = wg_dab.dir.zw;
    let rb_s = max(wg_dab.geom.x, 1.0 / SCALE);
    let lat = wg_brush.tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let ell = lat * rb_s;
    let travel = wg_dab.motion.y;
    let film_h = max(w_h - c_h, 0.0);
    let pickup = smoothstep(0.0, 0.5, w_h / c_h - brush_sat);
    let width = mix(0.6 / SCALE, max(0.6 / SCALE, 0.55 * rb_s), pickup);
    let tc = wg_brush.tr_c03;
    let tg = wg_brush.tr_g03;
    let tp = wg_brush.tr_p03;
    var hair = 0.0;
    hair += tg.x * exp(-abs(ell - (tc.x + 0.08 * sin((0.05 * SCALE) * travel + tp.x)) * rb_s) / width);
    hair += tg.y * exp(-abs(ell - (tc.y + 0.08 * sin((0.05 * SCALE) * travel + tp.y)) * rb_s) / width);
    hair += tg.z * exp(-abs(ell - (tc.z + 0.08 * sin((0.05 * SCALE) * travel + tp.z)) * rb_s) / width);
    hair += tg.w * exp(-abs(ell - (tc.w + 0.08 * sin((0.05 * SCALE) * travel + tp.w)) * rb_s) / width);
    let t45a = wg_brush.tr_45_a;
    let t45b = wg_brush.tr_45_b;
    let c4 = (t45a.x + 0.08 * sin((0.05 * SCALE) * travel + t45b.x)) * rb_s;
    let c5 = (t45a.y + 0.08 * sin((0.05 * SCALE) * travel + t45b.y)) * rb_s;
    hair += t45a.z * exp(-abs(ell - c4) / width) + t45a.w * exp(-abs(ell - c5) / width);
    hair = min(hair * ((0.6 / SCALE) / width), 1.0);
    let mob = smoothstep(0.3, 1.0, w_h / c_h) * (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h));
    return ((0.35 / SCALE) * shear_k * min(4.0 * speed, 3.0) * a_sel * mob * hair * wg_dab.rate.w) * axis;
}

fn ribbon_tip_exchange(lword: u32, tip_fp: f32, st: vec4<f32>) -> TipExchange {
    let load = wg_brush.open_wp.x / max(wg_brush.tip_cap.w, 1e-6);
    let h = contact_exchange_fraction(st.x, capacity(height_of(lword)), load, tip_fp, 0.3, wg_dab.rate.w);
    let radius = wg_brush.phys.x;
    let volume = max(3.0 * radius * radius, 1e-6);
    let fresh = wg_brush.tip_stock.xyz;
    let picked = wg_brush.tip_cap.xyz;
    let absorbance = wg_dab.abs_col.xyz;
    let pigment = fresh * absorbance + picked;
    let flux = max(h * ((pigment / volume) * st.x - st.yzw), -0.5 * st.yzw);
    let fraction = max(flux, vec3<f32>(0.0)) / select(vec3<f32>(1.0), pigment, pigment > vec3<f32>(0.0));
    return TipExchange(select(vec3<f32>(0.0), fraction * fresh, absorbance > vec3<f32>(0.0)),
        fraction * picked, max(-flux, vec3<f32>(0.0)));
}

fn ribbon_ridge_flux(global: vec2<i32>, dir: vec2<i32>, me: vec4<f32>, magnitude: f32, normal: f32, paper: f32, other_paper: u32, limit: f32) -> vec4<f32> {
    let ng = global + dir;
    let nc = ribbon_cell_index(ng);
    if nc < 0 { return vec4<f32>(0.0); }
    if ribbon_cells_rw.stat[u32(nc)].meta1.y == MISSING { return vec4<f32>(0.0); }
    let nb = ribbon_cells_rw.live[u32(nc)].state;
    if nb.x <= WET { return vec4<f32>(0.0); }
    let nblk = ribbon_block_of_global(ng);
    var neighbour_mag = 0.0;
    if nblk >= 0 && ribbon_block_bit(u32(nblk), wg_block_masks[0]) {
        neighbour_mag = ribbon_tmp_rw[u32(nc)].disp.x;
    }
    let q = clamp(0.5 * (magnitude * normal + neighbour_mag * normal), -limit, limit);
    let donor = select(nb, me, q > 0.0);
    let cap = select(capacity(height_of(other_paper)), paper, q > 0.0);
    let free_film = max(donor.x - cap, 0.0);
    return (q * (free_film / donor.x)) * donor;
}

fn ribbon_stage_fields(lane: u32, span_idx: u32, cur_masks: vec4<u32>, u_bflags: u32) -> u32 {
    let flags = ribbon_meta.spans[span_idx].dab_info.z;
    let run_shear = (flags & 1u) != 0u && (u_bflags & 1u) != 0u;
    let run_ridge = (flags & 2u) != 0u && ribbon_meta.dabs[span_idx].motion.x > 1e-3 && (u_bflags & 2u) != 0u;
    if lane == 0u {
        wg_block_masks[0] = vec2<u32>(0u);
        wg_block_masks[1] = vec2<u32>(0u);
        wg_block_masks[2] = vec2<u32>(0u);
        atomicStore(&wg_ribbon_flags, 0u);
        atomicStore(&wg_ribbon_rel_max, 0u);
    }
    workgroupBarrier();
    if !run_shear && !run_ridge { return 0u; }
    let body_mask = cur_masks.xy;
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let press = wg_dab.geom.w;
    let brush_sat = wg_brush.open_wp.x / max(wg_brush.tip_cap.w, 1e-6) * 2.0 * (0.45 + 0.55 * press);
    if lane == 0u { wg_brush_sat = brush_sat; }
    let ridge_prefix = (0.8 / SCALE) * wg_brush.dyn_p.x * min(wg_dab.motion.x / 0.5, 1.0) * press;
    let blk_box = ribbon_meta.spans[span_idx].block_box;
    for (var b = 0u; b < blocks; b += 1u) {
        let is_body = ribbon_block_bit(b, body_mask);
        let bx = i32(b % bw);
        let by = i32(b / bw);
        let in_box = bx >= blk_box.x && bx <= blk_box.z && by >= blk_box.y && by <= blk_box.w;
        if !is_body && !(run_ridge && in_box) { continue; }
        if lane == 0u { atomicStore(&displacement_flags, 0u); }
        workgroupBarrier();
        let block_origin = (ribbon_meta.block_grid.xy + vec2<i32>(bx, by)) * 8;
        let global = block_origin + lxy_off;
        let ci = ribbon_cell_index(global);
        var mag = 0.0;
        var d_shear = vec2<f32>(0.0);
        if ci >= 0 {
            let c = u32(ci);
            let gi = ribbon_geom_index(global);
            if gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u {
                let c_h = capacity(height_of(ribbon_cells_rw.stat[c].meta0.x));
                let w_h = ribbon_cells_rw.live[c].state.x;
                let film_h = max(w_h - c_h, 0.0);
                if run_ridge {
                    let r_env = ribbon_geom_ro[u32(gi)].v1.w;
                    if r_env > 0.0 {
                        let ext_now = max(ribbon_cells_rw.live[c].dep.w, min(w_h / c_h, 2.0));
                        let wet_r = smoothstep(0.4, 1.0, w_h / c_h) * (1.0 - smoothstep(0.15, 0.55, film_h))
                            * smoothstep(-0.2, 0.1, brush_sat - w_h / c_h) * 1.5 * smoothstep(0.25, 0.45, ext_now - w_h / c_h);
                        let r_side = bitcast<f32>(ribbon_geom_ro[u32(gi)].v2.y);
                        mag = ridge_prefix * wet_r * r_env * r_side * wg_dab.rate.w * ribbon_share(bitcast<f32>(ribbon_cells_rw.stat[c].meta0.w), vec2<f32>(global));
                    }
                }
                if run_shear && is_body {
                    let a_sel = ribbon_geom_ro[u32(gi)].v1.z;
                    if a_sel > 0.0 {
                        d_shear = ribbon_hair_drag(vec2<f32>(global), a_sel, w_h, c_h, brush_sat);
                    }
                }
            }
            ribbon_tmp_rw[c].disp = vec4<f32>(mag, d_shear.x, d_shear.y, brush_sat);
        }
        var df = select(0u, 1u, length(shear_clamp_d(d_shear)) > 0.02);
        if mag != 0.0 {
            df |= 2u
                | select(0u, 4u, lxy_off.x == 7)
                | select(0u, 8u, lxy_off.x == 0)
                | select(0u, 16u, lxy_off.y == 7)
                | select(0u, 32u, lxy_off.y == 0);
        }
        if df != 0u { atomicOr(&displacement_flags, df); }
        workgroupBarrier();
        if lane == 0u {
            let m = atomicLoad(&displacement_flags);
            if (m & 1u) != 0u {
                wg_block_masks[2] = ribbon_block_set(b, wg_block_masks[2]);
                atomicOr(&wg_ribbon_flags, 1u);
            }
            if (m & 2u) != 0u {
                wg_block_masks[0] = ribbon_block_set(b, wg_block_masks[0]);
                var rm = ribbon_block_set(b, wg_block_masks[1]);
                atomicOr(&wg_ribbon_flags, 2u);
                if (m & 4u) != 0u { let nb = ribbon_block_of_global(block_origin + vec2<i32>(8, 0)); if nb >= 0 { rm = ribbon_block_set(u32(nb), rm); } }
                if (m & 8u) != 0u { let nb = ribbon_block_of_global(block_origin + vec2<i32>(-1, 0)); if nb >= 0 { rm = ribbon_block_set(u32(nb), rm); } }
                if (m & 16u) != 0u { let nb = ribbon_block_of_global(block_origin + vec2<i32>(0, 8)); if nb >= 0 { rm = ribbon_block_set(u32(nb), rm); } }
                if (m & 32u) != 0u { let nb = ribbon_block_of_global(block_origin + vec2<i32>(0, -1)); if nb >= 0 { rm = ribbon_block_set(u32(nb), rm); } }
                wg_block_masks[1] = rm;
            }
        }
        workgroupBarrier();
    }
    storageBarrier();
    if lane == 0u { wg_u_scalar = atomicLoad(&wg_ribbon_flags); }
    return workgroupUniformLoad(&wg_u_scalar);
}

fn ribbon_stage_rel_max_and_demand(lane: u32, cur_masks: vec4<u32>, u_water: vec4<u32>, u_bflags: u32) {
    let body_mask = cur_masks.xy;
    let halo_mask = cur_masks.zw;
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let loaded = (wg_brush.open_wp.x / max(wg_brush.tip_cap.w, 1e-6)) >= 0.4;
    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, body_mask) { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        if ci >= 0 {
            let gi = ribbon_geom_index(global);
            if gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u {
                let v0 = ribbon_geom_ro[u32(gi)].v0;
                let rel_mask = select(select(1.0, v0.w, ribbon_cells_rw.live[u32(ci)].state.x <= WET), v0.w, loaded);
                let peak = bitcast<u32>((v0.xy * rel_mask).y);
                if peak > atomicLoad(&wg_ribbon_rel_max) { atomicMax(&wg_ribbon_rel_max, peak); }
            }
        }
    }
    workgroupBarrier();
    let rel_max = bitcast<f32>(atomicLoad(&wg_ribbon_rel_max));
    let free_water = u_water.xy;
    let wb_open = wg_brush.open_wp.x;
    let suction = wb_open < 0.5 * wg_brush.tip_cap.w;
    let ex_suction = (u_bflags & 4u) != 0u;

    for (var b = 0u; b < blocks; b += 1u) {
        let is_body = ribbon_block_bit(b, body_mask);
        let is_halo_demand = ribbon_block_bit(b, halo_mask) && ex_suction && ribbon_block_bit(b, free_water);
        if !is_body && !is_halo_demand { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        var req = vec3<f32>(0.0);
        if ci >= 0 {
            let c = u32(ci);
            let meta0 = ribbon_cells_rw.stat[c].meta0;
            let lword = meta0.x;
            let sel_frac = bitcast<f32>(meta0.w);
            if ribbon_cells_rw.stat[c].meta1.y != MISSING && (lword & LINK_ADMITTED) != 0u && sel_frac > 0.0 {
                let cell_pos = vec2<f32>(global);
                if ribbon_within_dab_wg(cell_pos, suction) {
                    let p_cell = height_of(lword);
                    let c_h = capacity(p_cell);
                    let w_sim = ribbon_cells_rw.live[c].state.x;
                    let gi = ribbon_geom_index(global);
                    let in_body = is_body && gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u;
                    if in_body || (w_sim > c_h && ex_suction) {
                        var contact = vec2<f32>(0.0);
                        var profile = 0.0;
                        if in_body {
                            let v0 = ribbon_geom_ro[u32(gi)].v0;
                            contact = v0.xy * select(1.0, v0.w, w_sim <= WET);
                            profile = clamp(contact.y / max(rel_max, 1e-9), 0.0, 1.0);
                        }
                        let q = ribbon_water_exchange(cell_pos, p_cell, bitcast<f32>(meta0.z), w_sim, c_h, ribbon_share(sel_frac, cell_pos), contact, profile);
                        let q_out = max(q, 0.0);
                        req.x = q_out;
                        req.y = max(-q, 0.0);
                        if wb_open > 1e-9 && q_out > 0.0 {
                            let streak_f = ribbon_streak_f(ribbon_geom_ro[u32(gi)].v1.y, w_sim, c_h);
                            req.z = (q_out * (0.6 + 0.8 * profile) * streak_f) / wb_open;
                        }
                    }
                }
            }
        }
        wg_dp[lane] = req;
        workgroupBarrier();
        if lane < 32u { wg_dp[lane] += wg_dp[lane + 32u]; }
        workgroupBarrier();
        if lane < 16u { wg_dp[lane] += wg_dp[lane + 16u]; }
        workgroupBarrier();
        if lane < 8u { wg_dp[lane] += wg_dp[lane + 8u]; }
        workgroupBarrier();
        if lane == 0u {
            let tot = ribbon_tree8_dp();
            wg_dw[0] = tot.x;
            wg_dw[1] = tot.y;
            wg_dw[2] = tot.z;
        }
        workgroupBarrier();
        if lane < 3u { add_wg_limb(lane, wg_dw[lane]); }
        workgroupBarrier();
    }

    if lane < 3u { wg_dw[lane] = take_wg_limb(lane); }
    workgroupBarrier();
    if lane == 0u {
        let tot_w_out = wg_dw[0];
        let tot_w_in = wg_dw[1];
        let tot_alpha_q = wg_dw[2];
        let wp = wg_brush.wp;
        let cap = max(wg_brush.tip_cap.w, 1e-6);
        let sb = max(wg_brush.stock.xyz, vec3<f32>(0.0));
        let owp = wg_brush.open_wp;
        let osb = wg_brush.open_stock.xyz;
        let wb = max(wp.x, 0.0);
        let s_w_out = select(1.0, min(1.0, wb / max(tot_w_out, 1e-30)), tot_w_out > wb);
        let room = max(1.05 * cap - wb + tot_w_out * s_w_out, 0.0);
        let s_w_in = select(1.0, min(1.0, room / max(tot_w_in, 1e-30)), tot_w_in > room);
        let tot_alpha = tot_alpha_q * s_w_out;
        wg_brush.stock_budget = vec4<f32>(osb * source_allowance(sb, tot_alpha * osb), 0.0);
        wg_brush.pickup_budget = vec4<f32>(owp.yzw * source_allowance(max(wp.yzw, vec3<f32>(0.0)), tot_alpha * owp.yzw), 0.0);
        wg_brush.budget = vec4<f32>(s_w_out, s_w_in, 0.0, 0.0);
    }
    workgroupBarrier();
}

fn ribbon_stage_inject(lane: u32, cur_masks: vec4<u32>, u_water: vec4<u32>) {
    let body_mask = cur_masks.xy;
    let halo_mask = cur_masks.zw;
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let rel_max = bitcast<f32>(atomicLoad(&wg_ribbon_rel_max));
    let free_water = u_water.xy;
    let any_water = u_water.zw;
    let wb_open = wg_brush.open_wp.x;
    let suction = wb_open < 0.5 * wg_brush.tip_cap.w;
    let ex_suction = (wb_open / max(wg_brush.tip_cap.w, 1e-6)) * 2.0 < 1.0;
    let is_midpoint = (wg_span.dab_info.z & 4u) != 0u;
    let bgt = wg_brush.budget.xy;
    let pb_eff = wg_brush.stock_budget.xyz * wg_dab.abs_col.xyz + wg_brush.pickup_budget.xyz;

    for (var b = 0u; b < blocks; b += 1u) {
        let is_body = ribbon_block_bit(b, body_mask);
        let is_halo_contact = ribbon_block_bit(b, halo_mask) && (ribbon_block_bit(b, any_water) || ribbon_block_bit(b, free_water));
        if !is_body && !is_halo_contact { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        var dw_acc = 0.0;
        wg_dp[lane] = vec3<f32>(0.0);
        wg_dpt[lane] = vec3<f32>(0.0, 1.0, 0.0);
        if ci >= 0 {
            let c = u32(ci);
            let meta0 = ribbon_cells_rw.stat[c].meta0;
            let lword = meta0.x;
            let sel_frac = bitcast<f32>(meta0.w);
            var touched_cell = false;
            if ribbon_cells_rw.stat[c].meta1.y != MISSING && (lword & LINK_ADMITTED) != 0u && sel_frac > 0.0 {
                let cell_pos = vec2<f32>(global);
                if ribbon_within_dab_wg(cell_pos, suction) {
                    touched_cell = true;
                    let p_cell = height_of(lword);
                    let w_sim = ribbon_cells_rw.live[c].state.x;
                    let c_h = capacity(p_cell);
                    let gi = ribbon_geom_index(global);
                    let in_body = is_body && gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u;
                    let blot = bitcast<f32>(meta0.z);
                    let share = ribbon_share(sel_frac, cell_pos);
                    var contact = vec3<f32>(0.0);
                    var sample_pixels = 0u;
                    if in_body {
                        let v0 = ribbon_geom_ro[u32(gi)].v0;
                        let real_mask = select(1.0, v0.w, w_sim <= WET);
                        let real_cov = select(0.0, ribbon_geom_ro[u32(gi)].v1.x, w_sim <= WET);
                        contact = vec3<f32>(v0.xy * real_mask, v0.x * real_cov);
                        if !is_midpoint { sample_pixels = ribbon_geom_ro[u32(gi)].v2.x; }
                    }
                    let profile = clamp(contact.y / max(rel_max, 1e-9), 0.0, 1.0);
                    var q = 0.0;
                    if in_body || (w_sim > c_h && ex_suction) {
                        q = ribbon_water_exchange(cell_pos, p_cell, blot, w_sim, c_h, share, contact.xy, profile);
                    }
                    var streak_f = 1.0;
                    if q != 0.0 {
                        if in_body {
                            streak_f = ribbon_streak_f(ribbon_geom_ro[u32(gi)].v1.y, w_sim, c_h);
                        } else {
                            let rxc = cell_pos - wg_dab.pos.xy;
                            let axis = wg_dab.dir.zw;
                            let rb_s = max(wg_dab.geom.x, 1.0 / SCALE);
                            let lat = wg_brush.tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
                            let u_loc = dot(rxc, axis);
                            let strands = wg_brush.char_p.y * 2.0 * rb_s * ((4.0 * SCALE) / 128.0);
                            let along = (wg_dab.motion.y + u_loc) / (2.0 * rb_s);
                            let nib = u_loc / max(wg_dab.geom.y + 0.85 * rb_s, 1.0 / SCALE);
                            let cseed = wg_brush.dyn_p.z;
                            let strand_y = clamp(lat, -1.0, 1.0) - 0.5 * wg_dab.motion.z * nib * nib + 0.25 * (vnoise(0.3 * along, 0.37 * cseed, 0.0) - 0.5);
                            let bristle = vnoise((strand_y * 0.5 + 0.5) * strands, 0.08 * along * strands + cseed, 0.0);
                            streak_f = ribbon_streak_f(2.0 * (0.6 * bristle + 0.4 * blot) - 1.0, w_sim, c_h);
                        }
                    }
                    let q_out = max(q, 0.0);
                    let q_out_app = bgt.x * q_out;
                    let q_in_app = min(bgt.y * max(-q, 0.0), 0.5 * w_sim);
                    let film_cur = max(w_sim - c_h, 0.0);
                    let q_film_app = min(q_in_app, film_cur);
                    let frac_app = min((q_film_app + 0.4 * (q_in_app - q_film_app)) / max(w_sim, 1e-9), 0.95);
                    wg_dpt[lane].y *= (1.0 - min(0.35 * q_in_app / max(w_sim, 1e-9), 0.95));
                    let w1 = max(w_sim + q_out_app - q_in_app, 0.0);
                    let st_yzw = ribbon_cells_rw.live[c].state.yzw;
                    let from_s = st_yzw * min(frac_app * streak_f, 0.95);
                    let alpha_app = select(0.0, (bgt.x * (q_out * (0.6 + 0.8 * profile)) * streak_f) / max(wb_open, 1e-9), wb_open > 1e-9);
                    var st_out = vec4<f32>(w1, max(st_yzw - from_s + alpha_app * pb_eff, vec3<f32>(0.0)));
                    dw_acc = w_sim - w1;
                    wg_dp[lane] += from_s;
                    wg_dpt[lane].x += alpha_app;
                    let a_sel = contact.x * share;
                    {
                        let dp0 = ribbon_cells_rw.live[c].dep;
                        var dep_out_xyz = dp0.xyz * wg_dpt[lane].y;
                        wg_dp[lane] = (wg_dp[lane] + (dp0.xyz - dep_out_xyz)) - wg_dpt[lane].x * wg_brush.pickup_budget.xyz;
                        if any(dep_out_xyz > vec3<f32>(0.0)) {
                            let load1 = wg_brush.open_wp.x / max(wg_brush.tip_cap.w, 1e-6);
                            let relift = contact_exchange_fraction(st_out.x, c_h, load1, max(0.0, a_sel), 2.0, wg_dab.rate.w);
                            let re = dep_out_xyz * relift;
                            dep_out_xyz -= re;
                            st_out = vec4<f32>(st_out.x, st_out.yzw + re);
                        }
                        ribbon_tmp_rw[c].state_tmp = st_out;
                        ribbon_tmp_rw[c].dep_tmp = vec4<f32>(dep_out_xyz, max(dp0.w, min(max(0.0, w1) / c_h, 2.0)));
                    }
                    {
                        let old_aux = ribbon_cells_rw.live[c].aux;
                        let old_dry = bitcast<f32>(old_aux.y);
                        let dry_cov = select(0.0, contact.z, q_out_app > 1e-6 && contact.z > 0.0);
                        let word_flag = select(0u, 1u, a_sel > 0.01 || q_out_app > 1e-6 || dry_cov > 1e-4);
                        let px = raise_word(old_aux.z, select(0u, raise_word(0u, sample_pixels), q_out_app > 0.0));
                        let cov_chg = dry_cov > old_dry || px != old_aux.z;
                        let dry_bits = bitcast<u32>(max(old_dry, dry_cov)) | select(0u, 0x80000000u, cov_chg);
                        let hold_bits = bitcast<u32>(max(bitcast<f32>(old_aux.w), max(0.0, a_sel))) | (word_flag << 31u);
                        ribbon_tmp_rw[c].flux_b = vec4<u32>(hold_bits, dry_bits, px, bitcast<u32>(w_sim));
                    }
                }
            }
            if !touched_cell {
                ribbon_tmp_rw[c].flux_b = vec4<u32>(0u, 0u, 0u, bitcast<u32>(-1.0));
            }
        }
        wg_dw[lane] = dw_acc;
        workgroupBarrier();
        if lane < 32u { wg_dw[lane] += wg_dw[lane + 32u]; wg_dp[lane] += wg_dp[lane + 32u]; wg_dpt[lane].x += wg_dpt[lane + 32u].x; }
        workgroupBarrier();
        if lane < 16u { wg_dw[lane] += wg_dw[lane + 16u]; wg_dp[lane] += wg_dp[lane + 16u]; wg_dpt[lane].x += wg_dpt[lane + 16u].x; }
        workgroupBarrier();
        if lane < 8u { wg_dw[lane] += wg_dw[lane + 8u]; wg_dp[lane] += wg_dp[lane + 8u]; wg_dpt[lane].x += wg_dpt[lane + 8u].x; }
        workgroupBarrier();
        if lane == 0u {
            let tot_dw = ribbon_tree8_f32();
            let tot_dp = ribbon_tree8_dp();
            let ds = -ribbon_tree8_dpt().x * wg_brush.stock_budget.xyz;
            wg_dw[0] = tot_dw;
            wg_dw[1] = tot_dp.x;
            wg_dw[2] = tot_dp.y;
            wg_dw[3] = tot_dp.z;
            wg_dw[4] = ds.x;
            wg_dw[5] = ds.y;
            wg_dw[6] = ds.z;
        }
        workgroupBarrier();
        if lane < 7u { add_wg_limb(lane, wg_dw[lane]); }
        workgroupBarrier();
    }
}

fn ribbon_stage_sync_and_tip(lane: u32, cur_masks: vec4<u32>, u_water: vec4<u32>) {
    let body_mask = cur_masks.xy;
    let halo_mask = cur_masks.zw;
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let free_water = u_water.xy;
    let any_water = u_water.zw;

    for (var b = 0u; b < blocks; b += 1u) {
        let is_body = ribbon_block_bit(b, body_mask);
        let is_halo_contact = ribbon_block_bit(b, halo_mask) && (ribbon_block_bit(b, any_water) || ribbon_block_bit(b, free_water));
        if !is_body && !is_halo_contact { continue; }
        if lane == 0u {
            atomicStore(&wg_state, 0u);
            atomicStore(&wg_topo, 0u);
        }
        workgroupBarrier();
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        var block_tidx = 0xffu;
        var tip_f = vec3<f32>(0.0);
        var tip_p = vec3<f32>(0.0);
        if ci >= 0 {
            let c = u32(ci);
            let meta1 = ribbon_cells_rw.stat[c].meta1;
            block_tidx = meta1.z;
            let fb = ribbon_tmp_rw[c].flux_b;
            let first_w = bitcast<f32>(fb.w);
            if meta1.y != MISSING && first_w >= 0.0 {
                let st_x = ribbon_tmp_rw[c].state_tmp.x;
                let dp_w = ribbon_tmp_rw[c].dep_tmp.w;
                let dp0_w = ribbon_cells_rw.live[c].dep.w;
                let old_word = ribbon_cells_rw.live[c].aux.x;
                let word = select(old_word, raise_word(old_word, meta1.x), (fb.x >> 31u) != 0u);
                let kept = first_w >= MOBILE && st_x >= MOBILE;
                let scaled = select(vec4<f32>(st_x / (6.0 * SCALE * SCALE)), ribbon_cells_rw.live[c].pops * (st_x / max(first_w, MOBILE)), kept);
                var pops = select(vec4<f32>(0.0), scaled, st_x >= MOBILE);
                let psum = sum4(pops);
                if psum > st_x { pops *= (st_x / psum) * 0.9999999; }
                ribbon_cells_rw.live[c].pops = pops;
                ribbon_cells_rw.live[c].aux = vec4<u32>(word, fb.y & 0x7fffffffu, fb.z, fb.x & 0x7fffffffu);
                let lword = ribbon_cells_rw.stat[c].meta0.x;
                let cap = capacity(height_of(lword));
                let cov0 = clamp(1.4 * max(dp0_w, min(first_w / cap, 2.0)), 0.0, 1.0);
                let cov1 = clamp(1.4 * max(dp_w, min(st_x / cap, 2.0)), 0.0, 1.0);
                let local = vec2<i32>(i32(meta1.y & 63u), i32((meta1.y >> 6u) & 63u));
                let water_bits = select(0u, 1u << 16u, st_x > cap)
                    | select(0u, 1u << 17u, bitcast<u32>(st_x) != 0u || any(bitcast<vec4<u32>>(pops) != vec4<u32>(0u)));
                let st_bits = select(0u, 1u | (border_flags(local) << 8u), cov1 != cov0 || (fb.y >> 31u) != 0u) | water_bits;
                if st_bits != 0u { atomicOr(&wg_state, st_bits); }
                let topo_chg = (word != old_word) || ((first_w > WET) != (st_x > WET));
                let dry_wake = DRY_WATER | select(0u, rim_wet_flags(local) << DRY_RIM_SHIFT, st_x > WET);
                atomicOr(&wg_topo, select(0u, 1u | (rim_border_flags(local) << 8u), topo_chg) | (dry_wake << 16u));
                if is_body {
                    let gi = ribbon_geom_index(global);
                    if gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u {
                        let ex = ribbon_tip_exchange(lword, ribbon_geom_ro[u32(gi)].v0.z, ribbon_tmp_rw[c].state_tmp);
                        tip_f = ex.fresh;
                        tip_p = ex.picked;
                    }
                }
            }
        }
        wg_dw[lane] = bitcast<f32>(block_tidx);
        if is_body {
            wg_dp[lane] = tip_f;
            wg_dpt[lane] = tip_p;
        }
        workgroupBarrier();
        if lane == 0u {
            var tidx = 0xffu;
            for (var k = 0u; k < 64u; k += 1u) {
                let t = bitcast<u32>(wg_dw[k]);
                if t != 0xffu { tidx = t; break; }
            }
            let st_f = atomicLoad(&wg_state);
            let td = atomicLoad(&wg_topo);
            if tidx != 0xffu {
                if (st_f & 1u) != 0u { ribbon_cells_rw.tile_reach_dirty[tidx] |= (st_f & 0xffffu); }
                if (td & 1u) != 0u { ribbon_cells_rw.tile_topo_dirty[tidx] |= (td & 0xffffu); }
                let dw = td >> 16u;
                if dw != 0u { ribbon_cells_rw.tile_dry_wake[tidx] |= dw; }
            }
            if (st_f & (1u << 16u)) != 0u { ribbon_cells_rw.free_water = ribbon_block_set(b, ribbon_cells_rw.free_water); }
            if (st_f & (1u << 17u)) != 0u { ribbon_cells_rw.any_water = ribbon_block_set(b, ribbon_cells_rw.any_water); }
        }
        if is_body {
            if lane < 32u { wg_dp[lane] += wg_dp[lane + 32u]; wg_dpt[lane] += wg_dpt[lane + 32u]; }
            workgroupBarrier();
            if lane < 16u { wg_dp[lane] += wg_dp[lane + 16u]; wg_dpt[lane] += wg_dpt[lane + 16u]; }
            workgroupBarrier();
            if lane < 8u { wg_dp[lane] += wg_dp[lane + 8u]; wg_dpt[lane] += wg_dpt[lane + 8u]; }
            workgroupBarrier();
            if lane == 0u {
                let tot_f = ribbon_tree8_dp();
                let tot_p = ribbon_tree8_dpt();
                wg_dw[0] = tot_f.x;
                wg_dw[1] = tot_f.y;
                wg_dw[2] = tot_f.z;
                wg_dw[3] = tot_p.x;
                wg_dw[4] = tot_p.y;
                wg_dw[5] = tot_p.z;
            }
            workgroupBarrier();
            if lane < 6u { add_wg_limb(7u + lane, wg_dw[lane]); }
        }
        workgroupBarrier();
    }

    if lane < 6u { wg_dw[lane] = take_wg_limb(7u + lane); }
    workgroupBarrier();
    if lane == 0u {
        let tot_ts = vec3<f32>(wg_dw[0], wg_dw[1], wg_dw[2]);
        let tot_ptp = vec3<f32>(wg_dw[3], wg_dw[4], wg_dw[5]);
        wg_brush.stock_budget = vec4<f32>(source_allowance(max(wg_brush.tip_stock.xyz, vec3<f32>(0.0)), tot_ts), 0.0);
        wg_brush.pickup_budget = vec4<f32>(source_allowance(max(wg_brush.tip_cap.xyz, vec3<f32>(0.0)), tot_ptp), 0.0);
    }
    workgroupBarrier();

    for (var b = 0u; b < blocks; b += 1u) {
        let is_body = ribbon_block_bit(b, body_mask);
        let is_halo_contact = ribbon_block_bit(b, halo_mask) && (ribbon_block_bit(b, any_water) || ribbon_block_bit(b, free_water));
        if !is_body && !is_halo_contact { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        var stock_out = vec3<f32>(0.0);
        var pickup_delta = vec3<f32>(0.0);
        if ci >= 0 {
            let c = u32(ci);
            if ribbon_cells_rw.stat[c].meta1.y != MISSING && bitcast<f32>(ribbon_tmp_rw[c].flux_b.w) >= 0.0 {
                let st0 = ribbon_tmp_rw[c].state_tmp;
                var out_v = st0;
                if is_body {
                    var tip_fp = 0.0;
                    let gi = ribbon_geom_index(global);
                    if gi >= 0 && ribbon_geom_ro[u32(gi)].v2.z != 0u {
                        tip_fp = ribbon_geom_ro[u32(gi)].v0.z;
                    }
                    let ex = ribbon_tip_exchange(ribbon_cells_rw.stat[c].meta0.x, tip_fp, st0);
                    stock_out = ex.fresh * wg_brush.stock_budget.xyz;
                    let pickup_out = ex.picked * wg_brush.pickup_budget.xyz;
                    pickup_delta = ex.uptake - pickup_out;
                    out_v = vec4<f32>(st0.x, (st0.yzw - ex.uptake) + stock_out * wg_dab.abs_col.xyz + pickup_out);
                }
                ribbon_cells_rw.live[c].state = out_v;
                ribbon_cells_rw.live[c].dep = ribbon_tmp_rw[c].dep_tmp;
                ribbon_cells_rw.dirty[c] = 1u;
            }
        }
        if is_body {
            wg_dp[lane] = -stock_out;
            wg_dpt[lane] = pickup_delta;
            workgroupBarrier();
            if lane < 32u { wg_dp[lane] += wg_dp[lane + 32u]; wg_dpt[lane] += wg_dpt[lane + 32u]; }
            workgroupBarrier();
            if lane < 16u { wg_dp[lane] += wg_dp[lane + 16u]; wg_dpt[lane] += wg_dpt[lane + 16u]; }
            workgroupBarrier();
            if lane < 8u { wg_dp[lane] += wg_dp[lane + 8u]; wg_dpt[lane] += wg_dpt[lane + 8u]; }
            workgroupBarrier();
            if lane == 0u {
                let tot_ts = ribbon_tree8_dp();
                let tot_pt = ribbon_tree8_dpt();
                wg_dw[0] = tot_ts.x;
                wg_dw[1] = tot_ts.y;
                wg_dw[2] = tot_ts.z;
                wg_dw[3] = tot_pt.x;
                wg_dw[4] = tot_pt.y;
                wg_dw[5] = tot_pt.z;
            }
            workgroupBarrier();
            if lane < 6u { add_wg_limb(7u + lane, wg_dw[lane]); }
            workgroupBarrier();
        }
    }

    if lane < 13u { wg_dw[lane] = take_wg_limb(lane); }
    workgroupBarrier();
    if lane == 0u {
        let wp0 = wg_brush.wp;
        let tc0 = wg_brush.tip_cap;
        let cap = max(tc0.w, 1e-6);
        let water = wp0.x + wg_dw[0];
        let wb_next = clamp(water, 0.0, 1.05 * cap);
        let kept = select(1.0, wb_next / max(water, 1e-30), water > wb_next);
        wg_brush.wp = vec4<f32>(wb_next, kept * max(wp0.yzw + vec3<f32>(wg_dw[1], wg_dw[2], wg_dw[3]), vec3<f32>(0.0)));
        wg_brush.tip_cap = vec4<f32>(max(tc0.xyz + vec3<f32>(wg_dw[10], wg_dw[11], wg_dw[12]), vec3<f32>(0.0)), tc0.w);
        wg_brush.stock = vec4<f32>(kept * max(wg_brush.stock.xyz + vec3<f32>(wg_dw[4], wg_dw[5], wg_dw[6]), vec3<f32>(0.0)), 0.0);
        wg_brush.tip_stock = vec4<f32>(max(wg_brush.tip_stock.xyz + vec3<f32>(wg_dw[7], wg_dw[8], wg_dw[9]), vec3<f32>(0.0)), 0.0);
        wg_brush.budget = vec4<f32>(1.0, 1.0, 1.0, 0.0);
    }
    workgroupBarrier();
    storageBarrier();
}

fn ribbon_stage_ridge(lane: u32, rflags: u32) {
    if (rflags & 2u) == 0u { return; }
    let ridge_m = wg_block_masks[0];
    let recip_m = workgroupUniformLoad(&wg_block_masks[1]);
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let axis = wg_dab.dir.zw;
    let normal = vec2<f32>(-axis.y, axis.x);
    let limit = bitcast<f32>(wg_span.dab_info.y);

    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, recip_m) { continue; }
        if lane == 0u { atomicStore(&wg_state, 0u); }
        workgroupBarrier();
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        var block_tidx = 0xffu;
        if ci >= 0 {
            let c = u32(ci);
            let meta1 = ribbon_cells_rw.stat[c].meta1;
            block_tidx = meta1.z;
            var valid = false;
            if meta1.y != MISSING {
                let me = ribbon_cells_rw.live[c].state;
                if me.x > WET {
                    let own_ridge = ribbon_block_bit(b, ridge_m);
                    var has_face = own_ridge;
                    if !has_face && lxy_off.x == 0 { let nb = ribbon_block_of_global(global - vec2<i32>(1, 0)); has_face = nb >= 0 && ribbon_block_bit(u32(nb), ridge_m); }
                    if !has_face && lxy_off.x == 7 { let nb = ribbon_block_of_global(global + vec2<i32>(1, 0)); has_face = nb >= 0 && ribbon_block_bit(u32(nb), ridge_m); }
                    if !has_face && lxy_off.y == 0 { let nb = ribbon_block_of_global(global - vec2<i32>(0, 1)); has_face = nb >= 0 && ribbon_block_bit(u32(nb), ridge_m); }
                    if !has_face && lxy_off.y == 7 { let nb = ribbon_block_of_global(global + vec2<i32>(0, 1)); has_face = nb >= 0 && ribbon_block_bit(u32(nb), ridge_m); }
                    if has_face {
                        let magnitude = select(0.0, ribbon_tmp_rw[c].disp.x, own_ridge);
                        let lxy = ribbon_cells_rw.stat[c].meta0.xy;
                        let cap = capacity(height_of(lxy.x));
                        let open = lxy.x >> LINK_OPEN_SHIFT;
                        var net = vec4<f32>(0.0);
                        for (var di = 0u; di < 4u; di += 1u) {
                            if ((open >> di) & 1u) != 0u {
                                var dir = vec2<i32>(0, -1);
                                var ncomp = -normal.y;
                                if di == 0u { dir = vec2<i32>(1, 0); ncomp = normal.x; }
                                else if di == 1u { dir = vec2<i32>(0, 1); ncomp = normal.y; }
                                else if di == 2u { dir = vec2<i32>(-1, 0); ncomp = -normal.x; }
                                net += ribbon_ridge_flux(global, dir, me, magnitude, ncomp, cap, lxy.y >> (di * 8u), limit);
                            }
                        }
                        if any(net != vec4<f32>(0.0)) {
                            valid = true;
                            let st = me - net;
                            let prior = ribbon_cells_rw.live[c].dep;
                            let dp = vec4<f32>(prior.xyz, max(prior.w, min(st.x / cap, 2.0)));
                            let pops = normalize_pops(st.x, ribbon_cells_rw.live[c].pops * (st.x / me.x));
                            let local = vec2<i32>(i32(meta1.y & 63u), i32((meta1.y >> 6u) & 63u));
                            var rb = select(0u, 1u | (border_flags(local) << 8u), min(1.4 * max(prior.w, me.x / cap), 1.0) != min(1.4 * dp.w, 1.0));
                            if st.x > cap { rb |= 1u << 16u; }
                            if bitcast<u32>(st.x) != 0u || any(bitcast<vec4<u32>>(pops) != vec4<u32>(0u)) { rb |= 1u << 17u; }
                            if rb != 0u { atomicOr(&wg_state, rb); }
                            ribbon_tmp_rw[c].state_tmp = st;
                            ribbon_tmp_rw[c].dep_tmp = dp;
                            ribbon_tmp_rw[c].flux_b = bitcast<vec4<u32>>(pops);
                        }
                    }
                }
            }
            ribbon_tmp_rw[c].disp.w = select(-1.0, 1.0, valid);
        }
        wg_dw[lane] = bitcast<f32>(block_tidx);
        workgroupBarrier();
        if lane == 0u {
            var tidx = 0xffu;
            for (var k = 0u; k < 64u; k += 1u) {
                let t = bitcast<u32>(wg_dw[k]);
                if t != 0xffu { tidx = t; break; }
            }
            let st_f = atomicLoad(&wg_state);
            if tidx != 0xffu && (st_f & 1u) != 0u { ribbon_cells_rw.tile_reach_dirty[tidx] |= (st_f & 0xffffu); }
            if (st_f & (1u << 16u)) != 0u { ribbon_cells_rw.free_water = ribbon_block_set(b, ribbon_cells_rw.free_water); }
            if (st_f & (1u << 17u)) != 0u { ribbon_cells_rw.any_water = ribbon_block_set(b, ribbon_cells_rw.any_water); }
        }
        workgroupBarrier();
    }
    storageBarrier();
    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, recip_m) { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        if ci >= 0 {
            let c = u32(ci);
            if ribbon_tmp_rw[c].disp.w > 0.0 {
                ribbon_cells_rw.live[c].state = ribbon_tmp_rw[c].state_tmp;
                ribbon_cells_rw.live[c].dep = ribbon_tmp_rw[c].dep_tmp;
                ribbon_cells_rw.live[c].pops = bitcast<vec4<f32>>(ribbon_tmp_rw[c].flux_b);
                ribbon_cells_rw.dirty[c] = 1u;
            }
        }
    }
    storageBarrier();
}

@compute @workgroup_size(64)
fn ribbon_causal_plain(@builtin(local_invocation_index) lane: u32) {
    let bslot = ribbon_meta.info.x;
    let span_count = ribbon_meta.info.y;
    if lane == 0u {
        wg_brush = brush_records_rw[bslot];
        let wb0 = wg_brush.open_wp.x;
        let cap0 = max(wg_brush.tip_cap.w, 1e-6);
        wg_u_scalar = u32(wg_brush.dyn_p.y > 0.0)
            | (u32(wg_brush.dyn_p.x > 0.0) << 1u)
            | (u32((wb0 / cap0) * 2.0 < 1.0) << 2u);
    }
    for (var l = lane; l < 130u; l += 64u) { wg_limbs[l] = 0u; }
    let u_bflags = workgroupUniformLoad(&wg_u_scalar);
    var completed = 0u;
    for (var i = 0u; i < span_count; i += 1u) {
        if lane == 0u {
            wg_dab = ribbon_meta.dabs[i];
            wg_span = ribbon_meta.spans[i];
            wg_cur_masks = ribbon_geom_ro[RIBBON_MAX_GEOM + i].v2;
            wg_u_water = vec4<u32>(ribbon_cells_rw.free_water, ribbon_cells_rw.any_water);
        }
        let cur_masks = workgroupUniformLoad(&wg_cur_masks);
        let u_water = workgroupUniformLoad(&wg_u_water);
        let rflags = ribbon_stage_fields(lane, i, cur_masks, u_bflags);
        if (rflags & 1u) != 0u { break; }
        ribbon_stage_rel_max_and_demand(lane, cur_masks, u_water, u_bflags);
        ribbon_stage_inject(lane, cur_masks, u_water);
        ribbon_stage_sync_and_tip(lane, cur_masks, u_water);
        ribbon_stage_ridge(lane, rflags);
        completed = i + 1u;
    }
    if lane == 0u {
        brush_records_rw[bslot] = wg_brush;
        ribbon_cells_rw.resume_span = completed;
    }
}

fn ribbon_shear_face_open(global: vec2<i32>, dir: u32) -> bool {
    let ci = ribbon_cell_index(global);
    if ci < 0 { return false; }
    if ribbon_cells_rw.stat[u32(ci)].meta1.y == MISSING { return false; }
    return ((ribbon_cells_rw.stat[u32(ci)].meta0.x >> (LINK_OPEN_SHIFT + dir)) & 1u) != 0u;
}

fn ribbon_shear_ray_trace(tile_g: vec2<i32>, start_local: vec2<i32>, goal_local: vec2<f32>) -> ShearHit {
    let doc_max = vec2<f32>(max(doc_cells() - vec2<i32>(1), vec2<i32>(0)));
    let dst = clamp(goal_local, vec2<f32>(-tile_g), doc_max - vec2<f32>(tile_g));
    let start_pos = vec2<f32>(start_local);
    let delta = dst - start_pos;
    if abs(delta.x) <= 1e-6 && abs(delta.y) <= 1e-6 {
        return ShearHit(start_pos, start_local);
    }
    var cur = start_local;
    let step_x = select(0, select(-1, 1, delta.x > 0.0), abs(delta.x) > 1e-6);
    let step_y = select(0, select(-1, 1, delta.y > 0.0), abs(delta.y) > 1e-6);
    let dir_x = select(2u, 0u, step_x > 0);
    let dir_y = select(3u, 1u, step_y > 0);
    let inv_x = select(1e30, 1.0 / abs(delta.x), step_x != 0);
    let inv_y = select(1e30, 1.0 / abs(delta.y), step_y != 0);
    var t_x = select(1e30, 0.5 * inv_x, step_x != 0);
    var t_y = select(1e30, 0.5 * inv_y, step_y != 0);
    let max_steps = i32(ceil(abs(delta.x)) + ceil(abs(delta.y))) + 4;
    for (var k = 0; k < max_steps; k += 1) {
        let t_min = min(t_x, t_y);
        if t_min > 1.0 { return ShearHit(shear_clamp_in_cell(dst, cur), cur); }
        if step_x != 0 && step_y != 0 && abs(t_x - t_y) <= 1e-6 {
            let path_xy = ribbon_shear_face_open(tile_g + cur, dir_x) && ribbon_shear_face_open(tile_g + cur + vec2<i32>(step_x, 0), dir_y);
            let path_yx = ribbon_shear_face_open(tile_g + cur, dir_y) && ribbon_shear_face_open(tile_g + cur + vec2<i32>(0, step_y), dir_x);
            if path_xy || path_yx {
                cur += vec2<i32>(step_x, step_y);
                t_x += inv_x;
                t_y += inv_y;
            } else {
                return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_min, 0.0), cur), cur);
            }
        } else if t_x < t_y {
            if ribbon_shear_face_open(tile_g + cur, dir_x) { cur.x += step_x; t_x += inv_x; }
            else { return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_x, 0.0), cur), cur); }
        } else {
            if ribbon_shear_face_open(tile_g + cur, dir_y) { cur.y += step_y; t_y += inv_y; }
            else { return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_y, 0.0), cur), cur); }
        }
    }
    return ShearHit(shear_clamp_in_cell(dst, cur), cur);
}

fn ribbon_shear_quad_mask(tile_g: vec2<i32>, i0: vec2<i32>, i1: vec2<i32>, anchor: vec2<i32>) -> u32 {
    var mask = 0u;
    if all(i0 == anchor) { mask |= 1u; }
    if all(vec2<i32>(i1.x, i0.y) == anchor) { mask |= 2u; }
    if all(vec2<i32>(i0.x, i1.y) == anchor) { mask |= 4u; }
    if all(i1 == anchor) { mask |= 8u; }
    let e_top = i0.x != i1.x && ribbon_shear_face_open(tile_g + i0, 0u);
    let e_bot = i0.x != i1.x && ribbon_shear_face_open(tile_g + vec2<i32>(i0.x, i1.y), 0u);
    let e_lft = i0.y != i1.y && ribbon_shear_face_open(tile_g + i0, 1u);
    let e_rgt = i0.y != i1.y && ribbon_shear_face_open(tile_g + vec2<i32>(i1.x, i0.y), 1u);
    for (var iter = 0; iter < 2; iter += 1) {
        var next = mask;
        if e_top && (mask & 3u) != 0u { next |= 3u; }
        if e_bot && (mask & 12u) != 0u { next |= 12u; }
        if e_lft && (mask & 5u) != 0u { next |= 5u; }
        if e_rgt && (mask & 10u) != 0u { next |= 10u; }
        mask = next;
    }
    return mask;
}

fn ribbon_shear_sample(tile_g: vec2<i32>, hit: ShearHit, anchor: vec3<f32>, original: bool, brush_sat: f32) -> ShearSample {
    let last = max(doc_cells() - vec2<i32>(1), vec2<i32>(0)) - tile_g;
    let i0 = min(vec2<i32>(floor(hit.pos)), last);
    let i1 = min(i0 + vec2<i32>(1), last);
    let f = clamp(hit.pos - vec2<f32>(i0), vec2<f32>(0.0), vec2<f32>(1.0));
    let mask = ribbon_shear_quad_mask(tile_g, i0, i1, hit.anchor);
    var mass = vec3<f32>(0.0);
    var volume = 0.0;
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    let shear_m = wg_block_masks[2];
    for (var corner = 0u; corner < 4u; corner++) {
        if (mask & (1u << corner)) == 0u { continue; }
        let upper = vec2<bool>((corner & 1u) != 0u, (corner & 2u) != 0u);
        let cg = tile_g + select(i0, i1, upper);
        let ci = ribbon_cell_index(cg);
        if ci < 0 { continue; }
        let c = u32(ci);
        if ribbon_cells_rw.stat[c].meta1.y == MISSING { continue; }
        let word = ribbon_cells_rw.stat[c].meta0.x;
        if (word & LINK_ADMITTED) == 0u { continue; }
        let blk = ribbon_block_of_global(cg);
        let use_live = original || blk < 0 || !ribbon_block_bit(u32(blk), shear_m);
        var sample: vec4<f32>;
        if use_live {
            sample = ribbon_cells_rw.live[c].state;
        } else {
            sample = ribbon_tmp_rw[c].state_tmp;
        }
        var water = sample.x;
        var colour = sample.yzw;
        if use_live {
            water *= shear_mobile_fraction(sample.x, word, brush_sat);
            colour /= max(sample.x, 1e-6);
        }
        if water <= 0.0 { continue; }
        let weights = select(vec2<f32>(1.0) - f, f, upper);
        let wet_weight = weights.x * weights.y * water;
        mass += wet_weight * colour;
        volume += wet_weight;
        lo = min(lo, colour);
        hi = max(hi, colour);
    }
    if volume <= 1e-9 { return ShearSample(anchor, anchor, anchor); }
    return ShearSample(mass / volume, lo, hi);
}

fn ribbon_run_shear_stage(lane: u32, span_idx: u32) {
    let shear_m = wg_block_masks[2];
    let bw = u32(ribbon_meta.block_grid.z);
    let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
    let lxy_off = vec2<i32>(i32(lane & 7u), i32(lane >> 3u));
    let brush_sat = wg_brush_sat;

    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, shear_m) { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        if ci >= 0 {
            let c = u32(ci);
            let meta1_y = ribbon_cells_rw.stat[c].meta1.y;
            if meta1_y != MISSING {
                let local = vec2<i32>(i32(meta1_y & 63u), i32((meta1_y >> 6u) & 63u));
                let tile_g = global - local;
                let orig = ribbon_cells_rw.live[c].state;
                let dv = shear_clamp_d(ribbon_tmp_rw[c].disp.yz);
                let word = ribbon_cells_rw.stat[c].meta0.x;
                let fraction = shear_mobile_fraction(orig.x, word, brush_sat);
                var s_fwd = orig.yzw / max(orig.x, 1e-6);
                if length(dv) > 0.02 && (word & LINK_ADMITTED) != 0u {
                    let hit = ribbon_shear_ray_trace(tile_g, local, vec2<f32>(local) - dv);
                    s_fwd = ribbon_shear_sample(tile_g, hit, s_fwd, true, brush_sat).colour;
                }
                ribbon_tmp_rw[c].state_tmp = vec4<f32>(orig.x * fraction, s_fwd);
            }
        }
    }
    storageBarrier();

    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, shear_m) { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        if ci >= 0 {
            let c = u32(ci);
            let meta1_y = ribbon_cells_rw.stat[c].meta1.y;
            if meta1_y != MISSING {
                let dv = shear_clamp_d(ribbon_tmp_rw[c].disp.yz);
                if length(dv) <= 0.02 || (ribbon_cells_rw.stat[c].meta0.x & LINK_ADMITTED) == 0u {
                    ribbon_tmp_rw[c].flux_b = bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0));
                } else {
                    let local = vec2<i32>(i32(meta1_y & 63u), i32((meta1_y >> 6u) & 63u));
                    let tile_g = global - local;
                    let forward = ribbon_tmp_rw[c].state_tmp;
                    let st = ribbon_cells_rw.live[c].state;
                    let orig = st.yzw / max(st.x, 1e-6);
                    let rev_hit = ribbon_shear_ray_trace(tile_g, local, vec2<f32>(local) + dv);
                    let rev = ribbon_shear_sample(tile_g, rev_hit, forward.yzw, false, brush_sat).colour;
                    let fwd_hit = ribbon_shear_ray_trace(tile_g, local, vec2<f32>(local) - dv);
                    let bounds = ribbon_shear_sample(tile_g, fwd_hit, orig, true, brush_sat);
                    let concentration = clamp(forward.yzw + 0.5 * (orig - rev), bounds.lo, bounds.hi);
                    let fraction = forward.x / max(st.x, 1e-6);
                    ribbon_tmp_rw[c].flux_b = bitcast<vec4<u32>>(vec4<f32>(fraction, forward.x * concentration));
                }
            }
        }
    }
    storageBarrier();

    let n_tiles = (ribbon_meta.spans[span_idx].dab_info.z >> 8u) & 7u;
    let stiles = ribbon_meta.spans[span_idx].support_tiles;
    let step = SLOT / 8;
    let bx_sub = i32(lane & 7u) * step;
    let by_sub = i32(lane >> 3u) * step;
    for (var ti = 0u; ti < n_tiles; ti += 1u) {
        let tidx = ribbon_vec4_u32_at(stiles, ti);
        var sb = vec3<f32>(0.0);
        var sa = vec3<f32>(0.0);
        if tidx != 0xffu {
            let tile_rel = vec2<i32>(i32(tidx % u32(ribbon_meta.tile_grid.z)), i32(tidx / u32(ribbon_meta.tile_grid.z)));
            let tile_g = (ribbon_meta.tile_grid.xy + tile_rel) * SLOT;
            let blk_id = ribbon_block_of_global(tile_g + vec2<i32>(bx_sub, by_sub));
            if blk_id >= 0 && ribbon_block_bit(u32(blk_id), shear_m) {
                for (var dy = 0; dy < step; dy += 1) {
                    for (var dx = 0; dx < step; dx += 1) {
                        let ci = ribbon_cell_index(tile_g + vec2<i32>(bx_sub + dx, by_sub + dy));
                        if ci >= 0 {
                            let c = u32(ci);
                            let mc = bitcast<vec4<f32>>(ribbon_tmp_rw[c].flux_b);
                            if mc.x >= 0.0 {
                                sb += ribbon_cells_rw.live[c].state.yzw * mc.x;
                                sa += max(mc.yzw, vec3<f32>(0.0));
                            }
                        }
                    }
                }
            }
        }
        wg_dp[lane] = sb;
        wg_dpt[lane] = sa;
        workgroupBarrier();
        if lane < 32u { wg_dp[lane] += wg_dp[lane + 32u]; wg_dpt[lane] += wg_dpt[lane + 32u]; }
        workgroupBarrier();
        if lane < 16u { wg_dp[lane] += wg_dp[lane + 16u]; wg_dpt[lane] += wg_dpt[lane + 16u]; }
        workgroupBarrier();
        if lane < 8u { wg_dp[lane] += wg_dp[lane + 8u]; wg_dpt[lane] += wg_dpt[lane + 8u]; }
        workgroupBarrier();
        if lane == 0u {
            wg_tile_sb[ti] = ribbon_tree8_dp();
            wg_tile_sa[ti] = ribbon_tree8_dpt();
        }
        workgroupBarrier();
    }
    if lane < n_tiles {
        wg_dp[lane] = wg_tile_sb[lane];
        wg_dpt[lane] = wg_tile_sa[lane];
    } else {
        wg_dp[lane] = vec3<f32>(0.0);
        wg_dpt[lane] = vec3<f32>(0.0);
    }
    workgroupBarrier();
    if lane < 32u { wg_dp[lane] += wg_dp[lane + 32u]; wg_dpt[lane] += wg_dpt[lane + 32u]; }
    workgroupBarrier();
    if lane < 16u { wg_dp[lane] += wg_dp[lane + 16u]; wg_dpt[lane] += wg_dpt[lane + 16u]; }
    workgroupBarrier();
    if lane < 8u { wg_dp[lane] += wg_dp[lane + 8u]; wg_dpt[lane] += wg_dpt[lane + 8u]; }
    workgroupBarrier();
    if lane == 0u {
        let b = ribbon_tree8_dp();
        let a = ribbon_tree8_dpt();
        let scale = clamp(b / max(a, vec3<f32>(1e-30)), vec3<f32>(0.9), vec3<f32>(1.1));
        let surviving = select(vec3<f32>(-1.0), scale, a > vec3<f32>(1e-12));
        let limited = (b < 0.9 * a) | (b > 1.1 * a);
        let weight = abs(b / scale - b) / max(abs(a - b), vec3<f32>(1e-30));
        wg_shear_scale[1] = vec4<f32>(0.0, select(vec3<f32>(1.0), clamp(weight, vec3<f32>(0.0), vec3<f32>(1.0)), limited));
        wg_shear_scale[0] = vec4<f32>(1.0, select(vec3<f32>(0.0), surviving, b > vec3<f32>(0.0)));
    }
    workgroupBarrier();

    let sc = wg_shear_scale[0].yzw;
    let sw = wg_shear_scale[1].yzw;
    for (var b = 0u; b < blocks; b += 1u) {
        if !ribbon_block_bit(b, shear_m) { continue; }
        let global = (ribbon_meta.block_grid.xy + vec2<i32>(i32(b % bw), i32(b / bw))) * 8 + lxy_off;
        let ci = ribbon_cell_index(global);
        if ci >= 0 {
            let c = u32(ci);
            if ribbon_cells_rw.stat[c].meta1.y != MISSING {
                let mc = bitcast<vec4<f32>>(ribbon_tmp_rw[c].flux_b);
                if mc.x >= 0.0 {
                    let orig = ribbon_cells_rw.live[c].state;
                    let mobile = orig.yzw * max(mc.x, 0.0);
                    let moved = mix(mobile, mc.yzw, sw);
                    let scaled = select(max(moved * sc, vec3<f32>(0.0)), mobile, sc < vec3<f32>(0.0));
                    ribbon_cells_rw.live[c].state = vec4<f32>(orig.x, (orig.yzw - mobile) + scaled);
                    ribbon_cells_rw.dirty[c] = 1u;
                }
            }
        }
    }
    storageBarrier();
}

@compute @workgroup_size(64)
fn ribbon_causal_with_shear(@builtin(local_invocation_index) lane: u32) {
    let span_count = ribbon_meta.info.y;
    if lane == 0u { wg_u_scalar = ribbon_cells_rw.resume_span; }
    let start = workgroupUniformLoad(&wg_u_scalar);
    if start >= span_count { return; }
    let bslot = ribbon_meta.info.x;
    if lane == 0u {
        wg_brush = brush_records_rw[bslot];
        let wb0 = wg_brush.open_wp.x;
        let cap0 = max(wg_brush.tip_cap.w, 1e-6);
        wg_u_scalar = u32(wg_brush.dyn_p.y > 0.0)
            | (u32(wg_brush.dyn_p.x > 0.0) << 1u)
            | (u32((wb0 / cap0) * 2.0 < 1.0) << 2u);
    }
    for (var l = lane; l < 130u; l += 64u) { wg_limbs[l] = 0u; }
    let u_bflags = workgroupUniformLoad(&wg_u_scalar);
    for (var i = start; i < span_count; i += 1u) {
        if lane == 0u {
            wg_dab = ribbon_meta.dabs[i];
            wg_span = ribbon_meta.spans[i];
            wg_cur_masks = ribbon_geom_ro[RIBBON_MAX_GEOM + i].v2;
            wg_u_water = vec4<u32>(ribbon_cells_rw.free_water, ribbon_cells_rw.any_water);
        }
        let cur_masks = workgroupUniformLoad(&wg_cur_masks);
        let u_water = workgroupUniformLoad(&wg_u_water);
        let rflags = ribbon_stage_fields(lane, i, cur_masks, u_bflags);
        ribbon_stage_rel_max_and_demand(lane, cur_masks, u_water, u_bflags);
        ribbon_stage_inject(lane, cur_masks, u_water);
        ribbon_stage_sync_and_tip(lane, cur_masks, u_water);
        ribbon_stage_ridge(lane, rflags);
        if (rflags & 1u) != 0u {
            ribbon_run_shear_stage(lane, i);
        }
    }
    if lane == 0u {
        brush_records_rw[bslot] = wg_brush;
        ribbon_cells_rw.resume_span = span_count;
    }
}

@compute @workgroup_size(8, 8)
fn ribbon_scatter_fields(@builtin(global_invocation_id) id: vec3<u32>) {
    let rx = i32(id.x);
    let ry = i32(id.y);
    if rx >= ribbon_meta.bbox.z || ry >= ribbon_meta.bbox.w { return; }
    let c = u32(ry * ribbon_meta.bbox.z + rx);
    if ribbon_cells_ro.dirty[c] == 0u { return; }
    let slot_local = ribbon_cells_ro.stat[c].meta1.y;
    if slot_local == MISSING { return; }
    let index = slot_local >> 12u;
    let local = vec2<i32>(i32(slot_local & 63u), i32((slot_local >> 6u) & 63u));
    let live = ribbon_cells_ro.live[c];
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if !reaches(edges, copy) { continue; }
        let dst = copy_at(index, local, edges, copy);
        textureStore(state_out, dst, live.state);
        textureStore(pops_out, dst, live.pops);
        textureStore(dep_out, dst, live.dep);
        textureStore(words_out, dst, vec4<u32>(live.aux.x, 0u, 0u, 0u));
    }
}

@compute @workgroup_size(8, 8)
fn ribbon_scatter_aux(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if group.x == 0u && group.y == 0u {
        let stride = flag_stride_rw();
        let n_tiles = u32(ribbon_meta.tile_grid.z * ribbon_meta.tile_grid.w);
        if lane < n_tiles {
            let slot = ribbon_tile_slot(lane);
            if slot != MISSING {
                let rd = ribbon_cells_ro.tile_reach_dirty[lane];
                if (rd & 1u) != 0u { mark_flag_plane(0u, slot, (rd >> 8u) & 255u); }
                let td = ribbon_cells_ro.tile_topo_dirty[lane];
                if (td & 1u) != 0u { mark_flag_plane(stride, slot, (td >> 8u) & 255u); }
                let dw = ribbon_cells_ro.tile_dry_wake[lane];
                if dw != 0u {
                    let dry_base = (2u + step_parity.x) * stride;
                    atomicOr(&tile_flags[dry_base + slot], dw);
                }
            }
        }
        let blocks = u32(ribbon_meta.block_grid.z * ribbon_meta.block_grid.w);
        if lane < blocks {
            let has_free = ribbon_block_bit(lane, ribbon_cells_ro.free_water);
            let has_any = ribbon_block_bit(lane, ribbon_cells_ro.any_water);
            if has_free || has_any {
                let bx = ribbon_meta.block_grid.x + i32(lane % u32(ribbon_meta.block_grid.z));
                let by = ribbon_meta.block_grid.y + i32(lane / u32(ribbon_meta.block_grid.z));
                let g = vec2<i32>(bx * 8, by * 8);
                let tile = g / SLOT;
                let tidx = ribbon_lookup_tile_idx(tile);
                if tidx != 0xffu {
                    let slot = ribbon_tile_slot(tidx);
                    if slot != MISSING {
                        let local = g - tile * SLOT;
                        let blk = (u32(local.y >> 3) << 3u) | u32(local.x >> 3);
                        let word = blk >> 5u;
                        let bit = 1u << (blk & 31u);
                        if has_free { atomicOr(&tile_flags[(4u + word) * stride + slot], bit); }
                        if has_any { atomicOr(&tile_flags[(6u + word) * stride + slot], bit); }
                    }
                }
            }
        }
    }
    let rx = i32(id.x);
    let ry = i32(id.y);
    if rx >= ribbon_meta.bbox.z || ry >= ribbon_meta.bbox.w { return; }
    let c = u32(ry * ribbon_meta.bbox.z + rx);
    if ribbon_cells_ro.dirty[c] == 0u { return; }
    let slot_local = ribbon_cells_ro.stat[c].meta1.y;
    if slot_local == MISSING { return; }
    let index = slot_local >> 12u;
    let local = vec2<i32>(i32(slot_local & 63u), i32((slot_local >> 6u) & 63u));
    let aux = ribbon_cells_ro.live[c].aux;
    let hold_v = bitcast<f32>(aux.w);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if !reaches(edges, copy) { continue; }
        let dst = copy_at(index, local, edges, copy);
        textureStore(dry_cov_out, dst, vec4<u32>(aux.y, aux.z, 0u, 0u));
        textureStore(hold_out, dst, vec4<f32>(hold_v, 0.0, 0.0, 0.0));
    }
}
