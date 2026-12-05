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

struct Dab { center: vec2<f32>, radii: vec2<f32>, rotation: vec2<f32>, hardness: f32, water: f32, absorbance: vec3<f32>, pickup: f32, flow: f32, pad0: f32, pad1: f32, pad2: f32 }

struct BakeBatch {
    tiles: array<vec4<u32>, 12>,
    info: vec4<u32>,
}

const DISPATCH_VECS: u32 = 1024u;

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

fn wg_dabs_hit(index: u32, group: vec2<u32>) -> bool {
    let low = vec2<f32>((slots[index].tile * SLOT + vec2<i32>(group) * 16) * 4) + 2.0;
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let centre = dabs[i].center;
        if dabs[i].flow > 0.0 && length(clamp(centre, low, low + 60.0) - centre) <= max(dabs[i].radii.x, dabs[i].radii.y) * 1.07 + 5.0 {
            return true;
        }
    }
    return false;
}

@compute @workgroup_size(16, 16)
fn spare(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatched(group.z);
    if !wg_dabs_hit(index, group.xy) { return; }
    let local = vec2<i32>(id.xy);
    let cell_center = vec2<f32>(global_cell(index, local) * 4) + 2.0;
    var hit = false;
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        if dabs[i].flow > 0.0 && length(cell_center - dabs[i].center) <= max(dabs[i].radii.x, dabs[i].radii.y) * 1.07 + 4.0 {
            hit = true;
            break;
        }
    }
    if !hit { return; }
    let at = padded(index) + local;
    textureStore(state_out, at, textureLoad(state_in, at, 0));
    textureStore(pops_out, at, textureLoad(pops_in, at, 0));
    textureStore(words_out, at, textureLoad(words_in, at, 0));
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
fn rf_of(film: f32) -> f32 {
    let t = clamp(film / 0.3, 0.0, 1.0);
    return 1.0 + 1.5 * (1.0 - t * t);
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
    var word = paper_code(origin(index) + local);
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
    let base_word = lxy.x & 0x1FFFu;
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
    nb_st: vec4<f32>, nb_cap: f32, nb_film: f32, nb_wet: bool, net: f32,
) -> vec3<f32> {
    let nb_phi = phi_of(nb_st.x, nb_cap);
    if phi_me == 0.0 && nb_phi == 0.0 { return vec3<f32>(0.0); }
    let nb_conc = nb_st.yzw * (nb_phi / max(nb_st.x, 1e-6));
    let rf_up = select(rf_of(nb_film), rf_me, net > 0.0);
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
        pos = max(carried_flux(c_w, film, wet, phi_me, conc_me, rf_me, nb_st, nb_cap, nb_film, nb_wet, out_passed - in_passed), vec3<f32>(0.0));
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
    let rf_me = rf_of(film);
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

fn coverage_at(idx: u32, point: vec2<f32>, height: f32) -> f32 {
    let p = point - dabs[idx].center;
    let rot = dabs[idx].rotation;
    let local = vec2<f32>(dot(p, rot), dot(p, vec2<f32>(-rot.y, rot.x)));
    let distance = length(local / max(dabs[idx].radii, vec2<f32>(1e-3)));
    let sharpness = min(1.0 / max(1.0 - dabs[idx].hardness, 1e-6), 10.0);
    let dryness = clamp((0.45 - dabs[idx].water) / 0.3, 0.0, 1.0);
    let raw = clamp((1.0 - distance + 0.12 * (height - 0.5)) * sharpness, 0.0, 1.0) * clamp(1.0 - dryness * (1.6 - 2.4 * height), 0.0, 1.0);
    return round(raw * 3.0) / 3.0;
}

fn full_core_at(idx: u32, centre: vec2<f32>) -> bool {
    let radii = dabs[idx].radii;
    let radius = min(max(radii.x, 1e-3), max(radii.y, 1e-3)) / length(dabs[idx].rotation);
    let sharpness = min(1.0 / max(1.0 - dabs[idx].hardness, 1e-6), 10.0);
    return dabs[idx].water >= 0.45 && (0.94 - (length(centre - dabs[idx].center) + 2.13) / radius) * sharpness >= 0.85;
}

fn level_u32(coverage: f32, selected: u32, documented: u32, bit: u32) -> u32 {
    return select(0u, min(u32(round(coverage * 3.0)), (selected >> (2u * bit)) & 3u), ((documented >> bit) & 1u) != 0u);
}
fn raised(word: u32, level: u32, bit: u32) -> u32 {
    let shift = 2u * bit;
    return (word & ~(3u << shift)) | (max((word >> shift) & 3u, level) << shift);
}

fn cell_dab_levels(idx: u32, index: u32, local: vec2<i32>, selected: u32, documented: u32, prev_word: u32) -> vec2<u32> {
    var word = prev_word;
    var sum_levels = 0u;
    let corner = vec2<f32>(global_cell(index, local) * 4);
    let core = full_core_at(idx, corner + 2.0);
    if core && selected == 0xFFFFFFFFu && documented == 0xFFFFu {
        return vec2<u32>(48u, 0xFFFFFFFFu);
    }
    if core {
        for (var bit = 0u; bit < 16u; bit += 1u) {
            let level = level_u32(1.0, selected, documented, bit);
            sum_levels += level;
            word = raised(word, level, bit);
        }
        return vec2<u32>(sum_levels, word);
    }
    let paper_at = origin(index) + local;
    for (var y = 0; y < 4; y += 1) {
        let row = paper_row(paper_at, y);
        let py = corner.y + f32(y) + 0.5;
        let b0 = u32(y * 4);
        let l0 = level_u32(coverage_at(idx, vec2<f32>(corner.x + 0.5, py), row.x), selected, documented, b0);
        let l1 = level_u32(coverage_at(idx, vec2<f32>(corner.x + 1.5, py), row.y), selected, documented, b0 + 1u);
        let l2 = level_u32(coverage_at(idx, vec2<f32>(corner.x + 2.5, py), row.z), selected, documented, b0 + 2u);
        let l3 = level_u32(coverage_at(idx, vec2<f32>(corner.x + 3.5, py), row.w), selected, documented, b0 + 3u);
        sum_levels += l0 + l1 + l2 + l3;
        word = raised(raised(raised(raised(word, l0, b0), l1, b0 + 1u), l2, b0 + 2u), l3, b0 + 3u);
    }
    return vec2<u32>(sum_levels, word);
}

@compute @workgroup_size(16, 16)
fn inject(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    if !wg_dabs_hit(index, group.xy) { return; }
    if lane == 0u {
        atomicStore(&wg_state, 0u);
        atomicStore(&wg_topo, 0u);
    }
    workgroupBarrier();

    let local = vec2<i32>(id.xy);
    let tile_origin = slots[index].tile * SLOT;
    let low = vec2<f32>((tile_origin + vec2<i32>(group.xy) * 16) * 4) + 2.0;
    let global = tile_origin + local;
    let cell_center = vec2<f32>(global * 4) + 2.0;
    var state = vec4<f32>(0.0);
    var word = 0u;
    var first = 0.0;
    var selected = 0u;
    var documented = 0u;
    var bits = 0u;
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let centre = dabs[i].center;
        let max_r = max(dabs[i].radii.x, dabs[i].radii.y);
        if dabs[i].flow <= 0.0 || length(clamp(centre, low, low + 60.0) - centre) > max_r * 1.07 + 5.0 { continue; }
        if length(cell_center - centre) > max_r * 1.07 + 4.0 { continue; }
        if (bits & 1u) == 0u {
            bits |= 1u;
            let at = padded(index) + local;
            state = textureLoad(state_in, at, 0);
            word = textureLoad(words_in, at, 0).x;
            first = state.x;
            if first >= MOBILE { bits |= 2u; }
            let unselected = brush_selection.info.y == 0u;
            let whole = in_document(global * 4) && in_document(global * 4 + 3);
            selected = select(0u, 0xFFFFFFFFu, unselected);
            documented = select(0u, 0xFFFFu, whole);
            if !unselected || !whole {
                for (var p = 0; p < 16; p += 1) {
                    let pixel = global * 4 + vec2<i32>(p % 4, p / 4);
                    if !unselected { selected |= selected_level(pixel) << (2u * u32(p)); }
                    if !whole { documented |= u32(in_document(pixel)) << u32(p); }
                }
            }
        }
        let res = cell_dab_levels(i, index, local, selected, documented, word);
        if res.y != word { bits |= 12u; }
        word = res.y;
        let c = f32(res.x) / 48.0 * dabs[i].flow;
        if c <= 0.0 { continue; }
        bits |= 4u;
        let absorbance = dabs[i].absorbance;
        let water = max(state.x + (dabs[i].water - state.x) * c, 0.0);
        let added = max(water - state.x, 0.0) * absorbance;
        let exchanged = (absorbance * water - state.yzw) * c;
        let pigment = max(state.yzw + select(max(exchanged, added), exchanged * dabs[i].pickup, exchanged < vec3<f32>(0.0)), vec3<f32>(0.0));
        if water < MOBILE { bits &= ~2u; }
        state = vec4<f32>(water, pigment);
    }
    if (bits & 4u) != 0u {
        let at = padded(index) + local;
        let carried = select(vec4<f32>(state.x / 6.0), textureLoad(pops_in, at, 0) * (state.x / max(first, MOBILE)), (bits & 2u) != 0u);
        let populations = select(vec4<f32>(0.0), carried, state.x >= MOBILE);
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let written = copy_at(index, local, edges, copy);
            textureStore(state_out, written, state);
            textureStore(pops_out, written, populations);
            textureStore(words_out, written, vec4<u32>(word, 0u, 0u, 0u));
        }
        if state.x != first && min(first, state.x) < 0.93 {
            let dep_w = textureLoad(dep_in, at, 0).w;
            let cap = capacity(height_of(textureLoad(link, at, 0).x));
            let cov0 = clamp(1.4 * max(dep_w, min(first / cap, 2.0)), 0.0, 1.0);
            let cov1 = clamp(1.4 * max(dep_w, min(state.x / cap, 2.0)), 0.0, 1.0);
            if cov1 != cov0 { atomicOr(&wg_state, 1u | (border_flags(local) << 8u)); }
        }
        let topo_chg = (bits & 8u) != 0u || ((first > WET) != (state.x > WET));
        let dry_wake = DRY_WATER | select(0u, rim_wet_flags(local) << DRY_RIM_SHIFT, state.x > WET);
        atomicOr(&wg_topo, select(0u, 1u | (rim_border_flags(local) << 8u), topo_chg) | (dry_wake << 16u));
    }
    workgroupBarrier();
    if lane == 0u {
        let stride = flag_stride_rw();
        let st = atomicLoad(&wg_state);
        if (st & 1u) != 0u { mark_flag_plane(0u, index, (st >> 8u) & 255u); }
        let td = atomicLoad(&wg_topo);
        if (td & 1u) != 0u { mark_flag_plane(stride, index, (td >> 8u) & 255u); }
        let dw = td >> 16u;
        if dw != 0u {
            let dry_base = (2u + step_parity.x) * stride;
            atomicOr(&tile_flags[dry_base + index], dw);
        }
    }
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
            let pixel_h = paper_pixel(origin(index) + local, within);
            let alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5)) * (f32(level) / 3.0);
            if alpha > 0.0 {
                let a = textureSampleLevel(prep_a_in, linear_clamp, uv, 0.0);
                let b = textureSampleLevel(prep_b_in, linear_clamp, uv, 0.0);
                let norm = max(a.w, 1e-3);
                let gran_g = (GRANULATION * 0.5) * GRAN_RGB;
                let gran = (vec3<f32>(1.0) + gran_g * (0.5 - pixel_h)) / max(vec3<f32>(1.0) + gran_g * (0.5 - b.w), vec3<f32>(1e-3));
                let density = (a.xyz / norm) * gran + (b.xyz / norm);
                t = vec3<f32>(1.0) + alpha * (exp(-density) - vec3<f32>(1.0));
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
