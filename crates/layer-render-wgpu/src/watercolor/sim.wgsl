const SUB_PX: i32 = i32(CELL_PX / 4u);
const SIDE: i32 = SLOT + 2;
const REACH_ROWS: i32 = SLOT + 10;
const RING: u32 = u32(4 * SIDE - 4);
const ATLAS_SLOTS: u32 = 32u;
const MISSING: u32 = 0xffffffffu;
const LINK_OPEN_SHIFT: u32 = 8u;
const LINK_ADMITTED: u32 = 1u << 12u;
const LINK_GATE_SHIFT: u32 = 13u;
const LINK_WET_SIDES_SHIFT: u32 = 17u;
const LINK_WET_CORNERS_SHIFT: u32 = 20u;
const LINK_TOOTH_SHIFT: u32 = 24u;

const MIDPOINT_FLAG: u32 = 1u << 31u;
const SELECT_COUNT_MASK: u32 = 0x07ffffffu;

const WET: f32 = 0.03;
const MOBILE: f32 = 6.1035156e-5;
const DT: f32 = 1.0 / 60.0;
const EVAPORATION: f32 = 0.075;
const EDGE_EVAPORATION: f32 = 0.6;
const KAPPA_DAMP: f32 = 0.99;
const KAPPA_DRY: f32 = 0.5;
const DM: f32 = 0.005 / (SCALE * SCALE);
const PUDDLE_MIX: f32 = 0.02 / (SCALE * SCALE);
const GRANULATION: f32 = 1.0;
const GRAN_WEIGHT: f32 = 1.28;
const DRY_TOOTH_FEATHER: f32 = 0.03;
const DRY_EDGE: vec2<f32> = vec2<f32>(0.35, 0.5);
const PAPER_CONTRAST: f32 = 0.12 / 0.17;
const SETTLE: f32 = 0.05;
const WET_DARKENING: f32 = 0.3;
const EDGE_REACH: i32 = 8 / i32(SCALE);
const BAKE_REACH: i32 = 5;
const ACTIVITY: u32 = 5u;
const BORDERS: u32 = 255u << 8u;
const GREW: u32 = 1u << 16u;
const OMEGA: f32 = 1.25;
const OMEGA_E: f32 = 1.6;
const DRY_WATER: u32 = 1u;
const DRY_RIM_SHIFT: u32 = 1u;
const DRY_STREAK_SHIFT: u32 = 5u;
const DRY_PRIOR: u32 = 1u << 7u;

struct Slot { tile: vec2<i32>, present: u32, pad: u32, axis: vec4<u32>, diagonal: vec4<u32> }

struct Params {
    evaporation: f32,
    relift: f32,
    pin: f32,
    alpha_locked: u32,
    extent: vec2<u32>,
    pad1: vec2<u32>,
    grain: vec4<f32>,
    axes: vec4<f32>,
}

struct Dab {
    pos: vec4<f32>,
    dir: vec4<f32>,
    geom: vec4<f32>,
    motion: vec4<f32>,
    rate: vec4<f32>,
    chisel: vec4<f32>,
    abs_col: vec4<f32>,
}

struct DabInput {
    info: vec4<u32>,
    words: array<vec4<f32>>,
}

struct BrushRecord {
    wp: vec4<f32>,
    tip_cap: vec4<f32>,
    phys: vec4<f32>,
    char_p: vec4<f32>,
    dyn_p: vec4<f32>,
    aux_p: vec4<f32>,
    tr_c03: vec4<f32>,
    tr_g03: vec4<f32>,
    tr_p03: vec4<f32>,
    tr_45_a: vec4<f32>,
    tr_45_b: vec4<f32>,
    stock: vec4<f32>,
    tip_stock: vec4<f32>,
    budget: vec4<f32>,
    open_wp: vec4<f32>,
    open_stock: vec4<f32>,
    stock_budget: vec4<f32>,
    pickup_budget: vec4<f32>,
    guide: vec4<f32>,
}

struct BeadParams {
    tip_reach: vec4<f32>,
    bend_spd_p: vec4<f32>,
    dwell_info: vec4<f32>,
    contact: vec4<f32>,
    elong: vec4<f32>,
    box_min_max: vec4<i32>,
    doc_sel_cnt: vec4<u32>,
    tiles: array<vec4<u32>, 16>,
}

struct BakeBatch {
    tiles: array<vec4<u32>, 12>,
    info: vec4<u32>,
    groups: array<vec4<u32>, 3>,
}

const DISPATCH_VECS: u32 = 1024u;
const BRUSH_SLOTS: u32 = 32u;
const BRUSH_SUMS: u32 = 13u;
const SUM_LIMBS: u32 = 10u;

@group(0) @binding(0) var<storage, read> slots: array<Slot>;
@group(0) @binding(1) var<uniform> dispatch: array<vec4<u32>, DISPATCH_VECS>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var state_in: texture_2d<f32>;
@group(0) @binding(4) var pops_in: texture_2d<f32>;
@group(0) @binding(5) var dep_in: texture_2d<f32>;
@group(0) @binding(6) var words_in: texture_2d<u32>;
@group(0) @binding(7) var link: texture_2d<u32>;
@group(0) @binding(8) var paper: texture_2d<f32>;
@group(0) @binding(9) var state_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(10) var pops_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(11) var dep_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(12) var words_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(13) var link_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(14) var paper_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(15) var<storage, read_write> activity: array<atomic<u32>>;
@group(0) @binding(16) var<storage, read> dab_packet: DabInput;
@group(1) @binding(17) var base: texture_2d<f32>;
@group(1) @binding(18) var paint_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(19) var paper_source: texture_2d<f32>;
@group(0) @binding(20) var paper_sampler: sampler;
@group(0) @binding(21) var gather_sampler: sampler;
@group(1) @binding(22) var<uniform> baked: vec4<u32>;
@group(0) @binding(23) var reach_h_in: texture_2d<u32>;
@group(0) @binding(24) var reach_in: texture_2d<f32>;
@group(0) @binding(25) var reach_h_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(26) var reach_out: texture_storage_2d<r32float, write>;
@group(0) @binding(27) var<uniform> bake_batch: BakeBatch;
@group(0) @binding(28) var<storage, read_write> tile_flags: array<atomic<u32>>;
@group(0) @binding(29) var<storage, read> tile_flags_ro: array<u32>;
@group(0) @binding(30) var flux_a_in: texture_2d<u32>;
@group(0) @binding(31) var flux_b_in: texture_2d<u32>;
@group(0) @binding(32) var flux_a_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(33) var flux_b_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(34) var act_r32_in: texture_2d<u32>;
@group(0) @binding(35) var act_r32_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(36) var prep_a_in: texture_2d<f32>;
@group(0) @binding(37) var prep_b_in: texture_2d<f32>;
@group(0) @binding(38) var prep_a_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(39) var prep_b_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(40) var linear_clamp: sampler;
@group(0) @binding(41) var<uniform> step_parity: vec4<u32>;
@group(0) @binding(42) var<uniform> batch_index: vec4<u32>;
@group(0) @binding(43) var dry_cov_in: texture_2d<u32>;
@group(0) @binding(44) var hold_in: texture_2d<f32>;
@group(0) @binding(45) var dry_cov_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(46) var hold_out: texture_storage_2d<r32float, write>;
@group(0) @binding(47) var<uniform> brush_records: array<BrushRecord, BRUSH_SLOTS>;
@group(0) @binding(48) var<storage, read_write> brush_records_rw: array<BrushRecord>;
@group(0) @binding(49) var<storage, read_write> brush_delta: array<atomic<u32>>;
@group(0) @binding(50) var<uniform> dab_meta: vec4<u32>;
@group(0) @binding(51) var<uniform> bead_params: BeadParams;
@group(0) @binding(52) var<storage, read> bead_result_ro: array<vec4<f32>>;
@group(0) @binding(53) var<storage, read_write> bead_result_rw: array<vec4<f32>>;
@group(0) @binding(54) var<storage, read> shear_sums_ro: array<vec4<f32>>;
@group(0) @binding(55) var<storage, read_write> shear_sums_rw: array<vec4<f32>>;
@group(0) @binding(56) var dep_spare_in: texture_2d<f32>;
@group(0) @binding(57) var<storage, read_write> dabs_rw: DabInput;
@group(0) @binding(58) var<storage, read_write> rel_max_rw: array<atomic<u32>>;
struct ContactList {
    keys: array<u32, 4096>,
    dimensions: vec4<u32>,
    pad: array<vec4<u32>, 15>,
}
struct ContactGroups { lists: array<ContactList, 4> }
struct DispList {
    keys: array<u32, 4096>,
    dim_x: u32,
    dim_y: u32,
    dim_z: atomic<u32>,
    dim_pad: u32,
    scales_dim_x: u32,
    scales_dim_y: u32,
    scales_dim_z: atomic<u32>,
    scales_pad: u32,
    sum_dim_x: u32,
    sum_dim_y: u32,
    sum_dim_z: atomic<u32>,
    sum_pad: u32,
    pad: array<vec4<u32>, 13>,
}
struct DispState {
    shear: DispList,
    ridge: DispList,
    mask: array<atomic<u32>>,
}
struct SelectMeta {
    info: vec4<u32>,
    dab: Dab,
}
@group(0) @binding(59) var<storage, read_write> contact_groups: ContactGroups;
@group(0) @binding(60) var prep_r_in: texture_2d<f32>;
@group(0) @binding(61) var prep_sub_in: texture_2d<f32>;
@group(0) @binding(62) var prep_r_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(63) var prep_sub_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(64) var<storage, read_write> disp_state: DispState;
@group(0) @binding(65) var<storage, read> disp_mask_ro: array<u32>;
@group(0) @binding(66) var<uniform> select_meta: SelectMeta;
var<workgroup> contact_offsets: array<u32, 256>;

fn dab_at(i: u32) -> Dab {
    let k = 7u * i;
    return Dab(dab_packet.words[k], dab_packet.words[k + 1u], dab_packet.words[k + 2u], dab_packet.words[k + 3u],
        dab_packet.words[k + 4u], dab_packet.words[k + 5u], dab_packet.words[k + 6u]);
}

fn lane_u32(v: vec4<u32>, k: u32) -> u32 {
    return select(select(v.x, v.y, k == 1u), select(v.z, v.w, k == 3u), k >= 2u);
}
fn dispatched(z: u32) -> u32 { return lane_u32(dispatch[z >> 2u], z & 3u); }
fn place(index: u32) -> vec2<i32> { return vec2<i32>(i32(index % ATLAS_SLOTS), i32(index / ATLAS_SLOTS)); }
fn origin(index: u32) -> vec2<i32> { return place(index) * SLOT; }
fn padded(index: u32) -> vec2<i32> { return place(index) * PITCH + 1; }
fn global_cell(index: u32, local: vec2<i32>) -> vec2<i32> { return slots[index].tile * SLOT + local; }
fn doc_cells() -> vec2<i32> { return vec2<i32>((params.extent + vec2<u32>(CELL_PX - 1u)) / CELL_PX); }
fn in_document(pixel: vec2<i32>) -> bool { return all(pixel >= vec2<i32>(0)) && all(pixel < vec2<i32>(params.extent)); }
fn selected_level(pixel: vec2<i32>) -> u32 { return u32(floor(clamp(brush_selection_at(vec2<f32>(pixel) + 0.5), 0.0, 1.0) * 3.0)); }
fn flag_stride_ro() -> u32 { return arrayLength(&tile_flags_ro) >> 3u; }
fn flag_stride_rw() -> u32 { return arrayLength(&tile_flags) >> 3u; }

fn neighbour(index: u32, step: vec2<i32>) -> u32 {
    if step.x == 0 || step.y == 0 {
        return lane_u32(slots[index].axis, select(select(1u, 3u, step.y < 0), select(0u, 2u, step.x < 0), step.x != 0));
    }
    return lane_u32(slots[index].diagonal, select(select(3u, 2u, step.x < 0), select(0u, 1u, step.x < 0), step.y > 0));
}

struct Source { slot: u32, local: vec2<i32>, inside: bool }

fn source(index: u32, local: vec2<i32>) -> Source {
    let step = vec2<i32>(select(0, -1, local.x < 0) + select(0, 1, local.x >= SLOT), select(0, -1, local.y < 0) + select(0, 1, local.y >= SLOT));
    if all(step == vec2<i32>(0)) { return Source(index, local, true); }
    let other = neighbour(index, step);
    if other == MISSING { return Source(index, clamp(local, vec2<i32>(0), vec2<i32>(SLOT - 1)), false); }
    return Source(other, local - step * SLOT, true);
}

struct Home { at: vec2<i32>, present: u32 }
struct Cell { at: vec2<i32>, inside: bool }

fn home(index: u32) -> Home { return Home(padded(index), slots[index].present); }
fn cell(home: Home, local: vec2<i32>) -> Cell {
    let side = vec2<i32>(select(select(1, 0, local.x < 0), 2, local.x >= SLOT), select(select(1, 0, local.y < 0), 2, local.y >= SLOT));
    return Cell(home.at + local, ((home.present >> u32(side.y * 3 + side.x)) & 1u) != 0u);
}

fn ring(t: u32) -> vec2<i32> {
    let i = i32(t);
    if i < SIDE { return vec2<i32>(i - 1, -1); }
    if i < 2 * SIDE { return vec2<i32>(i - SIDE - 1, SLOT); }
    if i < 2 * SIDE + SLOT { return vec2<i32>(-1, i - 2 * SIDE); }
    return vec2<i32>(SLOT, i - 2 * SIDE - SLOT);
}

