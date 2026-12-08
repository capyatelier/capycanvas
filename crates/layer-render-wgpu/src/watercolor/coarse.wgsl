const ATLAS_SLOTS: u32 = 32u;
const CANONICAL_COARSE: i32 = 5;
const RATIO: f32 = 5.0 / SCALE;
const OFFSET: f32 = 0.5 * (RATIO - 1.0);
const COARSE_TILE: i32 = 16;
const COARSE_SLOTS: u32 = 16u;
const MISSING: u32 = 0xffffffffu;
const LINK_OPEN_SHIFT: u32 = 8u;
const LINK_ADMITTED: u32 = 1u << 12u;
const ACTIVITY: u32 = 5u;
const MOBILE: f32 = 6.1035156e-5;
const WET: f32 = 0.03;
const WET_DARKENING: f32 = 0.3;
const EDGE_REACH: i32 = 8 / i32(SCALE);
const BAKE_REACH: i32 = 5;
const BORDERS: u32 = 255u << 8u;
const DRY_WATER: u32 = 1u;
const DRY_RIM_SHIFT: u32 = 1u;
const DRY_STREAK_SHIFT: u32 = 5u;
const DRY_PRIOR: u32 = 1u << 7u;
const D_MIN: f32 = 0.05 / SCALE;
const CONFINE_K: f32 = 0.15;
const CONFINE_CAP: f32 = 0.6 / SCALE;
const COARSE_NU: f32 = 0.05;
const TAU_REF: f32 = 1.5;
const TAU_MAX: f32 = 1.0;
const TICK_SECONDS: f32 = 1.0 / 60.0;
const COARSE_CELL_MM: f32 = 1.69;
const FILM_DEPTH_MM: f32 = 2.1;
const GRAVITY_MM_S2: f32 = 9810.0;
const MOM_FILM: f32 = 0.3;
const TEA_K: f32 = 1.0;
const MAX_COARSE_U: f32 = 64.0 / SCALE;
const FLAG_ANY_U: u32 = 0u;
const FLAG_MOVING: u32 = 1u;
const STATS_HEADER_WORDS: u32 = 4u;
const OUTSIDE_SENTINEL: f32 = 1e20;
const DISPATCH_VECS: u32 = 1024u;

struct CoarseParams {
    doc_cells: vec2<i32>,
    doc_coarse: vec2<i32>,
    fine_grid: vec2<i32>,
    coarse_grid: vec2<i32>,
    force_count: u32,
    selected: u32,
    fine_parity: u32,
    tile_count: u32,
    chunk_base: u32,
    force_flags: u32,
    batch_clamps: u32,
    header_base: u32,
}

struct CoarseSlot {
    tile: vec2<i32>,
    slot: u32,
    pad: u32,
}

struct CoarseForce {
    center: vec2<f32>,
    radius: f32,
    drag: f32,
    goal: vec2<f32>,
    segment: vec2<f32>,
}

struct FineSlot {
    tile: vec2<i32>,
    present: u32,
    carry_origin: u32,
    axis: vec4<u32>,
    diagonal: vec4<u32>,
}

@group(0) @binding(0) var<uniform> cparams: CoarseParams;
@group(0) @binding(1) var<storage, read> coarse_slots: array<CoarseSlot>;
@group(0) @binding(2) var<storage, read> coarse_grid: array<u32>;
@group(0) @binding(3) var<storage, read> fine_grid: array<u32>;
@group(0) @binding(4) var<storage, read> fine_slots: array<FineSlot>;
@group(0) @binding(5) var<uniform> dispatch: array<vec4<u32>, DISPATCH_VECS>;
@group(0) @binding(6) var<storage, read> forces: array<u32>;
@group(0) @binding(7) var<storage, read_write> stats_rw: array<atomic<u32>>;
@group(0) @binding(8) var<storage, read> stats_ro: array<u32>;
@group(0) @binding(9) var<storage, read_write> tile_sums_rw: array<vec4<f32>>;
@group(0) @binding(10) var<storage, read> tile_sums_ro: array<vec4<f32>>;
@group(0) @binding(11) var state_in: texture_2d<f32>;
@group(0) @binding(12) var pops_in: texture_2d<f32>;
@group(0) @binding(13) var dep_in: texture_2d<f32>;
@group(0) @binding(14) var link_in: texture_2d<u32>;
@group(0) @binding(15) var flux_a_in: texture_2d<u32>;
@group(0) @binding(16) var flux_b_in: texture_2d<u32>;
@group(0) @binding(17) var meta_in: texture_2d<f32>;
@group(0) @binding(18) var u_in: texture_2d<f32>;
@group(0) @binding(19) var u_aux_in: texture_2d<f32>;
@group(0) @binding(20) var q_in: texture_2d<f32>;
@group(0) @binding(21) var q_aux_in: texture_2d<f32>;
@group(0) @binding(22) var meta_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(23) var u_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(24) var q_out: texture_storage_2d<r32float, write>;
@group(0) @binding(25) var q_aux_out: texture_storage_2d<r32float, write>;
@group(0) @binding(26) var state_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(27) var pops_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(28) var dep_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(29) var flux_a_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(30) var flux_b_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(31) var f16_state_in: texture_2d<f32>;
@group(0) @binding(32) var f16_a_in: texture_2d<f32>;
@group(0) @binding(33) var f16_b_in: texture_2d<f32>;
@group(0) @binding(34) var f16_state_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(35) var f16_a_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(36) var f16_b_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(37) var act_r32_in: texture_2d<u32>;
@group(0) @binding(38) var act_r32_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(39) var<storage, read_write> tile_flags: array<atomic<u32>>;
@group(0) @binding(40) var linear_sampler: sampler;

fn dispatched(z: u32) -> u32 { return dispatch[z >> 2u][z & 3u]; }
fn fine_place(slot: u32) -> vec2<i32> { return vec2<i32>(i32(slot % ATLAS_SLOTS), i32(slot / ATLAS_SLOTS)); }
fn fine_origin(slot: u32) -> vec2<i32> { return fine_place(slot) * SLOT; }
fn fine_padded(slot: u32) -> vec2<i32> { return fine_place(slot) * PITCH + 1; }
fn carry_padded(slot: u32) -> vec2<i32> {
    let packed = fine_slots[slot].carry_origin;
    return vec2<i32>(i32(packed & 0xFFFFu), i32(packed >> 16u));
}
fn coarse_origin(slot: u32) -> vec2<i32> { return vec2<i32>(i32(slot % COARSE_SLOTS), i32(slot / COARSE_SLOTS)) * COARSE_TILE; }
fn capacity_of(link_word: u32) -> f32 { return 0.7 + 0.6 * f32(link_word & 255u) / 255.0; }
fn contact_capacity_floor(link_word: u32) -> f32 {
    let height = 1.0 - f32(link_word & 255u) / 255.0;
    return min(capacity_of(link_word), 0.7 + 0.6 * (1.0 - height)) - 1e-5;
}
fn phi_of(water: f32, cap: f32) -> f32 { return smoothstep(0.6, 1.0, water / cap); }
fn sum4(v: vec4<f32>) -> f32 { return (v.x + v.z) + (v.y + v.w); }
fn channel_span(d: vec3<f32>) -> f32 {
    return max(max(d.x, max(d.y, d.z)), 0.0) + max(max(-d.x, max(-d.y, -d.z)), 0.0);
}
fn plain_deposit(v: vec4<f32>) -> bool {
    let b = bitcast<vec4<u32>>(v);
    return all((b == vec4<u32>(0u)) | ((b >= vec4<u32>(0x00800000u)) & (b < vec4<u32>(0x7F800000u))));
}

fn pack_uf16_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 97u { return 0x0400u; }
    let q = ((e - 96u) << 10u) | ((b >> 13u) & 0x3FFu);
    return min(q + select(0u, 1u, (b & 0x1FFFu) != 0u), 0xFFFFu);
}
fn unpack_uf16(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 10u) + 96u) << 23u) | ((u & 0x3FFu) << 13u));
}
fn pack_uf11_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 108u { return 64u; }
    let q = ((e - 107u) << 6u) | ((b >> 17u) & 63u);
    return min(q + select(0u, 1u, (b & 0x1FFFFu) != 0u), 0x7FFu);
}
fn unpack_uf11(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 6u) + 107u) << 23u) | ((u & 63u) << 17u));
}

fn edge_flags(local: vec2<i32>) -> u32 {
    return (u32(local.x >= SLOT - EDGE_REACH) << 0u)
        | (u32(local.y >= SLOT - EDGE_REACH) << 1u)
        | (u32(local.x < EDGE_REACH) << 2u)
        | (u32(local.y < EDGE_REACH) << 3u);
}
fn border_flags(local: vec2<i32>) -> u32 {
    let e = local.x >= SLOT - BAKE_REACH;
    let s = local.y >= SLOT - BAKE_REACH;
    let w = local.x < BAKE_REACH;
    let n = local.y < BAKE_REACH;
    return (u32(e) << 0u) | (u32(s) << 1u) | (u32(w) << 2u) | (u32(n) << 3u)
        | (u32(e && s) << 4u) | (u32(w && s) << 5u) | (u32(w && n) << 6u) | (u32(e && n) << 7u);
}
fn rim_border_flags(local: vec2<i32>) -> u32 {
    let e = local.x == SLOT - 1;
    let s = local.y == SLOT - 1;
    let w = local.x == 0;
    let n = local.y == 0;
    return (u32(e) << 0u) | (u32(s) << 1u) | (u32(w) << 2u) | (u32(n) << 3u)
        | (u32(e && s) << 4u) | (u32(w && s) << 5u) | (u32(w && n) << 6u) | (u32(e && n) << 7u);
}
fn rim_wet_flags(local: vec2<i32>) -> u32 {
    return (u32(local.x == SLOT - 1) << 0u)
        | (u32(local.y == SLOT - 1) << 1u)
        | (u32(local.x == 0) << 2u)
        | (u32(local.y == 0) << 3u);
}

struct Lookup { inside: bool, at: vec2<i32> }

