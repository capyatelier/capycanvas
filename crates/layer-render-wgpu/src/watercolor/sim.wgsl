const SLOT: i32 = 64;
const SIDE: i32 = SLOT + 2;
const RING: u32 = u32(4 * SIDE - 4);
const ATLAS_SLOTS: u32 = 32u;
const MISSING: u32 = 0xffffffffu;
const LINK_OPEN_SHIFT: u32 = 8u;
const LINK_ADMITTED: u32 = 1u << 12u;
const LINK_GATE_SHIFT: u32 = 13u;
const LINK_WET_SIDES_SHIFT: u32 = 17u;
const LINK_WET_CORNERS_SHIFT: u32 = 20u;
const LINK_TOOTH_SHIFT: u32 = 24u;

const WET: f32 = 0.03;
const MOBILE: f32 = 6.1035156e-5;
const DT: f32 = 1.0 / 60.0;
const EVAPORATION: f32 = 0.075;
const EDGE_EVAPORATION: f32 = 0.6;
const KAPPA_DAMP: f32 = 0.99;
const KAPPA_DRY: f32 = 0.5;
const DM: f32 = 0.005;
const PUDDLE_MIX: f32 = 0.02;
const GRANULATION: f32 = 1.0;
const GRAN_RGB: vec3<f32> = vec3<f32>(0.3, 1.6, 1.0);
const DRY_TOOTH_FEATHER: f32 = 0.03;
const DRY_EDGE: vec2<f32> = vec2<f32>(0.35, 0.5);
const PAPER_CONTRAST: f32 = 0.12 / 0.17;
const SETTLE: f32 = 0.05;
const WET_DARKENING: f32 = 0.3;
const EDGE_REACH: i32 = 8;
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
    pad0: u32,
    extent: vec2<u32>,
    pad1: vec2<u32>,
    grain: vec4<f32>,
    axes: vec4<f32>,
    finish: vec4<f32>,
    luma: vec4<f32>,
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
    open_pt: vec4<f32>,
    open_tip_stock: vec4<f32>,
    stock_budget: vec4<f32>,
    pickup_budget: vec4<f32>,
}

struct BeadParams {
    tip_reach: vec4<f32>,
    bend_spd_p: vec4<f32>,
    dwell_info: vec4<f32>,
    box_min_max: vec4<i32>,
    doc_sel_cnt: vec4<u32>,
    tiles: array<vec4<u32>, 16>,
}

struct BakeBatch {
    tiles: array<vec4<u32>, 12>,
    info: vec4<u32>,
}

const DISPATCH_VECS: u32 = 1024u;
const BRUSH_SLOTS: u32 = 8u;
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
@group(0) @binding(16) var<storage, read> dabs: array<Dab>;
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
@group(0) @binding(57) var<storage, read_write> dabs_rw: array<Dab>;
@group(0) @binding(58) var<storage, read> rel_max_ro: array<u32>;
@group(0) @binding(59) var<storage, read_write> rel_max_rw: array<atomic<u32>>;

fn dispatched(z: u32) -> u32 { return dispatch[z >> 2u][z & 3u]; }
fn place(index: u32) -> vec2<i32> { return vec2<i32>(i32(index % ATLAS_SLOTS), i32(index / ATLAS_SLOTS)); }
fn origin(index: u32) -> vec2<i32> { return place(index) * SLOT; }
fn padded(index: u32) -> vec2<i32> { return place(index) * PITCH + 1; }
fn global_cell(index: u32, local: vec2<i32>) -> vec2<i32> { return slots[index].tile * SLOT + local; }
fn doc_cells() -> vec2<i32> { return vec2<i32>((params.extent + vec2<u32>(3u)) / 4u); }
fn in_document(pixel: vec2<i32>) -> bool { return all(pixel >= vec2<i32>(0)) && all(pixel < vec2<i32>(params.extent)); }
fn selected_level(pixel: vec2<i32>) -> u32 { return u32(floor(clamp(brush_selection_at(vec2<f32>(pixel) + 0.5), 0.0, 1.0) * 3.0)); }
fn flag_stride_ro() -> u32 { return arrayLength(&tile_flags_ro) >> 2u; }
fn flag_stride_rw() -> u32 { return arrayLength(&tile_flags) >> 2u; }

fn neighbour(index: u32, step: vec2<i32>) -> u32 {
    if step.x == 0 || step.y == 0 { return slots[index].axis[select(select(1u, 3u, step.y < 0), select(0u, 2u, step.x < 0), step.x != 0)]; }
    return slots[index].diagonal[select(select(3u, 2u, step.x < 0), select(0u, 1u, step.x < 0), step.y > 0)];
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

fn wg_dabs_hit(index: u32, group: vec2<u32>) -> bool {
    let low = vec2<f32>(slots[index].tile * SLOT + vec2<i32>(group) * 8);
    let high = low + vec2<f32>(7.0);
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let centre = dabs[i].pos.xy;
        let reach = dabs[i].chisel.z;
        if dabs[i].rate.z > 0.0 && length(clamp(centre, low, high) - centre) <= reach {
            return true;
        }
    }
    return false;
}

@compute @workgroup_size(8, 8)
fn spare(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    textureStore(state_out, at, textureLoad(state_in, at, 0));
    textureStore(pops_out, at, textureLoad(pops_in, at, 0));
    textureStore(dep_out, at, textureLoad(dep_in, at, 0));
    textureStore(words_out, at, textureLoad(words_in, at, 0));
}