@compute @workgroup_size(64)
fn border_values(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    let edge = source(index, ring(id.x));
    textureStore(state_out, vec2<u32>(id.x, index), textureLoad(state_in, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_values(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    textureStore(state_out, padded(index) + ring(id.x), textureLoad(state_in, vec2<u32>(id.x, index), 0));
}

@compute @workgroup_size(64)
fn border_words(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    let edge = source(index, ring(id.x));
    textureStore(words_out, vec2<u32>(id.x, index), textureLoad(words_in, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_words(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    textureStore(words_out, padded(index) + ring(id.x), textureLoad(words_in, vec2<u32>(id.x, index), 0));
}

@compute @workgroup_size(64)
fn border_links(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    let edge = source(index, ring(id.x));
    textureStore(link_out, vec2<u32>(id.x, index), textureLoad(link, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_links(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    textureStore(link_out, padded(index) + ring(id.x), textureLoad(link, vec2<u32>(id.x, index), 0));
}

@compute @workgroup_size(64)
fn border_scalar(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    let edge = source(index, ring(id.x));
    textureStore(hold_out, vec2<u32>(id.x, index), textureLoad(hold_in, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_scalar(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatched(id.z);
    textureStore(hold_out, padded(index) + ring(id.x), textureLoad(hold_in, vec2<u32>(id.x, index), 0));
}

@compute @workgroup_size(8, 8)
fn clear_hold(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let ox = i32(id.x);
    let oy = i32(id.y);
    if ox >= PITCH || oy >= PITCH { return; }
    textureStore(hold_out, place(index) * PITCH + vec2<i32>(ox, oy), vec4<f32>(0.0));
}

fn suction_enabled(bslot: u32) -> bool {
    return brush_records[bslot].open_wp.x < 0.5 * brush_records[bslot].tip_cap.w;
}

fn exchange_suction(bslot: u32) -> bool {
    return (brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6)) * 2.0 < 1.0;
}

fn within_dab_of(d: Dab, pos: vec2<f32>, suction: bool) -> bool {
    if d.rate.z <= 0.0 { return false; }
    let r = pos - d.pos.xy;
    if suction && length(r) <= d.pos.w { return true; }
    let sweep = vec2<f32>(d.motion.w, d.abs_col.w);
    let t = clamp(-dot(r, sweep) / max(dot(sweep, sweep), 1e-20), 0.0, 1.0);
    return length(r + t * sweep) <= d.pos.z;
}

fn within_dab(i: u32, pos: vec2<f32>, suction: bool) -> bool {
    return within_dab_of(dab_at(i), pos, suction);
}

fn dab_tile(index: u32) -> u32 {
    if index >= 4u * (dab_packet.info.z - dab_packet.info.y) { return 0u; }
    return lane_u32(bitcast<vec4<u32>>(dab_packet.words[dab_packet.info.y + (index >> 2u)]), index & 3u);
}

fn group_contact(centre: vec2<f32>, pos: vec4<f32>, sweep: vec2<f32>) -> vec2<bool> {
    let delta = centre - pos.xy;
    let t = clamp(-dot(delta, sweep) / max(dot(sweep, sweep), 1e-20), 0.0, 1.0);
    let contact = length(delta + t * sweep) <= pos.z + 5.0;
    return vec2<bool>(contact, contact || length(delta) <= pos.w + 5.0);
}

struct BodyTest {
    pos: vec2<f32>,
    axis0: vec2<f32>,
    axis1: vec2<f32>,
    has_axis1: bool,
    h0: f32,
    h1: f32,
    u_sw0: f32,
    t_sw0: f32,
    u_sw1: f32,
    t_sw1: f32,
    rb: f32,
    rb_safe: f32,
    rb085_safe: f32,
    lp_safe: f32,
    elong_s: f32,
    m: f32,
    kind: u32,
    chisel_scale: vec2<f32>,
}

fn make_body_test(bslot: u32, d: Dab, sweep: vec2<f32>) -> BodyTest {
    let kind = u32(round(brush_records[bslot].aux_p.z));
    let axis0 = select(d.chisel.xy, d.dir.xy, kind == 0u);
    let axis1 = d.chisel.xy;
    let has_axis1 = kind == 0u && any(d.dir.xy != d.chisel.xy);
    let max_bump = 0.075 + 0.5 * abs(brush_records[bslot].char_p.z * (1.5 - 0.5 * d.geom.w)) + 1e-4;
    return BodyTest(
        d.pos.xy,
        axis0,
        axis1,
        has_axis1,
        4.0 * (abs(axis0.x) + abs(axis0.y)),
        4.0 * (abs(axis1.x) + abs(axis1.y)),
        dot(sweep, axis0),
        -sweep.x * axis0.y + sweep.y * axis0.x,
        dot(sweep, axis1),
        -sweep.x * axis1.y + sweep.y * axis1.x,
        d.geom.x,
        max(d.geom.x, 1e-4),
        max(0.85 * d.geom.x, 1e-4),
        max(d.geom.y, 1e-4),
        d.geom.z,
        1.0 + max_bump,
        kind,
        max(vec2<f32>(d.geom.y, d.geom.x), vec2<f32>(0.25 / SCALE)),
    );
}

fn round_teardrop_box_hit(r0: vec2<f32>, axis: vec2<f32>, h: f32, u_sw: f32, t_sw: f32, rb: f32, rb_safe: f32, rb085_safe: f32, lp_safe: f32, elong_s: f32, m: f32) -> bool {
    let u0 = dot(r0, axis);
    let t0 = -r0.x * axis.y + r0.y * axis.x;
    let u_lo = u0 - h + min(0.0, u_sw);
    let u_hi = u0 + h + max(0.0, u_sw);
    let t_lo = t0 - h + min(0.0, t_sw);
    let t_hi = t0 + h + max(0.0, t_sw);
    let t_min = max(0.0, max(t_lo, -t_hi));
    if u_hi >= 0.0 {
        let u_pos = max(0.0, u_lo);
        if length(vec2<f32>(u_pos / rb085_safe, t_min / rb_safe)) < m {
            return true;
        }
    }
    if u_lo < 0.0 {
        let s_min = max(0.0, -u_hi / lp_safe);
        if s_min < m {
            if t_min == 0.0 { return true; }
            let taper = clamp(1.0 - s_min, 0.0, 1.0);
            let tp = select(0.0, pow(taper, 0.7), taper > 0.0);
            let hw = rb * (elong_s * tp + (1.0 - elong_s) * sqrt(max(1.0 - s_min * s_min, 0.0))) + 0.3 / SCALE;
            if t_min / max(hw, 1e-4) < m {
                return true;
            }
        }
    }
    return false;
}

fn tight_body_block_hit(b: BodyTest, centre: vec2<f32>) -> bool {
    let r0 = centre - b.pos;
    if b.kind == 0u {
        if round_teardrop_box_hit(r0, b.axis0, b.h0, b.u_sw0, b.t_sw0, b.rb, b.rb_safe, b.rb085_safe, b.lp_safe, b.elong_s, b.m) {
            return true;
        }
        return b.has_axis1
            && round_teardrop_box_hit(r0, b.axis1, b.h1, b.u_sw1, b.t_sw1, b.rb, b.rb_safe, b.rb085_safe, b.lp_safe, b.elong_s, b.m);
    }
    let u0 = dot(r0, b.axis0);
    let t0 = -r0.x * b.axis0.y + r0.y * b.axis0.x;
    let u_lo = u0 - b.h0 + min(0.0, b.u_sw0);
    let u_hi = u0 + b.h0 + max(0.0, b.u_sw0);
    let t_lo = t0 - b.h0 + min(0.0, b.t_sw0);
    let t_hi = t0 + b.h0 + max(0.0, b.t_sw0);
    let u_min = max(0.0, max(u_lo, -u_hi));
    let t_min = max(0.0, max(t_lo, -t_hi));
    let uv = vec2<f32>(u_min, t_min) / b.chisel_scale;
    var d_min = sqrt(dot(uv, uv));
    if b.kind == 1u {
        let sq = uv * uv;
        d_min = sqrt(sqrt(dot(sq, sq)));
    } else if b.kind == 4u {
        let sum = dot(uv * uv, sqrt(uv));
        d_min = select(0.0, pow(sum, 0.4), sum > 0.0);
    }
    return d_min < b.m;
}

@compute @workgroup_size(8, 8)
fn select_dab_groups(@builtin(local_invocation_index) lane: u32) {
    let flags = select_meta.info.z & 15u;
    let count = (select_meta.info.z >> 4u) & SELECT_COUNT_MASK;
    if (flags & 4u) != 0u {
        if lane == 0u {
            disp_state.shear.dim_x = 1u;
            disp_state.shear.dim_y = 1u;
            atomicStore(&disp_state.shear.dim_z, 0u);
            disp_state.shear.dim_pad = 0u;
            disp_state.shear.scales_dim_x = 1u;
            disp_state.shear.scales_dim_y = 1u;
            atomicStore(&disp_state.shear.scales_dim_z, 0u);
            disp_state.shear.scales_pad = 0u;
            disp_state.shear.sum_dim_x = 1u;
            disp_state.shear.sum_dim_y = 1u;
            atomicStore(&disp_state.shear.sum_dim_z, 0u);
            disp_state.shear.sum_pad = 0u;
            disp_state.ridge.dim_x = 1u;
            disp_state.ridge.dim_y = 1u;
            atomicStore(&disp_state.ridge.dim_z, 0u);
            disp_state.ridge.dim_pad = 0u;
        }
        let n_mask = arrayLength(&disp_state.mask);
        for (var w = lane; w < n_mask; w += 64u) {
            atomicStore(&disp_state.mask[w], 0u);
        }
    }
    var index = 0u;
    var contact_mask = vec2<u32>(0u);
    var body_mask = vec2<u32>(0u);
    var demand_mask = vec2<u32>(0u);
    var fields_mask = vec2<u32>(0u);
    let list_count = select(3u, 4u, (flags & 3u) != 0u);
    if lane < count {
        index = dispatched(lane);
        let bslot = select_meta.info.x;
        let dab = select_meta.dab;
        if dab.rate.z > 0.0 {
            let stride = flag_stride_ro();
            let free_w = vec2<u32>(tile_flags_ro[4u * stride + index], tile_flags_ro[5u * stride + index]);
            let any_w = vec2<u32>(tile_flags_ro[6u * stride + index], tile_flags_ro[7u * stride + index]);
            let suction = suction_enabled(bslot);
            let ex_suction = exchange_suction(bslot);
            let do_shear = (flags & 1u) != 0u && brush_records[bslot].dyn_p.y > 0.0;
            let do_ridge = (flags & 2u) != 0u && dab.motion.x > 1e-3 && brush_records[bslot].dyn_p.x > 0.0;
            let sweep = vec2<f32>(dab.motion.w, dab.abs_col.w);
            let p0 = dab.pos.xy;
            let p1 = p0 - sweep;
            let r_c = dab.pos.z + 5.0;
            var lo = min(p0, p1) - r_c;
            var hi = max(p0, p1) + r_c;
            if suction {
                let r_s = dab.pos.w + 5.0;
                lo = min(lo, p0 - r_s);
                hi = max(hi, p0 + r_s);
            }
            let base = global_cell(index, vec2<i32>(0));
            let blocks = u32(SLOT / 8);
            let base_f = vec2<f32>(base) + 3.5;
            let bx_lo = i32(clamp(ceil((lo.x - base_f.x - 1e-3) * 0.125), 0.0, f32(blocks)));
            let by_lo = i32(clamp(ceil((lo.y - base_f.y - 1e-3) * 0.125), 0.0, f32(blocks)));
            let bx_hi = i32(clamp(floor((hi.x - base_f.x + 1e-3) * 0.125), -1.0, f32(blocks) - 1.0));
            let by_hi = i32(clamp(floor((hi.y - base_f.y + 1e-3) * 0.125), -1.0, f32(blocks) - 1.0));
            if bx_lo <= bx_hi && by_lo <= by_hi {
                let body = make_body_test(bslot, dab, sweep);
                let ridge_axis = dab.dir.zw;
                let ridge_rb_s = max(dab.geom.x, 1.0 / SCALE);
                let ridge_mid = 0.5 * (0.85 * ridge_rb_s - dab.geom.y);
                let ridge_half_e = max(0.5 * (0.85 * ridge_rb_s + dab.geom.y), 1e-6);
                let ridge_h = 4.0 * (abs(ridge_axis.x) + abs(ridge_axis.y));
                let ridge_u_lim = ridge_half_e + ridge_h;
                let ridge_t_lim = 1.15 * ridge_rb_s + ridge_h;
                for (var by = u32(by_lo); by <= u32(by_hi); by++) {
                    for (var bx = u32(bx_lo); bx <= u32(bx_hi); bx++) {
                        let block = (by << 3u) | bx;
                        let word = block >> 5u;
                        let bit = 1u << (block & 31u);
                        let centre = base_f + vec2<f32>(f32(bx), f32(by)) * 8.0;
                        let hit = group_contact(centre, dab.pos, sweep);
                        let is_body = hit.x && tight_body_block_hit(body, centre);
                        let is_halo = !is_body && select(hit.x, hit.y, suction);
                        if is_body {
                            body_mask[word] |= bit;
                            demand_mask[word] |= bit;
                            contact_mask[word] |= bit;
                        } else if is_halo {
                            let has_free = (free_w[word] & bit) != 0u;
                            let has_any = (any_w[word] & bit) != 0u;
                            if has_any || has_free {
                                contact_mask[word] |= bit;
                            }
                            if ex_suction && has_free {
                                demand_mask[word] |= bit;
                            }
                        }
                        var ridge_field = false;
                        if do_ridge && hit.x {
                            let rr = centre - p0;
                            let ru = dot(rr, ridge_axis);
                            let rt = -rr.x * ridge_axis.y + rr.y * ridge_axis.x;
                            ridge_field = abs(ru - ridge_mid) < ridge_u_lim && abs(rt) < ridge_t_lim;
                        }
                        if (do_shear && is_body) || ridge_field {
                            fields_mask[word] |= bit;
                        }
                    }
                }
            }
        }
        contact_offsets[lane] = countOneBits(contact_mask.x) + countOneBits(contact_mask.y);
        contact_offsets[64u + lane] = countOneBits(body_mask.x) + countOneBits(body_mask.y);
        contact_offsets[128u + lane] = countOneBits(demand_mask.x) + countOneBits(demand_mask.y);
        if list_count > 3u {
            contact_offsets[192u + lane] = countOneBits(fields_mask.x) + countOneBits(fields_mask.y);
        }
    }
    workgroupBarrier();
    if lane < list_count {
        let base_off = lane * 64u;
        var total = 0u;
        for (var i = 0u; i < count; i++) {
            let c = contact_offsets[base_off + i];
            contact_offsets[base_off + i] = total;
            total += c;
        }
        contact_groups.lists[lane].dimensions = vec4<u32>(1u, 1u, total, 0u);
    }
    workgroupBarrier();
    if lane < count {
        let key_base = index << 6u;
        for (var list_idx = 0u; list_idx < list_count; list_idx++) {
            var mask = contact_mask;
            if list_idx == 1u { mask = body_mask; }
            else if list_idx == 2u { mask = demand_mask; }
            else if list_idx == 3u { mask = fields_mask; }
            if (mask.x | mask.y) == 0u { continue; }
            var offset = contact_offsets[list_idx * 64u + lane];
            let tag_body = list_idx != 1u;
            for (var half = 0u; half < 2u; half++) {
                var bits = mask[half];
                while bits != 0u {
                    let bit_idx = firstTrailingBit(bits);
                    let block = half * 32u + bit_idx;
                    let body_bit = select(0u, 0x80000000u, tag_body && ((body_mask[half] >> bit_idx) & 1u) != 0u);
                    contact_groups.lists[list_idx].keys[offset] = body_bit | key_base | block;
                    offset++;
                    bits &= bits - 1u;
                }
            }
        }
    }
}

fn rim(local: vec2<i32>) -> vec2<i32> { return vec2<i32>(local == vec2<i32>(SLOT - 1)) - vec2<i32>(local == vec2<i32>(0)); }
fn reaches(r: vec2<i32>, copy: i32) -> bool { return all(vec2<i32>(copy & 1, copy >> 1) <= abs(r)); }
fn copy_at(index: u32, local: vec2<i32>, r: vec2<i32>, copy: i32) -> vec2<i32> {
    let toward = r * vec2<i32>(copy & 1, copy >> 1);
    if all(toward == vec2<i32>(0)) { return padded(index) + local; }
    let other = neighbour(index, toward);
    if other == MISSING { return padded(index) + local + toward; }
    return padded(other) + local - toward * SLOT;
}

fn covered(word: u32) -> u32 { return countOneBits(word & 0x55555555u) + 2u * countOneBits(word & 0xAAAAAAAAu); }
fn level_at(word: u32, pixel: vec2<i32>) -> u32 { return (word >> (2u * u32(pixel.y * 4 + pixel.x))) & 3u; }
fn own_code(word: u32) -> u32 { return word & 255u; }
fn height_of(word: u32) -> f32 { return 1.0 - f32(own_code(word)) / 255.0; }
fn capacity(paper_height: f32) -> f32 { return 0.7 + 0.6 * (1.0 - paper_height); }
fn phi_of(water: f32, cap: f32) -> f32 { return smoothstep(0.6, 1.0, water / cap); }
fn rf_of(film: f32, hold: f32) -> f32 {
    let rf0 = 1.0 + 1.5 * (1.0 - clamp(hold, 0.0, 1.0));
    let t = clamp(film / 0.3, 0.0, 1.0);
    return 1.0 + (rf0 - 1.0) * (1.0 - t * t);
}
fn kappa_of(film: f32, paper_height: f32) -> f32 {
    let kp = clamp(0.1 * (1.3 - 0.6 * paper_height), 0.0, 0.9);
    return KAPPA_DAMP - (KAPPA_DAMP - kp) * clamp(film / 0.3, 0.0, 1.0);
}
fn sum4(v: vec4<f32>) -> f32 { return (v.x + v.z) + (v.y + v.w); }
fn normalize_pops(w: f32, raw: vec4<f32>) -> vec4<f32> {
    let sum = sum4(raw);
    return select(raw, raw * (w / max(sum, 1e-30)), sum > w);
}
fn channel_span(d: vec3<f32>) -> f32 {
    return max(max(d.x, max(d.y, d.z)), 0.0) + max(max(-d.x, max(-d.y, -d.z)), 0.0);
}
fn plain_deposit(v: vec4<f32>) -> bool {
    let b = bitcast<vec4<u32>>(v);
    return all((b == vec4<u32>(0u)) | ((b >= vec4<u32>(0x00800000u)) & (b < vec4<u32>(0x7F800000u))));
}

fn pack_uf16(v: f32) -> u32 {
    let b = bitcast<u32>(max(v, 0.0));
    let e = b >> 23u;
    if e < 97u { return 0u; }
    let q = ((e - 96u) << 10u) | ((b >> 13u) & 0x3FFu);
    return min(q, 0xFFFFu);
}
fn pack_uf16_up(v: f32) -> u32 {
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    let q = ((e - 96u) << 10u) | ((b >> 13u) & 0x3FFu);
    let hi = min(q + select(0u, 1u, (b & 0x1FFFu) != 0u), 0xFFFFu);
    return select(select(hi, 0x0400u, e < 97u), 0u, v <= 0.0);
}
fn unpack_uf16(u: u32) -> f32 {
    return select(bitcast<f32>((((u >> 10u) + 96u) << 23u) | ((u & 0x3FFu) << 13u)), 0.0, u == 0u);
}
fn pack_uf16x2(a: f32, b: f32) -> u32 { return pack_uf16(a) | (pack_uf16(b) << 16u); }
fn unpack_uf16x2(u: u32) -> vec2<f32> { return vec2<f32>(unpack_uf16(u & 0xFFFFu), unpack_uf16(u >> 16u)); }

fn pack_uf11_up(v: f32) -> u32 {
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    let q = ((e - 107u) << 6u) | ((b >> 17u) & 63u);
    let hi = min(q + select(0u, 1u, (b & 0x1FFFFu) != 0u), 0x7FFu);
    return select(select(hi, 64u, e < 108u), 0u, v <= 0.0);
}
fn unpack_uf11(u: u32) -> f32 {
    return select(bitcast<f32>((((u >> 6u) + 107u) << 23u) | ((u & 63u) << 17u)), 0.0, u == 0u);
}

fn pin_from_link(word: u32, paper_height: f32) -> f32 {
    let s = (word >> LINK_WET_SIDES_SHIFT) & 7u;
    let k = (word >> LINK_WET_CORNERS_SHIFT) & 7u;
    let curve = 1.6 - 0.3 * (f32(s) + 0.7 * f32(k)) * (4.0 / 6.8);
    return params.pin * (0.4 + 1.2 * paper_height) * curve;
}
fn wets_dry_paper(water: f32, code: u32, dry_word: u32) -> bool {
    let height = height_of(code);
    let dry_height = height_of(dry_word);
    return max(water - capacity(height), 0.0) + 0.2 * (height - dry_height) > pin_from_link(dry_word, dry_height);
}
fn exposed_from_link(word: u32) -> f32 {
    return (4.0 - f32((word >> LINK_WET_SIDES_SHIFT) & 7u)) * 0.25;
}

fn paper_row(at: vec2<i32>, row: i32) -> vec4<f32> { return textureLoad(paper, vec2<i32>(at.x * 4 + row, at.y), 0); }
fn paper_pixel(at: vec2<i32>, pixel: vec2<i32>) -> f32 { return textureLoad(paper, vec2<i32>(at.x * 4 + pixel.y, at.y), 0)[pixel.x]; }

@compute @workgroup_size(16, 16)
fn fill_paper(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatched(id.z);
    let texel = vec2<i32>(id.xy);
    let local = vec2<i32>(texel.x / 4, texel.y);
    let row = vec2<f32>(global_cell(index, local) * i32(CELL_PX)) + vec2<f32>(0.5, f32(texel.x % 4) + 0.5) * SCALE;
    let h0 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row, params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h1 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(SCALE, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h2 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(2.0 * SCALE, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h3 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(3.0 * SCALE, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let o = origin(index);
    textureStore(paper_out, vec2<i32>(o.x * 4 + texel.x, o.y + texel.y), vec4<f32>(h0, h1, h2, h3));
}

fn excluded(global: vec2<i32>) -> bool {
    let base = global * i32(CELL_PX);
    if !in_document(base) { return true; }
    if brush_selection.info.y == 0u { return false; }
    for (var y = 0; y < i32(CELL_PX); y += 1) {
        for (var x = 0; x < i32(CELL_PX); x += 1) {
            let pixel = base + vec2<i32>(x, y);
            if in_document(pixel) && selected_level(pixel) > 0u { return false; }
        }
    }
    return true;
}

fn paper_code(at: vec2<i32>) -> u32 {
    var sum = 0u;
    for (var r = 0; r < 4; r += 1) {
        let row = vec4<u32>(round(paper_row(at, r) * 255.0));
        sum += row.x + row.y + row.z + row.w;
    }
    return (4080u - sum + 8u) >> 4u;
}

fn neighbour_paper_code(index: u32, local: vec2<i32>, offset: vec2<i32>) -> u32 {
    let c = source(index, local + offset);
    if !c.inside { return 0u; }
    return paper_code(origin(c.slot) + c.local);
}

fn is_open_neighbour(index: u32, local: vec2<i32>, offset: vec2<i32>) -> bool {
    let c = source(index, local + offset);
    return c.inside && !excluded(global_cell(index, local) + offset);
}

@compute @workgroup_size(16, 16)
fn links(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatched(id.z);
    let local = vec2<i32>(id.xy);
    let point = vec2<f32>(global_cell(index, local) * i32(CELL_PX)) + 2.0 * SCALE;
    let grain = params.grain;
    let fine = paper_code(origin(index) + local);
    let medium = paper_sample(paper_source, paper_sampler, point, vec4<f32>(3.5 * grain.xy, grain.zw), params.axes);
    let broad = paper_sample(paper_source, paper_sampler, point, vec4<f32>(10.0 * grain.xy, grain.zw), params.axes);
    let tooth = 0.35 * (height_of(fine) - 0.5) + PAPER_CONTRAST * (0.85 * (medium - 0.5) + 0.65 * (broad - 0.5));
    var word = fine | (u32(round(clamp(0.5 + tooth, 0.0, 1.0) * 255.0)) << LINK_TOOTH_SHIFT);
    if !excluded(global_cell(index, local)) {
        let bits = u32(is_open_neighbour(index, local, vec2<i32>(1, 0)))
            | (u32(is_open_neighbour(index, local, vec2<i32>(0, 1))) << 1u)
            | (u32(is_open_neighbour(index, local, vec2<i32>(-1, 0))) << 2u)
            | (u32(is_open_neighbour(index, local, vec2<i32>(0, -1))) << 3u);
        word |= (bits << LINK_OPEN_SHIFT) | LINK_ADMITTED;
    }
    let nbp = neighbour_paper_code(index, local, vec2<i32>(1, 0))
        | (neighbour_paper_code(index, local, vec2<i32>(0, 1)) << 8u)
        | (neighbour_paper_code(index, local, vec2<i32>(-1, 0)) << 16u)
        | (neighbour_paper_code(index, local, vec2<i32>(0, -1)) << 24u);
    textureStore(link_out, padded(index) + local, vec4<u32>(word, nbp, 0u, 0u));
}

fn edge_flags(local: vec2<i32>) -> u32 {
    return select(0u, 1u, local.x >= SLOT - EDGE_REACH) | select(0u, 2u, local.y >= SLOT - EDGE_REACH)
        | select(0u, 4u, local.x < EDGE_REACH) | select(0u, 8u, local.y < EDGE_REACH);
}

fn rim_wet_flags(local: vec2<i32>) -> u32 {
    return select(0u, 1u, local.x == SLOT - 1) | select(0u, 2u, local.y == SLOT - 1)
        | select(0u, 4u, local.x == 0) | select(0u, 8u, local.y == 0);
}

fn pack_border_rim(r: vec2<i32>) -> u32 {
    let corner = select(select(3u, 2u, r.x < 0), select(0u, 1u, r.x < 0), r.y > 0);
    return select(0u, 1u, r.x > 0) | select(0u, 2u, r.y > 0) | select(0u, 4u, r.x < 0) | select(0u, 8u, r.y < 0)
        | select(0u, 16u << corner, all(r != vec2<i32>(0)));
}

fn bake_rim(local: vec2<i32>) -> vec2<i32> {
    return vec2<i32>(local >= vec2<i32>(SLOT - BAKE_REACH)) - vec2<i32>(local < vec2<i32>(BAKE_REACH));
}

fn border_flags(local: vec2<i32>) -> u32 { return pack_border_rim(bake_rim(local)); }
fn rim_border_flags(local: vec2<i32>) -> u32 { return pack_border_rim(rim(local)); }

fn mark_flag_plane(plane_base: u32, index: u32, borders: u32) {
    atomicStore(&tile_flags[plane_base + index], 1u);
    if borders != 0u {
        let axis = slots[index].axis;
        let diag = slots[index].diagonal;
        for (var b = 0u; b < 4u; b += 1u) {
            if ((borders >> b) & 1u) != 0u && axis[b] != MISSING { atomicStore(&tile_flags[plane_base + axis[b]], 1u); }
            if ((borders >> (b + 4u)) & 1u) != 0u && diag[b] != MISSING { atomicStore(&tile_flags[plane_base + diag[b]], 1u); }
        }
    }
}

fn tile_is_dry_culled_ro(index: u32) -> bool {
    let base = (2u + step_parity.x) * flag_stride_ro();
    let d = tile_flags_ro[base + index];
    if (d & (DRY_WATER | DRY_PRIOR)) != 0u || ((d >> DRY_STREAK_SHIFT) & 3u) < 2u { return false; }
    let axis = slots[index].axis;
    if axis.x != MISSING && (tile_flags_ro[base + axis.x] & (1u << (DRY_RIM_SHIFT + 2u))) != 0u { return false; }
    if axis.y != MISSING && (tile_flags_ro[base + axis.y] & (1u << (DRY_RIM_SHIFT + 3u))) != 0u { return false; }
    if axis.z != MISSING && (tile_flags_ro[base + axis.z] & (1u << (DRY_RIM_SHIFT + 0u))) != 0u { return false; }
    if axis.w != MISSING && (tile_flags_ro[base + axis.w] & (1u << (DRY_RIM_SHIFT + 1u))) != 0u { return false; }
    return true;
}

fn tile_is_dry_culled_rw(index: u32) -> bool {
    let base = (2u + step_parity.x) * flag_stride_rw();
    let d = atomicLoad(&tile_flags[base + index]);
    if (d & (DRY_WATER | DRY_PRIOR)) != 0u || ((d >> DRY_STREAK_SHIFT) & 3u) < 2u { return false; }
    let axis = slots[index].axis;
    if axis.x != MISSING && (atomicLoad(&tile_flags[base + axis.x]) & (1u << (DRY_RIM_SHIFT + 2u))) != 0u { return false; }
    if axis.y != MISSING && (atomicLoad(&tile_flags[base + axis.y]) & (1u << (DRY_RIM_SHIFT + 3u))) != 0u { return false; }
    if axis.z != MISSING && (atomicLoad(&tile_flags[base + axis.z]) & (1u << (DRY_RIM_SHIFT + 0u))) != 0u { return false; }
    if axis.w != MISSING && (atomicLoad(&tile_flags[base + axis.w]) & (1u << (DRY_RIM_SHIFT + 1u))) != 0u { return false; }
    return true;
}

@compute @workgroup_size(8, 8)
fn topo_update(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let index = dispatched(gid.z);
    if tile_flags_ro[flag_stride_ro() + index] == 0u { return; }
    let local = vec2<i32>(id.xy);
    let h = home(index);
    let at = h.at + local;
    let tile_g = slots[index].tile * SLOT;
    let doc_c = doc_cells();
    let lxy = textureLoad(link, at, 0).xy;
    let base_word = lxy.x & ((255u << LINK_TOOTH_SHIFT) | 0x1FFFu);
    let own_gate = covered(textureLoad(words_in, at, 0).x) >= 12u;
    var gates = 0u;
    if own_gate {
        let ce = cell(h, local + vec2<i32>(1, 0));
        let cs = cell(h, local + vec2<i32>(0, 1));
        let cw = cell(h, local + vec2<i32>(-1, 0));
        let cn = cell(h, local + vec2<i32>(0, -1));
        if ce.inside && covered(textureLoad(words_in, ce.at, 0).x) >= 12u { gates |= 1u; }
        if cs.inside && covered(textureLoad(words_in, cs.at, 0).x) >= 12u { gates |= 2u; }
        if cw.inside && covered(textureLoad(words_in, cw.at, 0).x) >= 12u { gates |= 4u; }
        if cn.inside && covered(textureLoad(words_in, cn.at, 0).x) >= 12u { gates |= 8u; }
    }
    var wet_sides = 0u;
    var wet_corners = 0u;
    for (var dy = -1; dy <= 1; dy += 1) {
        for (var dx = -1; dx <= 1; dx += 1) {
            if dx == 0 && dy == 0 { continue; }
            let nloc = local + vec2<i32>(dx, dy);
            let np = tile_g + nloc;
            let outside = np.x < 0 || np.y < 0 || np.x >= doc_c.x || np.y >= doc_c.y;
            var w_nb = outside;
            if !outside {
                let nc = cell(h, nloc);
                w_nb = nc.inside && textureLoad(state_in, nc.at, 0).x > WET;
            }
            if w_nb {
                if dx == 0 || dy == 0 { wet_sides += 1u; } else { wet_corners += 1u; }
            }
        }
    }
    let word = base_word | (gates << LINK_GATE_SHIFT) | (wet_sides << LINK_WET_SIDES_SHIFT) | (wet_corners << LINK_WET_CORNERS_SHIFT);
    let out_v = vec4<u32>(word, lxy.y, 0u, 0u);
    textureStore(link_out, at, out_v);
    let edges = rim(local);
    if any(edges != vec2<i32>(0)) {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) { textureStore(link_out, copy_at(index, local, edges, copy), out_v); }
        }
    }
}

@compute @workgroup_size(1)
fn clear_topo_dirty(@builtin(global_invocation_id) id: vec3<u32>) {
    atomicStore(&tile_flags[flag_stride_rw() + dispatched(id.x)], 0u);
}

fn carried_flux(
    c_w: f32, film: f32, wet: bool, phi_me: f32, conc_me: vec3<f32>, rf_me: f32,
    nb_st: vec4<f32>, nb_cap: f32, nb_film: f32, nb_hold: f32, nb_wet: bool, net: f32,
) -> vec3<f32> {
    let nb_phi = phi_of(nb_st.x, nb_cap);
    if phi_me == 0.0 && nb_phi == 0.0 { return vec3<f32>(0.0); }
    let nb_conc = nb_st.yzw * (nb_phi / max(nb_st.x, 1e-6));
    let rf_up = select(rf_of(nb_film, nb_hold), rf_me, net > 0.0);
    let conc_up = select(nb_conc, conc_me, net > 0.0);
    var carried = (net / rf_up) * conc_up;
    if wet && nb_wet {
        let f_min = min(film, nb_film);
        let p_t = min(f_min * (1.0 / 0.3), 1.0);
        let c_mean = 0.5 * (conc_me.x + conc_me.y + conc_me.z + nb_conc.x + nb_conc.y + nb_conc.z);
        let disp_raw = DM * min(f_min, 0.8) + 0.5 * abs(net) + PUDDLE_MIX * (p_t * p_t * p_t) / (1.0 + 2.0 * c_mean);
        let disp = min(disp_raw, 0.2 * min(c_w, nb_st.x));
        carried += disp * (conc_me - nb_conc);
    }
    return carried;
}

struct FaceOut { g_val: f32, drag: f32, flux: vec3<f32> }

fn eval_face(
    at: vec2<i32>, off: vec2<i32>,
    c_w: f32, word: u32, film: f32, k_me: f32, wet: bool,
    phi_me: f32, conc_me: vec3<f32>, rf_me: f32,
    out_pop: f32, opp_idx: u32, open_face: bool, nb_p_code: u32, both_gate: bool,
) -> FaceOut {
    if !open_face { return FaceOut(out_pop, 0.0, vec3<f32>(0.0)); }
    let nb_at = at + off;
    let nb_st = textureLoad(state_in, nb_at, 0);
    let nb_wet = nb_st.x > WET;
    let nb_p = height_of(nb_p_code);
    let nb_cap = capacity(nb_p);
    let nb_film = max(nb_st.x - nb_cap, 0.0);
    let in_pop = normalize_pops(nb_st.x, textureLoad(pops_in, nb_at, 0))[opp_idx];
    var in_passed = 0.0;
    var out_passed = 0.0;
    var out_bounced = out_pop;
    var out_drag = 0.0;
    if wet || nb_wet {
        let k60 = 0.5 * (k_me + kappa_of(nb_film, nb_p));
        let t = 0.5 * (film + nb_film) * (1.0 / 0.45);
        let m60 = clamp(t * t * t, 0.015, 1.0);
        let pass_f = (1.0 - k60) * m60;
        if wet { in_passed = pass_f * in_pop; }
        if nb_wet {
            out_passed = pass_f * out_pop;
            out_bounced = k60 * out_pop;
            out_drag = (1.0 - k60) * (1.0 - m60) * out_pop;
        }
        if wet != nb_wet {
            let nb_word = textureLoad(link, nb_at, 0).x;
            if wets_dry_paper(select(nb_st.x, c_w, wet), own_code(select(nb_word, word, wet)), select(word, nb_word, wet)) {
                if wet { out_passed = (1.0 - KAPPA_DRY) * out_pop; out_bounced = KAPPA_DRY * out_pop; }
                else { in_passed = (1.0 - KAPPA_DRY) * in_pop; }
            }
        }
    }
    var pos = vec3<f32>(0.0);
    if both_gate {
        let nb_hold = textureLoad(hold_in, nb_at, 0).x;
        pos = max(carried_flux(c_w, film, wet, phi_me, conc_me, rf_me, nb_st, nb_cap, nb_film, nb_hold, nb_wet, out_passed - in_passed), vec3<f32>(0.0));
    }
    return FaceOut(in_passed + out_bounced, out_drag, pos);
}

@compute @workgroup_size(8, 8)
fn flux_lbm(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let index = dispatched(gid.z);
    if tile_is_dry_culled_ro(index) { return; }
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let c = textureLoad(state_in, at, 0);
    let raw_pops = textureLoad(pops_in, at, 0);
    let lxy = textureLoad(link, at, 0).xy;
    let word = lxy.x;
    let nbp = lxy.y;
    let p_me = height_of(word);
    let cap = capacity(p_me);
    let film = max(c.x - cap, 0.0);
    let wet = c.x > WET;
    let k_me = kappa_of(film, p_me);
    let phi0 = phi_of(c.x, cap);
    let conc_me = c.yzw * select(0.0, phi0 / max(c.x, 1e-6), c.x > 1e-6);
    let hold_me = textureLoad(hold_in, at, 0).x;
    let rf_me = rf_of(film, hold_me);
    let own_pops = normalize_pops(c.x, raw_pops);
    let open = word >> LINK_OPEN_SHIFT;
    let gates = word >> LINK_GATE_SHIFT;
    var rest_new = max(c.x - sum4(own_pops), 0.0);
    let fe = eval_face(at, vec2<i32>(1, 0), c.x, word, film, k_me, wet, phi0, conc_me, rf_me, own_pops.x, 2u, (open & 1u) != 0u, nbp & 255u, (gates & 1u) != 0u);
    let fs = eval_face(at, vec2<i32>(0, 1), c.x, word, film, k_me, wet, phi0, conc_me, rf_me, own_pops.y, 3u, (open & 2u) != 0u, (nbp >> 8u) & 255u, (gates & 2u) != 0u);
    let fw = eval_face(at, vec2<i32>(-1, 0), c.x, word, film, k_me, wet, phi0, conc_me, rf_me, own_pops.z, 0u, (open & 4u) != 0u, (nbp >> 16u) & 255u, (gates & 4u) != 0u);
    let fn_ = eval_face(at, vec2<i32>(0, -1), c.x, word, film, k_me, wet, phi0, conc_me, rf_me, own_pops.w, 1u, (open & 8u) != 0u, (nbp >> 24u) & 255u, (gates & 8u) != 0u);
    rest_new += fe.drag + fs.drag + fw.drag + fn_.drag;
    let out_sum = fe.flux + fs.flux + fw.flux + fn_.flux;
    let limit = 0.9 * c.yzw;
    let scale = select(vec3<f32>(1.0), min(vec3<f32>(1.0), limit / max(out_sum, vec3<f32>(1e-30))), out_sum > limit);
    let oe = fe.flux * scale;
    let os = fs.flux * scale;
    let ow = fw.flux * scale;
    let on_ = fn_.flux * scale;
    let g = vec4<f32>(fw.g_val, fn_.g_val, fe.g_val, fs.g_val);
    let rho = rest_new + sum4(g);
    var u = vec2<f32>(g.x - g.z, g.y - g.w) / max(rho, 1e-6);
    let speed = length(u);
    if speed > 0.3 / SCALE { u *= (0.3 / SCALE) / max(speed, 1e-9); }
    let feq = (rho / 6.0) * (vec4<f32>(1.0 / (SCALE * SCALE)) + 3.0 * vec4<f32>(u.x, u.y, -u.x, -u.y));
    let feq0 = rho - sum4(feq);
    let d_dir = feq - g;
    let d0 = feq0 - rest_new;
    let e_corr = (OMEGA_E - OMEGA) * ((sum4(d_dir) - 4.0 * d0) * 0.05);
    let f_dir = max(g + OMEGA * d_dir + vec4<f32>(e_corr), vec4<f32>(0.0));
    let f0 = max(rest_new + OMEGA * d0 - 4.0 * e_corr, 0.0);
    let f_total = f0 + sum4(f_dir);
    let pops = select(vec4<f32>(0.0), f_dir * (rho / max(f_total, 1e-9)), f_total > 1e-9);
    let edge = select(0.0, exposed_from_link(word), rho > WET);
    let w2 = max(rho - DT * params.evaporation * EVAPORATION * (1.0 + (EDGE_EVAPORATION / SCALE) * edge), 0.0);
    var populations = select(vec4<f32>(0.0), pops * (w2 / max(rho, 1e-30)), w2 >= MOBILE);
    let psum = sum4(populations);
    if psum > w2 { populations *= (w2 / psum) * 0.9999999; }
    let pops_work = select(0u, 1u, any((bitcast<vec4<u32>>(raw_pops) | bitcast<vec4<u32>>(populations)) != vec4<u32>(0u)));
    let fa = vec4<u32>(pack_uf16x2(oe.x, oe.y), pack_uf16x2(oe.z, ow.x), pack_uf16x2(ow.y, ow.z), pops_work);
    let fb = vec4<u32>(pack_uf16x2(os.x, os.y), pack_uf16x2(os.z, on_.x), pack_uf16x2(on_.y, on_.z), bitcast<u32>(w2));
    textureStore(pops_out, at, populations);
    textureStore(flux_a_out, at, fa);
    textureStore(flux_b_out, at, fb);
    let edges = rim(local);
    if any(edges != vec2<i32>(0)) {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) { textureStore(pops_out, copy_at(index, local, edges, copy), populations); }
        }
        if edges.x != 0 {
            let nb = select(slots[index].axis.z, slots[index].axis.x, edges.x > 0);
            if nb != MISSING {
                textureStore(flux_a_out, padded(nb) + vec2<i32>(select(SLOT, -1, edges.x > 0), local.y), fa);
            }
        }
        if edges.y != 0 {
            let nb = select(slots[index].axis.w, slots[index].axis.y, edges.y > 0);
            if nb != MISSING {
                textureStore(flux_b_out, padded(nb) + vec2<i32>(local.x, select(SLOT, -1, edges.y > 0)), fb);
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn settle(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let index = dispatched(gid.z);
    if tile_is_dry_culled_ro(index) { return; }
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let c0 = textureLoad(state_in, at, 0);
    let deposit = textureLoad(dep_in, at, 0);
    let word = textureLoad(link, at, 0).x;
    let cap = capacity(height_of(word));
    let fa_me = textureLoad(flux_a_in, at, 0);
    let fb_me = textureLoad(flux_b_in, at, 0);
    let out_e = vec3<f32>(unpack_uf16x2(fa_me.x), unpack_uf16(fa_me.y & 0xFFFFu));
    let out_w = vec3<f32>(unpack_uf16(fa_me.y >> 16u), unpack_uf16x2(fa_me.z));
    let out_s = vec3<f32>(unpack_uf16x2(fb_me.x), unpack_uf16(fb_me.y & 0xFFFFu));
    let out_n = vec3<f32>(unpack_uf16(fb_me.y >> 16u), unpack_uf16x2(fb_me.z));
    let remain = c0.yzw - (out_e + out_w + out_s + out_n);
    let og = (word >> LINK_OPEN_SHIFT) & (word >> LINK_GATE_SHIFT) & 15u;
    let interior = u32(local.x < SLOT - 1)
        | (u32(local.y < SLOT - 1) << 1u)
        | (u32(local.x > 0) << 2u)
        | (u32(local.y > 0) << 3u);
    var nb_live = 0u;
    if interior != 15u {
        let ax = slots[index].axis;
        for (var d = 0u; d < 4u; d += 1u) {
            let nb = ax[d];
            if nb != MISSING && !tile_is_dry_culled_ro(nb) { nb_live |= 1u << d; }
        }
    }
    let live_faces = og & (interior | nb_live);
    var in_e = vec3<f32>(0.0);
    if (live_faces & 1u) != 0u {
        let fa_e = textureLoad(flux_a_in, at + vec2<i32>(1, 0), 0);
        in_e = vec3<f32>(unpack_uf16(fa_e.y >> 16u), unpack_uf16x2(fa_e.z));
    }
    var in_s = vec3<f32>(0.0);
    if (live_faces & 2u) != 0u {
        let fb_s = textureLoad(flux_b_in, at + vec2<i32>(0, 1), 0);
        in_s = vec3<f32>(unpack_uf16(fb_s.y >> 16u), unpack_uf16x2(fb_s.z));
    }
    var in_w = vec3<f32>(0.0);
    if (live_faces & 4u) != 0u {
        let fa_w = textureLoad(flux_a_in, at + vec2<i32>(-1, 0), 0);
        in_w = vec3<f32>(unpack_uf16x2(fa_w.x), unpack_uf16(fa_w.y & 0xFFFFu));
    }
    var in_n = vec3<f32>(0.0);
    if (live_faces & 8u) != 0u {
        let fb_n = textureLoad(flux_b_in, at + vec2<i32>(0, -1), 0);
        in_n = vec3<f32>(unpack_uf16x2(fb_n.x), unpack_uf16(fb_n.y & 0xFFFFu));
    }
    let w2 = bitcast<f32>(fb_me.w);
    let pigment = max(remain + (in_w + in_e + in_n + in_s), vec3<f32>(0.0));
    let film2 = max(w2 - cap, 0.0);
    let lifted = deposit.xyz * clamp(params.relift * clamp(film2 / 0.6, 0.0, 1.0), 0.0, 1.0);
    let m_pre = pigment + lifted;
    let d_pre = max(deposit.xyz - lifted, vec3<f32>(0.0));
    let locked = w2 < SETTLE;
    let m_out = select(m_pre, vec3<f32>(0.0), locked);
    let d_out = select(d_pre, d_pre + m_pre, locked);
    let peak_sat = max(deposit.w, min(w2 / cap, 2.0));
    let st1 = max(vec4<f32>(w2, m_out), vec4<f32>(0.0));
    let dp1 = max(vec4<f32>(d_out, peak_sat), vec4<f32>(0.0));
    textureStore(state_out, at, st1);
    textureStore(dep_out, at, dp1);
    let edges = rim(local);
    if any(edges != vec2<i32>(0)) {
        for (var copy = 1; copy < 4; copy += 1) {
            if reaches(edges, copy) {
                let dst = copy_at(index, local, edges, copy);
                textureStore(state_out, dst, st1);
                textureStore(dep_out, dst, dp1);
            }
        }
    }
    let phi0 = phi_of(c0.x, cap);
    let phi1 = phi_of(w2, cap);
    let sf0 = phi0 * (1.0 + WET_DARKENING * clamp(c0.x / cap, 0.0, 1.0));
    let sf1 = phi1 * (1.0 + WET_DARKENING * clamp(w2 / cap, 0.0, 1.0));
    let ds = select(m_out * sf1 - c0.yzw * sf0, vec3<f32>(0.0), all(m_out == c0.yzw) && sf1 == sf0);
    let dd = select((d_out + m_out * (1.0 - phi1)) - (deposit.xyz + c0.yzw * (1.0 - phi0)), vec3<f32>(0.0),
        all(d_out == deposit.xyz) && all(m_out == c0.yzw) && phi1 == phi0);
    let ext0 = max(deposit.w, min(c0.x / cap, 2.0));
    let ext1 = max(peak_sat, min(w2 / cap, 2.0));
    let cov0 = clamp(1.4 * ext0, 0.0, 1.0);
    let cov1 = clamp(1.4 * ext1, 0.0, 1.0);
    let change = channel_span(ds) + 1.8 * channel_span(dd) + 9.4 * abs(cov1 - cov0) + 4.0 * abs(clamp(ext1, 0.0, 1.0) - clamp(ext0, 0.0, 1.0));
    let cov_dirty = cov1 != cov0;
    let wet_flip = (c0.x > WET) != (w2 > WET);
    let local_work = fa_me.w != 0u || any((bitcast<vec4<u32>>(c0) | bitcast<vec4<u32>>(st1)) != vec4<u32>(0u))
        || !plain_deposit(deposit) || !plain_deposit(dp1);
    let packed = pack_uf16_up(change)
        | (pack_uf11_up(w2) << 16u)
        | select(0u, 1u << 27u, local_work)
        | select(0u, 1u << 28u, w2 > cap)
        | select(0u, 1u << 29u, w2 > WET)
        | select(0u, 1u << 30u, wet_flip)
        | select(0u, 1u << 31u, cov_dirty);
    textureStore(act_r32_out, origin(index) + local, vec4<u32>(packed, 0u, 0u, 0u));
}

var<workgroup> wettest: atomic<u32>;
var<workgroup> changed: atomic<u32>;
var<workgroup> flags: atomic<u32>;
var<workgroup> wg_state: atomic<u32>;
var<workgroup> wg_topo: atomic<u32>;
var<workgroup> wg_free_lo: atomic<u32>;
var<workgroup> wg_free_hi: atomic<u32>;
var<workgroup> wg_any_lo: atomic<u32>;
var<workgroup> wg_any_hi: atomic<u32>;

@compute @workgroup_size(64)
fn reduce_activity(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(gid.z);
    let stride = flag_stride_rw();
    let in_base = (2u + step_parity.x) * stride;
    let out_base = (2u + (1u - step_parity.x)) * stride;
    if lane == 0u {
        atomicStore(&wettest, 0u);
        atomicStore(&changed, 0u);
        atomicStore(&flags, 0u);
        atomicStore(&wg_state, select(0u, 2u, tile_is_dry_culled_rw(index)));
        atomicStore(&wg_topo, 0u);
        atomicStore(&wg_free_lo, 0u);
        atomicStore(&wg_free_hi, 0u);
        atomicStore(&wg_any_lo, 0u);
        atomicStore(&wg_any_hi, 0u);
    }
    workgroupBarrier();
    let culled = (atomicLoad(&wg_state) & 2u) != 0u;
    if !culled {
        let step = SLOT / 8;
        let bx = i32(lane & 7u) * step;
        let by = i32(lane >> 3u) * step;
        let base = origin(index);
        var max_ch = 0u;
        var max_w = 0u;
        var ef = 0u;
        var bf = 0u;
        var rd = 0u;
        var td = 0u;
        var dry_bits = 0u;
        var lane_free = false;
        var lane_any = false;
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
                if w11 != 0u { lane_any = true; }
                if (p & (1u << 28u)) != 0u { lane_free = true; }
                if w11 != 0u || (p & (1u << 27u)) != 0u { dry_bits |= DRY_WATER; }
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
        let blk = ((u32(by) >> 3u) << 3u) | (u32(bx) >> 3u);
        let blk_bit = 1u << (blk & 31u);
        if lane_free {
            if blk < 32u { atomicOr(&wg_free_lo, blk_bit); } else { atomicOr(&wg_free_hi, blk_bit); }
        }
        if lane_any {
            if blk < 32u { atomicOr(&wg_any_lo, blk_bit); } else { atomicOr(&wg_any_hi, blk_bit); }
        }
        if max_w != 0u { atomicMax(&wettest, max_w); }
        if max_ch != 0u { atomicMax(&changed, max_ch); }
        let packed_fl = ef | (bf << 8u);
        if packed_fl != 0u { atomicOr(&flags, packed_fl); }
        if rd != 0u { atomicOr(&wg_state, rd); }
        let topo_and_dry = td | (dry_bits << 16u);
        if topo_and_dry != 0u { atomicOr(&wg_topo, topo_and_dry); }
    }
    workgroupBarrier();
    if lane == 0u {
        if culled {
            atomicStore(&tile_flags[out_base + index], atomicLoad(&tile_flags[in_base + index]));
        } else {
            let w = atomicLoad(&wettest);
            if w != 0u { atomicMax(&activity[index * ACTIVITY], bitcast<u32>(unpack_uf11(w))); }
            let fl = atomicLoad(&flags);
            if (fl & 255u) != 0u { atomicOr(&activity[index * ACTIVITY + 1u], fl & 255u); }
            let ch = atomicLoad(&changed);
            if ch != 0u { atomicMax(&activity[index * ACTIVITY + 2u], bitcast<u32>(unpack_uf16(ch))); }
            if (fl & BORDERS) != 0u { atomicOr(&activity[index * ACTIVITY + 3u], (fl & BORDERS) >> 8u); }
            let rdv = atomicLoad(&wg_state);
            if (rdv & 1u) != 0u { mark_flag_plane(0u, index, (rdv >> 8u) & 255u); }
            let tdv = atomicLoad(&wg_topo);
            if (tdv & 1u) != 0u { mark_flag_plane(stride, index, (tdv >> 8u) & 255u); }
            let db = tdv >> 16u;
            var next_dry = db;
            if (db & DRY_WATER) == 0u {
                let prev = atomicLoad(&tile_flags[in_base + index]);
                let next_streak = select(1u, min(((prev >> DRY_STREAK_SHIFT) & 3u) + 1u, 2u), (prev & (DRY_WATER | DRY_PRIOR)) == 0u);
                next_dry = next_streak << DRY_STREAK_SHIFT;
            }
            atomicStore(&tile_flags[out_base + index], next_dry);
            atomicStore(&tile_flags[4u * stride + index], atomicLoad(&wg_free_lo));
            atomicStore(&tile_flags[5u * stride + index], atomicLoad(&wg_free_hi));
            atomicStore(&tile_flags[6u * stride + index], atomicLoad(&wg_any_lo));
            atomicStore(&tile_flags[7u * stride + index], atomicLoad(&wg_any_hi));
        }
    }
}

fn selected_subcell_max(first: vec2<i32>, sub: vec2<i32>) -> u32 {
    var lvl = 0u;
    for (var dy = 0; dy < SUB_PX; dy += 1) {
        for (var dx = 0; dx < SUB_PX; dx += 1) {
            let px = first + sub * SUB_PX + vec2<i32>(dx, dy);
            if in_document(px) { lvl = max(lvl, selected_level(px)); }
        }
    }
    return lvl;
}

fn joins(pixel: vec2<i32>, first: vec2<i32>, c: f32, wx: f32, wy: f32, height: f32, scale: f32) -> u32 {
    let o = abs(2.0 * vec2<f32>(pixel) - 3.0) / 8.0;
    let wp = c + (o.x * (wx - c) + o.y * (wy - c));
    return u32(wp * scale + 0.5 * (height - 0.5) > 1.0 && in_document(first + pixel * SUB_PX)) << u32(pixel.y * 4 + pixel.x);
}

fn expand_joined(bits: u32) -> u32 {
    var x = bits & 0xFFFFu;
    x = (x | (x << 8u)) & 0x00FF00FFu;
    x = (x | (x << 4u)) & 0x0F0F0F0Fu;
    x = (x | (x << 2u)) & 0x33333333u;
    x = (x | (x << 1u)) & 0x55555555u;
    return x | (x << 1u);
}

@compute @workgroup_size(16, 16)
fn grow(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(id.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    if lane == 0u { atomicStore(&flags, 0u); }
    workgroupBarrier();
    let word = textureLoad(words_in, at, 0).x;
    var out = word;
    if word != 0xFFFFFFFFu {
        let st_size = vec2<f32>(textureDimensions(state_in));
        let low = textureGather(0, state_in, gather_sampler, vec2<f32>(at) / st_size);
        let high = textureGather(0, state_in, gather_sampler, vec2<f32>(at + 1) / st_size);
        let c = low.y;
        let w = low.x;
        let s = low.z;
        let e = high.z;
        let n = high.x;
        let hi_w = max(c, max(max(e, n), max(w, s)));
        if hi_w > 0.1102 {
            let first = global_cell(index, local) * i32(CELL_PX);
            let lo_w = min(c, min(min(e, n), min(w, s)));
            if lo_w >= 0.35 && brush_selection.info.y == 0u && in_document(first + i32(CELL_PX) - 1) {
                out = 0xFFFFFFFFu;
            } else {
                let scale = 1.0 / (0.21 * capacity(height_of(textureLoad(link, at, 0).x)));
                var joined = 0u;
                if hi_w * scale + 0.25 > 1.0 {
                    for (var y = 0; y < 4; y += 1) {
                        let row = paper_row(origin(index) + local, y);
                        let wy = select(s, n, y >= 2);
                        joined |= joins(vec2<i32>(0, y), first, c, w, wy, row.x, scale) | joins(vec2<i32>(1, y), first, c, w, wy, row.y, scale)
                            | joins(vec2<i32>(2, y), first, c, e, wy, row.z, scale) | joins(vec2<i32>(3, y), first, c, e, wy, row.w, scale);
                    }
                }
                if joined != 0u {
                    if brush_selection.info.y == 0u {
                        out |= expand_joined(joined);
                    } else {
                        for (var bit = 0u; bit < 16u; bit += 1u) {
                            if ((joined >> bit) & 1u) == 0u { continue; }
                            let shift = 2u * bit;
                            let sub_lvl = selected_subcell_max(first, vec2<i32>(i32(bit % 4u), i32(bit / 4u)));
                            out = (out & ~(3u << shift)) | (max((out >> shift) & 3u, sub_lvl) << shift);
                        }
                    }
                }
            }
        }
    }
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(words_out, copy_at(index, local, edges, copy), vec4<u32>(out, 0u, 0u, 0u)); }
    }
    if out != word { atomicOr(&flags, GREW | (rim_border_flags(local) << 8u)); }
    workgroupBarrier();
    if lane == 0u {
        let packed = atomicLoad(&flags);
        if (packed & GREW) != 0u {
            atomicMax(&activity[index * ACTIVITY + 2u], bitcast<u32>(1.0));
            let brd = (packed & BORDERS) >> 8u;
            if brd != 0u { atomicOr(&activity[index * ACTIVITY + 3u], brd); }
            mark_flag_plane(flag_stride_rw(), index, brd);
        }
    }
}

fn hash2(ix: f32, iy: f32, seed: f32) -> f32 {
    return fract(sin(ix * 127.1 + iy * 311.7 + seed * 74.7) * 43758.5453);
}

fn vnoise(x: f32, y: f32, seed: f32) -> f32 {
    let ix = floor(x);
    let iy = floor(y);
    let fx = x - ix;
    let fy = y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy, seed);
    let b = hash2(ix + 1.0, iy, seed);
    let c = hash2(ix, iy + 1.0, seed);
    let d = hash2(ix + 1.0, iy + 1.0, seed);
    return mix(mix(a, b, ux), mix(c, d, ux), uy);
}

fn add_brush_sum(entry: u32, value: f32) {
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
            if negative {
                carry = u32(atomicSub(&brush_delta[at], part) < part);
            } else {
                carry = u32(atomicAdd(&brush_delta[at], part) > 0xffffffffu - part);
            }
        }
        part = rest + carry;
        rest = 0u;
        limb += 1u;
        if part == 0u || limb == SUM_LIMBS { break; }
    }
}

fn take_brush_sum(entry: u32) -> f32 {
    var words: array<u32, SUM_LIMBS>;
    for (var i = 0u; i < SUM_LIMBS; i += 1u) {
        let at = entry * SUM_LIMBS + i;
        let raw = atomicLoad(&brush_delta[at]);
        words[i] = raw;
        if raw != 0u { atomicStore(&brush_delta[at], 0u); }
    }
    let sign = words[SUM_LIMBS - 1u] & 0x80000000u;
    var lower_nonzero = false;
    var top = 0u;
    for (var i = 0u; i < SUM_LIMBS; i += 1u) {
        let raw = words[i];
        if sign != 0u { words[i] = select(0u - raw, ~raw, lower_nonzero); }
        if words[i] != 0u { top = i; }
        lower_nonzero = lower_nonzero || raw != 0u;
    }
    if top == 0u && words[0] < 0x800000u { return bitcast<f32>(sign | words[0]); }
    let highest_bit = top * 32u + 31u - countLeadingZeros(words[top]);
    if highest_bit > 276u { return bitcast<f32>(sign | 0x7f800000u); }

    let discarded = highest_bit - 23u;
    let index = discarded >> 5u;
    let offset = discarded & 31u;
    var significand = words[index] >> offset;
    if offset != 0u { significand |= words[index + 1u] << (32u - offset); }
    var round_up = false;
    if discarded != 0u {
        let guard_bit = discarded - 1u;
        let guard_index = guard_bit >> 5u;
        let guard_mask = 1u << (guard_bit & 31u);
        var sticky = words[guard_index] & (guard_mask - 1u);
        for (var i = 0u; i < guard_index; i += 1u) { sticky |= words[i]; }
        round_up = (words[guard_index] & guard_mask) != 0u
            && (sticky != 0u || (significand & 1u) != 0u);
    }
    let exponent = (highest_bit - 22u) << 23u;
    return bitcast<f32>(sign | (exponent + (significand & 0x7fffffu) + u32(round_up)));
}

fn round_teardrop_dist(rxy: vec2<f32>, axis: vec2<f32>, rb: f32, lp: f32, elong_s: f32) -> f32 {
    let u = dot(rxy, axis);
    let t = -rxy.x * axis.y + rxy.y * axis.x;
    let s_neg = max(-u / max(lp, 1e-4), 0.0);
    let taper = clamp(1.0 - s_neg, 0.0, 1.0);
    let tp = select(0.0, pow(taper, 0.7), taper > 0.0);
    let hw_neg = rb * (elong_s * tp + (1.0 - elong_s) * sqrt(max(1.0 - s_neg * s_neg, 0.0))) + 0.3 / SCALE;
    let hw = select(rb, hw_neg, u < 0.0);
    let d_pos = length(vec2<f32>(u / max(0.85 * rb, 1e-4), t / max(rb, 1e-4)));
    let d_neg = max(s_neg, abs(t) / max(hw, 1e-4));
    return select(d_neg, d_pos, u >= 0.0);
}

fn round_teardrop(rxy: vec2<f32>, axis: vec2<f32>, rb: f32, lp: f32, elong_s: f32, press: f32, bump: f32, sharp: f32) -> vec2<f32> {
    let u = dot(rxy, axis);
    let t = -rxy.x * axis.y + rxy.y * axis.x;
    let s_neg = max(-u / max(lp, 1e-4), 0.0);
    let taper = clamp(1.0 - s_neg, 0.0, 1.0);
    let tp = select(0.0, pow(taper, 0.7), taper > 0.0);
    let hw_neg = rb * (elong_s * tp + (1.0 - elong_s) * sqrt(max(1.0 - s_neg * s_neg, 0.0))) + 0.3 / SCALE;
    let hw = select(rb, hw_neg, u < 0.0);
    let d_pos = length(vec2<f32>(u / max(0.85 * rb, 1e-4), t / max(rb, 1e-4)));
    let d_neg = max(s_neg, abs(t) / max(hw, 1e-4));
    let dist = select(d_neg, d_pos, u >= 0.0);
    let a = clamp((1.0 - dist + bump) * sharp, 0.0, 1.0) * min(press * 4.0, 1.0);
    let along_rel = select(1.0 - 0.75 * elong_s * clamp(s_neg, 0.0, 1.0), 1.0, u >= 0.0);
    let n_lat = clamp(abs(t) / max(hw, 1e-4), 0.0, 1.0);
    let edge_rel = max(0.3, 1.0 + 0.1 * press * press * (n_lat * n_lat - 0.35));
    return vec2<f32>(a, a * along_rel * edge_rel);
}

fn tip_distance(kind: u32, pos: vec2<f32>, axis: vec2<f32>, width: f32, length: f32, elong: f32) -> f32 {
    if kind == 0u { return round_teardrop_dist(pos, axis, width, length, elong); }
    let uv = abs(vec2<f32>(dot(pos, axis), dot(pos, vec2<f32>(-axis.y, axis.x)))) / max(vec2<f32>(length, width), vec2<f32>(0.25 / SCALE));
    if kind == 1u {
        let sq = uv * uv;
        return sqrt(sqrt(dot(sq, sq)));
    }
    if kind == 4u {
        let sum = dot(uv * uv, sqrt(uv));
        return select(0.0, pow(sum, 0.4), sum > 0.0);
    }
    return sqrt(dot(uv, uv));
}

fn dab_distance_of(bslot: u32, d: Dab, pos: vec2<f32>, scale: f32) -> f32 {
    let kind = u32(round(brush_records[bslot].aux_p.z));
    return tip_distance(kind, pos - d.pos.xy, d.chisel.xy, d.geom.x * scale, d.geom.y * scale, d.geom.z);
}

fn dab_distance(bslot: u32, i: u32, pos: vec2<f32>, scale: f32) -> f32 {
    return dab_distance_of(bslot, dab_at(i), pos, scale);
}

fn contact_distance(kind: u32, d: Dab, pos: vec2<f32>) -> f32 {
    let sweep = vec2<f32>(d.motion.w, d.abs_col.w);
    let r = pos - d.pos.xy;
    let t = clamp(-dot(r, sweep) / max(dot(sweep, sweep), 1e-20), 0.0, 1.0);
    return tip_distance(kind, r + t * sweep, d.chisel.xy, d.geom.x, d.geom.y, d.geom.z);
}

fn copy_share(guide: vec4<f32>, kind: u32, d: Dab, pos: vec2<f32>) -> f32 {
    let own = contact_distance(kind, d, pos);
    var claims = 1.0;
    for (var k = 1u; k < symmetry_sections(guide); k += 1u) {
        claims += symmetry_claim(own - contact_distance(kind, d, symmetry_image(guide, k, pos)));
    }
    return 1.0 / claims;
}

fn eval_share_of(bslot: u32, d: Dab, global: vec2<i32>) -> f32 {
    let selected = eval_sel_frac(global);
    let guide = brush_records[bslot].guide;
    if selected <= 0.0 || guide.w == 0.0 { return selected; }
    return selected * copy_share(guide, u32(round(brush_records[bslot].aux_p.z)), d, vec2<f32>(global));
}

fn eval_share(bslot: u32, i: u32, global: vec2<i32>) -> f32 {
    if brush_records[bslot].guide.w == 0.0 { return eval_sel_frac(global); }
    return eval_share_of(bslot, dab_at(i), global);
}

fn eval_dab_shape_of(bslot: u32, d: Dab, pos: vec2<f32>, bump: f32) -> vec2<f32> {
    let sharp = select(brush_records[bslot].phys.w, -d.chisel.w, d.chisel.w < 0.0);
    if brush_records[bslot].aux_p.z == 0.0 {
        return round_teardrop(pos - d.pos.xy, d.dir.xy, d.geom.x, d.geom.y, d.geom.z, d.geom.w, bump, sharp);
    }
    let a = clamp((1.0 - dab_distance_of(bslot, d, pos, 1.0) + bump) * sharp, 0.0, 1.0) * min(4.0 * d.geom.w, 1.0);
    return vec2<f32>(a);
}

fn eval_dab_shape(bslot: u32, i: u32, pos: vec2<f32>, bump: f32) -> vec2<f32> {
    return eval_dab_shape_of(bslot, dab_at(i), pos, bump);
}

fn raise_word(word: u32, mask: u32) -> u32 {
    if mask == 0u || mask == word { return word; }
    if mask == 0xFFFFFFFFu { return 0xFFFFFFFFu; }
    var out = word;
    for (var bit = 0u; bit < 16u; bit += 1u) {
        let shift = 2u * bit;
        let cur = (out >> shift) & 3u;
        let add = (mask >> shift) & 3u;
        if add > cur {
            out = (out & ~(3u << shift)) | (add << shift);
        }
    }
    return out;
}

@compute @workgroup_size(1)
fn sample_start_wet() {
    let slot = dab_meta.x;
    let lx = i32(dab_meta.y);
    let ly = i32(dab_meta.z);
    let bslot = dab_meta.w;
    var wet_flag = 0.0;
    if slot != MISSING {
        let at = padded(slot) + vec2<i32>(lx, ly);
        let w = textureLoad(state_in, at, 0).x;
        let cap = capacity(height_of(textureLoad(link, at, 0).x));
        wet_flag = select(0.0, 1.0, w > 0.9 * cap);
    }
    brush_records_rw[bslot].aux_p.y = wet_flag;
}

var<workgroup> wg_dw: array<f32, 64>;
var<workgroup> wg_dp: array<vec3<f32>, 64>;
var<workgroup> wg_dpt: array<vec3<f32>, 64>;

fn eval_sel_frac(global: vec2<i32>) -> f32 {
    let unselected = brush_selection.info.y == 0u;
    let base = global * i32(CELL_PX);
    let whole = in_document(base) && in_document(base + i32(CELL_PX) - 1);
    if unselected && whole { return 1.0; }
    var sum_l = 0u;
    for (var y = 0; y < i32(CELL_PX); y += 1) {
        for (var x = 0; x < i32(CELL_PX); x += 1) {
            let px = base + vec2<i32>(x, y);
            if in_document(px) {
                sum_l += select(selected_level(px), 3u, unselected);
            }
        }
    }
    return f32(sum_l) / f32(3u * CELL_PX * CELL_PX);
}

fn eval_sel_subcell(base: vec2<i32>, sub: vec2<i32>, unselected: bool) -> vec2<u32> {
    var peak = 0u;
    var total = 0u;
    for (var dy = 0; dy < SUB_PX; dy += 1) {
        for (var dx = 0; dx < SUB_PX; dx += 1) {
            let px = base + sub * SUB_PX + vec2<i32>(dx, dy);
            if in_document(px) {
                let l = select(selected_level(px), 3u, unselected);
                peak = max(peak, l);
                total += l;
            }
        }
    }
    return vec2<u32>(peak, total);
}

fn eval_sel_mask(global: vec2<i32>) -> u32 {
    let unselected = brush_selection.info.y == 0u;
    let base = global * i32(CELL_PX);
    let whole = in_document(base) && in_document(base + i32(CELL_PX) - 1);
    if unselected && whole { return 0xFFFFFFFFu; }
    var mask = 0u;
    for (var p = 0; p < 16; p += 1) {
        mask |= eval_sel_subcell(base, vec2<i32>(p % 4, p / 4), unselected).x << (2u * u32(p));
    }
    return mask;
}

fn hair_drag(bslot: u32, d: Dab, cell_pos: vec2<f32>, a_sel: f32, w_h: f32, c_h: f32, brush_sat: f32) -> vec2<f32> {
    let speed = d.motion.x;
    if speed <= 1e-3 { return vec2<f32>(0.0); }
    let rxc = cell_pos - d.pos.xy;
    let axis = d.dir.zw;
    let rb_s = max(d.geom.x, 1.0 / SCALE);
    let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let travel = d.motion.y;
    let exposure = d.rate.w;
    let film_h = max(w_h - c_h, 0.0);
    let shear_k = brush_records[bslot].dyn_p.y;
    if shear_k > 0.0 && a_sel > 0.0 {
        let ell = lat * rb_s;
        let tc = brush_records[bslot].tr_c03;
        let tg = brush_records[bslot].tr_g03;
        let tp = brush_records[bslot].tr_p03;
        let pickup = smoothstep(0.0, 0.5, w_h / c_h - brush_sat);
        let width = mix(0.6 / SCALE, max(0.6 / SCALE, 0.55 * rb_s), pickup);
        var hair = 0.0;
        for (var k = 0; k < 4; k += 1) {
            let ck = (tc[k] + 0.08 * sin((0.05 * SCALE) * travel + tp[k])) * rb_s;
            hair += tg[k] * exp(-abs(ell - ck) / width);
        }
        let t45a = brush_records[bslot].tr_45_a;
        let t45b = brush_records[bslot].tr_45_b;
        let c4 = (t45a.x + 0.08 * sin((0.05 * SCALE) * travel + t45b.x)) * rb_s;
        let c5 = (t45a.y + 0.08 * sin((0.05 * SCALE) * travel + t45b.y)) * rb_s;
        hair += t45a.z * exp(-abs(ell - c4) / width) + t45a.w * exp(-abs(ell - c5) / width);
        hair = min(hair * ((0.6 / SCALE) / width), 1.0);
        let mob = smoothstep(0.3, 1.0, w_h / c_h) * (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h));
        return ((0.35 / SCALE) * shear_k * min(4.0 * speed, 3.0) * a_sel * mob * hair * exposure) * d.dir.zw;
    }

    return vec2<f32>(0.0);
}

fn ridge_strength(bslot: u32, d: Dab, cell_pos: vec2<f32>, sel_frac: f32, w_h: f32, c_h: f32, dep_w: f32) -> f32 {
    let speed = d.motion.x;
    if speed <= 1e-3 { return 0.0; }
    let rxc = cell_pos - d.pos.xy;
    let axis = d.dir.zw;
    let rb_s = max(d.geom.x, 1.0 / SCALE);
    let lp = d.geom.y;
    let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let u_loc = dot(rxc, axis);
    let travel = d.motion.y;
    let exposure = d.rate.w;
    let film_h = max(w_h - c_h, 0.0);
    let ridge_k = brush_records[bslot].dyn_p.x;
    if ridge_k > 0.0 {
        let uu = clamp(abs(lat) / 1.15, 0.0, 1.0);
        let mid = 0.5 * (0.85 * rb_s - lp);
        let half_e = max(0.5 * (0.85 * rb_s + lp), 1e-6);
        let env = clamp(1.0 - ((u_loc - mid) / half_e) * ((u_loc - mid) / half_e), 0.0, 1.0);
        if env > 0.0 && uu > 0.0 && uu < 1.0 {
            let along = (travel + u_loc) / (2.0 * rb_s);
            let turn_bias = d.motion.z;
            let press = d.geom.w;
            let sgn = select(-1.0, 1.0, lat >= 0.0) * brush_records[bslot].tr_45_b.z;
            let side = sgn * 6.75 * uu * uu * (1.0 - uu)
                * (0.4 + 1.2 * vnoise(2.0 * lat + 5.0, 1.5 * along + brush_records[bslot].dyn_p.w, 0.0))
                * (1.0 + 0.35 * lat * turn_bias);
            let bsat_nom = (brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6)) * 2.0 * (0.45 + 0.55 * press);
            let ext_now = max(dep_w, min(w_h / c_h, 2.0));
            let wet_r = smoothstep(0.4, 1.0, w_h / c_h) * (1.0 - smoothstep(0.15, 0.55, film_h))
                * smoothstep(-0.2, 0.1, bsat_nom - w_h / c_h) * 1.5 * smoothstep(0.25, 0.45, ext_now - w_h / c_h);
            return (0.8 / SCALE) * ridge_k * min(speed / 0.5, 1.0) * press * wet_r * env * side * exposure * sel_frac;
        }
    }
    return 0.0;
}

fn mark_ridge_block(slot: u32, blk: u32, append: bool) {
    let word = blk >> 5u;
    let bit = 1u << (blk & 31u);
    let prev = atomicOr(&disp_state.mask[slot * 6u + 4u + word], bit);
    if append && (prev & bit) == 0u {
        let dst = atomicAdd(&disp_state.ridge.dim_z, 1u);
        disp_state.ridge.keys[dst] = (slot << 6u) | blk;
    }
}

fn mark_ridge_neighbour(index: u32, loc: vec2<i32>, append: bool) {
    let nb = source(index, loc);
    if !nb.inside { return; }
    let nblk = (u32(nb.local.y >> 3) << 3u) | u32(nb.local.x >> 3);
    mark_ridge_block(nb.slot, nblk, append);
}

var<workgroup> displacement_flags: atomic<u32>;

@compute @workgroup_size(8, 8)
fn dab_fields(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let key = dispatched(group.z);
    let is_body = (key & 0x80000000u) != 0u;
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let bslot = select_meta.info.x;
    let d = select_meta.dab;
    let at = padded(index) + local;
    var magnitude = 0.0;
    var d_shear = vec2<f32>(0.0);
    var brush_sat = 0.0;
    if lane == 0u { atomicStore(&displacement_flags, 0u); }
    workgroupBarrier();
    if (select_meta.info.z & 2u) != 0u {
        let global = global_cell(index, local);
        let word = textureLoad(link, at, 0).x;
        if (word & LINK_ADMITTED) != 0u && within_dab_of(d, vec2<f32>(global), false) {
            let selection = eval_share_of(bslot, d, global);
            if selection > 0.0 {
                magnitude = ridge_strength(bslot, d, vec2<f32>(global), selection, textureLoad(state_in, at, 0).x,
                    capacity(height_of(word)), textureLoad(dep_in, at, 0).w);
            }
        }
        textureStore(act_r32_out, origin(index) + local, vec4<u32>(bitcast<u32>(magnitude), 0u, 0u, 0u));
    }
    if (select_meta.info.z & 1u) != 0u {
        brush_sat = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6) * 2.0 * (0.45 + 0.55 * d.geom.w);
        if is_body {
            let global = global_cell(index, local);
            let lword = textureLoad(link, at, 0).x;
            if (lword & LINK_ADMITTED) != 0u {
                let sel_frac = eval_share_of(bslot, d, global);
                if sel_frac > 0.0 {
                    let cell_pos = vec2<f32>(global);
                    let p_cell = height_of(lword);
                    let c_h = capacity(p_cell);
                    let w_h = textureLoad(state_in, at, 0).x;
                    let bxy = (cell_pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);
                    let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
                    if d.motion.x > 1e-3 && within_dab_of(d, cell_pos, false) {
                        let bump = 0.15 * (p_cell - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * d.geom.w) * (blot - 0.5);
                        let a = eval_dab_shape_of(bslot, d, cell_pos, bump).x;
                        d_shear = hair_drag(bslot, d, cell_pos, a * sel_frac, w_h, c_h, brush_sat);
                    }
                }
            }
        }
    }
    var flags = select(0u, 1u, length(shear_clamp_d(d_shear)) > 0.02);
    if magnitude != 0.0 {
        flags |= 2u
            | select(0u, 4u, id.x == 7u)
            | select(0u, 8u, id.x == 0u)
            | select(0u, 16u, id.y == 7u)
            | select(0u, 32u, id.y == 0u);
    }
    if flags != 0u { atomicOr(&displacement_flags, flags); }
    workgroupBarrier();
    let mask = atomicLoad(&displacement_flags);
    if lane == 0u && mask != 0u {
        let blk = (block.y << 3u) | block.x;
        let word = blk >> 5u;
        let bit = 1u << (blk & 31u);
        let base = index * 6u;
        let append = (select_meta.info.z & 8u) != 0u;
        if (mask & 1u) != 0u {
            atomicOr(&disp_state.mask[base + word], bit);
            atomicStore(&disp_state.shear.scales_dim_z, 1u);
            atomicStore(&disp_state.shear.sum_dim_z, (select_meta.info.z >> 4u) & SELECT_COUNT_MASK);
            if append {
                let dst = atomicAdd(&disp_state.shear.dim_z, 1u);
                disp_state.shear.keys[dst] = (index << 6u) | blk;
            }
        }
        if (mask & 2u) != 0u {
            atomicOr(&disp_state.mask[base + 2u + word], bit);
            mark_ridge_block(index, blk, append);
            let block_origin = vec2<i32>(block * 8u);
            if (mask & 4u) != 0u { mark_ridge_neighbour(index, block_origin + vec2<i32>(8, 0), append); }
            if (mask & 8u) != 0u { mark_ridge_neighbour(index, block_origin + vec2<i32>(-1, 0), append); }
            if (mask & 16u) != 0u { mark_ridge_neighbour(index, block_origin + vec2<i32>(0, 8), append); }
            if (mask & 32u) != 0u { mark_ridge_neighbour(index, block_origin + vec2<i32>(0, -1), append); }
        }
    }
    if (mask & 1u) != 0u {
        textureStore(flux_a_out, at, vec4<u32>(bitcast<u32>(brush_sat), mask & 3u, bitcast<vec2<u32>>(d_shear)));
    }
}

@compute @workgroup_size(8, 8)
fn compact_disp_chunk(@builtin(local_invocation_index) lane: u32) {
    let count = dab_meta.x;
    let is_ridge = dab_meta.y != 0u;
    let mask_off = select(0u, 4u, is_ridge);
    var index = 0u;
    var mask = vec2<u32>(0u);
    if lane < count {
        index = dispatched(lane);
        let base = index * 6u + mask_off;
        mask = vec2<u32>(atomicLoad(&disp_state.mask[base]), atomicLoad(&disp_state.mask[base + 1u]));
        contact_offsets[lane] = countOneBits(mask.x) + countOneBits(mask.y);
    }
    workgroupBarrier();
    if lane == 0u {
        var total = 0u;
        for (var i = 0u; i < count; i++) {
            let c = contact_offsets[i];
            contact_offsets[i] = total;
            total += c;
        }
        if is_ridge {
            disp_state.ridge.dim_x = 1u;
            disp_state.ridge.dim_y = 1u;
            atomicStore(&disp_state.ridge.dim_z, total);
            disp_state.ridge.dim_pad = 0u;
        } else {
            disp_state.shear.dim_x = 1u;
            disp_state.shear.dim_y = 1u;
            atomicStore(&disp_state.shear.dim_z, total);
            disp_state.shear.dim_pad = 0u;
        }
    }
    workgroupBarrier();
    if lane < count && (mask.x | mask.y) != 0u {
        var offset = contact_offsets[lane];
        let key_base = index << 6u;
        for (var half = 0u; half < 2u; half++) {
            var bits = mask[half];
            while bits != 0u {
                let block = half * 32u + firstTrailingBit(bits);
                if is_ridge {
                    disp_state.ridge.keys[offset] = key_base | block;
                } else {
                    disp_state.shear.keys[offset] = key_base | block;
                }
                offset++;
                bits &= bits - 1u;
            }
        }
    }
}

fn displacement_group(index: u32, local: vec2<i32>) -> u32 {
    let base = index * 6u;
    let blk = (u32(local.y >> 3) << 3u) | u32(local.x >> 3);
    let word = blk >> 5u;
    let bit = 1u << (blk & 31u);
    return select(0u, 1u, (disp_mask_ro[base + word] & bit) != 0u)
        | select(0u, 2u, (disp_mask_ro[base + 2u + word] & bit) != 0u);
}

fn tile_has_shear(index: u32) -> bool {
    let base = index * 6u;
    return (disp_mask_ro[base] | disp_mask_ro[base + 1u]) != 0u;
}

fn ridge_neighbour(index: u32, local: vec2<i32>) -> bool {
    let cell = source(index, local);
    if !cell.inside { return false; }
    return (displacement_group(cell.slot, cell.local) & 2u) != 0u;
}

fn has_ridge_face(index: u32, local: vec2<i32>) -> bool {
    if (displacement_group(index, local) & 2u) != 0u { return true; }
    let lane = local % 8;
    return (lane.x == 0 && ridge_neighbour(index, local - vec2<i32>(1, 0)))
        || (lane.x == 7 && ridge_neighbour(index, local + vec2<i32>(1, 0)))
        || (lane.y == 0 && ridge_neighbour(index, local - vec2<i32>(0, 1)))
        || (lane.y == 7 && ridge_neighbour(index, local + vec2<i32>(0, 1)));
}

fn eval_streak_f(bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, w_h: f32, c_h: f32, blot: f32) -> f32 {
    let rxc = cell_pos - dab_at(dab_idx).pos.xy;
    let axis = dab_at(dab_idx).dir.zw;
    let rb_s = max(dab_at(dab_idx).geom.x, 1.0 / SCALE);
    let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let u_loc = dot(rxc, axis);
    let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * ((4.0 * SCALE) / 128.0);
    let along = (dab_at(dab_idx).motion.y + u_loc) / (2.0 * rb_s);
    let nib = u_loc / max(dab_at(dab_idx).geom.y + 0.85 * rb_s, 1.0 / SCALE);
    let cseed = brush_records[bslot].dyn_p.z;
    let strand_y = clamp(lat, -1.0, 1.0) - 0.5 * dab_at(dab_idx).motion.z * nib * nib + 0.25 * (vnoise(0.3 * along, 0.37 * cseed, 0.0) - 0.5);
    let bristle = vnoise((strand_y * 0.5 + 0.5) * strands, 0.08 * along * strands + cseed, 0.0);
    let film_h = max(w_h - c_h, 0.0);
    let g_char = (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h)) * (0.35 + 0.65 * smoothstep(0.0, 0.5, w_h / c_h));
    return 1.0 + 0.25 * brush_records[bslot].char_p.x * g_char * (2.0 * (0.6 * bristle + 0.4 * blot) - 1.0);
}

struct DryTooth { transfer: f32, coverage: f32 }

fn eval_dry_tooth(bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, link_word: u32, db: f32) -> DryTooth {
    let rxc = cell_pos - dab_at(dab_idx).pos.xy;
    let axis = dab_at(dab_idx).dir.zw;
    let rb_s = max(dab_at(dab_idx).geom.x, 1.0 / SCALE);
    let lat = brush_records[bslot].tr_45_b.z * (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * ((4.0 * SCALE) / 128.0);
    let along = (dab_at(dab_idx).motion.y + dot(rxc, axis)) / (2.0 * rb_s);
    let dry_var = vnoise((clamp(lat, -1.0, 1.0) * 0.5 + 0.5) * strands, 0.08 * along * strands + brush_records[bslot].aux_p.x, 0.0);
    let thr = 0.45 + 0.27 * db - 0.2 * dab_at(dab_idx).geom.w;
    let tooth_height = f32(link_word >> LINK_TOOTH_SHIFT) / 255.0;
    let height = tooth_height + 0.3 * (dry_var - 0.5);
    let shoulder = 0.5 + (height - thr) / (2.0 * DRY_TOOTH_FEATHER);
    return DryTooth(smoothstep(thr - DRY_TOOTH_FEATHER, thr + DRY_TOOTH_FEATHER, height),
        clamp(mix(DRY_EDGE.x, DRY_EDGE.y, shoulder), 0.0, 1.0));
}

struct Contact {
    shape: vec3<f32>,
    pixels: u32,
}

fn contact_at(bslot: u32, i: u32, pos: vec2<f32>, bump: f32, tip: bool) -> vec2<f32> {
    if tip {
        return vec2<f32>(clamp((1.0 - dab_distance(bslot, i, pos, 1.0) + bump) * 4.0, 0.0, 1.0) * min(4.0 * dab_at(i).geom.w, 1.0));
    }
    return eval_dab_shape(bslot, i, pos, bump);
}

fn swept_shape(bslot: u32, i: u32, pixel: vec2<f32>, bump: f32, sweep: vec2<f32>, half_width: f32, tip: bool, midpoint: bool) -> vec3<f32> {
    let distance = length(sweep);
    if midpoint || distance <= 0.5 * max(half_width, 0.25) {
        let mid = contact_at(bslot, i, pixel + 0.5 * sweep, bump, tip);
        return vec3<f32>(mid, mid.x);
    }
    let centre = dab_at(i).pos.xy;
    let bound = length(vec2<f32>(dab_at(i).geom.x + 0.3 / SCALE, dab_at(i).geom.y));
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
        let a = contact_at(bslot, i, pixel + (lo + (f32(k) + 0.5) * step) * direction, bump, tip);
        sum += a;
        peak = max(peak, a.x);
    }
    return vec3<f32>(sum * (step / distance), peak);
}

struct ContactPair {
    contact: Contact,
    rel_peak: f32,
}

fn dab_contact_pair(bslot: u32, i: u32, cell_pos: vec2<f32>, lword: u32, blot: f32, w_sim: f32, midpoint: bool) -> ContactPair {
    let opening = brush_records[bslot].open_wp;
    let press = dab_at(i).geom.w;
    let bump = 0.15 * (height_of(lword) - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
    let sweep = vec2<f32>(dab_at(i).motion.w, dab_at(i).abs_col.w);
    let half_width = dab_at(i).geom.x;
    let sample_weight = select(1.0 - smoothstep(1.5, 3.0, half_width), 0.0, midpoint);
    let compact_tip = 1.0 - smoothstep(3.0, 4.0, dab_at(i).chisel.z);
    let thin_contact = 1.0 - smoothstep(1.5, 2.0, 2.0 * half_width);
    let native_weight = min(sample_weight, max(compact_tip, thin_contact));
    var shape = swept_shape(bslot, i, cell_pos, bump, sweep, half_width, false, midpoint).xy;
    if sample_weight == 0.0 && all(shape == vec2<f32>(0.0)) {
        return ContactPair(Contact(vec3<f32>(0.0), 0u), 0.0);
    }
    var pixels = 0u;
    let load = opening.x / max(brush_records[bslot].tip_cap.w, 1e-6);
    let fast = 1.0 - min(1.0, dab_at(i).rate.w / max(abs(dab_at(i).rate.x), 1e-9));
    let has_ink = dot(brush_records[bslot].open_stock.xyz * dab_at(i).abs_col.xyz + opening.yzw, vec3<f32>(1.0)) > 1e-9;
    let loaded = load >= 0.4;
    var tooth_mask = 1.0;
    var tooth_coverage = 0.0;
    var rel_tooth_mask = 1.0;
    if has_ink && (load < 0.4 || fast > 0.0) {
        let need_real = w_sim <= WET;
        if loaded || need_real {
            let dry = 1.0 - smoothstep(0.15, 0.4, load);
            let tooth = eval_dry_tooth(bslot, i, cell_pos, lword, dry);
            let mask = 1.0 - max(dry, 0.2 * fast) * (1.0 - tooth.transfer);
            rel_tooth_mask = mask;
            if need_real {
                tooth_mask = mask;
                tooth_coverage = select(0.0, tooth.coverage, load < 0.4);
            }
        }
    }
    if sample_weight > 0.0 && tooth_mask > 0.0 {
        let unselected = brush_selection.info.y == 0u;
        let base = vec2<i32>(cell_pos) * i32(CELL_PX);
        let whole = in_document(base) && in_document(base + i32(CELL_PX) - 1);
        let full = unselected && whole;
        let full_sub = vec2<u32>(3u, 3u * u32(SUB_PX * SUB_PX));
        var sum = vec2<f32>(0.0);
        var selected = 0.0;
        for (var bit = 0u; bit < 16u; bit++) {
            var sub = full_sub;
            if !full { sub = eval_sel_subcell(base, vec2<i32>(i32(bit & 3u), i32(bit >> 2u)), unselected); }
            if sub.x == 0u { continue; }
            let offset = (vec2<f32>(f32(bit & 3u), f32(bit >> 2u)) - 1.5) * 0.25;
            let pos = cell_pos + offset;
            let contact = swept_shape(bslot, i, pos, bump, sweep, half_width, false, midpoint);
            let weight = f32(sub.y);
            sum += contact.xy * weight;
            selected += weight;
            let covered = contact.z * native_weight;
            pixels |= u32(round(covered * f32(sub.x))) << (2u * bit);
        }
        shape = mix(shape, sum / max(selected, 1.0), sample_weight);
    }
    return ContactPair(Contact(vec3<f32>(shape * tooth_mask, shape.x * tooth_coverage), pixels), (shape * rel_tooth_mask).y);
}

fn exchange_fraction(rate: f32, exposure: f32) -> f32 {
    let r = clamp(rate, 0.0, 1.0);
    if exposure <= 0.0 { return 0.0; }
    if exposure == 1.0 { return r; }
    if r < 1e-5 {
        let x = exposure * r;
        if x < 1e-4 { return x; }
        return 1.0 - exp(-x);
    }
    return 1.0 - pow(1.0 - r, exposure);
}

fn dab_water_exchange(bslot: u32, i: u32, cell_pos: vec2<f32>, p_cell: f32, blot: f32, w: f32, c_h: f32,
    sel_frac: f32, shape: vec2<f32>, profile: f32) -> f32 {
    if all(shape == vec2<f32>(0.0)) && w <= c_h { return 0.0; }
    let load = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6);
    let press = dab_at(i).geom.w;
    let full_sat = load * 2.0 * (0.45 + 0.55 * press);
    let delta = full_sat * (0.55 + 0.45 * profile) - w / c_h;
    let a_sel = shape.x * sel_frac;
    let exposure = dab_at(i).rate.w;
    var q = min(c_h * full_sat - w, 0.0) * exchange_fraction(dab_at(i).rate.z * a_sel * brush_records[bslot].phys.y, exposure);
    if delta > 0.0 {
        q = c_h * delta * exchange_fraction(dab_at(i).rate.z * shape.y * sel_frac, abs(dab_at(i).rate.x));
    }
    let film_h = max(w - c_h, 0.0);
    if full_sat < w / c_h {
        let sub_t = clamp((w / c_h - full_sat) / 0.5, 0.0, 1.0);
        q -= film_h * exchange_fraction(0.5 * a_sel * sub_t, exposure);
        if load * 2.0 < 1.0 && film_h > 0.0 {
            let bump = 0.15 * (p_cell - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
            let lin = clamp(1.0 - dab_distance(bslot, i, cell_pos, 2.1) + bump, 0.0, 1.0);
            let st = smoothstep(0.0, 1.0, lin);
            q -= film_h * exchange_fraction(clamp(st * sqrt(st) - shape.x, 0.0, 1.0) * sel_frac * sub_t, exposure);
        }
    }
    if dab_at(i).rate.x < 0.0 && q < 0.0 {
        q *= smoothstep(0.3, 0.7, press / max(dab_at(i).rate.y, 1e-6));
    }
    return max(q, -0.5 * w);
}

@compute @workgroup_size(8, 8)
fn dab_rel_max(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let bslot = dab_meta.x;
    let i = dab_meta.w;
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let lword = textureLoad(link, at, 0).x;
    let global = global_cell(index, local);
    let pos = vec2<f32>(global);
    if (lword & LINK_ADMITTED) == 0u || eval_sel_frac(global) <= 0.0 || !within_dab(i, pos, false) { return; }
    let bxy = (pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);
    let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
    let w_sim = textureLoad(state_in, at, 0).x;
    let midpoint = (dab_meta.z & MIDPOINT_FLAG) != 0u;
    let pair = dab_contact_pair(bslot, i, pos, lword, blot, w_sim, midpoint);
    textureStore(pops_out, at, vec4<f32>(pair.contact.shape, blot));
    if !midpoint { textureStore(words_out, at, vec4<u32>(pair.contact.pixels, 0u, 0u, 0u)); }
    let peak = bitcast<u32>(pair.rel_peak);
    if peak > atomicLoad(&rel_max_rw[i]) { atomicMax(&rel_max_rw[i], peak); }
}

@compute @workgroup_size(1)
fn dab_patch_rel_max() {
    let i = dab_meta.w;
    dabs_rw.words[7u * i + 5u].w = bitcast<f32>(atomicExchange(&rel_max_rw[i], 0u));
}

@compute @workgroup_size(8, 8)
fn dab_belly_demand(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let key = dispatched(group.z);
    let is_body = (key & 0x80000000u) != 0u;
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let bslot = dab_meta.x;
    let i = dab_meta.w;
    var req_w_out = 0.0;
    var req_w_in = 0.0;
    var req_alpha_q = 0.0;
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let global = global_cell(index, local);
    let lword = textureLoad(link, at, 0).x;
    if (lword & LINK_ADMITTED) != 0u {
        let sel_frac = eval_share(bslot, i, global);
        if sel_frac > 0.0 {
            let cell_pos = vec2<f32>(global);
            let suction = suction_enabled(bslot);
            if within_dab(i, cell_pos, suction) {
                let p_cell = height_of(lword);
                let c_h = capacity(p_cell);
                let w_sim = textureLoad(state_in, at, 0).x;
                let in_body = is_body && within_dab(i, cell_pos, false);
                if in_body || (w_sim > c_h && exchange_suction(bslot)) {
                    let wb = brush_records[bslot].open_wp.x;
                    var blot = 0.0;
                    var contact = vec2<f32>(0.0);
                    var profile = 0.0;
                    if in_body {
                        let cached = textureLoad(pops_in, at, 0);
                        contact = cached.xy;
                        blot = cached.w;
                        profile = clamp(contact.y / max(dab_at(i).chisel.w, 1e-9), 0.0, 1.0);
                    } else {
                        let bxy = (cell_pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);
                        blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
                    }
                    let q = dab_water_exchange(bslot, i, cell_pos, p_cell, blot, w_sim, c_h, sel_frac, contact, profile);
                    let q_out = max(q, 0.0);
                    let q_in = max(-q, 0.0);
                    let q_rich = q_out * (0.6 + 0.8 * profile);
                    req_w_out = q_out;
                    req_w_in = q_in;
                    if wb > 1e-9 && q_out > 0.0 {
                        let streak_f = eval_streak_f(bslot, i, cell_pos, w_sim, c_h, blot);
                        req_alpha_q = (q_rich * streak_f) / wb;
                    }
                }
            }
        }
    }
    wg_dp[lane] = vec3<f32>(req_w_out, req_w_in, req_alpha_q);
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let base = bslot * BRUSH_SUMS;
        add_brush_sum(base + 0u, wg_dp[0].x);
        add_brush_sum(base + 1u, wg_dp[0].y);
        add_brush_sum(base + 2u, wg_dp[0].z);
    }
}

fn source_allowance(available: vec3<f32>, demand: vec3<f32>) -> vec3<f32> {
    let divisor = select(vec3<f32>(1.0), demand, demand > vec3<f32>(0.0));
    return select(vec3<f32>(1.0), min(available, demand) / divisor, demand > available);
}

@compute @workgroup_size(4)
fn dab_belly_budget(@builtin(local_invocation_index) lane: u32) {
    let bslot = dab_meta.x;
    let base = bslot * BRUSH_SUMS;
    if lane < 3u {
        wg_dw[lane] = take_brush_sum(base + lane);
    }
    workgroupBarrier();
    if lane != 0u { return; }
    let tot_w_out = wg_dw[0];
    let tot_w_in = wg_dw[1];
    let tot_alpha_q = wg_dw[2];
    let wp = brush_records_rw[bslot].wp;
    let cap = max(brush_records_rw[bslot].tip_cap.w, 1e-6);
    let sb = max(brush_records_rw[bslot].stock.xyz, vec3<f32>(0.0));
    let owp = brush_records_rw[bslot].open_wp;
    let osb = brush_records_rw[bslot].open_stock.xyz;
    let wb = max(wp.x, 0.0);
    let s_w_out = select(1.0, min(1.0, wb / max(tot_w_out, 1e-30)), tot_w_out > wb);
    let admitted_out = tot_w_out * s_w_out;
    let room = max(1.05 * cap - wb + admitted_out, 0.0);
    let s_w_in = select(1.0, min(1.0, room / max(tot_w_in, 1e-30)), tot_w_in > room);
    let tot_alpha = tot_alpha_q * s_w_out;
    let stock = osb * source_allowance(sb, tot_alpha * osb);
    let pickup = owp.yzw * source_allowance(max(wp.yzw, vec3<f32>(0.0)), tot_alpha * owp.yzw);
    brush_records_rw[bslot].stock_budget = vec4<f32>(stock, 0.0);
    brush_records_rw[bslot].pickup_budget = vec4<f32>(pickup, 0.0);
    brush_records_rw[bslot].budget = vec4<f32>(s_w_out, s_w_in, 0.0, 0.0);
}

@compute @workgroup_size(8, 8)
fn inject(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let key = dispatched(group.z);
    let is_body = (key & 0x80000000u) != 0u;
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let bslot = dab_meta.x;
    let i = dab_meta.w;

    var flags_bits = 0u;
    wg_b0[lane] = vec4<f32>(0.0);
    var dry_cov = 0.0;
    var pixels = 0u;
    wg_dw[lane] = 0.0;
    wg_dp[lane] = vec3<f32>(0.0);
    wg_dpt[lane] = vec3<f32>(0.0, 1.0, 0.0);

    let at0 = padded(index) + local;
    let lword = textureLoad(link, at0, 0).x;
    if (lword & LINK_ADMITTED) != 0u {
        let global = global_cell(index, local);
        let sel_frac = eval_share(bslot, i, global);
        if sel_frac > 0.0 {
            let cell_pos = vec2<f32>(global);
            let suction = suction_enabled(bslot);
            if within_dab(i, cell_pos, suction) {
                flags_bits |= 4u;
                let p_cell = height_of(lword);
                let st_init = textureLoad(state_in, at0, 0);
                wg_b0[lane] = st_init;
                let w_sim = st_init.x;
                let wb = brush_records[bslot].open_wp.x;
                let c_h = capacity(p_cell);
                let in_body = is_body && within_dab(i, cell_pos, false);
                let need_exchange = in_body || (w_sim > c_h && exchange_suction(bslot));
                var blot = 0.0;
                var contact = vec3<f32>(0.0);
                var sample_pixels = 0u;
                if in_body {
                    let cached = textureLoad(pops_in, at0, 0);
                    contact = cached.xyz;
                    blot = cached.w;
                    if (dab_meta.z & MIDPOINT_FLAG) == 0u { sample_pixels = textureLoad(words_in, at0, 0).x; }
                } else if need_exchange {
                    let bxy = (cell_pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);
                    blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
                }
                let profile = clamp(contact.y / max(dab_at(i).chisel.w, 1e-9), 0.0, 1.0);
                var q = 0.0;
                if need_exchange {
                    q = dab_water_exchange(bslot, i, cell_pos, p_cell, blot, w_sim, c_h, sel_frac, contact.xy, profile);
                }
                let q_out = max(q, 0.0);
                let q_in = max(-q, 0.0);
                let a_sel = contact.x * sel_frac;
                let tooth = contact.z;
                let q_rich = q_out * (0.6 + 0.8 * profile);
                var streak_f = 1.0;
                if q != 0.0 { streak_f = eval_streak_f(bslot, i, cell_pos, w_sim, c_h, blot); }

                let bgt = brush_records[bslot].budget;
                let st_cur = wg_b0[lane];
                let w_cur = st_cur.x;
                let q_out_app = bgt.x * q_out;
                let q_in_app = min(bgt.y * q_in, 0.5 * w_cur);
                let film_cur = max(w_cur - c_h, 0.0);
                let q_film_app = min(q_in_app, film_cur);
                let frac_app = min((q_film_app + 0.4 * (q_in_app - q_film_app)) / max(w_cur, 1e-9), 0.95);
                wg_dpt[lane].y *= (1.0 - min(0.35 * q_in_app / max(w_cur, 1e-9), 0.95));
                if q_out_app > 0.0 { pixels = raise_word(pixels, sample_pixels); }
                if q_out_app > 1e-6 && tooth > dry_cov {
                    dry_cov = tooth;
                }
                wg_dw[lane] = max(wg_dw[lane], a_sel);
                if a_sel > 0.01 || q_out_app > 1e-6 || dry_cov > 1e-4 {
                    flags_bits |= 1u;
                }
                let w1 = max(w_cur + q_out_app - q_in_app, 0.0);
                wg_dpt[lane].z = max(wg_dpt[lane].z, w1);

                let from_s = st_cur.yzw * min(frac_app * streak_f, 0.95);
                let alpha_app = select(0.0, (bgt.x * q_rich * streak_f) / max(wb, 1e-9), wb > 1e-9);
                let pb_eff = brush_records[bslot].stock_budget.xyz * dab_at(i).abs_col.xyz + brush_records[bslot].pickup_budget.xyz;
                wg_b0[lane] = vec4<f32>(w1, max(st_cur.yzw - from_s + alpha_app * pb_eff, vec3<f32>(0.0)));
                wg_dp[lane] += from_s;
                wg_dpt[lane].x += alpha_app;
            }
        }
    }

    let at = padded(index) + local;
    var dw_acc = 0.0;
    if (flags_bits & 4u) != 0u {
        var st_out = wg_b0[lane];
        let st0_w = textureLoad(state_in, at, 0).x;
        dw_acc = st0_w - st_out.x;
        let dp0 = textureLoad(dep_in, at, 0);
        let p_c = height_of(textureLoad(link, at, 0).x);
        let c_out = capacity(p_c);
        let ext_w = max(dp0.w, min(wg_dpt[lane].z / c_out, 2.0));
        var dep_out_xyz = dp0.xyz * wg_dpt[lane].y;
        wg_dp[lane] = (wg_dp[lane] + (dp0.xyz - dep_out_xyz)) - wg_dpt[lane].x * brush_records[bslot].pickup_budget.xyz;
        if any(dep_out_xyz > vec3<f32>(0.0)) {
            let load1 = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6);
            let relift = contact_exchange_fraction(st_out.x, c_out, load1, wg_dw[lane], 2.0, dab_at(i).rate.w);
            let re = dep_out_xyz * relift;
            dep_out_xyz -= re;
            st_out = vec4<f32>(st_out.x, st_out.yzw + re);
            wg_b0[lane] = st_out;
        }
        let dep_out_v = vec4<f32>(dep_out_xyz, ext_w);
        let old_hold = textureLoad(hold_in, at, 0).x;
        let old_contact = textureLoad(dry_cov_in, at, 0).xy;
        let old_dry = bitcast<f32>(old_contact.x);
        pixels = raise_word(old_contact.y, pixels);
        let coverage_changed = dry_cov > old_dry || pixels != old_contact.y;
        let dry_bits = bitcast<u32>(max(old_dry, dry_cov)) | select(0u, 0x80000000u, coverage_changed);
        let hold_bits = bitcast<u32>(max(old_hold, wg_dw[lane])) | ((flags_bits & 1u) << 31u);
        textureStore(state_out, at, st_out);
        textureStore(dep_out, at, dep_out_v);
        textureStore(flux_b_out, at, vec4<u32>(hold_bits, dry_bits, pixels, bitcast<u32>(st0_w)));
    } else {
        textureStore(flux_b_out, at, vec4<u32>(0u, 0u, 0u, bitcast<u32>(-1.0)));
    }

    wg_dw[lane] = dw_acc;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dw[lane] += wg_dw[lane + stride];
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane].x += wg_dpt[lane + stride].x;
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let base = bslot * BRUSH_SUMS;
        add_brush_sum(base + 0u, wg_dw[0]);
        add_brush_sum(base + 1u, wg_dp[0].x);
        add_brush_sum(base + 2u, wg_dp[0].y);
        add_brush_sum(base + 3u, wg_dp[0].z);
        let ds = -wg_dpt[0].x * brush_records[bslot].stock_budget.xyz;
        add_brush_sum(base + 4u, ds.x);
        add_brush_sum(base + 5u, ds.y);
        add_brush_sum(base + 6u, ds.z);
    }
    if is_body {
        demand_tip(index, local, lane, wg_b0[lane]);
    }
}

fn contact_exchange_fraction(w: f32, cap: f32, load: f32, footprint: f32, rate: f32, exposure: f32) -> f32 {
    if w <= 1e-6 || footprint <= 0.0 { return 0.0; }
    let film = max(w - cap, 0.0);
    let depth = film + 0.12 * min(load / 0.7, 1.0) * min(w, cap);
    let gate = 0.25 + 0.75 * clamp(film / 0.3, 0.0, 1.0);
    return exchange_fraction(rate * footprint * min(depth, 0.6) * gate / w, exposure);
}

fn tip_exchange_fraction(index: u32, local: vec2<i32>, w: f32) -> f32 {
    if w <= 1e-6 { return 0.0; }
    let bslot = dab_meta.x;
    let i = dab_meta.w;
    let global = global_cell(index, local);
    let pos = vec2<f32>(global);
    let lword = textureLoad(link, padded(index) + local, 0).x;
    if (lword & LINK_ADMITTED) == 0u || !within_dab(i, pos, false) { return 0.0; }
    let paper = height_of(lword);
    let cap = capacity(paper);
    let load = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6);
    let d = dab_at(i);
    let footprint = swept_shape(bslot, i, pos, 0.15 * (paper - 0.5),
        vec2<f32>(d.motion.w, d.abs_col.w), d.geom.x, true, false).x * eval_share(bslot, i, global);
    return contact_exchange_fraction(w, cap, load, footprint, 0.3, d.rate.w);
}

struct TipExchange {
    fresh: vec3<f32>,
    picked: vec3<f32>,
    uptake: vec3<f32>,
}

fn tip_exchange(index: u32, local: vec2<i32>, st: vec4<f32>) -> TipExchange {
    let h = tip_exchange_fraction(index, local, st.x);
    let slot = dab_meta.x;
    let radius = brush_records[slot].phys.x;
    let volume = max(3.0 * radius * radius, 1e-6);
    let fresh = brush_records[slot].tip_stock.xyz;
    let picked = brush_records[slot].tip_cap.xyz;
    let absorbance = dab_at(dab_meta.w).abs_col.xyz;
    let pigment = fresh * absorbance + picked;
    let flux = max(h * ((pigment / volume) * st.x - st.yzw), -0.5 * st.yzw);
    let fraction = max(flux, vec3<f32>(0.0)) / select(vec3<f32>(1.0), pigment, pigment > vec3<f32>(0.0));
    return TipExchange(select(vec3<f32>(0.0), fraction * fresh, absorbance > vec3<f32>(0.0)),
        fraction * picked, max(-flux, vec3<f32>(0.0)));
}

fn demand_tip(index: u32, local: vec2<i32>, lane: u32, st: vec4<f32>) {
    let exchange = tip_exchange(index, local, st);
    wg_dp[lane] = exchange.fresh;
    wg_dpt[lane] = exchange.picked;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane] += wg_dpt[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let base = dab_meta.x * BRUSH_SUMS;
        add_brush_sum(base + 7u, wg_dp[0].x);
        add_brush_sum(base + 8u, wg_dp[0].y);
        add_brush_sum(base + 9u, wg_dp[0].z);
        add_brush_sum(base + 10u, wg_dpt[0].x);
        add_brush_sum(base + 11u, wg_dpt[0].y);
        add_brush_sum(base + 12u, wg_dpt[0].z);
    }
}

@compute @workgroup_size(8)
fn dab_tip_budget(@builtin(local_invocation_index) lane: u32) {
    let bslot = dab_meta.x;
    let base = bslot * BRUSH_SUMS;
    if lane < 6u {
        wg_dw[lane] = take_brush_sum(base + 7u + lane);
    }
    workgroupBarrier();
    if lane != 0u { return; }
    let tot_ts = vec3<f32>(wg_dw[0], wg_dw[1], wg_dw[2]);
    let tot_ptp = vec3<f32>(wg_dw[3], wg_dw[4], wg_dw[5]);
    let ts = max(brush_records_rw[bslot].tip_stock.xyz, vec3<f32>(0.0));
    let ptp = max(brush_records_rw[bslot].tip_cap.xyz, vec3<f32>(0.0));
    brush_records_rw[bslot].stock_budget = vec4<f32>(source_allowance(ts, tot_ts), 0.0);
    brush_records_rw[bslot].pickup_budget = vec4<f32>(source_allowance(ptp, tot_ptp), 0.0);
}

@compute @workgroup_size(8, 8)
fn dab_tip(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let key = dispatched(group.z);
    let is_body = (key & 0x80000000u) != 0u;
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let bslot = dab_meta.x;
    var stock_out = vec3<f32>(0.0);
    var pickup_delta = vec3<f32>(0.0);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    if bitcast<f32>(textureLoad(flux_b_in, at, 0).w) >= 0.0 {
        let st0 = textureLoad(state_in, at, 0);
        var out_v = st0;
        if is_body {
            let exchange = tip_exchange(index, local, st0);
            stock_out = exchange.fresh * brush_records[bslot].stock_budget.xyz;
            let pickup_out = exchange.picked * brush_records[bslot].pickup_budget.xyz;
            pickup_delta = exchange.uptake - pickup_out;
            let pigment = (st0.yzw - exchange.uptake) + stock_out * dab_at(dab_meta.w).abs_col.xyz + pickup_out;
            out_v = vec4<f32>(st0.x, pigment);
        }
        let dp = textureLoad(dep_in, at, 0);
        let pops = textureLoad(pops_in, at, 0);
        let word = textureLoad(words_in, at, 0);
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(state_out, dst, out_v);
            textureStore(dep_out, dst, dp);
            textureStore(pops_out, dst, pops);
            textureStore(words_out, dst, word);
        }
    }
    if is_body {
        wg_dp[lane] = -stock_out;
        wg_dpt[lane] = pickup_delta;
        workgroupBarrier();
        for (var stride = 32u; stride > 0u; stride >>= 1u) {
            if lane < stride {
                wg_dp[lane] += wg_dp[lane + stride];
                wg_dpt[lane] += wg_dpt[lane + stride];
            }
            workgroupBarrier();
        }
        if lane == 0u {
            let base = bslot * BRUSH_SUMS;
            add_brush_sum(base + 7u, wg_dp[0].x);
            add_brush_sum(base + 8u, wg_dp[0].y);
            add_brush_sum(base + 9u, wg_dp[0].z);
            add_brush_sum(base + 10u, wg_dpt[0].x);
            add_brush_sum(base + 11u, wg_dpt[0].y);
            add_brush_sum(base + 12u, wg_dpt[0].z);
        }
    }
}