fn lookup_coarse(c: vec2<i32>) -> Lookup {
    let cc = clamp(c, vec2<i32>(0), max(cparams.doc_coarse - vec2<i32>(1), vec2<i32>(0)));
    let ct = cc / COARSE_TILE;
    if any(ct < vec2<i32>(0)) || any(ct >= cparams.coarse_grid) { return Lookup(false, vec2<i32>(0)); }
    let entry = coarse_grid[ct.y * cparams.coarse_grid.x + ct.x];
    if entry == 0u { return Lookup(false, vec2<i32>(0)); }
    return Lookup(true, coarse_origin(entry - 1u) + (cc - ct * COARSE_TILE));
}

fn lookup_coarse_zero(c: vec2<i32>) -> Lookup {
    if any(c < vec2<i32>(0)) || any(c >= cparams.doc_coarse) { return Lookup(false, vec2<i32>(0)); }
    let ct = c / COARSE_TILE;
    if any(ct >= cparams.coarse_grid) { return Lookup(false, vec2<i32>(0)); }
    let entry = coarse_grid[ct.y * cparams.coarse_grid.x + ct.x];
    if entry == 0u { return Lookup(false, vec2<i32>(0)); }
    return Lookup(true, coarse_origin(entry - 1u) + (c - ct * COARSE_TILE));
}