@compute @workgroup_size(8, 8)
fn bead_spare(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let ox = i32(id.x);
    let oy = i32(id.y);
    if ox >= PITCH || oy >= PITCH { return; }
    let at = place(index) * PITCH + vec2<i32>(ox, oy);
    textureStore(state_out, at, textureLoad(state_in, at, 0));
    if ox >= 1 && ox <= SLOT && oy >= 1 && oy <= SLOT {
        textureStore(pops_out, at, textureLoad(pops_in, at, 0));
        textureStore(dep_out, at, textureLoad(dep_in, at, 0));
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
fn conc_of(s: vec4<f32>, cap: f32) -> vec3<f32> { return s.yzw * (phi_of(s.x, cap) / max(s.x, 1e-6)); }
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
fn pack_uf16x2(a: f32, b: f32) -> u32 { return pack_uf16(a) | (pack_uf16(b) << 16u); }
fn unpack_uf16x2(u: u32) -> vec2<f32> { return vec2<f32>(unpack_uf16(u & 0xFFFFu), unpack_uf16(u >> 16u)); }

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

fn pin_from_link(word: u32, paper_height: f32) -> f32 {
    let s = (word >> LINK_WET_SIDES_SHIFT) & 7u;
    let k = (word >> LINK_WET_CORNERS_SHIFT) & 7u;
    let curve = 1.6 - 0.3 * (f32(s) + 0.7 * f32(k)) * (4.0 / 6.8);
    return params.pin * (0.4 + 1.2 * paper_height) * curve;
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
    let row = vec2<f32>(global_cell(index, local) * 4) + vec2<f32>(0.5, f32(texel.x % 4) + 0.5);
    let h0 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row, params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h1 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(1.0, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h2 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(2.0, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let h3 = clamp(0.5 + (paper_sample(paper_source, paper_sampler, row + vec2<f32>(3.0, 0.0), params.grain, params.axes) - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    let o = origin(index);
    textureStore(paper_out, vec2<i32>(o.x * 4 + texel.x, o.y + texel.y), vec4<f32>(h0, h1, h2, h3));
}

fn excluded(global: vec2<i32>) -> bool {
    if !in_document(global * 4) { return true; }
    if brush_selection.info.y == 0u { return false; }
    for (var y = 0; y < 4; y += 1) {
        for (var x = 0; x < 4; x += 1) {
            let pixel = global * 4 + vec2<i32>(x, y);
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
    let point = vec2<f32>(global_cell(index, local) * 4) + 2.0;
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

fn dry_cull_enabled() -> bool { return true; }

fn tile_is_dry_culled_ro(index: u32) -> bool {
    if !dry_cull_enabled() { return false; }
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
    if !dry_cull_enabled() { return false; }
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

override STEP_X: u32;
override STEP_Y: u32;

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
    c_w: f32, p_me: f32, film: f32, k_me: f32, pin_me: f32, wet: bool,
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
            let drive = select(nb_film + 0.2 * (nb_p - p_me), film + 0.2 * (p_me - nb_p), wet);
            let thresh = select(pin_me, pin_from_link(textureLoad(link, nb_at, 0).x, nb_p), wet);
            if drive > thresh {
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

@compute @workgroup_size(STEP_X, STEP_Y)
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
    let pin_me = pin_from_link(word, p_me);
    let phi0 = phi_of(c.x, cap);
    let conc_me = c.yzw * select(0.0, phi0 / max(c.x, 1e-6), c.x > 1e-6);
    let hold_me = textureLoad(hold_in, at, 0).x;
    let rf_me = rf_of(film, hold_me);
    let own_pops = normalize_pops(c.x, raw_pops);
    let open = word >> LINK_OPEN_SHIFT;
    let gates = word >> LINK_GATE_SHIFT;
    var rest_new = max(c.x - sum4(own_pops), 0.0);
    let fe = eval_face(at, vec2<i32>(1, 0), c.x, p_me, film, k_me, pin_me, wet, phi0, conc_me, rf_me, own_pops.x, 2u, (open & 1u) != 0u, nbp & 255u, (gates & 1u) != 0u);
    let fs = eval_face(at, vec2<i32>(0, 1), c.x, p_me, film, k_me, pin_me, wet, phi0, conc_me, rf_me, own_pops.y, 3u, (open & 2u) != 0u, (nbp >> 8u) & 255u, (gates & 2u) != 0u);
    let fw = eval_face(at, vec2<i32>(-1, 0), c.x, p_me, film, k_me, pin_me, wet, phi0, conc_me, rf_me, own_pops.z, 0u, (open & 4u) != 0u, (nbp >> 16u) & 255u, (gates & 4u) != 0u);
    let fn_ = eval_face(at, vec2<i32>(0, -1), c.x, p_me, film, k_me, pin_me, wet, phi0, conc_me, rf_me, own_pops.w, 1u, (open & 8u) != 0u, (nbp >> 24u) & 255u, (gates & 8u) != 0u);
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
    if speed > 0.3 { u *= 0.3 / max(speed, 1e-9); }
    let feq = (rho / 6.0) * (vec4<f32>(1.0) + 3.0 * vec4<f32>(u.x, u.y, -u.x, -u.y));
    let feq0 = rho - sum4(feq);
    let d_dir = feq - g;
    let d0 = feq0 - rest_new;
    let e_corr = (OMEGA_E - OMEGA) * ((sum4(d_dir) - 4.0 * d0) * 0.05);
    let f_dir = max(g + OMEGA * d_dir + vec4<f32>(e_corr), vec4<f32>(0.0));
    let f0 = max(rest_new + OMEGA * d0 - 4.0 * e_corr, 0.0);
    let f_total = f0 + sum4(f_dir);
    let pops = select(vec4<f32>(0.0), f_dir * (rho / max(f_total, 1e-9)), f_total > 1e-9);
    let edge = select(0.0, exposed_from_link(word), rho > WET);
    let w2 = max(rho - DT * params.evaporation * EVAPORATION * (1.0 + EDGE_EVAPORATION * edge), 0.0);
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

@compute @workgroup_size(STEP_X, STEP_Y)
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
    let og = (word >> LINK_OPEN_SHIFT) & (word >> LINK_GATE_SHIFT) & 15u;
    var in_e = vec3<f32>(0.0);
    if (og & 1u) != 0u && (local.x < SLOT - 1 || (slots[index].axis.x != MISSING && !tile_is_dry_culled_ro(slots[index].axis.x))) {
        let fa_e = textureLoad(flux_a_in, at + vec2<i32>(1, 0), 0);
        in_e = vec3<f32>(unpack_uf16(fa_e.y >> 16u), unpack_uf16x2(fa_e.z));
    }
    var in_s = vec3<f32>(0.0);
    if (og & 2u) != 0u && (local.y < SLOT - 1 || (slots[index].axis.y != MISSING && !tile_is_dry_culled_ro(slots[index].axis.y))) {
        let fb_s = textureLoad(flux_b_in, at + vec2<i32>(0, 1), 0);
        in_s = vec3<f32>(unpack_uf16(fb_s.y >> 16u), unpack_uf16x2(fb_s.z));
    }
    var in_w = vec3<f32>(0.0);
    if (og & 4u) != 0u && (local.x > 0 || (slots[index].axis.z != MISSING && !tile_is_dry_culled_ro(slots[index].axis.z))) {
        let fa_w = textureLoad(flux_a_in, at + vec2<i32>(-1, 0), 0);
        in_w = vec3<f32>(unpack_uf16x2(fa_w.x), unpack_uf16(fa_w.y & 0xFFFFu));
    }
    var in_n = vec3<f32>(0.0);
    if (og & 8u) != 0u && (local.y > 0 || (slots[index].axis.w != MISSING && !tile_is_dry_culled_ro(slots[index].axis.w))) {
        let fb_n = textureLoad(flux_b_in, at + vec2<i32>(0, -1), 0);
        in_n = vec3<f32>(unpack_uf16x2(fb_n.x), unpack_uf16(fb_n.y & 0xFFFFu));
    }
    let w2 = bitcast<f32>(fb_me.w);
    let pigment = max((c0.yzw - (out_e + out_w + out_s + out_n)) + (in_w + in_e + in_n + in_s), vec3<f32>(0.0));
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
    }
    workgroupBarrier();
    let culled = (atomicLoad(&wg_state) & 2u) != 0u;
    if !culled {
        let bx = i32((lane & 7u) * 8u);
        let by = i32((lane >> 3u) * 8u);
        let base = origin(index);
        var max_ch = 0u;
        var max_w = 0u;
        var ef = 0u;
        var bf = 0u;
        var rd = 0u;
        var td = 0u;
        var dry_bits = 0u;
        for (var dy = 0; dy < 8; dy += 1) {
            let y = by + dy;
            for (var dx = 0; dx < 8; dx += 1) {
                let x = bx + dx;
                let p = textureLoad(act_r32_in, base + vec2<i32>(x, y), 0).x;
                if p == 0u { continue; }
                let ch = p & 0xFFFFu;
                let w11 = (p >> 16u) & 0x7FFu;
                max_ch = max(max_ch, ch);
                max_w = max(max_w, w11);
                let loc = vec2<i32>(x, y);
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
        }
    }
}

fn joins(pixel: vec2<i32>, first: vec2<i32>, c: f32, wx: f32, wy: f32, height: f32, scale: f32) -> u32 {
    let o = abs(2.0 * vec2<f32>(pixel) - 3.0) / 8.0;
    let wp = c + (o.x * (wx - c) + o.y * (wy - c));
    return u32(wp * scale + 0.5 * (height - 0.5) > 1.0 && in_document(first + pixel)) << u32(pixel.y * 4 + pixel.x);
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
            let first = global_cell(index, local) * 4;
            let lo_w = min(c, min(min(e, n), min(w, s)));
            if lo_w >= 0.35 && brush_selection.info.y == 0u && in_document(first + 3) {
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
                            out = (out & ~(3u << shift)) | (max((out >> shift) & 3u, selected_level(first + vec2<i32>(i32(bit % 4u), i32(bit / 4u)))) << shift);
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
        words[i] = atomicExchange(&brush_delta[entry * SUM_LIMBS + i], 0u);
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
    let hw_neg = rb * (elong_s * tp + (1.0 - elong_s) * sqrt(max(1.0 - s_neg * s_neg, 0.0))) + 0.3;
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
    let hw_neg = rb * (elong_s * tp + (1.0 - elong_s) * sqrt(max(1.0 - s_neg * s_neg, 0.0))) + 0.3;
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

fn eval_dab_shape(bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, bump: f32) -> vec2<f32> {
    let tip_shape = u32(round(brush_records[bslot].aux_p.z));
    let press = dabs[dab_idx].geom.w;
    let sharp = brush_records[bslot].phys.w;
    if tip_shape == 0u {
        return round_teardrop(
            cell_pos - dabs[dab_idx].pos.xy, dabs[dab_idx].dir.xy,
            dabs[dab_idx].geom.x, dabs[dab_idx].geom.y, dabs[dab_idx].geom.z,
            press, bump, sharp,
        );
    }
    let rxy = cell_pos - dabs[dab_idx].pos.zw;
    let r_brush = brush_records[bslot].phys.x;
    let press_gate = min(press * 4.0, 1.0);
    var dist = 2.0;
    if tip_shape == 1u {
        let chisel = dabs[dab_idx].chisel.xy;
        let across = dot(rxy, chisel) / max(1.3 * r_brush * (0.6 + 0.4 * press), 0.25);
        let thick = (-rxy.x * chisel.y + rxy.y * chisel.x) / max(0.28 * r_brush * (0.6 + 0.6 * press), 0.25);
        let a2 = across * across;
        let t2 = thick * thick;
        dist = sqrt(sqrt(a2 * a2 + t2 * t2));
    } else if tip_shape == 2u {
        dist = length(rxy) / max(1.35 * r_brush * (0.7 + 0.3 * press), 0.25);
    } else if tip_shape == 3u {
        let axis = dabs[dab_idx].dir.xy;
        let u = dot(rxy, axis);
        let t = -rxy.x * axis.y + rxy.y * axis.x;
        let half_l = max(1.2 * r_brush, 0.5);
        let hw = max(0.35 * r_brush * (0.5 + 0.5 * press), 0.25);
        dist = length(vec2<f32>((u + 0.8 * r_brush) / half_l, t / hw));
    } else {
        let chisel = dabs[dab_idx].chisel.xy;
        let across = dot(rxy, chisel) / max(1.1 * r_brush * (0.6 + 0.4 * press), 0.25);
        let thick = (-rxy.x * chisel.y + rxy.y * chisel.x) / max(0.45 * r_brush * (0.6 + 0.6 * press), 0.25);
        let aa = abs(across);
        let tt = abs(thick);
        let s25 = aa * aa * sqrt(aa) + tt * tt * sqrt(tt);
        dist = select(0.0, pow(s25, 0.4), s25 > 0.0);
    }
    let a = clamp((1.0 - dist + bump) * sharp, 0.0, 1.0) * press_gate;
    return vec2<f32>(a, a);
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
    let whole = in_document(global * 4) && in_document(global * 4 + 3);
    if unselected && whole { return 1.0; }
    var sum_l = 0u;
    for (var p = 0; p < 16; p += 1) {
        let px = global * 4 + vec2<i32>(p % 4, p / 4);
        if in_document(px) {
            sum_l += select(selected_level(px), 3u, unselected);
        }
    }
    return f32(sum_l) / 48.0;
}

fn eval_sel_mask(global: vec2<i32>) -> u32 {
    let unselected = brush_selection.info.y == 0u;
    let whole = in_document(global * 4) && in_document(global * 4 + 3);
    if unselected && whole { return 0xFFFFFFFFu; }
    var mask = 0u;
    for (var p = 0; p < 16; p += 1) {
        let px = global * 4 + vec2<i32>(p % 4, p / 4);
        if in_document(px) {
            mask |= select(selected_level(px), 3u, unselected) << (2u * u32(p));
        }
    }
    return mask;
}

fn eval_dab_ridge_shear(
    bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, a_sel: f32, sel_frac: f32,
    w_h: f32, c_h: f32, dep_w: f32,
) -> vec4<f32> {
    let speed = dabs[dab_idx].motion.x;
    if speed <= 1e-3 { return vec4<f32>(0.0); }
    let rxc = cell_pos - dabs[dab_idx].pos.xy;
    let axis = dabs[dab_idx].dir.xy;
    let rb_s = max(dabs[dab_idx].geom.x, 1.0);
    let lp = dabs[dab_idx].geom.y;
    let lat = (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let u_loc = dot(rxc, axis);
    let travel = dabs[dab_idx].motion.y;
    let exposure = dabs[dab_idx].rate.w;
    let film_h = max(w_h - c_h, 0.0);
    var v_ridge = vec2<f32>(0.0);
    var d_shear = vec2<f32>(0.0);

    let shear_k = brush_records[bslot].dyn_p.y;
    if shear_k > 0.0 && a_sel > 0.0 {
        let ell = lat * rb_s;
        let tc = brush_records[bslot].tr_c03;
        let tg = brush_records[bslot].tr_g03;
        let tp = brush_records[bslot].tr_p03;
        let brush_sat = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6) * 2.0 * (0.45 + 0.55 * dabs[dab_idx].geom.w);
        let pickup = smoothstep(0.0, 0.5, w_h / c_h - brush_sat);
        let width = mix(0.6, max(0.6, 0.55 * rb_s), pickup);
        var hair = 0.0;
        for (var k = 0; k < 4; k += 1) {
            let ck = (tc[k] + 0.08 * sin(0.05 * travel + tp[k])) * rb_s;
            hair += tg[k] * exp(-abs(ell - ck) / width);
        }
        let t45a = brush_records[bslot].tr_45_a;
        let t45b = brush_records[bslot].tr_45_b;
        let c4 = (t45a.x + 0.08 * sin(0.05 * travel + t45b.x)) * rb_s;
        let c5 = (t45a.y + 0.08 * sin(0.05 * travel + t45b.y)) * rb_s;
        hair += t45a.z * exp(-abs(ell - c4) / width) + t45a.w * exp(-abs(ell - c5) / width);
        hair = min(hair * (0.6 / width), 1.0);
        let mob = smoothstep(0.3, 1.0, w_h / c_h) * (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h));
        d_shear = (0.35 * shear_k * min(4.0 * speed, 3.0) * a_sel * mob * hair * exposure) * dabs[dab_idx].dir.zw;
    }

    let ridge_k = brush_records[bslot].dyn_p.x;
    if ridge_k > 0.0 {
        let uu = clamp(abs(lat) / 1.15, 0.0, 1.0);
        let mid = 0.5 * (0.85 * rb_s - lp);
        let half_e = max(0.5 * (0.85 * rb_s + lp), 1e-6);
        let env = clamp(1.0 - ((u_loc - mid) / half_e) * ((u_loc - mid) / half_e), 0.0, 1.0);
        if env > 0.0 && uu > 0.0 && uu < 1.0 {
            let along = (travel + u_loc) / (2.0 * rb_s);
            let turn_bias = dabs[dab_idx].motion.z;
            let press = dabs[dab_idx].geom.w;
            let sgn = select(-1.0, 1.0, lat >= 0.0);
            let side = sgn * 6.75 * uu * uu * (1.0 - uu)
                * (0.4 + 1.2 * vnoise(2.0 * lat + 5.0, 1.5 * along + brush_records[bslot].dyn_p.w, 0.0))
                * (1.0 + 0.35 * lat * turn_bias);
            let bsat_nom = (brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6)) * 2.0 * (0.45 + 0.55 * press);
            let ext_now = max(dep_w, min(w_h / c_h, 2.0));
            let wet_r = smoothstep(0.4, 1.0, w_h / c_h) * (1.0 - smoothstep(0.15, 0.55, film_h))
                * smoothstep(-0.2, 0.1, bsat_nom - w_h / c_h) * 1.5 * smoothstep(0.25, 0.45, ext_now - w_h / c_h);
            let mag = 0.8 * ridge_k * min(speed / 0.5, 1.0) * press * wet_r * env * side * exposure * sel_frac;
            v_ridge = mag * vec2<f32>(-axis.y, axis.x);
        }
    }
    return vec4<f32>(v_ridge, d_shear);
}

@compute @workgroup_size(8, 8)
fn dab_fields(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let edges = rim(local);
    if !wg_dabs_hit(index, group.xy) {
        for (var copy = 0; copy < 4; copy += 1) {
            if reaches(edges, copy) { textureStore(flux_a_out, copy_at(index, local, edges, copy), vec4<u32>(0u)); }
        }
        return;
    }
    let bslot = dab_meta.x;
    let global = global_cell(index, local);
    let lword = textureLoad(link, at, 0).x;
    var v_ridge = vec2<f32>(0.0);
    var d_shear = vec2<f32>(0.0);
    if (lword & LINK_ADMITTED) != 0u {
        let sel_frac = eval_sel_frac(global);
        if sel_frac > 0.0 {
            let cell_pos = vec2<f32>(global);
            let p_cell = height_of(lword);
            let c_h = capacity(p_cell);
            let w_h = textureLoad(state_in, at, 0).x;
            let dep_w = textureLoad(dep_in, at, 0).w;
            let bxy = cell_pos / max(brush_records[bslot].char_p.w, 0.5);
            let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
            for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
                if dabs[i].rate.z <= 0.0 || dabs[i].motion.x <= 1e-3 || length(cell_pos - dabs[i].pos.xy) > dabs[i].chisel.z { continue; }
                let bump = 0.15 * (p_cell - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * dabs[i].geom.w) * (blot - 0.5);
                let a = eval_dab_shape(bslot, i, cell_pos, bump).x;
                let rs = eval_dab_ridge_shear(bslot, i, cell_pos, a * sel_frac, sel_frac, w_h, c_h, dep_w);
                v_ridge += rs.xy;
                d_shear += rs.zw;
            }
        }
    }
    let fa = bitcast<vec4<u32>>(vec4<f32>(v_ridge, d_shear));
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(flux_a_out, copy_at(index, local, edges, copy), fa); }
    }
}

fn eval_streak_f(bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, w_h: f32, c_h: f32, blot: f32) -> f32 {
    let rxc = cell_pos - dabs[dab_idx].pos.xy;
    let axis = dabs[dab_idx].dir.xy;
    let rb_s = max(dabs[dab_idx].geom.x, 1.0);
    let lat = (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let u_loc = dot(rxc, axis);
    let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * (4.0 / 128.0);
    let along = (dabs[dab_idx].motion.y + u_loc) / (2.0 * rb_s);
    let nib = u_loc / max(dabs[dab_idx].geom.y + 0.85 * rb_s, 1.0);
    let cseed = brush_records[bslot].dyn_p.z;
    let strand_y = clamp(lat, -1.0, 1.0) - 0.5 * dabs[dab_idx].motion.z * nib * nib + 0.25 * (vnoise(0.3 * along, 0.37 * cseed, 0.0) - 0.5);
    let bristle = vnoise((strand_y * 0.5 + 0.5) * strands, 0.08 * along * strands + cseed, 0.0);
    let film_h = max(w_h - c_h, 0.0);
    let g_char = (1.0 - 0.75 * smoothstep(0.3, 0.8, film_h)) * (0.35 + 0.65 * smoothstep(0.0, 0.5, w_h / c_h));
    return 1.0 + 0.25 * brush_records[bslot].char_p.x * g_char * (2.0 * (0.6 * bristle + 0.4 * blot) - 1.0);
}

struct DryTooth { transfer: f32, coverage: f32 }

fn eval_dry_tooth(bslot: u32, dab_idx: u32, cell_pos: vec2<f32>, link_word: u32, db: f32) -> DryTooth {
    let rxc = cell_pos - dabs[dab_idx].pos.xy;
    let axis = dabs[dab_idx].dir.xy;
    let rb_s = max(dabs[dab_idx].geom.x, 1.0);
    let lat = (-rxc.x * axis.y + rxc.y * axis.x) / rb_s;
    let strands = brush_records[bslot].char_p.y * 2.0 * rb_s * (4.0 / 128.0);
    let along = (dabs[dab_idx].motion.y + dot(rxc, axis)) / (2.0 * rb_s);
    let dry_var = vnoise((clamp(lat, -1.0, 1.0) * 0.5 + 0.5) * strands, 0.08 * along * strands + brush_records[bslot].aux_p.x, 0.0);
    let thr = 0.45 + 0.27 * db - 0.2 * dabs[dab_idx].geom.w;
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

fn contact_width(bslot: u32, i: u32) -> f32 {
    let r = brush_records[bslot].phys.x;
    let p = dabs[i].geom.w;
    switch u32(round(brush_records[bslot].aux_p.z)) {
        case 1u: { return 0.28 * r * (0.6 + 0.6 * p); }
        case 2u: { return 1.35 * r * (0.7 + 0.3 * p); }
        case 3u: { return 0.35 * r * (0.5 + 0.5 * p); }
        case 4u: { return 0.45 * r * (0.6 + 0.6 * p); }
        default: { return dabs[i].geom.x; }
    }
}

fn swept_shape(bslot: u32, i: u32, pixel: vec2<f32>, bump: f32, sweep: vec2<f32>, half_width: f32) -> vec3<f32> {
    let distance = length(sweep);
    if distance <= 0.5 * max(half_width, 0.25) {
        let mid = eval_dab_shape(bslot, i, pixel + 0.5 * sweep, bump);
        return vec3<f32>(mid, mid.x);
    }
    let kind = u32(round(brush_records[bslot].aux_p.z));
    var centre = select(dabs[i].pos.zw, dabs[i].pos.xy, kind == 0u);
    let r = brush_records[bslot].phys.x;
    if kind == 3u { centre -= 0.8 * r * dabs[i].dir.xy; }
    let bound = select(1.4 * r, length(vec2<f32>(dabs[i].geom.x + 0.3, dabs[i].geom.y)), kind == 0u);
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
        let a = eval_dab_shape(bslot, i, pixel + (lo + (f32(k) + 0.5) * step) * direction, bump);
        sum += a;
        peak = max(peak, a.x);
    }
    return vec3<f32>(sum * (step / distance), peak);
}

fn dab_contact(bslot: u32, i: u32, cell_pos: vec2<f32>, lword: u32, blot: f32, water: f32) -> Contact {
    let opening = brush_records[bslot].open_wp;
    let press = dabs[i].geom.w;
    let bump = 0.15 * (height_of(lword) - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
    let sweep = vec2<f32>(dabs[i].motion.w, dabs[i].abs_col.w);
    let half_width = contact_width(bslot, i);
    let sample_weight = 1.0 - smoothstep(1.5, 3.0, half_width);
    let compact_tip = 1.0 - smoothstep(3.0, 4.0, brush_records[bslot].phys.x);
    let thin_contact = 1.0 - smoothstep(1.5, 2.0, 2.0 * half_width);
    let native_weight = min(sample_weight, max(compact_tip, thin_contact));
    var shape = swept_shape(bslot, i, cell_pos, bump, sweep, half_width).xy;
    var pixels = 0u;
    let load = opening.x / max(brush_records[bslot].tip_cap.w, 1e-6);
    let fast = 1.0 - min(1.0, dabs[i].rate.w / max(abs(dabs[i].rate.x), 1e-9));
    var tooth_mask = 1.0;
    var tooth_coverage = 0.0;
    if water <= WET && (load < 0.4 || fast > 0.0) && dot(brush_records[bslot].open_stock.xyz * dabs[i].abs_col.xyz + opening.yzw, vec3<f32>(1.0)) > 1e-9 {
        let dry = 1.0 - smoothstep(0.15, 0.4, load);
        let tooth = eval_dry_tooth(bslot, i, cell_pos, lword, dry);
        tooth_mask = 1.0 - max(dry, 0.2 * fast) * (1.0 - tooth.transfer);
        tooth_coverage = select(0.0, tooth.coverage, load < 0.4);
    }
    if sample_weight > 0.0 && tooth_mask > 0.0 {
        let selection = eval_sel_mask(vec2<i32>(cell_pos));
        var sum = vec2<f32>(0.0);
        var selected = 0.0;
        for (var bit = 0u; bit < 16u; bit++) {
            let level = (selection >> (2u * bit)) & 3u;
            if level == 0u { continue; }
            let offset = (vec2<f32>(f32(bit & 3u), f32(bit >> 2u)) - 1.5) * 0.25;
            let pos = cell_pos + offset;
            let contact = swept_shape(bslot, i, pos, bump, sweep, half_width);
            let weight = f32(level);
            sum += contact.xy * weight;
            selected += weight;
            let covered = contact.z * native_weight;
            pixels |= u32(round(covered * weight)) << (2u * bit);
        }
        shape = mix(shape, sum / max(selected, 1.0), sample_weight);
    }
    return Contact(vec3<f32>(shape * tooth_mask, shape.x * tooth_coverage), pixels);
}

fn dab_water_exchange(bslot: u32, i: u32, cell_pos: vec2<f32>, p_cell: f32, blot: f32, w: f32, c_h: f32,
    sel_frac: f32, shape: vec2<f32>, profile: f32) -> f32 {
    let load = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6);
    let press = dabs[i].geom.w;
    let full_sat = load * 2.0 * (0.45 + 0.55 * press);
    let delta = full_sat * (0.55 + 0.45 * profile) - w / c_h;
    let a_sel = shape.x * sel_frac;
    let exposure = dabs[i].rate.w;
    let rate_e = dabs[i].rate.z * exposure;
    var q = rate_e * c_h * min(full_sat - w / c_h, 0.0) * a_sel * brush_records[bslot].phys.y;
    if delta > 0.0 {
        let r = clamp(dabs[i].rate.z * shape.y * sel_frac, 0.0, 1.0);
        let e = abs(dabs[i].rate.x);
        var fraction = 0.0;
        if e > 0.0 {
            if e == 1.0 { fraction = r; }
            else if r < 1e-5 && e * r < 1e-4 { fraction = e * r; }
            else { fraction = 1.0 - pow(1.0 - r, e); }
        }
        q = c_h * delta * fraction;
    }
    let film_h = max(w - c_h, 0.0);
    if full_sat < w / c_h {
        let sub_t = clamp((w / c_h - full_sat) / 0.5, 0.0, 1.0);
        q -= 0.5 * exposure * a_sel * film_h * sub_t;
        if load * 2.0 < 1.0 && film_h > 0.0 {
            let bump = 0.15 * (p_cell - 0.5) + brush_records[bslot].char_p.z * (1.5 - 0.5 * press) * (blot - 0.5);
            let lin = clamp(1.0 - round_teardrop_dist(cell_pos - dabs[i].pos.xy, dabs[i].dir.xy, dabs[i].geom.x * 2.1, dabs[i].geom.y * 2.1, dabs[i].geom.z) + bump, 0.0, 1.0);
            let st = smoothstep(0.0, 1.0, lin);
            q -= exposure * clamp(st * sqrt(st) - shape.x, 0.0, 1.0) * sel_frac * film_h * sub_t;
        }
    }
    if dabs[i].rate.x < 0.0 && q < 0.0 {
        q *= smoothstep(0.3, 0.7, press / max(dabs[i].rate.y, 1e-6));
    }
    return max(q, -0.5 * w);
}

fn within_dab(i: u32, pos: vec2<f32>) -> bool {
    return dabs[i].rate.z > 0.0 && length(pos - dabs[i].pos.xy) <= dabs[i].chisel.z;
}

@compute @workgroup_size(8, 8)
fn dab_rel_max(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let bslot = batch_index.x;
    let i = batch_index.z;
    let loaded = brush_records[bslot].open_wp.x / max(brush_records[bslot].tip_cap.w, 1e-6) >= 0.4;
    if loaded && i > 0u { return; }
    let index = dispatched(group.z);
    if !wg_dabs_hit(index, group.xy) { return; }
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let lword = textureLoad(link, at, 0).x;
    if (lword & LINK_ADMITTED) == 0u { return; }
    let global = global_cell(index, local);
    let sel_frac = eval_sel_frac(global);
    if sel_frac <= 0.0 { return; }
    let pos = vec2<f32>(global);
    let p = height_of(lword);
    let bxy = pos / max(brush_records[bslot].char_p.w, 0.5);
    let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
    var w = 0.0;
    if !loaded {
        w = textureLoad(state_in, at, 0).x;
        if i > 0u && within_dab(i - 1u, pos) {
            let prev = i - 1u;
            let sh = dab_contact(bslot, prev, pos, lword, blot, w).shape.xy;
            let peak = bitcast<f32>(atomicLoad(&rel_max_rw[prev]));
            let profile = clamp(sh.y / max(peak, 1e-9), 0.0, 1.0);
            w = max(w + dab_water_exchange(bslot, prev, pos, p, blot, w, capacity(p), sel_frac, sh, profile), 0.0);
        }
        if i + 1u < arrayLength(&dabs) { textureStore(state_out, at, vec4<f32>(w, 0.0, 0.0, 0.0)); }
    }
    let end = select(i + 1u, arrayLength(&dabs), loaded);
    for (var j = i; j < end; j += 1u) {
        if within_dab(j, pos) {
            let bits = bitcast<u32>(dab_contact(bslot, j, pos, lword, blot, w).shape.y);
            if bits > atomicLoad(&rel_max_rw[j]) { atomicMax(&rel_max_rw[j], bits); }
        }
    }
}

@compute @workgroup_size(64)
fn dab_patch_rel_max(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i < arrayLength(&dabs_rw) {
        dabs_rw[i].chisel.w = bitcast<f32>(rel_max_ro[i]);
    }
}

@compute @workgroup_size(8, 8)
fn dab_belly_demand(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    let bslot = dab_meta.x;
    let hit = wg_dabs_hit(index, group.xy);
    var req_w_out = 0.0;
    var req_w_in = 0.0;
    var req_alpha_q = 0.0;
    if hit {
        let local = vec2<i32>(id.xy);
        let at = padded(index) + local;
        let global = global_cell(index, local);
        let lword = textureLoad(link, at, 0).x;
        if (lword & LINK_ADMITTED) != 0u {
            let sel_frac = eval_sel_frac(global);
            if sel_frac > 0.0 {
                let cell_pos = vec2<f32>(global);
                let p_cell = height_of(lword);
                let c_h = capacity(p_cell);
                let wb = brush_records[bslot].open_wp.x;
                let bxy = cell_pos / max(brush_records[bslot].char_p.w, 0.5);
                let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
                var w_sim = textureLoad(state_in, at, 0).x;
                for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
                    if dabs[i].rate.z <= 0.0 || length(cell_pos - dabs[i].pos.xy) > dabs[i].chisel.z { continue; }
                    let sample = dab_contact(bslot, i, cell_pos, lword, blot, w_sim);
                    let contact = sample.shape;
                    let profile = clamp(contact.y / max(dabs[i].chisel.w, 1e-9), 0.0, 1.0);
                    let q = dab_water_exchange(bslot, i, cell_pos, p_cell, blot, w_sim, c_h, sel_frac, contact.xy, profile);
                    let q_out = max(q, 0.0);
                    let q_in = max(-q, 0.0);
                    let q_rich = q_out * (0.6 + 0.8 * profile);
                    let streak_f = eval_streak_f(bslot, i, cell_pos, w_sim, c_h, blot);
                    req_w_out += q_out;
                    req_w_in += q_in;
                    if wb > 1e-9 {
                        req_alpha_q += (q_rich * streak_f) / wb;
                    }
                    w_sim = max(w_sim + q_out - q_in, 0.0);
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
    if lane == 0u && hit {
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

@compute @workgroup_size(1)
fn dab_belly_budget() {
    let bslot = dab_meta.x;
    let base = bslot * BRUSH_SUMS;
    let tot_w_out = take_brush_sum(base + 0u);
    let tot_w_in = take_brush_sum(base + 1u);
    let tot_alpha_q = take_brush_sum(base + 2u);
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
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let bslot = dab_meta.x;
    let hit = wg_dabs_hit(index, group.xy);

    var flags_bits = 0u;
    wg_b0[lane] = vec4<f32>(0.0);
    var dry_cov = 0.0;
    var pixels = 0u;
    wg_dw[lane] = 0.0;
    wg_dp[lane] = vec3<f32>(0.0);
    wg_dpt[lane] = vec3<f32>(0.0, 1.0, 0.0);

    if hit {
        let at0 = padded(index) + local;
        let lword = textureLoad(link, at0, 0).x;
        if (lword & LINK_ADMITTED) != 0u {
            let global = global_cell(index, local);
            let sel_frac = eval_sel_frac(global);
            if sel_frac > 0.0 {
                let cell_pos = vec2<f32>(global);
                let p_cell = height_of(lword);
                let st_init = textureLoad(state_in, at0, 0);
                wg_b0[lane] = st_init;
                var w_sim = st_init.x;
                let bxy = cell_pos / max(brush_records[bslot].char_p.w, 0.5);
                let blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);
                for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
                    if dabs[i].rate.z <= 0.0 || length(cell_pos - dabs[i].pos.xy) > dabs[i].chisel.z { continue; }
                    flags_bits |= 4u;
                    let wb = brush_records[bslot].open_wp.x;
                    let c_h = capacity(p_cell);
                    let sample = dab_contact(bslot, i, cell_pos, lword, blot, w_sim);
                    let contact = sample.shape;
                    let profile = clamp(contact.y / max(dabs[i].chisel.w, 1e-9), 0.0, 1.0);
                    let q = dab_water_exchange(bslot, i, cell_pos, p_cell, blot, w_sim, c_h, sel_frac, contact.xy, profile);
                    let q_out = max(q, 0.0);
                    let q_in = max(-q, 0.0);
                    let a_sel = contact.x * sel_frac;
                    let tooth = contact.z;
                    let q_rich = q_out * (0.6 + 0.8 * profile);
                    let streak_f = eval_streak_f(bslot, i, cell_pos, w_sim, c_h, blot);
                    w_sim = max(w_sim + q_out - q_in, 0.0);

                    let bgt = brush_records[bslot].budget;
                    let st_cur = wg_b0[lane];
                    let w_cur = st_cur.x;
                    let q_out_app = bgt.x * q_out;
                    let q_in_app = min(bgt.y * q_in, 0.5 * w_cur);
                    let film_cur = max(w_cur - c_h, 0.0);
                    let q_film_app = min(q_in_app, film_cur);
                    let frac_app = min((q_film_app + 0.4 * (q_in_app - q_film_app)) / max(w_cur, 1e-9), 0.95);
                    wg_dpt[lane].y *= (1.0 - min(0.35 * q_in_app / max(w_cur, 1e-9), 0.95));
                    if q_out_app > 0.0 { pixels = raise_word(pixels, sample.pixels); }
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
                    let pb_eff = brush_records[bslot].stock_budget.xyz * dabs[i].abs_col.xyz + brush_records[bslot].pickup_budget.xyz;
                    wg_b0[lane] = vec4<f32>(w1, max(st_cur.yzw - from_s + alpha_app * pb_eff, vec3<f32>(0.0)));
                    wg_dp[lane] += from_s;
                    wg_dpt[lane].x += alpha_app;
                }
            }
        }
    }

    let at = padded(index) + local;
    var dw_acc = 0.0;
    if (flags_bits & 4u) != 0u {
        let st_out = wg_b0[lane];
        let st0_w = textureLoad(state_in, at, 0).x;
        dw_acc = st0_w - st_out.x;
        let dp0 = textureLoad(dep_in, at, 0);
        let p_c = height_of(textureLoad(link, at, 0).x);
        let ext_w = max(dp0.w, min(wg_dpt[lane].z / capacity(p_c), 2.0));
        let dep_out_xyz = dp0.xyz * wg_dpt[lane].y;
        wg_dp[lane] = (wg_dp[lane] + (dp0.xyz - dep_out_xyz)) - wg_dpt[lane].x * brush_records[bslot].pickup_budget.xyz;
        let dep_out_v = vec4<f32>(dep_out_xyz, ext_w);
        let old_hold = textureLoad(hold_in, at, 0).x;
        let old_contact = textureLoad(dry_cov_in, at, 0).xy;
        let old_dry = bitcast<f32>(old_contact.x);
        pixels = raise_word(old_contact.y, pixels);
        let coverage_changed = dry_cov > old_dry || pixels != old_contact.y;
        let dry_bits = bitcast<u32>(max(old_dry, dry_cov)) | select(0u, 0x80000000u, coverage_changed);
        let hold_bits = bitcast<u32>(max(old_hold, wg_dw[lane])) | ((flags_bits & 1u) << 31u);
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(state_out, dst, st_out);
            textureStore(dep_out, dst, dep_out_v);
        }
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
    if lane == 0u && hit {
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
}

@compute @workgroup_size(8, 8)
fn dab_tip_demand(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    let bslot = dab_meta.x;
    let hit = wg_dabs_hit(index, group.xy);
    var req_ts = vec3<f32>(0.0);
    var req_ptp = vec3<f32>(0.0);
    if hit {
        let local = vec2<i32>(id.xy);
        let at = padded(index) + local;
        let global = global_cell(index, local);
        let lword = textureLoad(link, at, 0).x;
        if (lword & LINK_ADMITTED) != 0u {
            let sel_frac = eval_sel_frac(global);
            let st0 = textureLoad(state_in, at, 0);
            if sel_frac > 0.0 && st0.x > 1e-6 {
                let cell_pos = vec2<f32>(global);
                let p_cell = height_of(lword);
                let c_h = capacity(p_cell);
                let film1 = max(st0.x - c_h, 0.0);
                let wb = brush_records[bslot].open_wp.x;
                let cap_b = max(brush_records[bslot].tip_cap.w, 1e-6);
                let r_b = brush_records[bslot].phys.x;
                let vt = max(3.0 * r_b * r_b, 1e-6);
                let tip_stock = brush_records[bslot].open_tip_stock.xyz;
                let pt_pick = brush_records[bslot].open_pt.xyz;
                let depth = film1 + 0.12 * min((wb / cap_b) / 0.7, 1.0) * min(st0.x, c_h);
                let wet_gate = 0.25 + 0.75 * clamp(film1 / 0.3, 0.0, 1.0);
                let bump_paper = 0.15 * (p_cell - 0.5);
                var s_sim = st0.yzw;
                for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
                    if dabs[i].rate.z <= 0.0 || length(cell_pos - dabs[i].pos.xy) > dabs[i].chisel.z { continue; }
                    let a_tip = round_teardrop(
                        cell_pos - dabs[i].pos.xy, dabs[i].dir.xy, dabs[i].geom.x, dabs[i].geom.y,
                        dabs[i].geom.z, dabs[i].geom.w, bump_paper, 4.0,
                    ).x * sel_frac;
                    if a_tip <= 0.0 { continue; }
                    let abs_i = dabs[i].abs_col.xyz;
                    let pt_eff = tip_stock * abs_i + pt_pick;
                    let ct = pt_eff / vt;
                    let flux_raw = (0.3 * dabs[i].rate.w * a_tip * min(depth, 0.6) * wet_gate) * (ct - s_sim / st0.x);
                    let flux = max(flux_raw, -0.5 * s_sim);
                    let pos_f = max(flux, vec3<f32>(0.0));
                    let fraction = pos_f / select(vec3<f32>(1.0), pt_eff, pt_eff > vec3<f32>(0.0));
                    req_ts += select(vec3<f32>(0.0), fraction * tip_stock, abs_i > vec3<f32>(0.0));
                    req_ptp += fraction * pt_pick;
                    s_sim = max(s_sim + flux, vec3<f32>(0.0));
                }
            }
        }
    }
    wg_dp[lane] = req_ts;
    wg_dpt[lane] = req_ptp;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane] += wg_dpt[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u && hit {
        let base = bslot * BRUSH_SUMS;
        add_brush_sum(base + 7u, wg_dp[0].x);
        add_brush_sum(base + 8u, wg_dp[0].y);
        add_brush_sum(base + 9u, wg_dp[0].z);
        add_brush_sum(base + 10u, wg_dpt[0].x);
        add_brush_sum(base + 11u, wg_dpt[0].y);
        add_brush_sum(base + 12u, wg_dpt[0].z);
    }
}

@compute @workgroup_size(1)
fn dab_tip_budget() {
    let bslot = dab_meta.x;
    let base = bslot * BRUSH_SUMS;
    let tot_ts = vec3<f32>(
        take_brush_sum(base + 7u),
        take_brush_sum(base + 8u),
        take_brush_sum(base + 9u),
    );
    let tot_ptp = vec3<f32>(
        take_brush_sum(base + 10u),
        take_brush_sum(base + 11u),
        take_brush_sum(base + 12u),
    );
    let ts = max(brush_records_rw[bslot].tip_stock.xyz, vec3<f32>(0.0));
    let ptp = max(brush_records_rw[bslot].tip_cap.xyz, vec3<f32>(0.0));
    brush_records_rw[bslot].stock_budget = vec4<f32>(source_allowance(ts, tot_ts), 0.0);
    brush_records_rw[bslot].pickup_budget = vec4<f32>(source_allowance(ptp, tot_ptp), 0.0);
}

@compute @workgroup_size(8, 8)
fn dab_tip(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    let bslot = dab_meta.x;
    let hit = wg_dabs_hit(index, group.xy);
    var d_ts_acc = vec3<f32>(0.0);
    var d_ptp_acc = vec3<f32>(0.0);
    if hit {
        let local = vec2<i32>(id.xy);
        let at = padded(index) + local;
        let global = global_cell(index, local);
        let lword = textureLoad(link, at, 0).x;
        if (lword & LINK_ADMITTED) != 0u {
            let sel_frac = eval_sel_frac(global);
            let st0 = textureLoad(state_in, at, 0);
            if sel_frac > 0.0 && st0.x > 1e-6 {
                let cell_pos = vec2<f32>(global);
                let p_cell = height_of(lword);
                let c_h = capacity(p_cell);
                let film1 = max(st0.x - c_h, 0.0);
                let wb = brush_records[bslot].open_wp.x;
                let cap_b = max(brush_records[bslot].tip_cap.w, 1e-6);
                let r_b = brush_records[bslot].phys.x;
                let vt = max(3.0 * r_b * r_b, 1e-6);
                let tip_stock = brush_records[bslot].open_tip_stock.xyz;
                let pt_pick = brush_records[bslot].open_pt.xyz;
                let depth = film1 + 0.12 * min((wb / cap_b) / 0.7, 1.0) * min(st0.x, c_h);
                let wet_gate = 0.25 + 0.75 * clamp(film1 / 0.3, 0.0, 1.0);
                let bump_paper = 0.15 * (p_cell - 0.5);
                var s_sim = st0.yzw;
                var s = st0.yzw;
                var changed = false;
                for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
                    if dabs[i].rate.z <= 0.0 || length(cell_pos - dabs[i].pos.xy) > dabs[i].chisel.z { continue; }
                    let a_tip = round_teardrop(
                        cell_pos - dabs[i].pos.xy, dabs[i].dir.xy, dabs[i].geom.x, dabs[i].geom.y,
                        dabs[i].geom.z, dabs[i].geom.w, bump_paper, 4.0,
                    ).x * sel_frac;
                    if a_tip <= 0.0 { continue; }
                    let abs_i = dabs[i].abs_col.xyz;
                    let pt_eff = tip_stock * abs_i + pt_pick;
                    let ct = pt_eff / vt;
                    let flux_raw = (0.3 * dabs[i].rate.w * a_tip * min(depth, 0.6) * wet_gate) * (ct - s_sim / st0.x);
                    let flux = max(flux_raw, -0.5 * s_sim);
                    s_sim = max(s_sim + flux, vec3<f32>(0.0));
                    let fraction = max(flux, vec3<f32>(0.0)) / select(vec3<f32>(1.0), pt_eff, pt_eff > vec3<f32>(0.0));
                    let stock_out = select(vec3<f32>(0.0), fraction * tip_stock * brush_records[bslot].stock_budget.xyz, abs_i > vec3<f32>(0.0));
                    let pickup_out = fraction * pt_pick * brush_records[bslot].pickup_budget.xyz;
                    let pickup_in = min(max(-flux, vec3<f32>(0.0)), 0.5 * s);
                    s = (s - pickup_in) + stock_out * abs_i + pickup_out;
                    d_ts_acc -= stock_out;
                    d_ptp_acc += pickup_in - pickup_out;
                    changed = true;
                }
                if changed {
                    let out_v = vec4<f32>(st0.x, s);
                    let edges = rim(local);
                    for (var copy = 0; copy < 4; copy += 1) {
                        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
                    }
                }
            }
        }
    }
    wg_dp[lane] = d_ts_acc;
    wg_dpt[lane] = d_ptp_acc;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            wg_dp[lane] += wg_dp[lane + stride];
            wg_dpt[lane] += wg_dpt[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u && hit {
        let base = bslot * BRUSH_SUMS;
        add_brush_sum(base + 7u, wg_dp[0].x);
        add_brush_sum(base + 8u, wg_dp[0].y);
        add_brush_sum(base + 9u, wg_dp[0].z);
        add_brush_sum(base + 10u, wg_dpt[0].x);
        add_brush_sum(base + 11u, wg_dpt[0].y);
        add_brush_sum(base + 12u, wg_dpt[0].z);
    }
}

@compute @workgroup_size(8, 8)
fn dab_sync(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    if lane == 0u {
        atomicStore(&wg_state, 0u);
        atomicStore(&wg_topo, 0u);
    }
    workgroupBarrier();
    let local = vec2<i32>(id.xy);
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
        let scaled = select(vec4<f32>(st.x / 6.0), old_pops * (st.x / max(first_w, MOBILE)), kept);
        var pops = select(vec4<f32>(0.0), scaled, st.x >= MOBILE);
        let psum = sum4(pops);
        if psum > st.x { pops *= (st.x / psum) * 0.9999999; }
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(pops_out, dst, pops);
            textureStore(words_out, dst, vec4<u32>(word, 0u, 0u, 0u));
            textureStore(dry_cov_out, dst, vec4<u32>(fb.y & 0x7fffffffu, fb.z, 0u, 0u));
            textureStore(hold_out, dst, vec4<f32>(hold_v, 0.0, 0.0, 0.0));
        }
        let cap = capacity(height_of(textureLoad(link, at, 0).x));
        let cov0 = clamp(1.4 * max(dp0.w, min(first_w / cap, 2.0)), 0.0, 1.0);
        let cov1 = clamp(1.4 * max(dp.w, min(st.x / cap, 2.0)), 0.0, 1.0);
        if cov1 != cov0 || dry_changed {
            atomicOr(&wg_state, 1u | (border_flags(local) << 8u));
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
        let td = atomicLoad(&wg_topo);
        if (td & 1u) != 0u { mark_flag_plane(stride, index, (td >> 8u) & 255u); }
        let dw = td >> 16u;
        if dw != 0u {
            let dry_base = (2u + step_parity.x) * stride;
            atomicOr(&tile_flags[dry_base + index], dw);
        }
    }
}

@compute @workgroup_size(1)
fn dab_commit_brush() {
    let s = dab_meta.x;
    let base = s * BRUSH_SUMS;
    let dw = take_brush_sum(base + 0u);
    let d_pb_pick = vec3<f32>(
        take_brush_sum(base + 1u),
        take_brush_sum(base + 2u),
        take_brush_sum(base + 3u),
    );
    let d_stock = vec3<f32>(
        take_brush_sum(base + 4u),
        take_brush_sum(base + 5u),
        take_brush_sum(base + 6u),
    );
    let d_tip_stock = vec3<f32>(
        take_brush_sum(base + 7u),
        take_brush_sum(base + 8u),
        take_brush_sum(base + 9u),
    );
    let d_pt_pick = vec3<f32>(
        take_brush_sum(base + 10u),
        take_brush_sum(base + 11u),
        take_brush_sum(base + 12u),
    );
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
        brush_records_rw[s].open_pt = vec4<f32>(pt_fin, 0.0);
        brush_records_rw[s].open_tip_stock = ts_fin;
    }
}

@compute @workgroup_size(8, 8)
fn dab_ridge(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let me = textureLoad(state_in, at, 0);
    let lword = textureLoad(link, at, 0).x;
    let open = lword >> LINK_OPEN_SHIFT;
    let ridge_cap = bitcast<f32>(dab_meta.y);
    var s_out = me.yzw;
    if me.x > WET {
        let v_me = bitcast<vec2<f32>>(textureLoad(flux_a_in, at, 0).xy);
        var net = vec3<f32>(0.0);
        if (open & 1u) != 0u {
            let nb = textureLoad(state_in, at + vec2<i32>(1, 0), 0);
            if nb.x > WET {
                let v_nb = bitcast<vec2<f32>>(textureLoad(flux_a_in, at + vec2<i32>(1, 0), 0).xy);
                let q = clamp(0.5 * (v_me.x + v_nb.x), -ridge_cap, ridge_cap);
                net += select(q * nb.yzw, q * me.yzw, q > 0.0);
            }
        }
        if (open & 2u) != 0u {
            let nb = textureLoad(state_in, at + vec2<i32>(0, 1), 0);
            if nb.x > WET {
                let v_nb = bitcast<vec2<f32>>(textureLoad(flux_a_in, at + vec2<i32>(0, 1), 0).xy);
                let q = clamp(0.5 * (v_me.y + v_nb.y), -ridge_cap, ridge_cap);
                net += select(q * nb.yzw, q * me.yzw, q > 0.0);
            }
        }
        if (open & 4u) != 0u {
            let nb = textureLoad(state_in, at + vec2<i32>(-1, 0), 0);
            if nb.x > WET {
                let v_nb = bitcast<vec2<f32>>(textureLoad(flux_a_in, at + vec2<i32>(-1, 0), 0).xy);
                let q = clamp(-0.5 * (v_me.x + v_nb.x), -ridge_cap, ridge_cap);
                net += select(q * nb.yzw, q * me.yzw, q > 0.0);
            }
        }
        if (open & 8u) != 0u {
            let nb = textureLoad(state_in, at + vec2<i32>(0, -1), 0);
            if nb.x > WET {
                let v_nb = bitcast<vec2<f32>>(textureLoad(flux_a_in, at + vec2<i32>(0, -1), 0).xy);
                let q = clamp(-0.5 * (v_me.y + v_nb.y), -ridge_cap, ridge_cap);
                net += select(q * nb.yzw, q * me.yzw, q > 0.0);
            }
        }
        s_out = max(me.yzw - net, vec3<f32>(0.0));
    }
    let out_v = vec4<f32>(me.x, s_out);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
    }
}

@compute @workgroup_size(8, 8)
fn dab_copy_state(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let st = textureLoad(state_in, padded(index) + local, 0);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), st); }
    }
}

fn shear_clamp_d(d: vec2<f32>) -> vec2<f32> {
    let m = length(d);
    return select(d, d * (16.0 / m), m > 16.0);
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

fn shear_sample_state(index: u32, hit: ShearHit, anchor_s: vec3<f32>) -> vec3<f32> {
    let tile_g = slots[index].tile * SLOT;
    let hi_l = max(doc_cells() - vec2<i32>(1), vec2<i32>(0)) - tile_g;
    let i0 = min(vec2<i32>(floor(hit.pos)), hi_l);
    let i1 = min(i0 + vec2<i32>(1), hi_l);
    let f = clamp(hit.pos - vec2<f32>(i0), vec2<f32>(0.0), vec2<f32>(1.0));
    let mask = shear_quad_mask(index, i0, i1, hit.anchor);
    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec3<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u {
        let c = source(index, i0);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(state_in, padded(c.slot) + c.local, 0).yzw * w00; wt += w00;
        }
    }
    if (mask & 2u) != 0u {
        let c = source(index, vec2<i32>(i1.x, i0.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(state_in, padded(c.slot) + c.local, 0).yzw * w10; wt += w10;
        }
    }
    if (mask & 4u) != 0u {
        let c = source(index, vec2<i32>(i0.x, i1.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(state_in, padded(c.slot) + c.local, 0).yzw * w01; wt += w01;
        }
    }
    if (mask & 8u) != 0u {
        let c = source(index, i1);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(state_in, padded(c.slot) + c.local, 0).yzw * w11; wt += w11;
        }
    }
    return select(anchor_s, sum / wt, wt > 1e-6);
}

fn shear_sample_f1(index: u32, hit: ShearHit, anchor_s: vec3<f32>) -> vec3<f32> {
    let tile_g = slots[index].tile * SLOT;
    let hi_l = max(doc_cells() - vec2<i32>(1), vec2<i32>(0)) - tile_g;
    let i0 = min(vec2<i32>(floor(hit.pos)), hi_l);
    let i1 = min(i0 + vec2<i32>(1), hi_l);
    let f = clamp(hit.pos - vec2<f32>(i0), vec2<f32>(0.0), vec2<f32>(1.0));
    let mask = shear_quad_mask(index, i0, i1, hit.anchor);
    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec3<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u {
        let c = source(index, i0);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(pops_in, padded(c.slot) + c.local, 0).yzw * w00; wt += w00;
        }
    }
    if (mask & 2u) != 0u {
        let c = source(index, vec2<i32>(i1.x, i0.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(pops_in, padded(c.slot) + c.local, 0).yzw * w10; wt += w10;
        }
    }
    if (mask & 4u) != 0u {
        let c = source(index, vec2<i32>(i0.x, i1.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(pops_in, padded(c.slot) + c.local, 0).yzw * w01; wt += w01;
        }
    }
    if (mask & 8u) != 0u {
        let c = source(index, i1);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            sum += textureLoad(pops_in, padded(c.slot) + c.local, 0).yzw * w11; wt += w11;
        }
    }
    return select(anchor_s, sum / wt, wt > 1e-6);
}

@compute @workgroup_size(8, 8)
fn shear_fwd(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let orig = textureLoad(state_in, at, 0);
    let d = shear_clamp_d(bitcast<vec2<f32>>(textureLoad(flux_a_in, at, 0).zw));
    var s_fwd = orig.yzw;
    if length(d) > 0.02 && (textureLoad(link, at, 0).x & LINK_ADMITTED) != 0u {
        let hit = shear_ray_trace(index, local, vec2<f32>(local) - d);
        s_fwd = shear_sample_state(index, hit, orig.yzw);
    }
    let out_v = vec4<f32>(orig.x, s_fwd);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
    }
}

@compute @workgroup_size(8, 8)
fn shear_mc(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let d = shear_clamp_d(bitcast<vec2<f32>>(textureLoad(flux_a_in, at, 0).zw));
    if length(d) <= 0.02 || (textureLoad(link, at, 0).x & LINK_ADMITTED) == 0u {
        textureStore(flux_b_out, at, bitcast<vec4<u32>>(vec4<f32>(-1.0, 0.0, 0.0, 0.0)));
        return;
    }
    let orig = textureLoad(state_in, at, 0).yzw;
    let f1 = textureLoad(pops_in, at, 0).yzw;
    let rev_hit = shear_ray_trace(index, local, vec2<f32>(local) + d);
    let rev = shear_sample_f1(index, rev_hit, f1);
    let fwd_hit = shear_ray_trace(index, local, vec2<f32>(local) - d);
    let tile_g = slots[index].tile * SLOT;
    let hi_l = max(doc_cells() - vec2<i32>(1), vec2<i32>(0)) - tile_g;
    let i0 = min(vec2<i32>(floor(fwd_hit.pos)), hi_l);
    let i1 = min(i0 + vec2<i32>(1), hi_l);
    let mask = shear_quad_mask(index, i0, i1, fwd_hit.anchor);
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    if (mask & 1u) != 0u {
        let c = source(index, i0);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            let v = textureLoad(state_in, padded(c.slot) + c.local, 0).yzw; lo = min(lo, v); hi = max(hi, v);
        }
    }
    if (mask & 2u) != 0u {
        let c = source(index, vec2<i32>(i1.x, i0.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            let v = textureLoad(state_in, padded(c.slot) + c.local, 0).yzw; lo = min(lo, v); hi = max(hi, v);
        }
    }
    if (mask & 4u) != 0u {
        let c = source(index, vec2<i32>(i0.x, i1.y));
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            let v = textureLoad(state_in, padded(c.slot) + c.local, 0).yzw; lo = min(lo, v); hi = max(hi, v);
        }
    }
    if (mask & 8u) != 0u {
        let c = source(index, i1);
        if c.inside && (textureLoad(link, padded(c.slot) + c.local, 0).x & LINK_ADMITTED) != 0u {
            let v = textureLoad(state_in, padded(c.slot) + c.local, 0).yzw; lo = min(lo, v); hi = max(hi, v);
        }
    }
    if lo.x > hi.x { lo = orig; hi = orig; }
    let s_mc = max(clamp(f1 + 0.5 * (orig - rev), lo, hi), vec3<f32>(0.0));
    textureStore(flux_b_out, at, bitcast<vec4<u32>>(vec4<f32>(1.0, s_mc)));
}

@compute @workgroup_size(64)
fn shear_sum_tiles(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(gid.z);
    let base = padded(index);
    let bx = i32((lane & 7u) * 8u);
    let by = i32((lane >> 3u) * 8u);
    var sb = vec3<f32>(0.0);
    var sa = vec3<f32>(0.0);
    for (var dy = 0; dy < 8; dy += 1) {
        for (var dx = 0; dx < 8; dx += 1) {
            let at = base + vec2<i32>(bx + dx, by + dy);
            let mc = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
            if mc.x >= 0.0 {
                sb += textureLoad(state_in, at, 0).yzw;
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
    let index = dispatched(group.z);
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    let orig = textureLoad(state_in, at, 0);
    let mc = bitcast<vec4<f32>>(textureLoad(flux_b_in, at, 0));
    let sc = shear_sums_ro[0].yzw;
    let moved = mix(orig.yzw, mc.yzw, shear_sums_ro[1].yzw);
    let s_scaled = select(max(moved * sc, vec3<f32>(0.0)), orig.yzw, sc < vec3<f32>(0.0));
    let s_out = select(orig.yzw, s_scaled, mc.x >= 0.0);
    let out_v = vec4<f32>(orig.x, s_out);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(state_out, copy_at(index, local, edges, copy), out_v); }
    }
}

fn bead_slot_for(tile: vec2<i32>) -> u32 {
    let n = bead_params.doc_sel_cnt.w;
    for (var i = 0u; i < n; i += 1u) {
        let t = bead_params.tiles[i];
        if i32(t.x) == tile.x && i32(t.y) == tile.y { return t.z; }
    }
    return MISSING;
}

var<workgroup> wg_b0: array<vec4<f32>, 64>;

@compute @workgroup_size(64)
fn bead_solve(@builtin(local_invocation_index) lane: u32) {
    let tip = bead_params.tip_reach.xy;
    let reach = max(bead_params.tip_reach.z, 1.0);
    let bslot = u32(round(bead_params.tip_reach.w));
    let bend = bead_params.bend_spd_p.xy;
    let speed = bead_params.bend_spd_p.z;
    let press = bead_params.bend_spd_p.w;
    let dwell_f = bead_params.dwell_info.x;
    let x0 = bead_params.box_min_max.x;
    let y0 = bead_params.box_min_max.y;
    let x1 = bead_params.box_min_max.z;
    let y1 = bead_params.box_min_max.w;
    let bw = max(x1 - x0 + 1, 0);
    let bh = max(y1 - y0 + 1, 0);
    let total = u32(bw * bh);
    let bend_len = length(bend);
    let bn = select(vec2<f32>(0.0), bend / max(bend_len, 1e-6), bend_len > 1e-3);

    var cnt = 0.0;
    var s_foot = 0.0;
    var s_along = 0.0;
    var far_l = -1e30;
    for (var idx = lane; idx < total; idx += 64u) {
        let gx = x0 + i32(idx % u32(max(bw, 1)));
        let gy = y0 + i32(idx / u32(max(bw, 1)));
        let sl = bead_slot_for(vec2<i32>(gx / SLOT, gy / SLOT));
        if sl == MISSING { continue; }
        let at = padded(sl) + vec2<i32>(gx % SLOT, gy % SLOT);
        if (textureLoad(link, at, 0).x & LINK_ADMITTED) == 0u { continue; }
        if textureLoad(state_in, at, 0).x <= WET { continue; }
        let r = vec2<f32>(f32(gx), f32(gy)) - tip;
        let t = clamp(1.0 - length(r) / reach, 0.0, 1.0);
        if t <= 0.0 { continue; }
        let foot = pow(t, 0.4);
        let along = dot(r, bn);
        cnt += 1.0;
        s_foot += foot;
        s_along += foot * along;
        far_l = max(far_l, along);
    }
    wg_b0[lane] = vec4<f32>(cnt, s_foot, s_along, far_l);
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            let a = wg_b0[lane];
            let b = wg_b0[lane + stride];
            wg_b0[lane] = vec4<f32>(a.x + b.x, a.y + b.y, a.z + b.z, max(a.w, b.w));
        }
        workgroupBarrier();
    }
    let g_cnt = wg_b0[0].x;
    let g_foot = wg_b0[0].y;
    let g_along = wg_b0[0].z;
    let far = wg_b0[0].w;

    let br = brush_records[bslot];
    let wb = br.wp.x;
    let cap = max(br.tip_cap.w, 1e-6);
    let start_wet = br.aux_p.y > 0.5;
    let excess = max(wb - 0.35 * cap, 0.0);
    var amount = 0.15 * excess * (0.3 + 0.7 * exp(-speed / 0.25));
    if !start_wet { amount *= press; }
    amount *= dwell_f;
    amount = min(amount, 2.0 * g_cnt);

    var lam_final = 0.0;
    var norm_sum = g_foot;
    let do_bisect = amount > 0.0 && g_foot > 0.0;
    if bend_len > 1e-3 {
        let base_c = select(0.0, g_along / max(g_foot, 1e-30), do_bisect);
        let goal_c = min(base_c + 0.8 * reach * min(bend_len, 1.0), base_c + 0.8 * (far - base_c));
        var lo = 0.0;
        var hi = 8.0 / reach;
        for (var it = 0; it < 24; it += 1) {
            let mid = 0.5 * (lo + hi);
            var k_sum = 0.0;
            var ka_sum = 0.0;
            if do_bisect {
                for (var idx = lane; idx < total; idx += 64u) {
                    let gx = x0 + i32(idx % u32(max(bw, 1)));
                    let gy = y0 + i32(idx / u32(max(bw, 1)));
                    let sl = bead_slot_for(vec2<i32>(gx / SLOT, gy / SLOT));
                    if sl == MISSING { continue; }
                    let at = padded(sl) + vec2<i32>(gx % SLOT, gy % SLOT);
                    if (textureLoad(link, at, 0).x & LINK_ADMITTED) == 0u { continue; }
                    if textureLoad(state_in, at, 0).x <= WET { continue; }
                    let r = vec2<f32>(f32(gx), f32(gy)) - tip;
                    let t = clamp(1.0 - length(r) / reach, 0.0, 1.0);
                    if t <= 0.0 { continue; }
                    let along = dot(r, bn);
                    let kw = pow(t, 0.4) * exp(mid * (along - far));
                    k_sum += kw;
                    ka_sum += kw * along;
                }
            }
            wg_b0[lane] = vec4<f32>(k_sum, ka_sum, 0.0, 0.0);
            workgroupBarrier();
            for (var stride = 32u; stride > 0u; stride >>= 1u) {
                if lane < stride {
                    wg_b0[lane] = wg_b0[lane] + wg_b0[lane + stride];
                }
                workgroupBarrier();
            }
            let c_mid = wg_b0[0].y / max(wg_b0[0].x, 1e-30);
            if c_mid < goal_c { lo = mid; } else { hi = mid; }
        }
        lam_final = select(0.0, lo, do_bisect);
        var n_sum = 0.0;
        if do_bisect {
            for (var idx = lane; idx < total; idx += 64u) {
                let gx = x0 + i32(idx % u32(max(bw, 1)));
                let gy = y0 + i32(idx / u32(max(bw, 1)));
                let sl = bead_slot_for(vec2<i32>(gx / SLOT, gy / SLOT));
                if sl == MISSING { continue; }
                let at = padded(sl) + vec2<i32>(gx % SLOT, gy % SLOT);
                if (textureLoad(link, at, 0).x & LINK_ADMITTED) == 0u { continue; }
                if textureLoad(state_in, at, 0).x <= WET { continue; }
                let r = vec2<f32>(f32(gx), f32(gy)) - tip;
                let t = clamp(1.0 - length(r) / reach, 0.0, 1.0);
                if t <= 0.0 { continue; }
                let along = dot(r, bn);
                n_sum += pow(t, 0.4) * exp(lam_final * (along - far));
            }
        }
        wg_b0[lane] = vec4<f32>(n_sum, 0.0, 0.0, 0.0);
        workgroupBarrier();
        for (var stride = 32u; stride > 0u; stride >>= 1u) {
            if lane < stride { wg_b0[lane].x += wg_b0[lane + stride].x; }
            workgroupBarrier();
        }
        norm_sum = select(g_foot, wg_b0[0].x, do_bisect);
    }
    if lane == 0u {
        bead_result_rw[0] = vec4<f32>(amount, lam_final, far, norm_sum);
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
    let reach = max(bead_params.tip_reach.z, 1.0);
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
    var dw_acc = 0.0;
    if has_bead && (lword & LINK_ADMITTED) != 0u && st0.x > WET {
        let r = vec2<f32>(g) - tip;
        let t = clamp(1.0 - length(r) / reach, 0.0, 1.0);
        if t > 0.0 {
            let along = dot(r, bn);
            let wt = select(pow(t, 0.4), pow(t, 0.4) * exp(res.y * (along - res.z)), bend_len > 1e-3);
            var k = wt * amount / norm_sum;
            let open = lword >> LINK_OPEN_SHIFT;
            let wet_e = (open & 1u) != 0u && textureLoad(state_in, at + vec2<i32>(1, 0), 0).x > WET;
            let wet_s = (open & 2u) != 0u && textureLoad(state_in, at + vec2<i32>(0, 1), 0).x > WET;
            let wet_w = (open & 4u) != 0u && textureLoad(state_in, at + vec2<i32>(-1, 0), 0).x > WET;
            let wet_n = (open & 8u) != 0u && textureLoad(state_in, at + vec2<i32>(0, -1), 0).x > WET;
            let p_cell = height_of(lword);
            let cap = capacity(p_cell);
            if !(wet_e && wet_s && wet_w && wet_n) {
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
                var pops = select(vec4<f32>(w1 / 6.0), old_pops * (w1 / max(st0.x, MOBILE)), kept);
                let psum = sum4(pops);
                if psum > w1 { pops *= (w1 / psum) * 0.9999999; }
                let edges = rim(local);
                for (var copy = 0; copy < 4; copy += 1) {
                    if !reaches(edges, copy) { continue; }
                    let dst = copy_at(index, local, edges, copy);
                    textureStore(state_out, dst, vec4<f32>(w1, s1));
                    textureStore(pops_out, dst, pops);
                    textureStore(dep_out, dst, dp1);
                }
                dw_acc = -k;
                let cov0 = clamp(1.4 * max(dp0.w, min(st0.x / cap, 2.0)), 0.0, 1.0);
                let cov1 = clamp(1.4 * max(dp1.w, min(w1 / cap, 2.0)), 0.0, 1.0);
                if cov1 != cov0 { atomicOr(&wg_state, 1u | (border_flags(local) << 8u)); }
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

@compute @workgroup_size(8, 8)
fn reach_h(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let o = i32(id.x);
    let y = i32(id.y);
    if o >= PITCH || y >= 74 { return; }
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
    let dst = vec2<i32>(i32(gid.z & 3u) * PITCH + o, i32(gid.z >> 2u) * 74 + y);
    textureStore(reach_h_out, dst, vec4<u32>(bitcast<u32>(res.x), bitcast<u32>(res.y), 0u, 0u));
}

@compute @workgroup_size(8, 8)
fn reach_v(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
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
    let in_base = i32(gid.z >> 2u) * 74 + (gy - tile_y) + 5;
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
    textureStore(reach_out, place(index) * PITCH + vec2<i32>(x, o), vec4<f32>(max(b4, 0.9 * b1), 0.0, 0.0, 0.0));
}

@compute @workgroup_size(16)
fn clear_reach_dirty(@builtin(local_invocation_index) lane: u32) {
    if lane < bake_batch.info.x {
        atomicStore(&tile_flags[bake_batch.tiles[lane].x], 0u);
    }
}

fn absent_cell_height(g: vec2<i32>) -> f32 {
    let base_px = vec2<f32>(g * 4);
    var sum = 0u;
    for (var py = 0; py < 4; py += 1) {
        for (var px = 0; px < 4; px += 1) {
            let raw = paper_sample(paper_source, paper_sampler, base_px + vec2<f32>(f32(px) + 0.5, f32(py) + 0.5), params.grain, params.axes);
            sum += u32(round(clamp(0.5 + PAPER_CONTRAST * (raw - 0.5), 0.0, 1.0) * 255.0));
        }
    }
    return 1.0 - f32((4080u - sum + 8u) >> 4u) / 255.0;
}

fn laid(existing: vec4<f32>, transmittance: vec3<f32>, minimum: f32) -> vec4<f32> {
    let clear = 1.0 - existing.a;
    return vec4<f32>(existing.rgb * transmittance + clear * (transmittance - vec3<f32>(minimum)), existing.a + clear * (1.0 - minimum));
}

@compute @workgroup_size(8, 8)
fn bake_prep(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>) {
    let px = i32(id.x);
    let py = i32(id.y);
    if px >= PITCH || py >= PITCH { return; }
    let batch_idx = gid.z;
    let tile_info = bake_batch.tiles[batch_idx];
    let index = tile_info.x;
    let tile_g = vec2<i32>(i32(tile_info.y), i32(tile_info.z)) * SLOT;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let g = clamp(tile_g + vec2<i32>(px - 1, py - 1), vec2<i32>(0), doc_max);
    let cl = g - tile_g;
    let h = Home(padded(index), tile_info.w);
    let in_pad = cl.x >= -1 && cl.x <= SLOT && cl.y >= -1 && cl.y <= SLOT;
    let c = cell(h, cl);
    var out_a = vec4<f32>(0.0);
    var out_b = vec4<f32>(0.0, 0.0, 0.0, 0.5);
    if in_pad && c.inside {
        let s = textureLoad(state_in, c.at, 0);
        let d = textureLoad(dep_in, c.at, 0);
        let p = height_of(textureLoad(link, c.at, 0).x);
        let cap = capacity(p);
        let wt = clamp(max(d.w, min(s.x / cap, 2.0)), 0.0, 1.0);
        let phi = phi_of(s.x, cap);
        let wet_gain = 1.0 + WET_DARKENING * clamp(s.x / cap, 0.0, 1.0);
        out_a = vec4<f32>((d.xyz + s.yzw * (1.0 - phi)) * wt, wt);
        out_b = vec4<f32>(s.yzw * (phi * wet_gain) * wt, p);
    } else {
        out_b = vec4<f32>(0.0, 0.0, 0.0, absent_cell_height(g));
    }
    let dst = vec2<i32>(i32(batch_idx & 3u) * PITCH + px, i32(batch_idx >> 2u) * PITCH + py);
    textureStore(prep_a_out, dst, out_a);
    textureStore(prep_b_out, dst, out_b);
}

fn reach_tap(base_at: vec2<i32>, tile_g: vec2<i32>, doc_max: vec2<i32>, c: vec2<i32>) -> f32 {
    let cl = clamp(tile_g + c, vec2<i32>(0), doc_max) - tile_g;
    if cl.x < -1 || cl.x > SLOT || cl.y < -1 || cl.y > SLOT { return 0.0; }
    return textureLoad(reach_in, base_at + cl, 0).x;
}

fn dry_cov_tap(base_at: vec2<i32>, tile_g: vec2<i32>, doc_max: vec2<i32>, c: vec2<i32>) -> f32 {
    let cl = clamp(tile_g + c, vec2<i32>(0), doc_max) - tile_g;
    if cl.x < -1 || cl.x > SLOT || cl.y < -1 || cl.y > SLOT { return 0.0; }
    return bitcast<f32>(textureLoad(dry_cov_in, base_at + cl, 0).x);
}

@compute @workgroup_size(16, 16)
fn bake_sample(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = baked.x;
    let pixel = vec2<i32>(id.xy);
    let local = pixel >> vec2<u32>(2u);
    let within = pixel & vec2<i32>(3);
    let level = level_at(textureLoad(words_in, padded(index) + local, 0).x, within);
    var paint = vec4<f32>(0.0);
    if baked.y != 0u || level != 0u {
        var t = vec3<f32>(1.0);
        if level != 0u {
            let bidx = batch_index.x;
            let prep_base = vec2<f32>(f32(bidx & 3u) * f32(PITCH) + 1.0, f32(bidx >> 2u) * f32(PITCH) + 1.0);
            let uv = (prep_base + (vec2<f32>(pixel) + 0.5) * 0.25) / vec2<f32>(textureDimensions(prep_a_in));
            let tile_g = vec2<i32>(i32(baked.z), i32(baked.w)) * SLOT;
            let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
            let rt = vec2<f32>(pixel) * 0.25 - 0.375;
            let r0 = vec2<i32>(floor(rt));
            let rf = rt - vec2<f32>(r0);
            let r1 = r0 + vec2<i32>(1);
            let base_at = padded(index);
            let r00 = reach_tap(base_at, tile_g, doc_max, r0);
            let r10 = reach_tap(base_at, tile_g, doc_max, vec2<i32>(r1.x, r0.y));
            let r01 = reach_tap(base_at, tile_g, doc_max, vec2<i32>(r0.x, r1.y));
            let r11 = reach_tap(base_at, tile_g, doc_max, r1);
            let cover = mix(mix(r00, r10, rf.x), mix(r01, r11, rf.x), rf.y);
            let d00 = dry_cov_tap(base_at, tile_g, doc_max, r0);
            let d10 = dry_cov_tap(base_at, tile_g, doc_max, vec2<i32>(r1.x, r0.y));
            let d01 = dry_cov_tap(base_at, tile_g, doc_max, vec2<i32>(r0.x, r1.y));
            let d11 = dry_cov_tap(base_at, tile_g, doc_max, r1);
            let dry_c = mix(mix(d00, d10, rf.x), mix(d01, d11, rf.x), rf.y);
            let pixel_h = paper_pixel(origin(index) + local, within);
            let wet_alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5));
            let dry_alpha = select(0.0, smoothstep(DRY_EDGE.x, DRY_EDGE.y, dry_c + 0.6 * (pixel_h - 0.5)), dry_c > 0.0);
            let contact = textureLoad(dry_cov_in, base_at + local, 0).y;
            let native_alpha = f32(min(level_at(contact, within), level)) / 3.0;
            let bulk_alpha = max(wet_alpha, dry_alpha) * (f32(level) / 3.0);
            if native_alpha > 0.0 || bulk_alpha > 0.0 {
                let a = textureSampleLevel(prep_a_in, linear_clamp, uv, 0.0);
                let b = textureSampleLevel(prep_b_in, linear_clamp, uv, 0.0);
                let norm = max(a.w, 1e-3);
                let gran_g = (GRANULATION * 0.5) * GRAN_RGB;
                let gran = (vec3<f32>(1.0) + gran_g * (0.5 - pixel_h)) / max(vec3<f32>(1.0) + gran_g * (0.5 - b.w), vec3<f32>(1e-3));
                let density = (a.xyz / norm) * gran + (b.xyz / norm);
                if bulk_alpha > 0.0 { t += bulk_alpha * (exp(-density) - vec3<f32>(1.0)); }
                if native_alpha > bulk_alpha {
                    let area = f32(countOneBits(contact & 0x55555555u) + 2u * countOneBits(contact & 0xaaaaaaaau)) / 48.0;
                    let painted = area + (1.0 - area) * bulk_alpha;
                    t += (native_alpha - bulk_alpha) * (exp(-density / painted) - vec3<f32>(1.0));
                }
            }
        }
        var under = vec4<f32>(0.0);
        if baked.y != 0u { under = textureLoad(base, pixel, 0); }
        paint = laid(under, t, min(t.r, min(t.g, t.b)));
        if params.finish.z != 0.0 { paint = vec4<f32>(select(vec3<f32>(0.0), paint.rgb / paint.a, paint.a >= 1.17549435e-38) * under.a, under.a); }
        paint = layer_color(paint, params.luma.rgb, params.finish.x, params.finish.y);
    }
    textureStore(paint_out, pixel, paint);
}