@compute @workgroup_size(8, 8)
fn dab_sync(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    if lane == 0u {
        atomicStore(&wg_state, 0u);
        atomicStore(&wg_topo, 0u);
    }
    workgroupBarrier();
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let fb = textureLoad(flux_b_in, at, 0);
    let first_w = bitcast<f32>(fb.w);
    if first_w >= 0.0 {
        let st = textureLoad(state_in, at, 0);
        let dp = textureLoad(dep_in, at, 0);
        let dp0 = textureLoad(dep_spare_in, at, 0);
        let old_word = textureLoad(words_in, at, 0).x;
        let word = select(old_word, raise_word(old_word, eval_sel_mask(global_cell(index, local))), (fb.x >> 31u) != 0u);
        let hold_v = bitcast<f32>(fb.x & 0x7fffffffu);
        let dry_changed = (fb.y >> 31u) != 0u;
        let kept = first_w >= MOBILE && st.x >= MOBILE;
        let old_pops = textureLoad(pops_in, at, 0);
        let scaled = select(vec4<f32>(st.x / (6.0 * SCALE * SCALE)), old_pops * (st.x / max(first_w, MOBILE)), kept);
        var pops = select(vec4<f32>(0.0), scaled, st.x >= MOBILE);
        let psum = sum4(pops);
        if psum > st.x { pops *= (st.x / psum) * 0.9999999; }
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(dry_cov_out, dst, vec4<u32>(fb.y & 0x7fffffffu, fb.z, 0u, 0u));
            textureStore(hold_out, dst, vec4<f32>(hold_v, 0.0, 0.0, 0.0));
        }
        textureStore(pops_out, at, pops);
        textureStore(words_out, at, vec4<u32>(word, 0u, 0u, 0u));
        let cap = capacity(height_of(textureLoad(link, at, 0).x));
        let cov0 = clamp(1.4 * max(dp0.w, min(first_w / cap, 2.0)), 0.0, 1.0);
        let cov1 = clamp(1.4 * max(dp.w, min(st.x / cap, 2.0)), 0.0, 1.0);
        let water_bits = select(0u, 1u << 16u, st.x > cap)
            | select(0u, 1u << 17u, bitcast<u32>(st.x) != 0u || any(bitcast<vec4<u32>>(pops) != vec4<u32>(0u)));
        let st_bits = select(0u, 1u | (border_flags(local) << 8u), cov1 != cov0 || dry_changed) | water_bits;
        if st_bits != 0u {
            atomicOr(&wg_state, st_bits);
        }
        let topo_chg = (word != old_word) || ((first_w > WET) != (st.x > WET));
        let dry_wake = DRY_WATER | select(0u, rim_wet_flags(local) << DRY_RIM_SHIFT, st.x > WET);
        atomicOr(&wg_topo, select(0u, 1u | (rim_border_flags(local) << 8u), topo_chg) | (dry_wake << 16u));
    }
    workgroupBarrier();
    if lane == 0u {
        let stride = flag_stride_rw();
        let st_f = atomicLoad(&wg_state);
        if (st_f & 1u) != 0u { mark_flag_plane(0u, index, (st_f >> 8u) & 255u); }
        let blk = (block.y << 3u) | block.x;
        let word = blk >> 5u;
        let bit = 1u << (blk & 31u);
        if (st_f & (1u << 16u)) != 0u { atomicOr(&tile_flags[(4u + word) * stride + index], bit); }
        if (st_f & (1u << 17u)) != 0u { atomicOr(&tile_flags[(6u + word) * stride + index], bit); }
        let td = atomicLoad(&wg_topo);
        if (td & 1u) != 0u { mark_flag_plane(stride, index, (td >> 8u) & 255u); }
        let dw = td >> 16u;
        if dw != 0u {
            let dry_base = (2u + step_parity.x) * stride;
            atomicOr(&tile_flags[dry_base + index], dw);
        }
    }
}