fn lookup_fine(g: vec2<i32>) -> Lookup {
    let gc = clamp(g, vec2<i32>(0), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let ft = gc / SLOT;
    if any(ft < vec2<i32>(0)) || any(ft >= cparams.fine_grid) { return Lookup(false, vec2<i32>(0)); }
    let entry = fine_grid[ft.y * cparams.fine_grid.x + ft.x];
    if entry == 0u { return Lookup(false, vec2<i32>(0)); }
    return Lookup(true, fine_padded(entry - 1u) + (gc - ft * SLOT));
}

fn lookup_carry(g: vec2<i32>) -> Lookup {
    let gc = clamp(g, vec2<i32>(0), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let ft = gc / SLOT;
    if any(ft < vec2<i32>(0)) || any(ft >= cparams.fine_grid) { return Lookup(false, vec2<i32>(0)); }
    let entry = fine_grid[ft.y * cparams.fine_grid.x + ft.x];
    if entry == 0u { return Lookup(false, vec2<i32>(0)); }
    return Lookup(true, carry_padded(entry - 1u) + (gc - ft * SLOT));
}

fn load_u(c: vec2<i32>) -> vec2<f32> {
    let l = lookup_coarse(c);
    if !l.inside { return vec2<f32>(0.0); }
    return textureLoad(u_in, l.at, 0).xy;
}

fn load_u_zero(c: vec2<i32>) -> vec2<f32> {
    let l = lookup_coarse_zero(c);
    if !l.inside { return vec2<f32>(0.0); }
    return textureLoad(u_in, l.at, 0).xy;
}

fn load_u_aux(c: vec2<i32>) -> vec2<f32> {
    let l = lookup_coarse(c);
    if !l.inside { return vec2<f32>(0.0); }
    return textureLoad(u_aux_in, l.at, 0).xy;
}

fn load_q(c: vec2<i32>) -> f32 {
    let l = lookup_coarse(c);
    if !l.inside { return 0.0; }
    return textureLoad(q_in, l.at, 0).x;
}

fn bilerp_u(p: vec2<f32>) -> vec2<f32> {
    let hi = vec2<f32>(max(cparams.doc_coarse - vec2<i32>(1), vec2<i32>(0)));
    let sp = clamp(p, vec2<f32>(0.0), hi);
    let i0 = min(vec2<i32>(floor(sp)), max(cparams.doc_coarse - vec2<i32>(2), vec2<i32>(0)));
    let i1 = min(i0 + vec2<i32>(1), max(cparams.doc_coarse - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(i0);
    let a = mix(load_u(i0), load_u(vec2<i32>(i1.x, i0.y)), f.x);
    let b = mix(load_u(vec2<i32>(i0.x, i1.y)), load_u(i1), f.x);
    return mix(a, b, f.y);
}

fn bilerp_u_aux(p: vec2<f32>) -> vec2<f32> {
    let hi = vec2<f32>(max(cparams.doc_coarse - vec2<i32>(1), vec2<i32>(0)));
    let sp = clamp(p, vec2<f32>(0.0), hi);
    let i0 = min(vec2<i32>(floor(sp)), max(cparams.doc_coarse - vec2<i32>(2), vec2<i32>(0)));
    let i1 = min(i0 + vec2<i32>(1), max(cparams.doc_coarse - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(i0);
    let a = mix(load_u_aux(i0), load_u_aux(vec2<i32>(i1.x, i0.y)), f.x);
    let b = mix(load_u_aux(vec2<i32>(i0.x, i1.y)), load_u_aux(i1), f.x);
    return mix(a, b, f.y);
}

fn fine_tile_resident(ft: vec2<i32>) -> bool {
    if any(ft < vec2<i32>(0)) || any(ft >= cparams.fine_grid) { return false; }
    return fine_grid[ft.y * cparams.fine_grid.x + ft.x] != 0u;
}

fn ray_box_resident(a: vec2<i32>, b: vec2<i32>) -> bool {
    let t0 = min(a, b) / SLOT;
    let t1 = max(a, b) / SLOT;
    if all(t0 == t1) { return fine_tile_resident(t0); }
    if t1.x - t0.x > 1 || t1.y - t0.y > 1 { return false; }
    for (var ty = t0.y; ty <= t1.y; ty += 1) {
        for (var tx = t0.x; tx <= t1.x; tx += 1) {
            if !fine_tile_resident(vec2<i32>(tx, ty)) { return false; }
        }
    }
    return true;
}

fn fine_admitted(g: vec2<i32>) -> bool {
    if any(g < vec2<i32>(0)) || any(g >= cparams.doc_cells) { return false; }
    if cparams.selected == 0u { return fine_tile_resident(g / SLOT); }
    let l = lookup_fine(g);
    return l.inside && (textureLoad(link_in, l.at, 0).x & LINK_ADMITTED) != 0u;
}

fn dir_offset(dir: u32) -> vec2<i32> {
    if dir == 0u { return vec2<i32>(1, 0); }
    if dir == 1u { return vec2<i32>(0, 1); }
    if dir == 2u { return vec2<i32>(-1, 0); }
    return vec2<i32>(0, -1);
}

fn face_open(g: vec2<i32>, dir: u32) -> bool {
    let ng = g + dir_offset(dir);
    if any(g < vec2<i32>(0)) || any(g >= cparams.doc_cells) || any(ng < vec2<i32>(0)) || any(ng >= cparams.doc_cells) {
        return false;
    }
    if cparams.selected == 0u {
        return fine_tile_resident(g / SLOT) && fine_tile_resident(ng / SLOT);
    }
    let l = lookup_fine(g);
    if !l.inside { return false; }
    return ((textureLoad(link_in, l.at, 0).x >> (LINK_OPEN_SHIFT + dir)) & 1u) != 0u;
}

struct TraceHit { pos: vec2<f32>, anchor: vec2<i32> }

fn clamp_in_cell(p: vec2<f32>, cell: vec2<i32>) -> vec2<f32> {
    return clamp(p, vec2<f32>(cell) - vec2<f32>(0.499), vec2<f32>(cell) + vec2<f32>(0.499));
}

fn ray_clamp_from(start_cell: vec2<i32>, start_pos: vec2<f32>, goal: vec2<f32>) -> TraceHit {
    let hi = vec2<f32>(max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let dst = clamp(goal, vec2<f32>(0.0), hi);
    if cparams.selected == 0u {
        let dst_lo = vec2<i32>(floor(dst));
        let dst_hi = vec2<i32>(ceil(dst));
        if ray_box_resident(min(start_cell, dst_lo), max(start_cell, dst_hi)) {
            return TraceHit(dst, vec2<i32>(round(dst)));
        }
    }
    let delta = dst - start_pos;
    if abs(delta.x) <= 1e-6 && abs(delta.y) <= 1e-6 {
        return TraceHit(clamp_in_cell(start_pos, start_cell), start_cell);
    }
    var cur = start_cell;
    let step_x = select(0, select(-1, 1, delta.x > 0.0), abs(delta.x) > 1e-6);
    let step_y = select(0, select(-1, 1, delta.y > 0.0), abs(delta.y) > 1e-6);
    let dir_x = select(2u, 0u, step_x > 0);
    let dir_y = select(3u, 1u, step_y > 0);
    let inv_x = select(1e30, 1.0 / abs(delta.x), step_x != 0);
    let inv_y = select(1e30, 1.0 / abs(delta.y), step_y != 0);
    let edge_x = f32(cur.x) + select(-0.5, 0.5, step_x > 0);
    let edge_y = f32(cur.y) + select(-0.5, 0.5, step_y > 0);
    var t_x = select(1e30, (edge_x - start_pos.x) * f32(step_x) * inv_x, step_x != 0);
    var t_y = select(1e30, (edge_y - start_pos.y) * f32(step_y) * inv_y, step_y != 0);
    let max_steps = i32(ceil(abs(delta.x)) + ceil(abs(delta.y))) + 4;
    for (var k = 0; k < max_steps; k += 1) {
        let t_min = min(t_x, t_y);
        if t_min > 1.0 {
            return TraceHit(clamp_in_cell(dst, cur), cur);
        }
        if step_x != 0 && step_y != 0 && abs(t_x - t_y) <= 1e-6 {
            let path_xy = face_open(cur, dir_x) && face_open(cur + vec2<i32>(step_x, 0), dir_y);
            let path_yx = face_open(cur, dir_y) && face_open(cur + vec2<i32>(0, step_y), dir_x);
            if path_xy || path_yx {
                cur += vec2<i32>(step_x, step_y);
                t_x += inv_x;
                t_y += inv_y;
            } else {
                let p = start_pos + delta * max(t_min, 0.0);
                return TraceHit(clamp_in_cell(p, cur), cur);
            }
        } else if t_x < t_y {
            if face_open(cur, dir_x) {
                cur.x += step_x;
                t_x += inv_x;
            } else {
                let p = start_pos + delta * max(t_x, 0.0);
                return TraceHit(clamp_in_cell(p, cur), cur);
            }
        } else {
            if face_open(cur, dir_y) {
                cur.y += step_y;
                t_y += inv_y;
            } else {
                let p = start_pos + delta * max(t_y, 0.0);
                return TraceHit(clamp_in_cell(p, cur), cur);
            }
        }
    }
    return TraceHit(clamp_in_cell(dst, cur), cur);
}

fn quad_mask(i0: vec2<i32>, i1: vec2<i32>, anchor: vec2<i32>) -> u32 {
    if cparams.selected == 0u && ray_box_resident(i0, i1) { return 15u; }
    let g00 = i0;
    let g10 = vec2<i32>(i1.x, i0.y);
    let g01 = vec2<i32>(i0.x, i1.y);
    let g11 = i1;
    var mask = 0u;
    if all(g00 == anchor) { mask |= 1u; }
    if all(g10 == anchor) { mask |= 2u; }
    if all(g01 == anchor) { mask |= 4u; }
    if all(g11 == anchor) { mask |= 8u; }
    let e_top = i0.x != i1.x && face_open(g00, 0u);
    let e_bot = i0.x != i1.x && face_open(g01, 0u);
    let e_lft = i0.y != i1.y && face_open(g00, 1u);
    let e_rgt = i0.y != i1.y && face_open(g10, 1u);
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

fn box_is_open(i0: vec2<i32>) -> vec2<u32> {
    if any(i0 < vec2<i32>(0)) || any(i0 + vec2<i32>(1) >= cparams.doc_cells) {
        return vec2<u32>(0u, 0u);
    }
    let ft = i0 / SLOT;
    if any(ft >= cparams.fine_grid) { return vec2<u32>(0u, 0u); }
    let entry = fine_grid[ft.y * cparams.fine_grid.x + ft.x];
    if entry == 0u { return vec2<u32>(0u, 0u); }
    let loc = i0 - ft * SLOT;
    if loc.x == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(1, 0)) { return vec2<u32>(0u, 0u); }
    if loc.y == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(0, 1)) { return vec2<u32>(0u, 0u); }
    if loc.x == SLOT - 1 && loc.y == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(1, 1)) { return vec2<u32>(0u, 0u); }
    if cparams.selected != 0u {
        if !face_open(i0, 0u) || !face_open(i0, 1u) || !face_open(i0 + vec2<i32>(0, 1), 0u) || !face_open(i0 + vec2<i32>(1, 0), 1u) {
            return vec2<u32>(0u, 0u);
        }
        if !fine_admitted(i0) || !fine_admitted(i0 + vec2<i32>(1, 0)) || !fine_admitted(i0 + vec2<i32>(0, 1)) || !fine_admitted(i0 + vec2<i32>(1, 1)) {
            return vec2<u32>(0u, 0u);
        }
    }
    return vec2<u32>(1u, entry - 1u);
}

fn fine_film(g: vec2<i32>) -> f32 {
    if any(g < vec2<i32>(0)) || any(g >= cparams.doc_cells) { return 0.0; }
    let l = lookup_fine(g);
    if !l.inside { return 0.0; }
    let lw = textureLoad(link_in, l.at, 0).x;
    if cparams.selected != 0u && (lw & LINK_ADMITTED) == 0u { return 0.0; }
    let w = textureLoad(state_in, l.at, 0).x;
    return max(w - capacity_of(lw), 0.0);
}

fn fine_mf(g: vec2<i32>) -> f32 {
    let t = clamp(fine_film(g) / MOM_FILM, 0.0, 1.0);
    return t * t;
}

fn w5_at(d: i32) -> f32 {
    let a = abs(d);
    return select(select(1.0 / 16.0, 4.0 / 16.0, a == 1), 6.0 / 16.0, a == 0);
}

fn eval_blur2_exact(g: vec2<i32>, doc_max: vec2<i32>) -> f32 {
    var sum = 0.0;
    for (var dy = -2; dy <= 2; dy += 1) {
        let wy = w5_at(dy);
        for (var dx = -2; dx <= 2; dx += 1) {
            sum += (wy * w5_at(dx)) * fine_mf(clamp(g + vec2<i32>(dx, dy), vec2<i32>(0), doc_max));
        }
    }
    return sum;
}

fn rim(local: vec2<i32>) -> u32 {
    return (u32(local.x == 0) << 0u) | (u32(local.x == SLOT - 1) << 1u) | (u32(local.y == 0) << 2u) | (u32(local.y == SLOT - 1) << 3u);
}

fn reaches(edges: u32, copy: i32) -> bool {
    if copy == 0 { return true; }
    if copy == 1 { return (edges & 3u) != 0u; }
    if copy == 2 { return (edges & 12u) != 0u; }
    return (edges & 3u) != 0u && (edges & 12u) != 0u;
}

fn fine_neighbour(index: u32, step: vec2<i32>) -> u32 {
    if step.x == 0 || step.y == 0 { return fine_slots[index].axis[select(select(1u, 3u, step.y < 0), select(0u, 2u, step.x < 0), step.x != 0)]; }
    return fine_slots[index].diagonal[select(select(3u, 2u, step.x < 0), select(0u, 1u, step.x < 0), step.y > 0)];
}

fn copy_at(index: u32, local: vec2<i32>, edges: u32, copy: i32) -> vec2<i32> {
    if copy == 0 { return fine_padded(index) + local; }
    let x = select(0, select(1, -1, (edges & 1u) != 0u), copy == 1 || copy == 3);
    let y = select(0, select(1, -1, (edges & 4u) != 0u), copy == 2 || copy == 3);
    let other = fine_neighbour(index, vec2<i32>(x, y));
    if other == MISSING { return fine_padded(index) + local + vec2<i32>(x, y); }
    return fine_padded(other) + local - vec2<i32>(x, y) * SLOT;
}

fn carry_copy_at(index: u32, local: vec2<i32>, edges: u32, copy: i32) -> vec2<i32> {
    if copy == 0 { return carry_padded(index) + local; }
    let x = select(0, select(1, -1, (edges & 1u) != 0u), copy == 1 || copy == 3);
    let y = select(0, select(1, -1, (edges & 4u) != 0u), copy == 2 || copy == 3);
    let other = fine_neighbour(index, vec2<i32>(x, y));
    if other == MISSING { return carry_padded(index) + local + vec2<i32>(x, y); }
    return carry_padded(other) + local - vec2<i32>(x, y) * SLOT;
}

fn is_fast_tile(index: u32) -> bool {
    let sl = fine_slots[index];
    return sl.present == 0x1FFu
        && sl.tile.x > 0 && sl.tile.y > 0
        && (sl.tile.x + 2) * SLOT <= cparams.doc_cells.x
        && (sl.tile.y + 2) * SLOT <= cparams.doc_cells.y;
}

fn fast_uv(index: u32, p_local: vec2<f32>, inv_dim: vec2<f32>) -> vec2<f32> {
    let p = round(p_local * 256.0) * (1.0 / 256.0);
    let td = vec2<i32>(
        select(0, select(1, -1, p.x < 0.0), p.x < 0.0 || p.x >= f32(SLOT)),
        select(0, select(1, -1, p.y < 0.0), p.y < 0.0 || p.y >= f32(SLOT)),
    );
    let s = select(fine_neighbour(index, td), index, td.x == 0 && td.y == 0);
    let loc = p - vec2<f32>(td * SLOT);
    return (vec2<f32>(carry_padded(s)) + loc + vec2<f32>(0.5)) * inv_dim;
}

fn fast_donor_origin(index: u32, p_local: vec2<f32>) -> vec2<i32> {
    let i0 = vec2<i32>(floor(p_local));
    let td = vec2<i32>(
        select(0, select(1, -1, i0.x < 0), i0.x < 0 || i0.x >= SLOT),
        select(0, select(1, -1, i0.y < 0), i0.y < 0 || i0.y >= SLOT),
    );
    let s = select(fine_neighbour(index, td), index, td.x == 0 && td.y == 0);
    let loc = i0 - td * SLOT;
    return fine_padded(s) + loc;
}

fn bilerp_f16_a_open(pos: vec2<f32>, anchor: vec2<i32>, inv_dim: vec2<f32>) -> vec4<f32> {
    let hi = vec2<f32>(max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let sp = round(clamp(pos, vec2<f32>(0.0), hi) * 256.0) * (1.0 / 256.0);
    let i0 = vec2<i32>(floor(sp));
    let b = box_is_open(i0);
    if b.x != 0u {
        let loc = i0 - (i0 / SLOT) * SLOT;
        let f = sp - vec2<f32>(i0);
        let uv = (vec2<f32>(carry_padded(b.y) + loc) + f + vec2<f32>(0.5)) * inv_dim;
        return textureSampleLevel(f16_a_in, linear_sampler, uv, 0.0);
    }
    let c0 = min(i0, max(cparams.doc_cells - vec2<i32>(2), vec2<i32>(0)));
    let c1 = min(c0 + vec2<i32>(1), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(c0);
    let mask = quad_mask(c0, c1, anchor);
    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u { let l = lookup_carry(c0); if l.inside { sum += textureLoad(f16_a_in, l.at, 0) * w00; wt += w00; } }
    if (mask & 2u) != 0u { let l = lookup_carry(vec2<i32>(c1.x, c0.y)); if l.inside { sum += textureLoad(f16_a_in, l.at, 0) * w10; wt += w10; } }
    if (mask & 4u) != 0u { let l = lookup_carry(vec2<i32>(c0.x, c1.y)); if l.inside { sum += textureLoad(f16_a_in, l.at, 0) * w01; wt += w01; } }
    if (mask & 8u) != 0u { let l = lookup_carry(c1); if l.inside { sum += textureLoad(f16_a_in, l.at, 0) * w11; wt += w11; } }
    if wt > 1e-6 { return sum / wt; }
    let la = lookup_carry(anchor);
    return select(vec4<f32>(0.0), textureLoad(f16_a_in, la.at, 0), la.inside);
}

fn bilerp_f16_state_open(pos: vec2<f32>, anchor: vec2<i32>, inv_dim: vec2<f32>) -> vec4<f32> {
    let hi = vec2<f32>(max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let sp = round(clamp(pos, vec2<f32>(0.0), hi) * 256.0) * (1.0 / 256.0);
    let i0 = vec2<i32>(floor(sp));
    let b = box_is_open(i0);
    if b.x != 0u {
        let loc = i0 - (i0 / SLOT) * SLOT;
        let f = sp - vec2<f32>(i0);
        let uv = (vec2<f32>(carry_padded(b.y) + loc) + f + vec2<f32>(0.5)) * inv_dim;
        return textureSampleLevel(f16_state_in, linear_sampler, uv, 0.0);
    }
    let c0 = min(i0, max(cparams.doc_cells - vec2<i32>(2), vec2<i32>(0)));
    let c1 = min(c0 + vec2<i32>(1), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(c0);
    let mask = quad_mask(c0, c1, anchor);
    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u { let l = lookup_carry(c0); if l.inside { sum += textureLoad(f16_state_in, l.at, 0) * w00; wt += w00; } }
    if (mask & 2u) != 0u { let l = lookup_carry(vec2<i32>(c1.x, c0.y)); if l.inside { sum += textureLoad(f16_state_in, l.at, 0) * w10; wt += w10; } }
    if (mask & 4u) != 0u { let l = lookup_carry(vec2<i32>(c0.x, c1.y)); if l.inside { sum += textureLoad(f16_state_in, l.at, 0) * w01; wt += w01; } }
    if (mask & 8u) != 0u { let l = lookup_carry(c1); if l.inside { sum += textureLoad(f16_state_in, l.at, 0) * w11; wt += w11; } }
    if wt > 1e-6 { return sum / wt; }
    let la = lookup_carry(anchor);
    return select(vec4<f32>(0.0), textureLoad(f16_state_in, la.at, 0), la.inside);
}

fn bilerp_f16_b_open(pos: vec2<f32>, anchor: vec2<i32>, inv_dim: vec2<f32>) -> vec4<f32> {
    let hi = vec2<f32>(max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let sp = round(clamp(pos, vec2<f32>(0.0), hi) * 256.0) * (1.0 / 256.0);
    let i0 = vec2<i32>(floor(sp));
    let b = box_is_open(i0);
    if b.x != 0u {
        let loc = i0 - (i0 / SLOT) * SLOT;
        let f = sp - vec2<f32>(i0);
        let uv = (vec2<f32>(carry_padded(b.y) + loc) + f + vec2<f32>(0.5)) * inv_dim;
        return textureSampleLevel(f16_b_in, linear_sampler, uv, 0.0);
    }
    let c0 = min(i0, max(cparams.doc_cells - vec2<i32>(2), vec2<i32>(0)));
    let c1 = min(c0 + vec2<i32>(1), max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0)));
    let f = sp - vec2<f32>(c0);
    let mask = quad_mask(c0, c1, anchor);
    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u { let l = lookup_carry(c0); if l.inside { sum += textureLoad(f16_b_in, l.at, 0) * w00; wt += w00; } }
    if (mask & 2u) != 0u { let l = lookup_carry(vec2<i32>(c1.x, c0.y)); if l.inside { sum += textureLoad(f16_b_in, l.at, 0) * w10; wt += w10; } }
    if (mask & 4u) != 0u { let l = lookup_carry(vec2<i32>(c0.x, c1.y)); if l.inside { sum += textureLoad(f16_b_in, l.at, 0) * w01; wt += w01; } }
    if (mask & 8u) != 0u { let l = lookup_carry(c1); if l.inside { sum += textureLoad(f16_b_in, l.at, 0) * w11; wt += w11; } }
    if wt > 1e-6 { return sum / wt; }
    let la = lookup_carry(anchor);
    return select(vec4<f32>(0.0), textureLoad(f16_b_in, la.at, 0), la.inside);
}

struct Extrema { lo: vec4<f32>, hi: vec4<f32> }

fn donor_extrema(at: vec2<i32>) -> Extrema {
    let a = textureLoad(state_in, at, 0);
    let b = textureLoad(state_in, at + vec2<i32>(1, 0), 0);
    let c = textureLoad(state_in, at + vec2<i32>(0, 1), 0);
    let d = textureLoad(state_in, at + vec2<i32>(1), 0);
    return Extrema(min(min(a, b), min(c, d)), max(max(a, b), max(c, d)));
}

fn open_donor_extrema(pos: vec2<f32>, anchor: vec2<i32>) -> Extrema {
    if any(anchor < vec2<i32>(0)) || any(anchor >= cparams.doc_cells) {
        return Extrema(vec4<f32>(0.0), vec4<f32>(0.0));
    }
    let last = max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0));
    let i0 = vec2<i32>(floor(clamp(pos, vec2<f32>(0.0), vec2<f32>(last))));
    let open_box = box_is_open(i0);
    if open_box.x != 0u { return donor_extrema(fine_padded(open_box.y) + i0 % SLOT); }
    let lo = min(i0, max(last - vec2<i32>(1), vec2<i32>(0)));
    let hi = min(lo + vec2<i32>(1), last);
    let mask = quad_mask(lo, hi, anchor);
    let anchor_at = lookup_fine(anchor);
    if !anchor_at.inside { return Extrema(vec4<f32>(0.0), vec4<f32>(0.0)); }
    let v = textureLoad(state_in, anchor_at.at, 0);
    var bounds = Extrema(v, v);
    for (var i = 0u; i < 4u; i += 1u) {
        if (mask & (1u << i)) != 0u {
            let loc = lookup_fine(select(lo, hi, vec2<bool>((i & 1u) != 0u, (i & 2u) != 0u)));
            if loc.inside {
                let value = textureLoad(state_in, loc.at, 0);
                bounds.lo = min(bounds.lo, value);
                bounds.hi = max(bounds.hi, value);
            }
        }
    }
    return bounds;
}

fn limited_transport(current: vec4<f32>, original: vec4<f32>, forward: vec4<f32>, reverse: vec4<f32>, water: Extrema, pigment: Extrema) -> vec4<f32> {
    let delta = (forward - original) + 0.5 * (original - reverse);
    return clamp(current + delta, vec4<f32>(water.lo.x, pigment.lo.yzw), vec4<f32>(water.hi.x, pigment.hi.yzw));
}

@compute @workgroup_size(64, 1)
fn coarse_zero_stats(@builtin(local_invocation_index) lane: u32) {
    for (var i = lane; i < arrayLength(&stats_rw); i += 64u) {
        atomicStore(&stats_rw[i], 0u);
    }
    let stride = arrayLength(&tile_flags) >> 3u;
    let out_base = (2u + (1u - cparams.fine_parity)) * stride;
    for (var i = lane; i < stride; i += 64u) {
        atomicStore(&tile_flags[out_base + i], 0u);
        atomicStore(&tile_flags[4u * stride + i], 0u);
        atomicStore(&tile_flags[5u * stride + i], 0u);
        atomicStore(&tile_flags[6u * stride + i], 0u);
        atomicStore(&tile_flags[7u * stride + i], 0u);
    }
}

@compute @workgroup_size(8, 8)
fn coarse_restrict(@builtin(global_invocation_id) id: vec3<u32>) {
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(q_out, out_at, vec4<f32>(0.0));
        textureStore(q_aux_out, out_at, vec4<f32>(0.0));
        return;
    }
    var sum_mf = 0.0;
    var sum_film = 0.0;
    var admitted = 0u;
    let step_px = i32(SCALE);
    let lo = c * CANONICAL_COARSE;
    let hi = lo + CANONICAL_COARSE;
    let begin = lo / step_px;
    let end = (hi + step_px - 1) / step_px;
    for (var yy = begin.y; yy < end.y; yy += 1) {
        for (var xx = begin.x; xx < end.x; xx += 1) {
            let g = vec2<i32>(xx, yy);
            if fine_admitted(g) {
                admitted += 1u;
                let film = fine_film(g);
                let t = clamp(film / MOM_FILM, 0.0, 1.0);
                if CELL_PX == 4u {
                    sum_film += film;
                    sum_mf += t * t;
                } else {
                    let overlap = min(hi, (g + 1) * step_px) - max(lo, g * step_px);
                    let weight = f32(overlap.x * overlap.y);
                    sum_film += film * weight;
                    sum_mf += (t * t) * weight;
                }
            }
        }
    }
    textureStore(q_out, out_at, vec4<f32>(sum_mf / 25.0, 0.0, 0.0, 0.0));
    let film_out = select(sum_film / 25.0, -1.0, cparams.selected != 0u && admitted == 0u);
    textureStore(q_aux_out, out_at, vec4<f32>(film_out, 0.0, 0.0, 0.0));
}

fn clamp_u(u: vec2<f32>) -> vec2<f32> {
    let m = length(u);
    return select(u, u * (MAX_COARSE_U / m), m > MAX_COARSE_U);
}

fn contact_drag(f: CoarseForce, at: vec2<f32>) -> f32 {
    let relative = at - f.center;
    let t = clamp(dot(relative, f.segment) / max(dot(f.segment, f.segment), 1e-9), -1.0, 1.0);
    return f.drag * clamp((1.0 - length(relative - t * f.segment) / (f.radius + 2.5 / SCALE)) * 2.0, 0.0, 1.0);
}

fn clamp_u_repeat(u_in: vec2<f32>, count: u32) -> vec2<f32> {
    var u = u_in;
    for (var c = 0u; c < count; c += 1u) {
        let m = length(u);
        if !(m > MAX_COARSE_U) {
            break;
        }
        u *= MAX_COARSE_U / m;
    }
    return u;
}

fn load_force(base: u32) -> CoarseForce {
    return CoarseForce(
        vec2<f32>(bitcast<f32>(forces[base]), bitcast<f32>(forces[base + 1u])),
        bitcast<f32>(forces[base + 2u]),
        bitcast<f32>(forces[base + 3u]),
        vec2<f32>(bitcast<f32>(forces[base + 4u]), bitcast<f32>(forces[base + 5u])),
        vec2<f32>(bitcast<f32>(forces[base + 6u]), bitcast<f32>(forces[base + 7u])),
    );
}

fn apply_group_forces(u_start: vec2<f32>, xf: vec2<f32>, group_idx: u32) -> vec2<f32> {
    var u = u_start;
    var any_u = false;
    if (cparams.force_flags & 1u) != 0u {
        let h0 = forces[group_idx * 2u];
        let start = h0 & 0xffffu;
        let lead_clamps = h0 >> 16u;
        let count = forces[group_idx * 2u + 1u];
        if lead_clamps != 0u {
            u = clamp_u_repeat(u, lead_clamps);
            any_u = any_u || max(abs(u.x), abs(u.y)) > 1e-4;
        }
        let end = start + count;
        for (var k = start; k < end; k += 1u) {
            let entry = forces[k];
            let f = load_force(entry & 0xffffu);
            let d = contact_drag(f, xf);
            if d != 0.0 {
                u += d * (f.goal - u);
            }
            let clamps_after = entry >> 16u;
            if clamps_after != 0u {
                u = clamp_u_repeat(u, clamps_after);
                any_u = any_u || max(abs(u.x), abs(u.y)) > 1e-4;
            }
        }
    } else if cparams.batch_clamps != 0u {
        u = clamp_u_repeat(u, cparams.batch_clamps);
        any_u = max(abs(u.x), abs(u.y)) > 1e-4;
    }
    if any_u && atomicLoad(&stats_rw[FLAG_ANY_U]) == 0u {
        atomicMax(&stats_rw[FLAG_ANY_U], 1u);
    }
    return u;
}

@compute @workgroup_size(8, 8)
fn coarse_blur_force(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) wg: vec3<u32>,
) {
    let slot_idx = cparams.chunk_base + wg.z;
    let cs = coarse_slots[slot_idx];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(meta_out, out_at, vec4<f32>(0.0));
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let m0 = load_q(c);
    let me = load_q(c + vec2<i32>(1, 0));
    let mw = load_q(c + vec2<i32>(-1, 0));
    let ms = load_q(c + vec2<i32>(0, 1));
    let mn = load_q(c + vec2<i32>(0, -1));
    let mse = load_q(c + vec2<i32>(1, 1));
    let mnw = load_q(c + vec2<i32>(-1, -1));
    let msw = load_q(c + vec2<i32>(-1, 1));
    let mne = load_q(c + vec2<i32>(1, -1));
    let mc = (4.0 * m0 + 2.0 * ((me + mw) + (ms + mn)) + ((mse + mnw) + (msw + mne))) / 16.0;
    let raw_film = textureLoad(q_aux_in, out_at, 0).x;
    let live = select(smoothstep(0.0, 0.1, mc), 0.0, raw_film < 0.0);
    let film_c = max(raw_film, 0.0);
    textureStore(meta_out, out_at, vec4<f32>(mc, live, film_c, 0.0));
    let group_idx = (cparams.header_base + wg.z) * 4u + wg.y * 2u + wg.x;
    let u = apply_group_forces(textureLoad(u_in, out_at, 0).xy, vec2<f32>(c) * RATIO + OFFSET, group_idx);
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn coarse_apply_forces(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) wg: vec3<u32>,
) {
    let slot_idx = cparams.chunk_base + wg.z;
    let cs = coarse_slots[slot_idx];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let group_idx = (cparams.header_base + wg.z) * 4u + wg.y * 2u + wg.x;
    let u = apply_group_forces(textureLoad(u_in, out_at, 0).xy, vec2<f32>(c) * RATIO + OFFSET, group_idx);
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
}

fn friction_time(film: f32) -> f32 {
    return min(TAU_REF * film * film, TAU_MAX);
}

@compute @workgroup_size(8, 8)
fn coarse_advect_friction(@builtin(global_invocation_id) id: vec3<u32>) {
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let m = textureLoad(meta_in, out_at, 0);
    let u0 = textureLoad(u_in, out_at, 0).xy;
    if stats_ro[FLAG_ANY_U] == 0u {
        textureStore(u_out, out_at, vec4<f32>(u0 * m.y, 0.0, 0.0));
        return;
    }
    var u = bilerp_u(vec2<f32>(c) - u0 / RATIO);
    let tau = friction_time(m.z);
    u *= exp(-1.0 / max(60.0 * tau, 1e-3));
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn coarse_vort(@builtin(global_invocation_id) id: vec3<u32>) {
    if stats_ro[FLAG_ANY_U] == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(q_out, out_at, vec4<f32>(0.0));
        return;
    }
    let ue = load_u(c + vec2<i32>(1, 0)).y;
    let uw = load_u(c + vec2<i32>(-1, 0)).y;
    let us = load_u(c + vec2<i32>(0, 1)).x;
    let un = load_u(c + vec2<i32>(0, -1)).x;
    let vort = 0.5 * (ue - uw) - 0.5 * (us - un);
    textureStore(q_out, out_at, vec4<f32>(vort, 0.0, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn coarse_confine(@builtin(global_invocation_id) id: vec3<u32>) {
    if stats_ro[FLAG_ANY_U] == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let m = textureLoad(meta_in, out_at, 0);
    let vort = load_q(c);
    let gx = 0.5 * (abs(load_q(c + vec2<i32>(1, 0))) - abs(load_q(c + vec2<i32>(-1, 0))));
    let gy = 0.5 * (abs(load_q(c + vec2<i32>(0, 1))) - abs(load_q(c + vec2<i32>(0, -1))));
    let norm = length(vec2<f32>(gx, gy)) + 1e-6;
    let t = clamp(m.z / MOM_FILM, 0.0, 1.0);
    let gate = t * t;
    var f = (CONFINE_K * gate * vort / norm) * vec2<f32>(gy, -gx);
    let fmag = length(f);
    if fmag > CONFINE_CAP { f *= CONFINE_CAP / max(fmag, 1e-9); }
    let u = (textureLoad(u_in, out_at, 0).xy + f) * m.y;
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn coarse_visc(@builtin(global_invocation_id) id: vec3<u32>) {
    if stats_ro[FLAG_ANY_U] == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        textureStore(q_out, out_at, vec4<f32>(0.0));
        return;
    }
    let m = textureLoad(meta_in, out_at, 0);
    let u0 = textureLoad(u_in, out_at, 0).xy;
    let ue = load_u(c + vec2<i32>(1, 0));
    let uw = load_u(c + vec2<i32>(-1, 0));
    let us = load_u(c + vec2<i32>(0, 1));
    let un = load_u(c + vec2<i32>(0, -1));
    let lap = (ue + uw) + (us + un) - 4.0 * u0;
    let u = (u0 + COARSE_NU * lap) * m.y;
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
    textureStore(q_out, out_at, vec4<f32>(0.0));
}

@compute @workgroup_size(8, 8)
fn coarse_div(@builtin(global_invocation_id) id: vec3<u32>) {
    if stats_ro[FLAG_ANY_U] == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let film_mask = textureLoad(meta_in, out_at, 0);
    let tau = friction_time(film_mask.z);
    let depth_mm = FILM_DEPTH_MM * film_mask.z;
    let length_sq = GRAVITY_MM_S2 * depth_mm * TICK_SECONDS * TICK_SECONDS * (tau / (tau + TICK_SECONDS));
    let weight = film_mask.y * length_sq / (4.0 * length_sq + COARSE_CELL_MM * COARSE_CELL_MM);
    let ue = load_u_zero(c + vec2<i32>(1, 0)).x;
    let uw = load_u_zero(c + vec2<i32>(-1, 0)).x;
    let vs = load_u_zero(c + vec2<i32>(0, 1)).y;
    let vn = load_u_zero(c + vec2<i32>(0, -1)).y;
    let div = 0.5 * ((ue - uw) + (vs - vn));
    textureStore(u_out, out_at, vec4<f32>(div, weight, 0.0, 0.0));
}

var<workgroup> pressure_mid: array<f32, 100>;
var<workgroup> pressure_active: u32;

fn pressure_neighbours(c: vec2<i32>) -> f32 {
    return (load_q(c + vec2<i32>(1, 0)) + load_q(c - vec2<i32>(1, 0)))
        + (load_q(c + vec2<i32>(0, 1)) + load_q(c - vec2<i32>(0, 1)));
}

fn first_pressure(c: vec2<i32>) -> f32 {
    let cc = clamp(c, vec2<i32>(0), cparams.doc_coarse - 1);
    let l = lookup_coarse(cc);
    if !l.inside { return 0.0; }
    let dl = textureLoad(u_aux_in, l.at, 0).xy;
    return (pressure_neighbours(cc) - dl.x) * dl.y;
}

@compute @workgroup_size(8, 8)
fn coarse_jacobi(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) lane: u32) {
    if lane == 0u { pressure_active = stats_ro[FLAG_ANY_U]; }
    if workgroupUniformLoad(&pressure_active) == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    let base = c - vec2<i32>(lid.xy);
    let k = (lid.y + 1u) * 10u + lid.x + 1u;
    let dl = textureLoad(u_aux_in, out_at, 0).xy;
    if all(c < cparams.doc_coarse) {
        pressure_mid[k] = (pressure_neighbours(c) - dl.x) * dl.y;
    } else {
        pressure_mid[k] = first_pressure(c);
    }
    if lane < 32u {
        let edge = i32(lane % 8u);
        var offset = vec2<i32>(edge, -1);
        switch lane / 8u {
            case 1u: { offset = vec2<i32>(edge, 8); }
            case 2u: { offset = vec2<i32>(-1, edge); }
            case 3u: { offset = vec2<i32>(8, edge); }
            default: {}
        }
        pressure_mid[(offset.y + 1) * 10 + offset.x + 1] = first_pressure(base + offset);
    }
    workgroupBarrier();
    let nb = (pressure_mid[k + 1u] + pressure_mid[k - 1u]) + (pressure_mid[k + 10u] + pressure_mid[k - 10u]);
    textureStore(q_out, out_at, vec4<f32>(select(0.0, (nb - dl.x) * dl.y, all(c < cparams.doc_coarse)), 0., 0., 0.));
}

var<workgroup> projected_motion: atomic<u32>;

@compute @workgroup_size(8, 8)
fn coarse_project(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if lane == 0u { atomicStore(&projected_motion, 0u); }
    workgroupBarrier();
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    var u = vec2<f32>(0.0);
    var energy = 0.0;
    if all(c < cparams.doc_coarse) {
        u = textureLoad(u_in, out_at, 0).xy;
        if atomicLoad(&stats_rw[FLAG_ANY_U]) != 0u {
            let m = textureLoad(meta_in, out_at, 0);
            let gx = 0.5 * (load_q(c + vec2<i32>(1, 0)) - load_q(c - vec2<i32>(1, 0)));
            let gy = 0.5 * (load_q(c + vec2<i32>(0, 1)) - load_q(c - vec2<i32>(0, 1)));
            u = clamp_u((u - vec2<f32>(gx, gy)) * m.y);
            energy = dot(u, u) * m.x;
            let speed = max(abs(u.x), abs(u.y));
            if speed > 1e-4 { atomicOr(&projected_motion, select(1u, 3u, speed > 0.25 * D_MIN)); }
        }
    }
    textureStore(u_out, out_at, vec4<f32>(u, 0.0, 0.0));
    textureStore(q_aux_out, out_at, vec4<f32>(energy, 0.0, 0.0, 0.0));
    workgroupBarrier();
    let motion = atomicLoad(&projected_motion);
    if motion == 0u { return; }
    if lane == 0u { atomicMax(&stats_rw[FLAG_MOVING], 1u); }
    if motion < 2u { return; }
    let block = c - (local % 8);
    let first = select(vec2<i32>(floor(vec2<f32>(block - 1) * RATIO + OFFSET)) - 1, (block - 1) * CANONICAL_COARSE + 1, CELL_PX == 4u);
    let end = select(vec2<i32>(ceil(vec2<f32>(block + 8) * RATIO + OFFSET)) + 1, (block + 8) * CANONICAL_COARSE + 3, CELL_PX == 4u);
    let apron = i32(MAX_COARSE_U) + 2;
    let lo = max(first - apron, vec2<i32>(0)) / SLOT;
    let hi = min((end + apron) / SLOT, cparams.fine_grid - 1);
    let size = hi - lo + 1;
    if i32(lane) < size.x * size.y {
        let tile = lo + vec2<i32>(i32(lane) % size.x, i32(lane) / size.x);
        let entry = fine_grid[tile.y * cparams.fine_grid.x + tile.x];
        if entry != 0u {
            let core = all(tile * SLOT <= end) && all((tile + 1) * SLOT > first);
            atomicOr(&stats_rw[STATS_HEADER_WORDS + entry - 1u], select(2u, 3u, core));
        }
    }
}

@compute @workgroup_size(8, 8)
fn coarse_tea_grad(@builtin(global_invocation_id) id: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let cs = coarse_slots[id.z];
    let local = vec2<i32>(id.xy);
    let c = cs.tile * COARSE_TILE + local;
    let out_at = coarse_origin(cs.slot) + local;
    if any(c >= cparams.doc_coarse) {
        textureStore(u_out, out_at, vec4<f32>(0.0));
        return;
    }
    let gx = 0.5 * (load_q(c + vec2<i32>(1, 0)) - load_q(c + vec2<i32>(-1, 0))) / RATIO;
    let gy = 0.5 * (load_q(c + vec2<i32>(0, 1)) - load_q(c + vec2<i32>(0, -1))) / RATIO;
    textureStore(u_out, out_at, vec4<f32>(clamp_u(vec2<f32>(gx, gy)), 0.0, 0.0));
}

fn carry_core(slot: u32) -> bool { return (stats_ro[STATS_HEADER_WORDS + slot] & 1u) != 0u; }
fn carry_apron(slot: u32) -> bool { return stats_ro[STATS_HEADER_WORDS + slot] != 0u; }

@compute @workgroup_size(8, 8)
fn carry_prep(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    let local = vec2<i32>(id.xy);
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    let st = textureLoad(state_in, at, 0);
    let word = textureLoad(link_in, at, 0).x;
    let admitted = cparams.selected == 0u || (word & LINK_ADMITTED) != 0u;
    let film = max(st.x - capacity_of(word), 0.0);
    let t = clamp(film / MOM_FILM, 0.0, 1.0);
    let mf4 = vec4<f32>(select(0.0, t * t, admitted), 0.0, 0.0, 0.0);
    textureStore(f16_state_out, cat, st);
    textureStore(f16_a_out, cat, mf4);
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                let x = select(0, select(1, -1, (edges & 1u) != 0u), copy == 1 || copy == 3);
                let y = select(0, select(1, -1, (edges & 4u) != 0u), copy == 2 || copy == 3);
                let other = fine_neighbour(index, vec2<i32>(x, y));
                if other == MISSING {
                    let dst = carry_padded(index) + local + vec2<i32>(x, y);
                    textureStore(f16_state_out, dst, st);
                    textureStore(f16_a_out, dst, vec4<f32>(0.0));
                } else {
                    let dst = carry_padded(other) + local - vec2<i32>(x, y) * SLOT;
                    textureStore(f16_state_out, dst, st);
                    textureStore(f16_a_out, dst, mf4);
                }
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_mf_b1(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    let local = vec2<i32>(id.xy);
    let cat = carry_padded(index) + local;
    let g = fine_slots[index].tile * SLOT + local;
    let doc_max = max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0));
    let mf_c = textureLoad(f16_a_in, cat, 0).x;
    var b1 = 0.0;
    if g.x >= 1 && g.x < doc_max.x && g.y >= 1 && g.y < doc_max.y {
        let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_a_in));
        let base = vec2<f32>(cat) + 0.5;
        let s00 = textureSampleLevel(f16_a_in, linear_sampler, (base + vec2<f32>(-0.5, -0.5)) * inv_dim, 0.0).x;
        let s10 = textureSampleLevel(f16_a_in, linear_sampler, (base + vec2<f32>(0.5, -0.5)) * inv_dim, 0.0).x;
        let s01 = textureSampleLevel(f16_a_in, linear_sampler, (base + vec2<f32>(-0.5, 0.5)) * inv_dim, 0.0).x;
        let s11 = textureSampleLevel(f16_a_in, linear_sampler, (base + vec2<f32>(0.5, 0.5)) * inv_dim, 0.0).x;
        b1 = 0.25 * (s00 + s10 + s01 + s11);
    } else {
        for (var dy = -1; dy <= 1; dy += 1) {
            let wy = select(1.0, 2.0, dy == 0);
            for (var dx = -1; dx <= 1; dx += 1) {
                let wx = select(1.0, 2.0, dx == 0);
                let l = lookup_carry(clamp(g + vec2<i32>(dx, dy), vec2<i32>(0), doc_max));
                if l.inside { b1 += (wx * wy / 16.0) * textureLoad(f16_a_in, l.at, 0).x; }
            }
        }
    }
    let out_v = vec4<f32>(b1, mf_c, 0.0, 0.0);
    textureStore(f16_b_out, cat, out_v);
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                textureStore(f16_b_out, carry_copy_at(index, local, edges, copy), out_v);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_disp(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    let local = vec2<i32>(id.xy);
    let cat = carry_padded(index) + local;
    let g = fine_slots[index].tile * SLOT + local;
    let doc_max = max(cparams.doc_cells - vec2<i32>(1), vec2<i32>(0));
    var total = vec4<f32>(0.0);
    if carry_core(index) && all(g < cparams.doc_cells) && fine_admitted(g) {
        let b1_mf = textureLoad(f16_b_in, cat, 0).xy;
        var mf_c = b1_mf.y;
        var m_d = 0.0;
        let interior_full = (fine_slots[index].present == 0x1FFu) || (local.x >= 1 && local.x <= SLOT - 2 && local.y >= 1 && local.y <= SLOT - 2);
        if interior_full && g.x >= 1 && g.x < doc_max.x && g.y >= 1 && g.y < doc_max.y {
            let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_b_in));
            let base = vec2<f32>(cat) + 0.5;
            let s00 = textureSampleLevel(f16_b_in, linear_sampler, (base + vec2<f32>(-0.5, -0.5)) * inv_dim, 0.0).x;
            let s10 = textureSampleLevel(f16_b_in, linear_sampler, (base + vec2<f32>(0.5, -0.5)) * inv_dim, 0.0).x;
            let s01 = textureSampleLevel(f16_b_in, linear_sampler, (base + vec2<f32>(-0.5, 0.5)) * inv_dim, 0.0).x;
            let s11 = textureSampleLevel(f16_b_in, linear_sampler, (base + vec2<f32>(0.5, 0.5)) * inv_dim, 0.0).x;
            m_d = 0.25 * (s00 + s10 + s01 + s11);
        } else {
            m_d = eval_blur2_exact(g, doc_max);
        }
        let cp = (vec2<f32>(g) - OFFSET) * (1.0 / RATIO);
        let u_c = clamp_u(bilerp_u(cp));
        var d_raw = u_c * m_d;
        var mag = length(d_raw);
        if abs(mag - 0.5 * D_MIN) <= length(u_c) * 0.002 + 1e-4 {
            m_d = eval_blur2_exact(g, doc_max);
            mf_c = fine_mf(g);
            d_raw = u_c * m_d;
            mag = length(d_raw);
        }
        let moving = mag > 0.5 * D_MIN;
        let fade = max(smoothstep(0.5 * D_MIN, 1.5 * D_MIN, mag), 0.005);
        let tea = clamp_u(bilerp_u_aux(cp) * mf_c);
        total = select(vec4<f32>(0.0), vec4<f32>(d_raw * fade, tea), moving);
    }
    textureStore(f16_a_out, cat, total);
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                textureStore(f16_a_out, carry_copy_at(index, local, edges, copy), total);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_fwd_fast(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u || cparams.selected != 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    if !is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    let dt = textureLoad(f16_a_in, cat, 0);
    let moving = any(dt.xy != vec2<f32>(0.0));
    var f1 = textureLoad(f16_state_in, cat, 0);
    var offs = vec4<f32>(OUTSIDE_SENTINEL, 0.0, 0.0, 0.0);
    if moving {
        let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
        let d = clamp_u(dt.xy);
        let tea = clamp_u(dt.zw);
        let lx = vec2<f32>(local);
        let d_mid = clamp_u(textureSampleLevel(f16_a_in, linear_sampler, fast_uv(index, lx - 0.5 * d, inv_dim), 0.0).xy);
        let src_off = -d_mid;
        let tsrc_off = clamp_u(src_off + TEA_K * tea);
        let w_fwd = textureSampleLevel(f16_state_in, linear_sampler, fast_uv(index, lx + src_off, inv_dim), 0.0).x;
        let s_fwd = textureSampleLevel(f16_state_in, linear_sampler, fast_uv(index, lx + tsrc_off, inv_dim), 0.0).yzw;
        f1 = vec4<f32>(w_fwd, s_fwd);
        offs = vec4<f32>(src_off, tsrc_off);
    }
    textureStore(f16_b_out, cat, f1);
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(offs));
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                textureStore(f16_b_out, carry_copy_at(index, local, edges, copy), f1);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_fwd_hw(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_apron(index) { return; }
    if cparams.selected == 0u && is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let g = fine_slots[index].tile * SLOT + local;
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    var f1 = vec4<f32>(0.0);
    var offs = vec4<f32>(OUTSIDE_SENTINEL, 0.0, 0.0, 0.0);
    if all(g < cparams.doc_cells) {
        let dt = textureLoad(f16_a_in, cat, 0);
        if !any(dt.xy != vec2<f32>(0.0)) || !fine_admitted(g) {
            f1 = textureLoad(f16_state_in, cat, 0);
        } else {
            let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
            let d = clamp_u(dt.xy);
            let tea = clamp_u(dt.zw);
            let x = vec2<f32>(g);
            let mid = ray_clamp_from(g, x, x - 0.5 * d);
            let d_mid = clamp_u(bilerp_f16_a_open(mid.pos, mid.anchor, inv_dim).xy);
            let src = ray_clamp_from(g, x, x - d_mid);
            let tsrc_target = x + clamp_u((src.pos - x) + TEA_K * tea);
            let tsrc = ray_clamp_from(src.anchor, src.pos, tsrc_target);
            let w_fwd = bilerp_f16_state_open(src.pos, src.anchor, inv_dim).x;
            let s_fwd = bilerp_f16_state_open(tsrc.pos, tsrc.anchor, inv_dim).yzw;
            f1 = vec4<f32>(w_fwd, s_fwd);
            offs = vec4<f32>(src.pos - x, tsrc.pos - x);
        }
    }
    textureStore(f16_b_out, cat, f1);
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(offs));
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                textureStore(f16_b_out, carry_copy_at(index, local, edges, copy), f1);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn carry_mc_fast(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u || cparams.selected != 0u { return; }
    let index = dispatched(gid.z);
    if !carry_core(index) { return; }
    if !is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    let offs = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    if offs.x >= 1e19 {
        textureStore(flux_a_out, at, bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0)));
        return;
    }
    let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
    let lx = vec2<f32>(local);
    let src = lx + offs.xy;
    let tsrc = lx + offs.zw;
    let rev_w = lx - offs.xy;
    let rev_s = lx - offs.zw;
    let f1 = textureLoad(f16_b_in, cat, 0);
    let orig = textureLoad(f16_state_in, cat, 0);
    let w_rev = textureSampleLevel(f16_b_in, linear_sampler, fast_uv(index, rev_w, inv_dim), 0.0).x;
    let s_rev = textureSampleLevel(f16_b_in, linear_sampler, fast_uv(index, rev_s, inv_dim), 0.0).yzw;
    let transported = limited_transport(textureLoad(state_in, at, 0), orig, f1, vec4<f32>(w_rev, s_rev),
        donor_extrema(fast_donor_origin(index, src)), donor_extrema(fast_donor_origin(index, tsrc)));
    textureStore(flux_a_out, at, bitcast<vec4<u32>>(transported));
}

@compute @workgroup_size(8, 8)
fn carry_mc_hw(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if stats_ro[FLAG_MOVING] == 0u { return; }
    let index = dispatched(gid.z);
    if !carry_core(index) { return; }
    if cparams.selected == 0u && is_fast_tile(index) { return; }
    let local = vec2<i32>(id.xy);
    let g = fine_slots[index].tile * SLOT + local;
    let at = fine_padded(index) + local;
    let cat = carry_padded(index) + local;
    let offs = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    if any(g >= cparams.doc_cells) || offs.x >= 1e19 {
        textureStore(flux_a_out, at, bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0)));
        return;
    }
    let inv_dim = 1.0 / vec2<f32>(textureDimensions(f16_state_in));
    let x = vec2<f32>(g);
    let src = ray_clamp_from(g, x, x + offs.xy);
    let tsrc = ray_clamp_from(src.anchor, src.pos, x + offs.zw);
    let rev_w = ray_clamp_from(g, x, x - offs.xy);
    let rev_s = ray_clamp_from(g, x, x - offs.zw);
    let f1 = textureLoad(f16_b_in, cat, 0);
    let orig = textureLoad(f16_state_in, cat, 0);
    let w_rev = bilerp_f16_b_open(rev_w.pos, rev_w.anchor, inv_dim).x;
    let s_rev = bilerp_f16_b_open(rev_s.pos, rev_s.anchor, inv_dim).yzw;
    let transported = limited_transport(textureLoad(state_in, at, 0), orig, f1, vec4<f32>(w_rev, s_rev),
        open_donor_extrema(src.pos, src.anchor), open_donor_extrema(tsrc.pos, tsrc.anchor));
    textureStore(flux_a_out, at, bitcast<vec4<u32>>(transported));
}