@compute @workgroup_size(16)
fn dab_commit_brush(@builtin(local_invocation_index) lane: u32) {
    let s = dab_meta.x;
    let base = s * BRUSH_SUMS;
    if lane < 13u {
        wg_dw[lane] = take_brush_sum(base + lane);
    }
    workgroupBarrier();
    if lane != 0u { return; }
    let dw = wg_dw[0];
    let d_pb_pick = vec3<f32>(wg_dw[1], wg_dw[2], wg_dw[3]);
    let d_stock = vec3<f32>(wg_dw[4], wg_dw[5], wg_dw[6]);
    let d_tip_stock = vec3<f32>(wg_dw[7], wg_dw[8], wg_dw[9]);
    let d_pt_pick = vec3<f32>(wg_dw[10], wg_dw[11], wg_dw[12]);
    let wp0 = brush_records_rw[s].wp;
    let tc0 = brush_records_rw[s].tip_cap;
    let cap = max(tc0.w, 1e-6);
    let water = wp0.x + dw;
    let wb_next = clamp(water, 0.0, 1.05 * cap);
    let kept = select(1.0, wb_next / max(water, 1e-30), water > wb_next);
    let pb_next = kept * max(wp0.yzw + d_pb_pick, vec3<f32>(0.0));
    let stock_next = kept * max(brush_records_rw[s].stock.xyz + d_stock, vec3<f32>(0.0));
    let ts_next = max(brush_records_rw[s].tip_stock.xyz + d_tip_stock, vec3<f32>(0.0));
    let pt_next = max(tc0.xyz + d_pt_pick, vec3<f32>(0.0));
    brush_records_rw[s].wp = vec4<f32>(wb_next, pb_next);
    brush_records_rw[s].tip_cap = vec4<f32>(pt_next, tc0.w);
    brush_records_rw[s].stock = vec4<f32>(stock_next, 0.0);
    brush_records_rw[s].tip_stock = vec4<f32>(ts_next, 0.0);
    brush_records_rw[s].budget = vec4<f32>(1.0, 1.0, 1.0, 0.0);
}

@compute @workgroup_size(1)
fn settle_brush() {
    let mask = dab_meta.x;
    for (var s = 0u; s < BRUSH_SLOTS; s += 1u) {
        if ((mask >> s) & 1u) == 0u { continue; }
        let wp0 = brush_records_rw[s].wp;
        let tc0 = brush_records_rw[s].tip_cap;
        let cap = max(tc0.w, 1e-6);
        let r_b = brush_records_rw[s].phys.x;
        let wb_next = wp0.x;
        let pb_mid = wp0.yzw;
        let stock_mid = brush_records_rw[s].stock.xyz;
        let ts_mid = brush_records_rw[s].tip_stock.xyz;
        let pt_mid = tc0.xyz;
        let vt = 3.0 * r_b * r_b;
        let thirst = clamp((1.05 - wb_next / cap) / 0.5, 0.2, 2.0);
        let total_water = wb_next + vt;
        let tip_share = vt / total_water;
        let belly_share = wb_next / total_water;
        let rate = select(0.0, min(1.0, 0.1 * thirst / max(belly_share, 1e-30)), dab_meta.y == 0u);
        let feed_s = rate * (tip_share * stock_mid - belly_share * ts_mid);
        let feed_p = rate * (tip_share * pb_mid - belly_share * pt_mid);
        let wp_fin = vec4<f32>(wb_next, max(pb_mid - feed_p, vec3<f32>(0.0)));
        let pt_fin = max(pt_mid + feed_p, vec3<f32>(0.0));
        let sb_fin = vec4<f32>(max(stock_mid - feed_s, vec3<f32>(0.0)), 0.0);
        let ts_fin = vec4<f32>(max(ts_mid + feed_s, vec3<f32>(0.0)), 0.0);
        brush_records_rw[s].wp = wp_fin;
        brush_records_rw[s].tip_cap = vec4<f32>(pt_fin, tc0.w);
        brush_records_rw[s].stock = sb_fin;
        brush_records_rw[s].tip_stock = ts_fin;
        brush_records_rw[s].budget = vec4<f32>(1.0, 1.0, 1.0, 0.0);
        brush_records_rw[s].open_wp = wp_fin;
        brush_records_rw[s].open_stock = sb_fin;
    }
}