var<workgroup> wg_sum_b: array<vec3<f32>, 64>;
var<workgroup> wg_sum_a: array<vec3<f32>, 64>;

@compute @workgroup_size(64)
fn carry_sum_tiles(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let moving_tick = stats_ro[FLAG_MOVING] != 0u;
    var sb = vec3<f32>(0.0);
    var sa = vec3<f32>(0.0);
    let index = dispatched(gid.z);
    if moving_tick && carry_core(index) {
        let base = fine_padded(index);
        let step = SLOT / 8;
        let bx = i32(lane & 7u) * step;
        let by = i32(lane >> 3u) * step;
        for (var dy = 0; dy < step; dy += 1) {
            let y = by + dy;
            for (var dx = 0; dx < step; dx += 1) {
                let at = base + vec2<i32>(bx + dx, y);
                let mc = bitcast<vec4<f32>>(textureLoad(flux_a_in, at, 0));
                if mc.x >= 0.0 {
                    sb += textureLoad(state_in, at, 0).yzw;
                    sa += max(mc.yzw, vec3<f32>(0.0));
                }
            }
        }
    }
    wg_sum_b[lane] = sb;
    wg_sum_a[lane] = sa;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_sum_b[lane] += wg_sum_b[lane + stride];
            wg_sum_a[lane] += wg_sum_a[lane + stride];
        }
        workgroupBarrier();
    }
    if moving_tick && lane == 0u {
        let out_idx = (cparams.chunk_base + gid.z) * 2u;
        tile_sums_rw[out_idx] = vec4<f32>(wg_sum_b[0], 0.0);
        tile_sums_rw[out_idx + 1u] = vec4<f32>(wg_sum_a[0], 0.0);
    }
}