fn ridge_flux(index: u32, local: vec2<i32>, dir: vec2<i32>, me: vec4<f32>, magnitude: f32, normal: f32, paper: f32, other_paper: u32) -> vec4<f32> {
    let nb_cell = source(index, local + dir);
    if !nb_cell.inside || (nb_cell.slot != index && dab_tile(nb_cell.slot) == 0u) { return vec4<f32>(0.0); }
    let other = padded(index) + local + dir;
    let nb = textureLoad(state_in, other, 0);
    if nb.x <= WET { return vec4<f32>(0.0); }
    let neighbour_bits = textureLoad(act_r32_in, origin(nb_cell.slot) + nb_cell.local, 0).x;
    let valid = select(within_dab(dab_meta.w, vec2<f32>(global_cell(nb_cell.slot, nb_cell.local)), false), true, nb_cell.slot == index);
    let nb_has_ridge = (displacement_group(nb_cell.slot, nb_cell.local) & 2u) != 0u;
    let neighbour_mag = bitcast<f32>(select(0u, neighbour_bits, valid & nb_has_ridge));
    let limit = bitcast<f32>(dab_meta.y);
    let q = clamp(0.5 * (magnitude * normal + neighbour_mag * normal), -limit, limit);
    let donor = select(nb, me, q > 0.0);
    let cap = select(capacity(height_of(other_paper)), paper, q > 0.0);
    let free_film = max(donor.x - cap, 0.0);
    return (q * (free_film / donor.x)) * donor;
}

@compute @workgroup_size(8, 8)
fn dab_ridge(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    if !has_ridge_face(index, local) { textureStore(flux_b_out, at, vec4<u32>(bitcast<u32>(-1.0))); return; }
    let me = textureLoad(state_in, at, 0);
    if me.x <= WET { textureStore(flux_b_out, at, vec4<u32>(bitcast<u32>(-1.0))); return; }
    let raw_mag = textureLoad(act_r32_in, origin(index) + local, 0).x;
    let magnitude = bitcast<f32>(select(0u, raw_mag, (displacement_group(index, local) & 2u) != 0u));
    let axis = dab_at(dab_meta.w).dir.zw;
    let normal = vec2<f32>(-axis.y, axis.x);
    let lxy = textureLoad(link, at, 0).xy;
    let cap = capacity(height_of(lxy.x));
    let open = lxy.x >> LINK_OPEN_SHIFT;
    var net = vec4<f32>(0.0);
    if (open & 1u) != 0u { net += ridge_flux(index, local, vec2<i32>(1, 0), me, magnitude, normal.x, cap, lxy.y); }
    if (open & 2u) != 0u { net += ridge_flux(index, local, vec2<i32>(0, 1), me, magnitude, normal.y, cap, lxy.y >> 8u); }
    if (open & 4u) != 0u { net += ridge_flux(index, local, vec2<i32>(-1, 0), me, magnitude, -normal.x, cap, lxy.y >> 16u); }
    if (open & 8u) != 0u { net += ridge_flux(index, local, vec2<i32>(0, -1), me, magnitude, -normal.y, cap, lxy.y >> 24u); }
    if all(net == vec4<f32>(0.0)) { textureStore(flux_b_out, at, vec4<u32>(bitcast<u32>(-1.0))); return; }
    let st = me - net;
    let prior = textureLoad(dep_in, at, 0);
    let dp = vec4<f32>(prior.xyz, max(prior.w, min(st.x / cap, 2.0)));
    let pops = normalize_pops(st.x, textureLoad(pops_in, at, 0) * (st.x / me.x));
    if min(1.4 * max(prior.w, me.x / cap), 1.0) != min(1.4 * dp.w, 1.0) {
        mark_flag_plane(0u, index, border_flags(local));
    }
    let stride = flag_stride_rw();
    let blk = (block.y << 3u) | block.x;
    let bword = blk >> 5u;
    let bbit = 1u << (blk & 31u);
    if st.x > cap && (atomicLoad(&tile_flags[(4u + bword) * stride + index]) & bbit) == 0u {
        atomicOr(&tile_flags[(4u + bword) * stride + index], bbit);
    }
    if (bitcast<u32>(st.x) != 0u || any(bitcast<vec4<u32>>(pops) != vec4<u32>(0u)))
        && (atomicLoad(&tile_flags[(6u + bword) * stride + index]) & bbit) == 0u {
        atomicOr(&tile_flags[(6u + bword) * stride + index], bbit);
    }
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(st));
    textureStore(pops_out, at, pops);
    textureStore(dep_out, at, dp);
}

fn publish_contact_cell(index: u32, local: vec2<i32>) {
    let at = padded(index) + local;
    let state = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    if state.x < 0.0 { return; }
    let pops = textureLoad(pops_in, at, 0);
    let deposit = textureLoad(dep_in, at, 0);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) {
            let dst = copy_at(index, local, edges, copy);
            textureStore(state_out, dst, state);
            textureStore(pops_out, dst, pops);
            textureStore(dep_out, dst, deposit);
        }
    }
}

@compute @workgroup_size(8, 8)
fn publish_contact(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    publish_contact_cell(dispatched(group.z), vec2<i32>(id.xy));
}

@compute @workgroup_size(8, 8)
fn publish_ridge(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    publish_contact_cell(index, vec2<i32>(block * 8u + id.xy));
}

fn shear_clamp_d(d: vec2<f32>) -> vec2<f32> {
    let lim = 16.0 / SCALE;
    let m = length(d);
    return select(d, d * (lim / m), m > lim);
}

fn shear_face_open(index: u32, loc: vec2<i32>, dir: u32) -> bool {
    let c = source(index, loc);
    if !c.inside { return false; }
    return ((textureLoad(link, padded(c.slot) + c.local, 0).x >> (LINK_OPEN_SHIFT + dir)) & 1u) != 0u;
}

struct ShearHit { pos: vec2<f32>, anchor: vec2<i32> }

fn shear_clamp_in_cell(p: vec2<f32>, cell: vec2<i32>) -> vec2<f32> {
    return clamp(p, vec2<f32>(cell) - vec2<f32>(0.499), vec2<f32>(cell) + vec2<f32>(0.499));
}

fn shear_ray_trace(index: u32, start_local: vec2<i32>, goal_local: vec2<f32>) -> ShearHit {
    let tile_g = slots[index].tile * SLOT;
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
        if t_min > 1.0 {
            return ShearHit(shear_clamp_in_cell(dst, cur), cur);
        }
        if step_x != 0 && step_y != 0 && abs(t_x - t_y) <= 1e-6 {
            let path_xy = shear_face_open(index, cur, dir_x) && shear_face_open(index, cur + vec2<i32>(step_x, 0), dir_y);
            let path_yx = shear_face_open(index, cur, dir_y) && shear_face_open(index, cur + vec2<i32>(0, step_y), dir_x);
            if path_xy || path_yx {
                cur += vec2<i32>(step_x, step_y);
                t_x += inv_x;
                t_y += inv_y;
            } else {
                return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_min, 0.0), cur), cur);
            }
        } else if t_x < t_y {
            if shear_face_open(index, cur, dir_x) {
                cur.x += step_x;
                t_x += inv_x;
            } else {
                return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_x, 0.0), cur), cur);
            }
        } else {
            if shear_face_open(index, cur, dir_y) {
                cur.y += step_y;
                t_y += inv_y;
            } else {
                return ShearHit(shear_clamp_in_cell(start_pos + delta * max(t_y, 0.0), cur), cur);
            }
        }
    }
    return ShearHit(shear_clamp_in_cell(dst, cur), cur);
}

fn shear_quad_mask(index: u32, i0: vec2<i32>, i1: vec2<i32>, anchor: vec2<i32>) -> u32 {
    let g00 = i0;
    let g10 = vec2<i32>(i1.x, i0.y);
    let g01 = vec2<i32>(i0.x, i1.y);
    let g11 = i1;
    var mask = 0u;
    if all(g00 == anchor) { mask |= 1u; }
    if all(g10 == anchor) { mask |= 2u; }
    if all(g01 == anchor) { mask |= 4u; }
    if all(g11 == anchor) { mask |= 8u; }
    let e_top = i0.x != i1.x && shear_face_open(index, g00, 0u);
    let e_bot = i0.x != i1.x && shear_face_open(index, g01, 0u);
    let e_lft = i0.y != i1.y && shear_face_open(index, g00, 1u);
    let e_rgt = i0.y != i1.y && shear_face_open(index, g10, 1u);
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

fn shear_mobile_fraction(water: f32, word: u32, brush_sat: f32) -> f32 {
    let cap = capacity(height_of(word));
    let free = max(water - cap, 0.0) / max(water, 1e-6);
    let pickup = smoothstep(0.0, 0.5, water / cap - brush_sat);
    return mix(free, 1.0, pickup);
}

struct ShearSample { colour: vec3<f32>, lo: vec3<f32>, hi: vec3<f32> }

fn shear_sample(index: u32, hit: ShearHit, anchor: vec3<f32>, field: texture_2d<f32>, original: bool, brush_sat: f32) -> ShearSample {
    let tile_g = slots[index].tile * SLOT;
    let last = max(doc_cells() - vec2<i32>(1), vec2<i32>(0)) - tile_g;
    let i0 = min(vec2<i32>(floor(hit.pos)), last);
    let i1 = min(i0 + vec2<i32>(1), last);
    let f = clamp(hit.pos - vec2<f32>(i0), vec2<f32>(0.0), vec2<f32>(1.0));
    let mask = shear_quad_mask(index, i0, i1, hit.anchor);
    var mass = vec3<f32>(0.0);
    var volume = 0.0;
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var corner = 0u; corner < 4u; corner++) {
        if (mask & (1u << corner)) == 0u { continue; }
        let upper = vec2<bool>((corner & 1u) != 0u, (corner & 2u) != 0u);
        let cell = source(index, select(i0, i1, upper));
        if !cell.inside { continue; }
        let at = padded(cell.slot) + cell.local;
        let word = textureLoad(link, at, 0).x;
        if (word & LINK_ADMITTED) == 0u { continue; }
        var sample = textureLoad(field, at, 0);
        let stationary = !original && (displacement_group(cell.slot, cell.local) & 1u) == 0u;
        if stationary { sample = textureLoad(state_in, at, 0); }
        var water = sample.x;
        var colour = sample.yzw;
        if original || stationary {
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

@compute @workgroup_size(8, 8)
fn shear_fwd(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let orig = textureLoad(state_in, at, 0);
    let drag = bitcast<vec4<f32>>(textureLoad(flux_a_in, at, 0));
    let d = shear_clamp_d(drag.zw);
    let word = textureLoad(link, at, 0).x;
    let fraction = shear_mobile_fraction(orig.x, word, drag.x);
    var s_fwd = orig.yzw / max(orig.x, 1e-6);
    if length(d) > 0.02 && (word & LINK_ADMITTED) != 0u {
        let hit = shear_ray_trace(index, local, vec2<f32>(local) - d);
        s_fwd = shear_sample(index, hit, s_fwd, state_in, true, drag.x).colour;
    }
    let out_v = vec4<f32>(orig.x * fraction, s_fwd);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
    }
}

@compute @workgroup_size(8, 8)
fn shear_mc(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let drag = bitcast<vec4<f32>>(textureLoad(flux_a_in, at, 0));
    let d = shear_clamp_d(drag.zw);
    if length(d) <= 0.02 || (textureLoad(link, at, 0).x & LINK_ADMITTED) == 0u {
        textureStore(flux_b_out, at, bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0)));
        return;
    }
    let forward = textureLoad(pops_in, at, 0);
    let st = textureLoad(state_in, at, 0);
    let orig = st.yzw / max(st.x, 1e-6);
    let rev_hit = shear_ray_trace(index, local, vec2<f32>(local) + d);
    let rev = shear_sample(index, rev_hit, forward.yzw, pops_in, false, drag.x).colour;
    let fwd_hit = shear_ray_trace(index, local, vec2<f32>(local) - d);
    let bounds = shear_sample(index, fwd_hit, orig, state_in, true, drag.x);
    let concentration = clamp(forward.yzw + 0.5 * (orig - rev), bounds.lo, bounds.hi);
    let fraction = forward.x / max(st.x, 1e-6);
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(vec4<f32>(fraction, forward.x * concentration)));
}

@compute @workgroup_size(64)
fn shear_sum_tiles(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(gid.z);
    if !tile_has_shear(index) {
        if lane == 0u {
            let out_idx = (dab_meta.x + gid.z) * 2u;
            shear_sums_rw[out_idx] = vec4<f32>(0.0);
            shear_sums_rw[out_idx + 1u] = vec4<f32>(0.0);
        }
        return;
    }
    let base = padded(index);
    let step = SLOT / 8;
    let bx = i32(lane & 7u) * step;
    let by = i32(lane >> 3u) * step;
    var sb = vec3<f32>(0.0);
    var sa = vec3<f32>(0.0);
    let rows = select(0, step, (displacement_group(index, vec2<i32>(bx, by)) & 1u) != 0u);
    for (var dy = 0; dy < rows; dy += 1) {
        for (var dx = 0; dx < step; dx += 1) {
            let at = base + vec2<i32>(bx + dx, by + dy);
            let mc = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
            if mc.x >= 0.0 {
                let original = textureLoad(state_in, at, 0);
                textureStore(state_out, at, original);
                sb += original.yzw * mc.x;
                sa += max(mc.yzw, vec3<f32>(0.0));
            }
        }
    }
    wg_dp[lane] = sb;
    wg_dpt[lane] = sa;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane] += wg_dpt[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let out_idx = (dab_meta.x + gid.z) * 2u;
        shear_sums_rw[out_idx] = vec4<f32>(wg_dp[0], 0.0);
        shear_sums_rw[out_idx + 1u] = vec4<f32>(wg_dpt[0], 0.0);
    }
}

@compute @workgroup_size(64)
fn shear_scales(@builtin(local_invocation_index) lane: u32) {
    let count = dab_meta.y;
    var sb = vec3<f32>(0.0);
    var sa = vec3<f32>(0.0);
    for (var i = lane; i < count; i += 64u) {
        sb += shear_sums_rw[i * 2u].xyz;
        sa += shear_sums_rw[i * 2u + 1u].xyz;
    }
    wg_dp[lane] = sb;
    wg_dpt[lane] = sa;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane] += wg_dpt[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let b = wg_dp[0];
        let a = wg_dpt[0];
        let scale = clamp(b / max(a, vec3<f32>(1e-30)), vec3<f32>(0.9), vec3<f32>(1.1));
        let surviving = select(vec3<f32>(-1.0), scale, a > vec3<f32>(1e-12));
        let limited = (b < 0.9 * a) | (b > 1.1 * a);
        let weight = abs(b / scale - b) / max(abs(a - b), vec3<f32>(1e-30));
        shear_sums_rw[1] = vec4<f32>(0.0, select(vec3<f32>(1.0), clamp(weight, vec3<f32>(0.0), vec3<f32>(1.0)), limited));
        shear_sums_rw[0] = vec4<f32>(1.0, select(vec3<f32>(0.0), surviving, b > vec3<f32>(0.0)));
    }
}

@compute @workgroup_size(8, 8)
fn shear_apply(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let key = dispatched(group.z);
    let index = (key >> 6u) & 0x01ffffffu;
    let block = vec2<u32>(key & 7u, (key >> 3u) & 7u);
    let local = vec2<i32>(block * 8u + id.xy);
    let at = padded(index) + local;
    let mc = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    if mc.x < 0.0 { return; }
    let orig = textureLoad(state_in, at, 0);
    let sc = shear_sums_ro[0].yzw;
    let mobile = orig.yzw * max(mc.x, 0.0);
    let moved = mix(mobile, mc.yzw, shear_sums_ro[1].yzw);
    let scaled = select(max(moved * sc, vec3<f32>(0.0)), mobile, sc < vec3<f32>(0.0));
    let s_out = (orig.yzw - mobile) + scaled;
    let out_v = vec4<f32>(orig.x, s_out);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
    }
}

var<workgroup> wg_b0: array<vec4<f32>, 64>;

fn bead_reduce(lane: u32, value: vec4<f32>) -> vec4<f32> {
    wg_b0[lane] = value;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            let a = wg_b0[lane];
            let b = wg_b0[lane + stride];
            wg_b0[lane] = vec4<f32>(a.xyz + b.xyz, max(a.w, b.w));
        }
        workgroupBarrier();
    }
    return wg_b0[0];
}

fn bead_local(id: vec2<u32>, tile: vec4<u32>) -> vec2<i32> {
    return vec2<i32>(id + vec2<u32>(tile.w & 255u, tile.w >> 8u));
}

fn bead_partial(group: vec3<u32>) -> vec2<i32> {
    return vec2<i32>(i32(group.x + group.y * u32(bead_params.elong.y)), i32(group.z));
}

@compute @workgroup_size(8, 8)
fn bead_samples(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let tile = bead_params.tiles[group.z];
    let local = bead_local(id.xy, tile);
    var sums = vec4<f32>(0.0, 0.0, 0.0, -1e30);
    if all(local < vec2<i32>(SLOT)) {
        let g = vec2<i32>(tile.xy) * SLOT + local;
        let at = padded(tile.z) + local;
        if all(g >= bead_params.box_min_max.xy) && all(g <= bead_params.box_min_max.zw)
            && (textureLoad(link, at, 0).x & LINK_ADMITTED) != 0u && textureLoad(state_in, at, 0).x > WET {
            let r = vec2<f32>(g) - bead_params.tip_reach.xy;
            let contact = bead_params.contact;
            let bslot = u32(round(bead_params.tip_reach.w));
            let t = clamp(1.0 - tip_distance(u32(round(brush_records[bslot].aux_p.z)), r, contact.xy, contact.z, contact.w, bead_params.elong.x), 0.0, 1.0);
            if t > 0.0 {
                let bend = bead_params.bend_spd_p.xy;
                let len = length(bend);
                let along = dot(r, select(vec2<f32>(0.0), bend / max(len, 1e-6), len > 1e-3));
                let foot = pow(t, 0.4);
                sums = vec4<f32>(1.0, foot, foot * along, along);
            }
        }
        textureStore(flux_a_out, at, bitcast<vec4<u32>>(vec4<f32>(sums.yw, 0.0, 0.0)));
    }
    let partial = bead_reduce(lane, sums);
    if lane == 0u { textureStore(flux_b_out, bead_partial(group), bitcast<vec4<u32>>(partial)); }
}

fn bead_total(lane: u32) -> vec4<f32> {
    let groups = u32(bead_params.elong.y) * u32(bead_params.elong.z);
    let count = groups * bead_params.doc_sel_cnt.w;
    var sum = vec4<f32>(0.0, 0.0, 0.0, -1e30);
    for (var i = lane; i < count; i += 64u) {
        let v = bitcast<vec4<f32>>(textureLoad(flux_b_in, vec2<i32>(i32(i % groups), i32(i / groups)), 0));
        sum = vec4<f32>(sum.xyz + v.xyz, max(sum.w, v.w));
    }
    return bead_reduce(lane, sum);
}

@compute @workgroup_size(64)
fn bead_solve(@builtin(local_invocation_index) lane: u32) {
    let total = bead_total(lane);
    if lane != 0u { return; }
    let br = brush_records[u32(round(bead_params.tip_reach.w))];
    let excess = max(br.wp.x - 0.35 * max(br.tip_cap.w, 1e-6), 0.0);
    var amount = 0.15 * excess * (0.3 + 0.7 * exp(-bead_params.bend_spd_p.z / 0.25));
    if br.aux_p.y <= 0.5 { amount *= bead_params.bend_spd_p.w; }
    amount = min(amount * bead_params.dwell_info.x, 2.0 * total.x);
    let base = total.z / max(total.y, 1e-30);
    let reach = max(bead_params.tip_reach.z, 1.0 / SCALE);
    let bend = length(bead_params.bend_spd_p.xy);
    let goal = min(base + 0.8 * reach * min(bend, 1.0), base + 0.8 * (total.w - base));
    bead_result_rw[0] = vec4<f32>(amount, 0.0, total.w, total.y);
    bead_result_rw[1] = vec4<f32>(select(0.0, 8.0 / reach, bend > 1e-3 && amount > 0.0 && total.y > 0.0), goal, 0.0, 0.0);
}

@compute @workgroup_size(8, 8)
fn bead_weights(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let tile = bead_params.tiles[group.z];
    let local = bead_local(id.xy, tile);
    var weights = vec2<f32>(0.0);
    if all(local < vec2<i32>(SLOT)) {
        let sample = bitcast<vec4<f32>>(textureLoad(flux_a_in, padded(tile.z) + local, 0)).xy;
        if sample.x > 0.0 {
            let mid = 0.5 * (bead_result_ro[0].y + bead_result_ro[1].x);
            let weight = sample.x * exp(mid * (sample.y - bead_result_ro[0].z));
            weights = vec2<f32>(weight, weight * sample.y);
        }
    }
    let partial = bead_reduce(lane, vec4<f32>(weights, 0.0, 0.0));
    if lane == 0u { textureStore(flux_b_out, bead_partial(group), bitcast<vec4<u32>>(partial)); }
}

@compute @workgroup_size(64)
fn bead_bisect(@builtin(local_invocation_index) lane: u32) {
    let total = bead_total(lane);
    if lane != 0u { return; }
    let bracket = bead_result_rw[1];
    if bracket.x <= 0.0 { return; }
    let mid = 0.5 * (bead_result_rw[0].y + bracket.x);
    if total.y / max(total.x, 1e-30) < bracket.y {
        bead_result_rw[0].y = mid;
        bead_result_rw[0].w = total.x;
    } else {
        bead_result_rw[1].x = mid;
    }
}

@compute @workgroup_size(8, 8)
fn bead_apply(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let res = bead_result_ro[0];
    let amount = res.x;
    let norm_sum = res.w;
    let has_bead = amount > 0.0 && norm_sum > 0.0;
    let index = dispatched(group.z);
    if lane == 0u {
        atomicStore(&wg_state, 0u);
        atomicStore(&wg_topo, 0u);
    }
    workgroupBarrier();

    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let tip = bead_params.tip_reach.xy;
    let reach = max(bead_params.tip_reach.z, 1.0 / SCALE);
    let bslot = u32(round(bead_params.tip_reach.w));
    let bend = bead_params.bend_spd_p.xy;
    let bend_len = length(bend);
    let bn = select(vec2<f32>(0.0), bend / max(bend_len, 1e-6), bend_len > 1e-3);
    let br = brush_records[bslot];
    let wb = br.wp.x;
    let pb_eff = br.stock.xyz * bead_params.dwell_info.yzw + br.wp.yzw;
    let conc_b = select(vec3<f32>(0.0), pb_eff / max(wb, 1e-9), wb > 1e-9);

    let g = global_cell(index, local);
    let lword = textureLoad(link, at, 0).x;
    let st0 = textureLoad(state_in, at, 0);
    textureStore(flux_b_out, at, vec4<u32>(bitcast<u32>(-1.0)));
    var dw_acc = 0.0;
    if has_bead && (lword & LINK_ADMITTED) != 0u && st0.x > WET {
        let r = vec2<f32>(g) - tip;
        let t = clamp(1.0 - tip_distance(u32(round(brush_records[bslot].aux_p.z)), r, bead_params.contact.xy, bead_params.contact.z, bead_params.contact.w, bead_params.elong.x), 0.0, 1.0);
        if t > 0.0 {
            let along = dot(r, bn);
            var wt = select(pow(t, 0.4), pow(t, 0.4) * exp(res.y * (along - res.z)), bend_len > 1e-3);
            if br.guide.w != 0.0 {
                let c = bead_params.contact;
                wt *= copy_share(br.guide, u32(round(br.aux_p.z)), Dab(vec4<f32>(tip, 0.0, 0.0), vec4<f32>(0.0), vec4<f32>(c.z, c.w, bead_params.elong.x, 0.0),
                    vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(c.xy, 0.0, 0.0), vec4<f32>(0.0)), vec2<f32>(g));
            }
            var k = wt * amount / norm_sum;
            let open = lword >> LINK_OPEN_SHIFT;
            let wet_e = (open & 1u) != 0u && textureLoad(state_in, at + vec2<i32>(1, 0), 0).x > WET;
            let wet_s = (open & 2u) != 0u && textureLoad(state_in, at + vec2<i32>(0, 1), 0).x > WET;
            let wet_w = (open & 4u) != 0u && textureLoad(state_in, at + vec2<i32>(-1, 0), 0).x > WET;
            let wet_n = (open & 8u) != 0u && textureLoad(state_in, at + vec2<i32>(0, -1), 0).x > WET;
            let p_cell = height_of(lword);
            let cap = capacity(p_cell);
            if br.aux_p.y <= 0.5 || !(wet_e && wet_s && wet_w && wet_n) {
                let lim = cap + 0.7 * (0.4 + 1.2 * p_cell);
                k = min(k, max(lim - st0.x, 0.0));
            }
            if k > 0.0 {
                let w1 = st0.x + k;
                let s1 = st0.yzw + k * conc_b;
                let dp0 = textureLoad(dep_in, at, 0);
                let dp1 = vec4<f32>(dp0.xyz, max(dp0.w, min(w1 / cap, 2.0)));
                let old_pops = textureLoad(pops_in, at, 0);
                let kept = st0.x >= MOBILE && w1 >= MOBILE;
                var pops = select(vec4<f32>(w1 / (6.0 * SCALE * SCALE)), old_pops * (w1 / max(st0.x, MOBILE)), kept);
                let psum = sum4(pops);
                if psum > w1 { pops *= (w1 / psum) * 0.9999999; }
                textureStore(flux_b_out, at, bitcast<vec4<u32>>(vec4<f32>(w1, s1)));
                textureStore(pops_out, at, pops);
                textureStore(dep_out, at, dp1);
                dw_acc = -k;
                let cov0 = clamp(1.4 * max(dp0.w, min(st0.x / cap, 2.0)), 0.0, 1.0);
                let cov1 = clamp(1.4 * max(dp1.w, min(w1 / cap, 2.0)), 0.0, 1.0);
                let st_bits = select(0u, 1u | (border_flags(local) << 8u), cov1 != cov0)
                    | select(0u, 1u << 16u, w1 > cap)
                    | (1u << 17u);
                atomicOr(&wg_state, st_bits);
                let dry_wake = DRY_WATER | (rim_wet_flags(local) << DRY_RIM_SHIFT);
                atomicOr(&wg_topo, dry_wake << 16u);
            }
        }
    }
    wg_dw[lane] = dw_acc;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dw[lane] += wg_dw[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u && has_bead {
        let base = bslot * BRUSH_SUMS;
        add_brush_sum(base + 0u, wg_dw[0]);
        let stride = flag_stride_rw();
        let st_f = atomicLoad(&wg_state);
        if (st_f & 1u) != 0u { mark_flag_plane(0u, index, (st_f >> 8u) & 255u); }
        let blk = (group.y << 3u) | group.x;
        let bword = blk >> 5u;
        let bbit = 1u << (blk & 31u);
        if (st_f & (1u << 16u)) != 0u { atomicOr(&tile_flags[(4u + bword) * stride + index], bbit); }
        if (st_f & (1u << 17u)) != 0u { atomicOr(&tile_flags[(6u + bword) * stride + index], bbit); }
        let dw_fl = atomicLoad(&wg_topo) >> 16u;
        if dw_fl != 0u {
            let dry_base = (2u + step_parity.x) * stride;
            atomicOr(&tile_flags[dry_base + index], dw_fl);
        }
    }
}

@compute @workgroup_size(1)
fn bead_debit() {
    let bslot = dab_meta.x;
    let base = bslot * BRUSH_SUMS;
    let dw = take_brush_sum(base + 0u);
    let wp0 = brush_records_rw[bslot].wp;
    let wb0 = wp0.x;
    let cap = max(brush_records_rw[bslot].tip_cap.w, 1e-6);
    let wb1 = clamp(wb0 + dw, 0.0, 1.05 * cap);
    let keep = select(0.0, clamp(wb1 / max(wb0, 1e-9), 0.0, 1.0), wb0 > 1e-9);
    let wp1 = vec4<f32>(wb1, wp0.yzw * keep);
    let sb1 = vec4<f32>(brush_records_rw[bslot].stock.xyz * keep, 0.0);
    brush_records_rw[bslot].wp = wp1;
    brush_records_rw[bslot].stock = sb1;
    brush_records_rw[bslot].open_wp = wp1;
    brush_records_rw[bslot].open_stock = sb1;
}

fn extent_at(index: u32, tile_g: vec2<i32>, doc_max: vec2<i32>, h: Home, pos: vec2<i32>, needs_water: bool) -> f32 {
    let g = clamp(tile_g + pos, vec2<i32>(0), doc_max);
    let cl = g - tile_g;
    var at = vec2<i32>(0);
    if cl.x >= -1 && cl.x <= SLOT && cl.y >= -1 && cl.y <= SLOT {
        let c = cell(h, cl);
        if !c.inside { return 0.0; }
        at = c.at;
    } else {
        let s = source(index, cl);
        if !s.inside { return 0.0; }
        at = padded(s.slot) + s.local;
    }
    let d = textureLoad(dep_in, at, 0).w;
    if !needs_water { return clamp(1.4 * d, 0.0, 1.0); }
    let w = textureLoad(state_in, at, 0).x;
    let cap = capacity(height_of(textureLoad(link, at, 0).x));
    return clamp(1.4 * max(d, min(w / cap, 2.0)), 0.0, 1.0);
}

fn blur4_edge(v0: f32, v1: f32, v2: f32, v3: f32, v4: f32, v5: f32, v6: f32, v7: f32, v8: f32, lo: i32, hi: i32) -> vec2<f32> {
    let h1 = (select(v3, v4, lo >= 4) + 2.0 * v4 + select(v5, v4, hi <= 4)) * 0.25;
    var wa = vec4<f32>(0.0);
    var wb = vec4<f32>(0.0);
    switch lo * 5 + (hi - 4) {
        case 0: { wa = vec4<f32>(1.0, 9.0, 36.0, 84.0); wb = vec4<f32>(126.0, 0.0, 0.0, 0.0); }
        case 1: { wa = vec4<f32>(1.0, 8.0, 28.0, 57.0); wb = vec4<f32>(78.0, 84.0, 0.0, 0.0); }
        case 2: { wa = vec4<f32>(1.0, 8.0, 28.0, 56.0); wb = vec4<f32>(70.0, 57.0, 36.0, 0.0); }
        case 3: { wa = vec4<f32>(1.0, 8.0, 28.0, 56.0); wb = vec4<f32>(70.0, 56.0, 28.0, 9.0); }
        case 4: { wa = vec4<f32>(1.0, 8.0, 28.0, 56.0); wb = vec4<f32>(70.0, 56.0, 28.0, 8.0); }
        case 5: { wa = vec4<f32>(0.0, 10.0, 36.0, 84.0); wb = vec4<f32>(126.0, 0.0, 0.0, 0.0); }
        case 6: { wa = vec4<f32>(0.0, 9.0, 28.0, 57.0); wb = vec4<f32>(78.0, 84.0, 0.0, 0.0); }
        case 7: { wa = vec4<f32>(0.0, 9.0, 28.0, 56.0); wb = vec4<f32>(70.0, 57.0, 36.0, 0.0); }
        case 8: { wa = vec4<f32>(0.0, 9.0, 28.0, 56.0); wb = vec4<f32>(70.0, 56.0, 28.0, 9.0); }
        case 9: { wa = vec4<f32>(0.0, 9.0, 28.0, 56.0); wb = vec4<f32>(70.0, 56.0, 28.0, 8.0); }
        case 10: { wa = vec4<f32>(0.0, 0.0, 45.0, 85.0); wb = vec4<f32>(126.0, 0.0, 0.0, 0.0); }
        case 11: { wa = vec4<f32>(0.0, 0.0, 36.0, 58.0); wb = vec4<f32>(78.0, 84.0, 0.0, 0.0); }
        case 12: { wa = vec4<f32>(0.0, 0.0, 36.0, 57.0); wb = vec4<f32>(70.0, 57.0, 36.0, 0.0); }
        case 13: { wa = vec4<f32>(0.0, 0.0, 36.0, 57.0); wb = vec4<f32>(70.0, 56.0, 28.0, 9.0); }
        case 14: { wa = vec4<f32>(0.0, 0.0, 36.0, 57.0); wb = vec4<f32>(70.0, 56.0, 28.0, 8.0); }
        case 15: { wa = vec4<f32>(0.0, 0.0, 0.0, 120.0); wb = vec4<f32>(136.0, 0.0, 0.0, 0.0); }
        case 16: { wa = vec4<f32>(0.0, 0.0, 0.0, 85.0); wb = vec4<f32>(86.0, 85.0, 0.0, 0.0); }
        case 17: { wa = vec4<f32>(0.0, 0.0, 0.0, 84.0); wb = vec4<f32>(78.0, 58.0, 36.0, 0.0); }
        case 18: { wa = vec4<f32>(0.0, 0.0, 0.0, 84.0); wb = vec4<f32>(78.0, 57.0, 28.0, 9.0); }
        case 19: { wa = vec4<f32>(0.0, 0.0, 0.0, 84.0); wb = vec4<f32>(78.0, 57.0, 28.0, 8.0); }
        case 20: { wb = vec4<f32>(256.0, 0.0, 0.0, 0.0); }
        case 21: { wb = vec4<f32>(136.0, 120.0, 0.0, 0.0); }
        case 22: { wb = vec4<f32>(126.0, 85.0, 45.0, 0.0); }
        case 23: { wb = vec4<f32>(126.0, 84.0, 36.0, 10.0); }
        default: { wb = vec4<f32>(126.0, 84.0, 36.0, 9.0); }
    }
    let wc = select(0.0, 1.0, hi == 8);
    let h4 = (dot(wa, vec4<f32>(v0, v1, v2, v3)) + dot(wb, vec4<f32>(v4, v5, v6, v7)) + wc * v8) * (1.0 / 256.0);
    return vec2<f32>(h1, h4);
}

fn bake_groups_at(i: u32) -> u32 {
    return lane_u32(bake_batch.groups[i >> 2u], i & 3u);
}

@compute @workgroup_size(8, 8)
fn reach_h(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if bake_groups_at(gid.z) == 0u { return; }
    let o = i32(id.x);
    let y = i32(id.y);
    if o >= PITCH || y >= REACH_ROWS { return; }
    let tile_info = bake_batch.tiles[gid.z];
    let index = tile_info.x;
    if tile_flags_ro[index] == 0u { return; }
    let needs_water = bake_batch.info.y != 0u;
    let h = Home(padded(index), tile_info.w);
    let tile_g = vec2<i32>(i32(tile_info.y), i32(tile_info.z)) * SLOT;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let gx = clamp(tile_g.x + (o - 1), 0, doc_max.x);
    let px = gx - tile_g.x;
    let py = y - 5;
    let x0 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px - 4, py), needs_water);
    let x1 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px - 3, py), needs_water);
    let x2 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px - 2, py), needs_water);
    let x3 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px - 1, py), needs_water);
    let x4 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px, py), needs_water);
    let x5 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px + 1, py), needs_water);
    let x6 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px + 2, py), needs_water);
    let x7 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px + 3, py), needs_water);
    let x8 = extent_at(index, tile_g, doc_max, h, vec2<i32>(px + 4, py), needs_water);
    var res: vec2<f32>;
    if gx >= 4 && gx + 4 <= doc_max.x {
        let h1 = (x3 + 2.0 * x4 + x5) * 0.25;
        let h4 = (x0 + 8.0 * x1 + 28.0 * x2 + 56.0 * x3 + 70.0 * x4 + 56.0 * x5 + 28.0 * x6 + 8.0 * x7 + x8) * (1.0 / 256.0);
        res = vec2<f32>(h1, h4);
    } else {
        let lo_k = max(0, 4 - gx);
        let hi_k = min(8, 4 + doc_max.x - gx);
        res = blur4_edge(x0, x1, x2, x3, x4, x5, x6, x7, x8, lo_k, hi_k);
    }
    if SCALE > 1.0 { res = mix(vec2<f32>(x4), res, 1.0 / (SCALE * SCALE)); }
    let dst = vec2<i32>(i32(gid.z & 3u) * PITCH + o, i32(gid.z >> 2u) * REACH_ROWS + y);
    textureStore(reach_h_out, dst, vec4<u32>(bitcast<u32>(res.x), bitcast<u32>(res.y), 0u, 0u));
}