@compute @workgroup_size(64)
fn carry_scales(@builtin(local_invocation_index) lane: u32) {
    let moving_tick = stats_ro[FLAG_MOVING] != 0u;
    var sb = vec3<f32>(0.0);
    var sa = vec3<f32>(0.0);
    if moving_tick {
        for (var i = lane; i < cparams.tile_count; i += 64u) {
            sb += tile_sums_ro[i * 2u].xyz;
            sa += tile_sums_ro[i * 2u + 1u].xyz;
        }
    }
    wg_sum_b[lane] = sb;
    wg_sum_a[lane] = sa;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_sum_b[lane] += wg_sum_b[lane + stride];
            wg_sum_a[lane] += wg_sum_a[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        if !moving_tick {
            tile_sums_rw[0] = vec4<f32>(1.0);
        } else {
            let b = wg_sum_b[0];
            let a = wg_sum_a[0];
            let sr = select(0.0, select(1.0, clamp(b.x / max(a.x, 1e-30), 0.9, 1.1), a.x > 1e-12), b.x > 0.0);
            let sg = select(0.0, select(1.0, clamp(b.y / max(a.y, 1e-30), 0.9, 1.1), a.y > 1e-12), b.y > 0.0);
            let sb_c = select(0.0, select(1.0, clamp(b.z / max(a.z, 1e-30), 0.9, 1.1), a.z > 1e-12), b.z > 0.0);
            tile_sums_rw[0] = vec4<f32>(1.0, sr, sg, sb_c);
        }
    }
}