@compute @workgroup_size(8, 8)
fn reach_v(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    if bake_groups_at(gid.z) == 0u { return; }
    let x = i32(id.x);
    let o = i32(id.y);
    if x >= PITCH || o >= PITCH { return; }
    let tile_info = bake_batch.tiles[gid.z];
    let index = tile_info.x;
    if tile_flags_ro[index] == 0u { return; }
    let tile_y = i32(tile_info.z) * SLOT;
    let doc_max_y = max(doc_cells().y - 1, 0);
    let gy = clamp(tile_y + (o - 1), 0, doc_max_y);
    let in_x = i32(gid.z & 3u) * PITCH + x;
    let in_base = i32(gid.z >> 2u) * REACH_ROWS + (gy - tile_y) + 5;
    let y0 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base - 4), 0).y);
    let y1 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base - 3), 0).y);
    let y2 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base - 2), 0).y);
    let vm1 = bitcast<vec2<f32>>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base - 1), 0).xy);
    let v0 = bitcast<vec2<f32>>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base), 0).xy);
    let vp1 = bitcast<vec2<f32>>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base + 1), 0).xy);
    let y6 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base + 2), 0).y);
    let y7 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base + 3), 0).y);
    let y8 = bitcast<f32>(textureLoad(reach_h_in, vec2<i32>(in_x, in_base + 4), 0).y);
    var b1: f32;
    var b4: f32;
    if gy >= 4 && gy + 4 <= doc_max_y {
        b1 = (vm1.x + 2.0 * v0.x + vp1.x) * 0.25;
        b4 = (y0 + 8.0 * y1 + 28.0 * y2 + 56.0 * vm1.y + 70.0 * v0.y + 56.0 * vp1.y + 28.0 * y6 + 8.0 * y7 + y8) * (1.0 / 256.0);
    } else {
        let lo_k = max(0, 4 - gy);
        let hi_k = min(8, 4 + doc_max_y - gy);
        let h1_l = select(vm1.x, v0.x, lo_k == 4);
        let h1_r = select(vp1.x, v0.x, hi_k == 4);
        b1 = (h1_l + 2.0 * v0.x + h1_r) * 0.25;
        b4 = blur4_edge(y0, y1, y2, vm1.y, v0.y, vp1.y, y6, y7, y8, lo_k, hi_k).y;
    }
    if SCALE > 1.0 {
        b1 = mix(v0.x, b1, 1.0 / (SCALE * SCALE));
        b4 = mix(v0.y, b4, 1.0 / (SCALE * SCALE));
    }
    textureStore(reach_out, place(index) * PITCH + vec2<i32>(x, o), vec4<f32>(max(b4, 0.9 * b1), 0.0, 0.0, 0.0));
}

@compute @workgroup_size(16)
fn clear_reach_dirty(@builtin(local_invocation_index) lane: u32) {
    if lane < bake_batch.info.x && bake_groups_at(lane) != 0u {
        atomicStore(&tile_flags[bake_batch.tiles[lane].x], 0u);
    }
}

fn absent_cell_height(g: vec2<i32>) -> f32 {
    let base_px = vec2<f32>(g * i32(CELL_PX));
    var sum = 0u;
    for (var py = 0; py < 4; py += 1) {
        for (var px = 0; px < 4; px += 1) {
            let raw = paper_sample(paper_source, paper_sampler, base_px + vec2<f32>(f32(px) + 0.5, f32(py) + 0.5) * SCALE, params.grain, params.axes);
            sum += u32(round(clamp(0.5 + PAPER_CONTRAST * (raw - 0.5), 0.0, 1.0) * 255.0));
        }
    }
    return 1.0 - f32((4080u - sum + 8u) >> 4u) / 255.0;
}

fn laid(existing: vec4<f32>, transmittance: vec3<f32>, minimum: f32) -> vec4<f32> {
    let clear = 1.0 - existing.a;
    return vec4<f32>(existing.rgb * transmittance + clear * (transmittance - vec3<f32>(minimum)), existing.a + clear * (1.0 - minimum));
}

struct PrepDensity { a: vec4<f32>, b: vec4<f32> }

fn prep_density_at(h: Home, g: vec2<i32>, cl: vec2<i32>, in_pad: bool) -> PrepDensity {
    let c = cell(h, cl);
    if in_pad && c.inside {
        let s = textureLoad(state_in, c.at, 0);
        let d = textureLoad(dep_in, c.at, 0);
        let p = height_of(textureLoad(link, c.at, 0).x);
        let cap = capacity(p);
        let wt = clamp(max(d.w, min(s.x / cap, 2.0)), 0.0, 1.0);
        let phi = phi_of(s.x, cap);
        let wet_gain = 1.0 + WET_DARKENING * clamp(s.x / cap, 0.0, 1.0);
        let contact = textureLoad(dry_cov_in, c.at, 0);
        let area = f32(covered(contact.y)) / 48.0;
        var scale = 1.0;
        if area > 0.0 {
            let reach_c = textureLoad(reach_in, h.at + cl, 0).x;
            let dry_c = bitcast<f32>(contact.x);
            let bulk_c = max(
                smoothstep(0.42, 0.58, reach_c),
                select(0.0, smoothstep(DRY_EDGE.x, DRY_EDGE.y, dry_c), dry_c > 0.0),
            );
            scale = 1.0 / max(1e-6, area + (1.0 - area) * bulk_c);
        }
        return PrepDensity(
            vec4<f32>((d.xyz + s.yzw * (1.0 - phi)) * (wt * scale), wt),
            vec4<f32>(s.yzw * (phi * wet_gain * wt * scale), p),
        );
    }
    return PrepDensity(vec4<f32>(0.0), vec4<f32>(0.0, 0.0, 0.0, absent_cell_height(g)));
}

@compute @workgroup_size(8, 8)
fn bake_prep(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let px = i32(id.x);
    let py = i32(id.y);
    if px >= PITCH || py >= PITCH { return; }
    let batch_idx = gid.z;
    let groups = bake_groups_at(batch_idx);
    let step_g = 16u / CELL_PX;
    let start = vec2<u32>(groups & 255u, (groups >> 8u) & 255u) * step_g;
    let end = vec2<u32>((groups >> 16u) & 255u, groups >> 24u) * step_g;
    if groups == 0u || any(id.xy < start) || any(id.xy > end + 1u) { return; }
    let tile_info = bake_batch.tiles[batch_idx];
    let tile_g = vec2<i32>(i32(tile_info.y), i32(tile_info.z)) * SLOT;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let g = clamp(tile_g + vec2<i32>(px - 1, py - 1), vec2<i32>(0), doc_max);
    let cl = g - tile_g;
    let h = Home(padded(tile_info.x), tile_info.w);
    let in_pad = cl.x >= -1 && cl.x <= SLOT && cl.y >= -1 && cl.y <= SLOT;
    let density = prep_density_at(h, g, cl, in_pad);
    let dst = vec2<i32>(i32(batch_idx & 3u) * PITCH + px, i32(batch_idx >> 2u) * PITCH + py);
    textureStore(prep_a_out, dst, density.a);
    textureStore(prep_b_out, dst, density.b);
}

@compute @workgroup_size(8, 8)
fn bake_prep_coarse(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let px = i32(id.x);
    let py = i32(id.y);
    if px >= PITCH || py >= PITCH { return; }
    let batch_idx = gid.z;
    let groups = bake_groups_at(batch_idx);
    let step_g = 16u / CELL_PX;
    let start = vec2<u32>(groups & 255u, (groups >> 8u) & 255u) * step_g;
    let end = vec2<u32>((groups >> 16u) & 255u, groups >> 24u) * step_g;
    if groups == 0u || any(id.xy < start) || any(id.xy > end + 1u) { return; }
    let tile_info = bake_batch.tiles[batch_idx];
    let tile_g = vec2<i32>(i32(tile_info.y), i32(tile_info.z)) * SLOT;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let g = clamp(tile_g + vec2<i32>(px - 1, py - 1), vec2<i32>(0), doc_max);
    let cl = g - tile_g;
    let h = Home(padded(tile_info.x), tile_info.w);
    let in_pad = cl.x >= -1 && cl.x <= SLOT && cl.y >= -1 && cl.y <= SLOT;
    let density = prep_density_at(h, g, cl, in_pad);
    var reach_v = 0.0;
    var dry_v = 0.0;
    if in_pad {
        reach_v = textureLoad(reach_in, h.at + cl, 0).x;
        let c = cell(h, cl);
        if c.inside {
            dry_v = bitcast<f32>(textureLoad(dry_cov_in, c.at, 0).x);
        }
    }
    let dst = vec2<i32>(i32(batch_idx & 3u) * PITCH + px, i32(batch_idx >> 2u) * PITCH + py);
    textureStore(prep_a_out, dst, density.a);
    textureStore(prep_b_out, dst, density.b);
    textureStore(prep_r_out, dst, vec4<f32>(reach_v, dry_v, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn bake_subcells(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let px = i32(id.x);
    let py = i32(id.y);
    if px >= PITCH || py >= PITCH { return; }
    let batch_idx = gid.z;
    let groups = bake_groups_at(batch_idx);
    let step_g = 16u / CELL_PX;
    let start = vec2<u32>(groups & 255u, (groups >> 8u) & 255u) * step_g;
    let end = vec2<u32>((groups >> 16u) & 255u, groups >> 24u) * step_g;
    if groups == 0u || any(id.xy < start) || any(id.xy > end + 1u) { return; }
    let tile_info = bake_batch.tiles[batch_idx];
    let tile_g = vec2<i32>(i32(tile_info.y), i32(tile_info.z)) * SLOT;
    let cl = vec2<i32>(px - 1, py - 1);
    let h = Home(padded(tile_info.x), tile_info.w);
    let c = cell(h, cl);
    var word = 0u;
    var contact_word = 0u;
    if c.inside {
        word = textureLoad(words_in, c.at, 0).x;
        contact_word = textureLoad(dry_cov_in, c.at, 0).y;
    }
    let dst_base = vec2<i32>(i32(batch_idx & 3u) * SUB_PITCH, i32(batch_idx >> 2u) * SUB_PITCH);
    let sub_lo = vec2<i32>(start * 4u);
    let sub_hi = vec2<i32>(end * 4u) + vec2<i32>(2);
    let tx_base = vec2<i32>(px, py) * 4 - vec2<i32>(3);
    let d_lo = max(vec2<i32>(0), sub_lo - tx_base);
    let d_hi = min(vec2<i32>(4), sub_hi - tx_base);
    let ext = vec2<i32>(params.extent);
    let cell_sub = tile_g * 4 + cl * 4;
    for (var dy = d_lo.y; dy < d_hi.y; dy += 1) {
        for (var dx = d_lo.x; dx < d_hi.x; dx += 1) {
            let global_sub = cell_sub + vec2<i32>(dx, dy);
            var out_v = vec4<f32>(0.0);
            if c.inside && all(global_sub >= vec2<i32>(0)) && all(global_sub * SUB_PX < ext) {
                let xy = vec2<i32>(dx, dy);
                let lvl = level_at(word, xy);
                let contact = min(level_at(contact_word, xy), lvl);
                out_v = vec4<f32>(f32(lvl * 64u) * (1.0 / 255.0), f32(contact * 64u) * (1.0 / 255.0), 0.0, 0.0);
            }
            textureStore(prep_sub_out, dst_base + tx_base + vec2<i32>(dx, dy), out_v);
        }
    }
}

fn reach_tap(base_at: vec2<i32>, tile_g: vec2<i32>, doc_max: vec2<i32>, c: vec2<i32>) -> f32 {
    let cl = clamp(tile_g + c, vec2<i32>(0), doc_max) - tile_g;
    if cl.x < -1 || cl.x > SLOT || cl.y < -1 || cl.y > SLOT { return 0.0; }
    return textureLoad(reach_in, base_at + cl, 0).x;
}

fn dry_cov_tap(h: Home, tile_g: vec2<i32>, doc_max: vec2<i32>, c_off: vec2<i32>) -> f32 {
    let cl = clamp(tile_g + c_off, vec2<i32>(0), doc_max) - tile_g;
    if cl.x < -1 || cl.x > SLOT || cl.y < -1 || cl.y > SLOT { return 0.0; }
    let c = cell(h, cl);
    if CELL_PX > 4u && !c.inside { return 0.0; }
    return bitcast<f32>(textureLoad(dry_cov_in, c.at, 0).x);
}

fn coverage_tap(h: Home, tile_g: vec2<i32>, sc: vec2<i32>) -> vec2<f32> {
    let global_sub = tile_g * 4 + sc;
    if any(global_sub < vec2<i32>(0)) || any(global_sub * SUB_PX >= vec2<i32>(params.extent)) { return vec2<f32>(0.0); }
    let cl = sc >> vec2<u32>(2u);
    if any(cl < vec2<i32>(-1)) || any(cl > vec2<i32>(SLOT)) { return vec2<f32>(0.0); }
    let c = cell(h, cl);
    if !c.inside { return vec2<f32>(0.0); }
    let xy = sc & vec2<i32>(3);
    let lvl = level_at(textureLoad(words_in, c.at, 0).x, xy);
    let contact_word = textureLoad(dry_cov_in, c.at, 0).y;
    let contact = min(level_at(contact_word, xy), lvl);
    return vec2<f32>(f32(lvl) * (1.0 / 3.0), f32(contact) * (1.0 / 3.0));
}

@compute @workgroup_size(16, 16)
fn bake_sample(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let index = baked.x;
    let packed = bake_groups_at(batch_index.x);
    let start = select(vec2<u32>(packed & 255u, (packed >> 8u) & 255u) * 16u, vec2<u32>(0u), all(groups.xy == vec2<u32>(16u)));
    let pixel = vec2<i32>(id.xy + start);
    let bidx = batch_index.x;
    let base_at = padded(index);
    let tile_g = vec2<i32>(i32(baked.z), i32(baked.w)) * SLOT;
    let h = Home(base_at, bake_batch.tiles[bidx].w);
    let doc_px = vec2<i32>(baked.zw * 256u) + pixel;
    let local = pixel / i32(CELL_PX);
    let within = pixel & vec2<i32>(3);
    let center = (vec2<f32>(pixel) + 0.5) / SCALE;
    var level_f = 0.0;
    var native_alpha = 0.0;
    if CELL_PX == 4u {
        let level = level_at(textureLoad(words_in, base_at + local, 0).x, within);
        level_f = f32(level) / 3.0;
        if level != 0u {
            let contact = textureLoad(dry_cov_in, base_at + local, 0).y;
            native_alpha = f32(min(level_at(contact, within), level)) / 3.0;
        }
    } else {
        let in_doc = in_document(doc_px);
        let sel_cap = select(0.0, select(1.0, f32(selected_level(doc_px)) / 3.0, brush_selection.info.y != 0u), in_doc);
        if sel_cap > 0.0 {
            let cp = center - 0.5;
            let q = vec2<i32>(floor(cp));
            let f = cp - vec2<f32>(q);
            let raw = mix(mix(coverage_tap(h, tile_g, q), coverage_tap(h, tile_g, q + vec2<i32>(1, 0)), f.x),
                          mix(coverage_tap(h, tile_g, q + vec2<i32>(0, 1)), coverage_tap(h, tile_g, q + vec2<i32>(1, 1)), f.x), f.y);
            level_f = min(raw.x, sel_cap);
            native_alpha = min(raw.y, level_f);
        }
    }
    var paint = vec4<f32>(0.0);
    if baked.y != 0u || level_f > 0.0 {
        var t = vec3<f32>(1.0);
        if level_f > 0.0 {
            let prep_base = vec2<f32>(f32(bidx & 3u) * f32(PITCH) + 1.0, f32(bidx >> 2u) * f32(PITCH) + 1.0);
            let uv = (prep_base + center * 0.25) / vec2<f32>(textureDimensions(prep_a_in));
            let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
            let rt = select(center * 0.25 - 0.5, vec2<f32>(pixel) * 0.25 - 0.375, CELL_PX == 4u);
            let r0 = vec2<i32>(floor(rt));
            let rf = rt - vec2<f32>(r0);
            let r1 = r0 + vec2<i32>(1);
            let cover = mix(mix(reach_tap(base_at, tile_g, doc_max, r0), reach_tap(base_at, tile_g, doc_max, vec2<i32>(r1.x, r0.y)), rf.x),
                            mix(reach_tap(base_at, tile_g, doc_max, vec2<i32>(r0.x, r1.y)), reach_tap(base_at, tile_g, doc_max, r1), rf.x), rf.y);
            let dry_c = mix(mix(dry_cov_tap(h, tile_g, doc_max, r0), dry_cov_tap(h, tile_g, doc_max, vec2<i32>(r1.x, r0.y)), rf.x),
                            mix(dry_cov_tap(h, tile_g, doc_max, vec2<i32>(r0.x, r1.y)), dry_cov_tap(h, tile_g, doc_max, r1), rf.x), rf.y);
            var pixel_h = 0.0;
            if CELL_PX == 4u {
                pixel_h = paper_pixel(origin(index) + local, within);
            } else {
                pixel_h = round(clamp(0.5 + (paper_sample(paper_source, paper_sampler, vec2<f32>(doc_px) + 0.5, params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0) * 255.0) / 255.0;
            }
            let wet_alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5));
            let dry_alpha = select(0.0, smoothstep(DRY_EDGE.x, DRY_EDGE.y, dry_c + 0.6 * (pixel_h - 0.5)), dry_c > 0.0);
            let bulk_alpha = max(wet_alpha, dry_alpha) * level_f;
            if native_alpha > 0.0 || bulk_alpha > 0.0 {
                let a = textureSampleLevel(prep_a_in, linear_clamp, uv, 0.0);
                let b = textureSampleLevel(prep_b_in, linear_clamp, uv, 0.0);
                let norm = max(a.w, 1e-3);
                let gran_g = (GRANULATION * 0.5) * GRAN_WEIGHT;
                let gran = (1.0 + gran_g * (0.5 - pixel_h)) / max(1.0 + gran_g * (0.5 - b.w), 1e-3);
                let density = (a.xyz / norm) * gran + (b.xyz / norm);
                t += max(native_alpha, bulk_alpha) * (exp(-density) - vec3<f32>(1.0));
            }
        }
        var under = vec4<f32>(0.0);
        if baked.y != 0u { under = textureLoad(base, pixel, 0); }
        paint = laid(under, t, min(t.r, min(t.g, t.b)));
        if params.alpha_locked != 0u && (CELL_PX == 4u || any(t != vec3<f32>(1.0))) {
            paint = vec4<f32>(select(vec3<f32>(0.0), paint.rgb / paint.a, paint.a >= 1.17549435e-38) * under.a, under.a);
        }
    }
    textureStore(paint_out, pixel, paint);
}

@compute @workgroup_size(16, 16)
fn bake_sample_packed(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let bidx = batch_index.x;
    let packed = bake_groups_at(bidx);
    let start = select(vec2<u32>(packed & 255u, (packed >> 8u) & 255u) * 16u, vec2<u32>(0u), all(groups.xy == vec2<u32>(16u)));
    let pixel = vec2<i32>(id.xy + start);
    let doc_px = vec2<i32>(baked.zw * 256u) + pixel;
    let center = (vec2<f32>(pixel) + 0.5) / SCALE;
    var level_f = 0.0;
    var native_alpha = 0.0;
    let in_doc = in_document(doc_px);
    let sel_cap = select(0.0, select(1.0, f32(selected_level(doc_px)) * (1.0 / 3.0), brush_selection.info.y != 0u), in_doc);
    if sel_cap > 0.0 {
        let sub_base = vec2<f32>(f32(bidx & 3u) * f32(SUB_PITCH) + 1.0, f32(bidx >> 2u) * f32(SUB_PITCH) + 1.0);
        let sub_uv = (sub_base + center) * vec2<f32>(1.0 / f32(SUB_PITCH * 4), 1.0 / f32(SUB_PITCH * 3));
        let j = round(textureSampleLevel(prep_sub_in, linear_clamp, sub_uv, 0.0) * 255.0);
        level_f = min(j.x * (1.0 / 192.0), sel_cap);
        native_alpha = min(j.y * (1.0 / 192.0), level_f);
    }
    var paint = vec4<f32>(0.0);
    if baked.y != 0u || level_f > 0.0 {
        var t = vec3<f32>(1.0);
        if level_f > 0.0 {
            let prep_base = vec2<f32>(f32(bidx & 3u) * f32(PITCH) + 1.0, f32(bidx >> 2u) * f32(PITCH) + 1.0);
            let uv = (prep_base + center * 0.25) * vec2<f32>(1.0 / f32(PITCH * 4), 1.0 / f32(PITCH * 3));
            let rd = textureSampleLevel(prep_r_in, linear_clamp, uv, 0.0);
            let cover = rd.x;
            let dry_c = rd.y;
            let pixel_h = round(clamp(0.5 + (paper_sample(paper_source, paper_sampler, vec2<f32>(doc_px) + 0.5, params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0) * 255.0) / 255.0;
            let wet_alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5));
            let dry_alpha = select(0.0, smoothstep(DRY_EDGE.x, DRY_EDGE.y, dry_c + 0.6 * (pixel_h - 0.5)), dry_c > 0.0);
            let bulk_alpha = max(wet_alpha, dry_alpha) * level_f;
            if native_alpha > 0.0 || bulk_alpha > 0.0 {
                let a = textureSampleLevel(prep_a_in, linear_clamp, uv, 0.0);
                let b = textureSampleLevel(prep_b_in, linear_clamp, uv, 0.0);
                let norm = max(a.w, 1e-3);
                let gran_g = (GRANULATION * 0.5) * GRAN_WEIGHT;
                let gran = (1.0 + gran_g * (0.5 - pixel_h)) / max(1.0 + gran_g * (0.5 - b.w), 1e-3);
                let density = (a.xyz / norm) * gran + (b.xyz / norm);
                t += max(native_alpha, bulk_alpha) * (exp(-density) - vec3<f32>(1.0));
            }
        }
        var under = vec4<f32>(0.0);
        if baked.y != 0u { under = textureLoad(base, pixel, 0); }
        paint = laid(under, t, min(t.r, min(t.g, t.b)));
        if params.alpha_locked != 0u && any(t != vec3<f32>(1.0)) {
            paint = vec4<f32>(select(vec3<f32>(0.0), paint.rgb / paint.a, paint.a >= 1.17549435e-38) * under.a, under.a);
        }
    }
    textureStore(paint_out, pixel, paint);
}