fn carry_activity_pack(old_s: vec4<f32>, new_s: vec4<f32>, old_dep: vec4<f32>, dep: vec4<f32>, cap: f32, new_work: bool, prior_work: bool) -> u32 {
    let phi0 = phi_of(old_s.x, cap);
    let phi1 = phi_of(new_s.x, cap);
    let sf0 = phi0 * (1.0 + WET_DARKENING * clamp(old_s.x / cap, 0.0, 1.0));
    let sf1 = phi1 * (1.0 + WET_DARKENING * clamp(new_s.x / cap, 0.0, 1.0));
    let sus0 = old_s.yzw * sf0;
    let sus1 = new_s.yzw * sf1;
    let dp0_rgb = old_dep.xyz + old_s.yzw * (1.0 - phi0);
    let dp1_rgb = dep.xyz + new_s.yzw * (1.0 - phi1);
    let ds = select(sus1 - sus0, vec3<f32>(0.0), all(new_s.yzw == old_s.yzw) && sf1 == sf0);
    let dd = select(dp1_rgb - dp0_rgb, vec3<f32>(0.0), all(dep.xyz == old_dep.xyz) && all(new_s.yzw == old_s.yzw) && phi1 == phi0);
    let ext0 = max(old_dep.w, min(old_s.x / cap, 2.0));
    let ext1 = max(dep.w, min(new_s.x / cap, 2.0));
    let cov0 = clamp(1.4 * ext0, 0.0, 1.0);
    let cov1 = clamp(1.4 * ext1, 0.0, 1.0);
    let wt0 = clamp(ext0, 0.0, 1.0);
    let wt1 = clamp(ext1, 0.0, 1.0);
    let q_sus = select(0.0, min(max(max(sus0.x, sus0.y), max(sus0.z, max(sus1.x, max(sus1.y, sus1.z)))), 1.0) * 0.0005, any(sus1 != sus0));
    let q_dp = select(0.0, min(max(max(dp0_rgb.x, dp0_rgb.y), max(dp0_rgb.z, max(dp1_rgb.x, max(dp1_rgb.y, dp1_rgb.z)))), 1.0) * 0.0009, any(dp1_rgb != dp0_rgb));
    let q_wt = select(0.0, max(wt0, wt1) * 0.004, wt1 != wt0);
    let change = channel_span(ds) + 1.8 * channel_span(dd) + 9.4 * abs(cov1 - cov0) + 4.0 * abs(wt1 - wt0) + q_sus + q_dp + q_wt;
    let wet_flip = (old_s.x > WET) != (new_s.x > WET);
    let cov_dirty = cov1 != cov0;
    return pack_uf16_up(change)
        | (pack_uf11_up(new_s.x) << 16u)
        | select(0u, 1u << 27u, new_work)
        | select(0u, 1u << 28u, prior_work)
        | select(0u, 1u << 29u, new_s.x > WET)
        | select(0u, 1u << 30u, wet_flip)
        | select(0u, 1u << 31u, cov_dirty);
}

@compute @workgroup_size(8, 8)
fn carry_apply_full(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if lane == 0u { atomicStore(&wg_state, 0u); }
    workgroupBarrier();
    let moving_tick = stats_ro[FLAG_MOVING] != 0u;
    let index = dispatched(gid.z);
    let local = vec2<i32>(id.xy);
    let at = fine_padded(index) + local;
    let old_s = textureLoad(state_in, at, 0);
    let old_pops = textureLoad(pops_in, at, 0);
    let old_dep = textureLoad(dep_in, at, 0);
    let link_word = textureLoad(link_in, at, 0).x;
    let cap = capacity_of(link_word);
    var new_s = old_s;
    var pops = old_pops;
    var dep = old_dep;
    if moving_tick && carry_core(index) {
        let mc = bitcast<vec4<f32>>(textureLoad(flux_a_in, at, 0));
        if mc.x >= 0.0 {
            new_s = max(mc * tile_sums_ro[0], vec4<f32>(0.0));
        }
        let w_moved = new_s.x != old_s.x;
        if w_moved {
            let kept = old_s.x >= MOBILE && new_s.x >= MOBILE;
            let scaled = select(vec4<f32>(new_s.x / (6.0 * SCALE * SCALE)), old_pops * (new_s.x / max(old_s.x, MOBILE)), kept);
            pops = select(vec4<f32>(0.0), scaled, new_s.x >= MOBILE);
            let psum = sum4(pops);
            if psum > new_s.x { pops *= new_s.x / max(psum, 1e-30); }
            dep.w = max(dep.w, min(new_s.x / cap, 2.0));
        }
    }
    let water_bits = select(0u, 1u, new_s.x > contact_capacity_floor(link_word))
        | select(0u, 2u, bitcast<u32>(new_s.x) != 0u || any(bitcast<vec4<u32>>(pops) != vec4<u32>(0u)));
    if water_bits != 0u { atomicOr(&wg_state, water_bits); }
    textureStore(state_out, at, new_s);
    textureStore(pops_out, at, pops);
    textureStore(dep_out, at, dep);
    let edges = rim(local);
    if edges != 0u {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                let dst = copy_at(index, local, edges, copy);
                textureStore(state_out, dst, new_s);
                textureStore(pops_out, dst, pops);
                textureStore(dep_out, dst, dep);
            }
        }
    }
    let new_work = any((bitcast<vec4<u32>>(new_s) | bitcast<vec4<u32>>(pops)) != vec4<u32>(0u)) || !plain_deposit(dep);
    let prior_work = any((bitcast<vec4<u32>>(old_s) | bitcast<vec4<u32>>(old_pops)) != vec4<u32>(0u)) || !plain_deposit(old_dep) || any(old_dep != dep);
    let packed = carry_activity_pack(old_s, new_s, old_dep, dep, cap, new_work, prior_work);
    textureStore(act_r32_out, fine_origin(index) + local, vec4<u32>(packed, 0u, 0u, 0u));
    workgroupBarrier();
    if lane == 0u {
        let wf = atomicLoad(&wg_state);
        if wf != 0u {
            let stride = arrayLength(&tile_flags) >> 3u;
            let blk = (gid.y << 3u) | gid.x;
            let word = blk >> 5u;
            let bit = 1u << (blk & 31u);
            if (wf & 1u) != 0u { atomicOr(&tile_flags[(4u + word) * stride + index], bit); }
            if (wf & 2u) != 0u { atomicOr(&tile_flags[(6u + word) * stride + index], bit); }
        }
    }
}

fn mark_flag_plane(plane_base: u32, index: u32, mask: u32) {
    atomicStore(&tile_flags[plane_base + index], 1u);
    let ax = fine_slots[index].axis;
    let dg = fine_slots[index].diagonal;
    if (mask & 1u) != 0u && ax.x != MISSING { atomicStore(&tile_flags[plane_base + ax.x], 1u); }
    if (mask & 2u) != 0u && ax.y != MISSING { atomicStore(&tile_flags[plane_base + ax.y], 1u); }
    if (mask & 4u) != 0u && ax.z != MISSING { atomicStore(&tile_flags[plane_base + ax.z], 1u); }
    if (mask & 8u) != 0u && ax.w != MISSING { atomicStore(&tile_flags[plane_base + ax.w], 1u); }
    if (mask & 16u) != 0u && dg.x != MISSING { atomicStore(&tile_flags[plane_base + dg.x], 1u); }
    if (mask & 32u) != 0u && dg.y != MISSING { atomicStore(&tile_flags[plane_base + dg.y], 1u); }
    if (mask & 64u) != 0u && dg.z != MISSING { atomicStore(&tile_flags[plane_base + dg.z], 1u); }
    if (mask & 128u) != 0u && dg.w != MISSING { atomicStore(&tile_flags[plane_base + dg.w], 1u); }
}

var<workgroup> wg_wettest: atomic<u32>;
var<workgroup> wg_changed: atomic<u32>;
var<workgroup> wg_flags: atomic<u32>;
var<workgroup> wg_state: atomic<u32>;
var<workgroup> wg_topo: atomic<u32>;

@compute @workgroup_size(64)
fn carry_reduce_act(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(gid.z);
    let stride = arrayLength(&tile_flags) >> 3u;
    let in_base = (2u + cparams.fine_parity) * stride;
    let out_base = (2u + (1u - cparams.fine_parity)) * stride;
    if lane == 0u {
        atomicStore(&wg_wettest, 0u);
        atomicStore(&wg_changed, 0u);
        atomicStore(&wg_flags, 0u);
        atomicStore(&wg_state, 0u);
        atomicStore(&wg_topo, 0u);
    }
    workgroupBarrier();
    let step = SLOT / 8;
    let bx = i32(lane & 7u) * step;
    let by = i32(lane >> 3u) * step;
    let base = fine_origin(index);
    var max_ch = 0u;
    var max_w = 0u;
    var ef = 0u;
    var bf = 0u;
    var rd = 0u;
    var td = 0u;
    var dry_bits = 0u;
    for (var dy = 0; dy < step; dy += 1) {
        let y = by + dy;
        for (var dx = 0; dx < step; dx += 1) {
            let x = bx + dx;
            let p = textureLoad(act_r32_in, base + vec2<i32>(x, y), 0).x;
            if p == 0u { continue; }
            let ch = p & 0xFFFFu;
            let w11 = (p >> 16u) & 0x7FFu;
            max_ch = max(max_ch, ch);
            max_w = max(max_w, w11);
            let loc = vec2<i32>(x, y);
            if w11 != 0u || (p & (1u << 27u)) != 0u { dry_bits |= DRY_WATER; }
            if (p & (1u << 28u)) != 0u { dry_bits |= DRY_PRIOR; }
            if (p & (1u << 29u)) != 0u {
                ef |= edge_flags(loc);
                dry_bits |= rim_wet_flags(loc) << DRY_RIM_SHIFT;
            }
            if ch != 0u { bf |= rim_border_flags(loc); }
            if (p & (1u << 30u)) != 0u { td |= 1u | (rim_border_flags(loc) << 8u); }
            if (p & (1u << 31u)) != 0u {
                let b = border_flags(loc);
                bf |= b;
                rd |= 1u | (b << 8u);
            }
        }
    }
    if max_w != 0u { atomicMax(&wg_wettest, max_w); }
    if max_ch != 0u { atomicMax(&wg_changed, max_ch); }
    let packed_fl = ef | (bf << 8u);
    if packed_fl != 0u { atomicOr(&wg_flags, packed_fl); }
    if rd != 0u { atomicOr(&wg_state, rd); }
    let topo_and_dry = td | (dry_bits << 16u);
    if topo_and_dry != 0u { atomicOr(&wg_topo, topo_and_dry); }
    workgroupBarrier();
    if lane == 0u {
        let w = atomicLoad(&wg_wettest);
        if w != 0u { atomicMax(&stats_rw[index * ACTIVITY], bitcast<u32>(unpack_uf11(w))); }
        let fl = atomicLoad(&wg_flags);
        if (fl & 255u) != 0u { atomicOr(&stats_rw[index * ACTIVITY + 1u], fl & 255u); }
        let ch = atomicLoad(&wg_changed);
        if ch != 0u { atomicMax(&stats_rw[index * ACTIVITY + 4u], bitcast<u32>(unpack_uf16(ch))); }
        if (fl & BORDERS) != 0u { atomicOr(&stats_rw[index * ACTIVITY + 3u], (fl & BORDERS) >> 8u); }
        let rdv = atomicLoad(&wg_state);
        if (rdv & 1u) != 0u { mark_flag_plane(0u, index, (rdv >> 8u) & 255u); }
        let tdv = atomicLoad(&wg_topo);
        if (tdv & 1u) != 0u { mark_flag_plane(stride, index, (tdv >> 8u) & 255u); }
        let db = tdv >> 16u;
        var next_dry = db;
        if (db & (DRY_WATER | DRY_PRIOR)) == 0u {
            let prev = atomicLoad(&tile_flags[in_base + index]);
            let next_streak = select(1u, min(((prev >> DRY_STREAK_SHIFT) & 3u) + 1u, 2u), (prev & (DRY_WATER | DRY_PRIOR)) == 0u);
            next_dry = next_streak << DRY_STREAK_SHIFT;
        }
        atomicStore(&tile_flags[out_base + index], next_dry);
    }
}
