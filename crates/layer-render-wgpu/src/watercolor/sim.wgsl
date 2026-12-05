const SLOT: i32 = 64;
const SIDE: i32 = SLOT + 2;
const RING: u32 = u32(4 * SIDE - 4);
const ATLAS_SLOTS: u32 = 32u;
const MISSING: u32 = 0xffffffffu;
const LINK_OPEN_SHIFT: u32 = 8u;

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
const NOTICED: f32 = 1.0 / 16384.0;
const EDGE_REACH: i32 = 8;
const BAKE_REACH: i32 = 5;
const ACTIVITY: u32 = 4u;
const BORDERS: u32 = 255u << 8u;
const GREW: u32 = 1u << 16u;
const NOT_QUIET: u32 = 1u << 4u;
const OMEGA: f32 = 1.25;
const OMEGA_E: f32 = 1.6;
const ROOM_MAX: u32 = 1023u;
const ROOM_FULL: u32 = 0x3fffffffu;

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
@group(0) @binding(13) var link_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(14) var paper_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(15) var<storage, read_write> activity: array<atomic<u32>>;
@group(0) @binding(16) var<storage, read> dabs: array<Dab>;
@group(1) @binding(17) var base: texture_2d<f32>;
@group(1) @binding(18) var paint_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(19) var paper_source: texture_2d<f32>;
@group(0) @binding(20) var paper_sampler: sampler;
@group(0) @binding(21) var gather_sampler: sampler;
@group(1) @binding(22) var<uniform> baked: vec2<u32>;
@group(0) @binding(23) var reach_h_in: texture_2d<u32>;
@group(0) @binding(24) var reach_in: texture_2d<f32>;
@group(0) @binding(25) var reach_h_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(26) var reach_out: texture_storage_2d<r32float, write>;
@group(0) @binding(27) var<uniform> reach_slots: array<vec4<u32>, 4>;
@group(0) @binding(28) var<storage, read_write> reach_dirty: array<atomic<u32>>;
@group(0) @binding(29) var<storage, read> reach_dirty_ro: array<u32>;

fn reach_slot(z: u32) -> u32 { return reach_slots[z >> 2u][z & 3u]; }

fn dispatched(z: u32) -> u32 { return dispatch[z >> 2u][z & 3u]; }
fn place(index: u32) -> vec2<i32> { return vec2<i32>(i32(index % ATLAS_SLOTS), i32(index / ATLAS_SLOTS)); }
fn origin(index: u32) -> vec2<i32> { return place(index) * SLOT; }
fn padded(index: u32) -> vec2<i32> { return place(index) * PITCH + 1; }
fn global_cell(index: u32, local: vec2<i32>) -> vec2<i32> { return slots[index].tile * SLOT + local; }
fn doc_cells() -> vec2<i32> { return vec2<i32>((params.extent + vec2<u32>(3u)) / 4u); }
fn in_doc_cell(g: vec2<i32>) -> bool { return all(g >= vec2<i32>(0)) && all(g < doc_cells()); }
fn in_document(pixel: vec2<i32>) -> bool { return all(pixel >= vec2<i32>(0)) && all(pixel < vec2<i32>(params.extent)); }
fn selected_level(pixel: vec2<i32>) -> u32 { return u32(floor(clamp(brush_selection_at(vec2<f32>(pixel) + 0.5), 0.0, 1.0) * 3.0)); }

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
fn reaches(rim: vec2<i32>, copy: i32) -> bool { return all(vec2<i32>(copy & 1, copy >> 1) <= abs(rim)); }
fn copy_at(index: u32, local: vec2<i32>, rim: vec2<i32>, copy: i32) -> vec2<i32> {
    let toward = rim * vec2<i32>(copy & 1, copy >> 1);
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
fn pack_room_u32(r: vec3<f32>) -> u32 {
    let q = vec3<u32>(floor(clamp(r, vec3<f32>(0.0), vec3<f32>(1.0)) * f32(ROOM_MAX)));
    return q.x | (q.y << 10u) | (q.z << 20u);
}
fn unpack_room_u32(code: u32) -> vec3<f32> {
    return vec3<f32>(f32(code & 1023u), f32((code >> 10u) & 1023u), f32((code >> 20u) & 1023u)) / f32(ROOM_MAX);
}

fn channel_span(d: vec3<f32>) -> f32 {
    return max(max(d.x, max(d.y, d.z)), 0.0) + max(max(-d.x, max(-d.y, -d.z)), 0.0);
}

fn paper_row(at: vec2<i32>, row: i32) -> vec4<f32> { return textureLoad(paper, vec2<i32>(at.x * 4 + row, at.y), 0); }
fn paper_pixel(at: vec2<i32>, pixel: vec2<i32>) -> f32 { return textureLoad(paper, vec2<i32>(at.x * 4 + pixel.y, at.y), 0)[pixel.x]; }

@compute @workgroup_size(16, 16)
fn fill_paper(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatched(id.z);
    let texel = vec2<i32>(id.xy);
    let local = vec2<i32>(texel.x / 4, texel.y);
    let row = vec2<f32>(global_cell(index, local) * 4) + vec2<f32>(0.5, f32(texel.x % 4) + 0.5);
    var heights = vec4<f32>(0.0);
    for (var i = 0; i < 4; i += 1) {
        let raw = paper_sample(paper_source, paper_sampler, row + vec2<f32>(f32(i), 0.0), params.grain, params.axes);
        heights[i] = clamp(0.5 + (raw - 0.5) * PAPER_CONTRAST, 0.0, 1.0);
    }
    let o = origin(index);
    textureStore(paper_out, vec2<i32>(o.x * 4 + texel.x, o.y + texel.y), heights);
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
        word |= bits << LINK_OPEN_SHIFT;
    }
    textureStore(link_out, padded(index) + local, vec4<u32>(word, 0u, 0u, 0u));
}

fn is_wet_at(index: u32, h: Home, local: vec2<i32>) -> bool {
    if !in_doc_cell(global_cell(index, local)) { return true; }
    if local.x >= -1 && local.x <= SLOT && local.y >= -1 && local.y <= SLOT {
        let c = cell(h, local);
        return c.inside && textureLoad(state_in, c.at, 0).x > WET;
    }
    let s = source(index, local);
    if !s.inside { return false; }
    return textureLoad(state_in, padded(s.slot) + s.local, 0).x > WET;
}

fn edge_flags(local: vec2<i32>) -> u32 {
    return select(0u, 1u, local.x >= SLOT - EDGE_REACH) | select(0u, 2u, local.y >= SLOT - EDGE_REACH)
        | select(0u, 4u, local.x < EDGE_REACH) | select(0u, 8u, local.y < EDGE_REACH);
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

fn mark_reach_dirty(index: u32, borders: u32) {
    atomicStore(&reach_dirty[index], 1u);
    if borders != 0u {
        let axis = slots[index].axis;
        let diag = slots[index].diagonal;
        for (var b = 0u; b < 4u; b += 1u) {
            if ((borders >> b) & 1u) != 0u && axis[b] != MISSING { atomicStore(&reach_dirty[axis[b]], 1u); }
            if ((borders >> (b + 4u)) & 1u) != 0u && diag[b] != MISSING { atomicStore(&reach_dirty[diag[b]], 1u); }
        }
    }
}

override STEP_X: u32;
override STEP_Y: u32;

var<workgroup> wettest: atomic<u32>;
var<workgroup> changed: atomic<u32>;
var<workgroup> flags: atomic<u32>;
var<workgroup> wg_state: atomic<u32>;
var<workgroup> wet_rows: array<atomic<u32>, STEP_Y + 6u>;
var<workgroup> st_lds: array<vec4<f32>, (STEP_X + 2u) * (STEP_Y + 2u)>;
var<workgroup> pops_lds: array<vec4<f32>, (STEP_X + 2u) * (STEP_Y + 2u)>;
var<workgroup> link_lds: array<u32, (STEP_X + 2u) * (STEP_Y + 2u)>;
var<workgroup> room_lds: array<u32, (STEP_X + 2u) * (STEP_Y + 2u)>;

fn note(water: f32, edges: u32, change: f32, borders: u32) {
    if water > 0.0 { atomicMax(&wettest, bitcast<u32>(water)); }
    if change > 0.0 { atomicMax(&changed, bitcast<u32>(change)); }
    let packed = edges | (borders << 8u);
    if packed != 0u { atomicOr(&flags, packed); }
}

fn report_change(index: u32, change: u32, packed: u32) {
    if change != 0u { atomicMax(&activity[index * ACTIVITY + 2u], change); }
    if (packed & BORDERS) != 0u { atomicOr(&activity[index * ACTIVITY + 3u], (packed & BORDERS) >> 8u); }
}

fn report(index: u32) {
    let water = atomicLoad(&wettest);
    if water != 0u { atomicMax(&activity[index * ACTIVITY], water); }
    let packed = atomicLoad(&flags);
    if (packed & 255u) != 0u { atomicOr(&activity[index * ACTIVITY + 1u], packed & 255u); }
    report_change(index, atomicLoad(&changed), packed);
}

fn plain_deposit(v: vec4<f32>) -> bool {
    let b = bitcast<vec4<u32>>(v);
    return all((b == vec4<u32>(0u)) | ((b >= vec4<u32>(0x00800000u)) & (b < vec4<u32>(0x7F800000u))));
}

fn wet_sides_from_rows(bx: u32, by: u32) -> u32 {
    let r0 = atomicLoad(&wet_rows[by - 1u]);
    let r1 = atomicLoad(&wet_rows[by]);
    let r2 = atomicLoad(&wet_rows[by + 1u]);
    return countOneBits(((r1 >> (bx - 1u)) & 5u) | (((r0 >> bx) & 1u) << 3u) | (((r2 >> bx) & 1u) << 4u));
}

fn pin_from_rows(bx: u32, by: u32, paper_height: f32) -> f32 {
    let r0 = atomicLoad(&wet_rows[by - 1u]);
    let r1 = atomicLoad(&wet_rows[by]);
    let r2 = atomicLoad(&wet_rows[by + 1u]);
    let s = countOneBits(((r1 >> (bx - 1u)) & 5u) | (((r0 >> bx) & 1u) << 3u) | (((r2 >> bx) & 1u) << 4u));
    let k = countOneBits(((r0 >> (bx - 1u)) & 5u) | (((r2 >> (bx - 1u)) & 5u) << 4u));
    let curve = 1.6 - 0.3 * (f32(s) + 0.7 * f32(k)) * (4.0 / 6.8);
    return params.pin * (0.4 + 1.2 * paper_height) * curve;
}

fn perimeter_pos(i: u32, w: u32, h: u32) -> vec2<u32> {
    let top_bot = w * 2u;
    if i < top_bot {
        return vec2<u32>(select(i, i - w, i >= w), select(0u, h - 1u, i >= w));
    }
    let j = i - top_bot;
    return vec2<u32>(select(0u, w - 1u, (j & 1u) != 0u), (j >> 1u) + 1u);
}

fn fill_wet_ring(index: u32, h: Home, base_local_3: vec2<i32>, inset: u32, w: u32, side_h: u32, lane: u32) {
    let total = 2u * w + 2u * (side_h - 2u);
    let group_size = STEP_X * STEP_Y;
    for (var i = lane; i < total; i += group_size) {
        let p = perimeter_pos(i, w, side_h) + vec2<u32>(inset, inset);
        if is_wet_at(index, h, base_local_3 + vec2<i32>(p)) {
            atomicOr(&wet_rows[p.y], 1u << p.x);
        }
    }
}

fn carried_flux(
    c: vec4<f32>, cap: f32, film: f32, wet: bool,
    nb_st: vec4<f32>, nb_cap: f32, nb_film: f32, nb_wet: bool,
    net: f32,
) -> vec3<f32> {
    let conc_me = conc_of(c, cap);
    let nb_conc = conc_of(nb_st, nb_cap);
    let rf_up = select(rf_of(nb_film), rf_of(film), net > 0.0);
    let conc_up = select(nb_conc, conc_me, net > 0.0);
    var carried = (net / rf_up) * conc_up;
    if wet && nb_wet {
        let f_min = min(film, nb_film);
        let p_t = min(f_min / 0.3, 1.0);
        let c_mean = 0.5 * (dot(conc_me, vec3<f32>(1.0)) + dot(nb_conc, vec3<f32>(1.0)));
        let disp_raw = DM * min(f_min, 0.8) + 0.5 * abs(net)
            + PUDDLE_MIX * (p_t * p_t * p_t) / (1.0 + 2.0 * c_mean);
        let disp = min(disp_raw, 0.2 * min(c.x, nb_st.x));
        carried += disp * (conc_me - nb_conc);
    }
    return carried;
}

fn compute_room(index: u32, wg_origin: vec2<i32>, sx: u32, sy: u32, sw: u32, sh: u32) -> u32 {
    let s_idx = sy * sw + sx;
    let w_me = st_lds[s_idx].x;
    if !(w_me > 0.595 && any(st_lds[s_idx].yzw > vec3<f32>(0.0))) { return ROOM_FULL; }
    let word = link_lds[s_idx];
    if ((word >> 12u) & 1u) == 0u { return ROOM_FULL; }
    let paper_height = height_of(word);
    let cap = capacity(paper_height);
    var out_sum = vec3<f32>(0.0);

    for (var dir = 0u; dir < 4u; dir += 1u) {
        if ((word >> (LINK_OPEN_SHIFT + dir)) & 1u) == 0u { continue; }
        let off = vec2<i32>(select(0, select(-1, 1, dir == 0u), (dir & 1u) == 0u), select(0, select(-1, 1, dir == 1u), (dir & 1u) == 1u));
        let opp = dir ^ 2u;
        let nsx = i32(sx) + off.x;
        let nsy = i32(sy) + off.y;
        var nb_st = vec4<f32>(0.0);
        var in_pop = 0.0;
        var nb_word = 0u;
        if nsx >= 0 && nsx < i32(sw) && nsy >= 0 && nsy < i32(sh) {
            let n_idx = u32(nsy) * sw + u32(nsx);
            nb_word = link_lds[n_idx];
            if ((nb_word >> 12u) & 1u) == 0u { continue; }
            nb_st = st_lds[n_idx];
            in_pop = pops_lds[n_idx][opp];
        } else {
            let nb_local = wg_origin + vec2<i32>(nsx - 1, nsy - 1);
            let src = source(index, nb_local);
            if !src.inside { continue; }
            let nb_at = padded(src.slot) + src.local;
            if covered(textureLoad(words_in, nb_at, 0).x) < 12u { continue; }
            nb_st = textureLoad(state_in, nb_at, 0);
            nb_word = textureLoad(link, nb_at, 0).x;
            in_pop = normalize_pops(nb_st.x, textureLoad(pops_in, nb_at, 0))[opp];
        }
        let nb_p = height_of(nb_word);
        let nb_cap = capacity(nb_p);
        let nb_film = max(nb_st.x - nb_cap, 0.0);
        let nb_wet = nb_st.x > WET;
        let film = max(w_me - cap, 0.0);
        let wet = w_me > WET;
        let out_pop = pops_lds[s_idx][dir];

        var in_passed = 0.0;
        var out_passed = 0.0;
        if wet || nb_wet {
            let k60 = 0.5 * (kappa_of(film, paper_height) + kappa_of(nb_film, nb_p));
            let t = 0.5 * (film + nb_film) / 0.45;
            let m60 = clamp(t * t * t, 0.015, 1.0);
            let pass_f = (1.0 - k60) * m60;
            if wet { in_passed = pass_f * in_pop; }
            if nb_wet { out_passed = pass_f * out_pop; }
            if wet != nb_wet {
                let drive = select(nb_film + 0.2 * (nb_p - paper_height), film + 0.2 * (paper_height - nb_p), wet);
                let pin_x = select(sx + 2u, u32(i32(sx + 2u) + off.x), wet);
                let pin_y = select(sy + 2u, u32(i32(sy + 2u) + off.y), wet);
                if drive > pin_from_rows(pin_x, pin_y, select(paper_height, nb_p, wet)) {
                    if wet { out_passed = (1.0 - KAPPA_DRY) * out_pop; } else { in_passed = (1.0 - KAPPA_DRY) * in_pop; }
                }
            }
        }
        let carried = carried_flux(st_lds[s_idx], cap, film, wet, nb_st, nb_cap, nb_film, nb_wet, out_passed - in_passed);
        out_sum += max(carried, vec3<f32>(0.0));
    }
    let limit = 0.9 * st_lds[s_idx].yzw;
    let room_me = select(vec3<f32>(1.0), limit / max(out_sum, vec3<f32>(1e-30)), out_sum > limit);
    return pack_room_u32(room_me);
}

@compute @workgroup_size(STEP_X, STEP_Y)
fn step(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(id.z);
    let local = vec2<i32>(id.xy);
    let sw = STEP_X + 2u;
    let sh = STEP_Y + 2u;
    let s_idx = (lid.y + 1u) * sw + (lid.x + 1u);

    if lane == 0u {
        atomicStore(&wettest, 0u);
        atomicStore(&changed, 0u);
        atomicStore(&flags, 0u);
        atomicStore(&wg_state, 0u);
    }
    if lane < STEP_Y + 6u { atomicStore(&wet_rows[lane], 0u); }
    workgroupBarrier();

    var dry_self = false;
    {
        let h = home(index);
        let at = h.at + local;
        let c0 = textureLoad(state_in, at, 0);
        let raw0 = textureLoad(pops_in, at, 0);
        st_lds[s_idx] = c0;
        pops_lds[s_idx] = normalize_pops(c0.x, raw0);
        dry_self = all((bitcast<vec4<u32>>(c0) | bitcast<vec4<u32>>(raw0)) == vec4<u32>(0u));
        if c0.x > 0.595 && any(c0.yzw > vec3<f32>(0.0)) { atomicOr(&wg_state, 4u); }
        if !in_doc_cell(global_cell(index, local)) || c0.x > WET { atomicOr(&wet_rows[lid.y + 3u], 1u << (lid.x + 3u)); }

        let ring1_n = 2u * sw + 2u * STEP_Y;
        if lane < ring1_n {
            let rp = perimeter_pos(lane, sw, sh);
            let rl = local - vec2<i32>(lid.xy) + vec2<i32>(rp) - vec2<i32>(1, 1);
            let rc = cell(h, rl);
            let rst = select(vec4<f32>(0.0), textureLoad(state_in, rc.at, 0), rc.inside);
            st_lds[rp.y * sw + rp.x] = rst;
            if rst.x > 0.595 && any(rst.yzw > vec3<f32>(0.0)) { atomicOr(&wg_state, 4u); }
            if !in_doc_cell(global_cell(index, rl)) || rst.x > WET { atomicOr(&wet_rows[rp.y + 2u], 1u << (rp.x + 2u)); }
        }
    }
    workgroupBarrier();

    var bypass = false;
    if dry_self {
        let nb_max_w = max(
            max(st_lds[s_idx + 1u].x, st_lds[s_idx - 1u].x),
            max(st_lds[s_idx + sw].x, st_lds[s_idx - sw].x),
        );
        if nb_max_w == 0.0 && plain_deposit(textureLoad(dep_in, padded(index) + local, 0)) {
            bypass = true;
        }
    }
    if !bypass { atomicOr(&wg_state, 1u); }
    workgroupBarrier();

    if (atomicLoad(&wg_state) & 1u) != 0u {
        let h = home(index);
        let at = h.at + local;
        let lw = textureLoad(link, at, 0).x;
        let ww = textureLoad(words_in, at, 0).x;
        link_lds[s_idx] = (lw & 4095u) | (u32(covered(ww) >= 12u) << 12u);
        let wg_origin = local - vec2<i32>(lid.xy);
        let ring1_n = 2u * sw + 2u * STEP_Y;
        if lane < ring1_n {
            let rp = perimeter_pos(lane, sw, sh);
            let r_idx = rp.y * sw + rp.x;
            let rl = wg_origin + vec2<i32>(rp) - vec2<i32>(1, 1);
            let rc = cell(h, rl);
            if rc.inside {
                pops_lds[r_idx] = normalize_pops(st_lds[r_idx].x, textureLoad(pops_in, rc.at, 0));
                let rlw = textureLoad(link, rc.at, 0).x;
                let rww = textureLoad(words_in, rc.at, 0).x;
                link_lds[r_idx] = (rlw & 4095u) | (u32(covered(rww) >= 12u) << 12u);
            } else {
                pops_lds[r_idx] = vec4<f32>(0.0);
                link_lds[r_idx] = 0u;
            }
        }
        let base_local_3 = wg_origin - vec2<i32>(3, 3);
        fill_wet_ring(index, h, base_local_3, 1u, STEP_X + 4u, STEP_Y + 4u, lane);
        if (atomicLoad(&wg_state) & 4u) != 0u {
            fill_wet_ring(index, h, base_local_3, 0u, STEP_X + 6u, STEP_Y + 6u, lane);
        }
    }
    workgroupBarrier();

    if (atomicLoad(&wg_state) & 5u) == 5u {
        let wg_origin = local - vec2<i32>(lid.xy);
        let border_n = 2u * (STEP_X + STEP_Y);
        let passes = select(1u, 2u, lane < border_n);
        for (var p = 0u; p < passes; p += 1u) {
            var csx = lid.x + 1u;
            var csy = lid.y + 1u;
            if p == 1u {
                if lane < 2u * STEP_X {
                    csx = select(lane, lane - STEP_X, lane >= STEP_X) + 1u;
                    csy = select(0u, sh - 1u, lane >= STEP_X);
                } else {
                    let j = lane - 2u * STEP_X;
                    csx = select(0u, sw - 1u, j >= STEP_Y);
                    csy = select(j, j - STEP_Y, j >= STEP_Y) + 1u;
                }
            }
            room_lds[csy * sw + csx] = compute_room(index, wg_origin, csx, csy, sw, sh);
        }
    }
    workgroupBarrier();

    if bypass {
        let settled = textureLoad(dep_in, padded(index) + local, 0);
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(state_out, dst, vec4<f32>(0.0));
            textureStore(pops_out, dst, vec4<f32>(0.0));
            textureStore(dep_out, dst, settled);
        }
    } else {
        let word = link_lds[s_idx];
        let paper_height = height_of(word);
        let cap = capacity(paper_height);
        let w_me = st_lds[s_idx].x;
        let has_pigment_wg = (atomicLoad(&wg_state) & 4u) != 0u;

        var drag = 0.0;
        var g = vec4<f32>(0.0);
        var flux_sum = vec3<f32>(0.0);

        for (var dir = 0u; dir < 4u; dir += 1u) {
            let off = vec2<i32>(select(0, select(-1, 1, dir == 0u), (dir & 1u) == 0u), select(0, select(-1, 1, dir == 1u), (dir & 1u) == 1u));
            let opp = dir ^ 2u;
            let open = ((word >> (LINK_OPEN_SHIFT + dir)) & 1u) != 0u;
            let out_pop = pops_lds[s_idx][dir];
            var g_val = out_pop;
            if open {
                let n_idx = u32(i32(lid.y + 1u) + off.y) * sw + u32(i32(lid.x + 1u) + off.x);
                let nb_w = st_lds[n_idx].x;
                let nb_word = link_lds[n_idx];
                let nb_p = height_of(nb_word);
                let nb_cap = capacity(nb_p);
                let nb_film = max(nb_w - nb_cap, 0.0);
                let nb_wet = nb_w > WET;
                let film = max(w_me - cap, 0.0);
                let wet = w_me > WET;
                let in_pop = pops_lds[n_idx][opp];

                var in_passed = 0.0;
                var out_passed = 0.0;
                var out_bounced = out_pop;
                var out_drag = 0.0;
                if wet || nb_wet {
                    let k60 = 0.5 * (kappa_of(film, paper_height) + kappa_of(nb_film, nb_p));
                    let t = 0.5 * (film + nb_film) / 0.45;
                    let m60 = clamp(t * t * t, 0.015, 1.0);
                    let pass_f = (1.0 - k60) * m60;
                    if wet { in_passed = pass_f * in_pop; }
                    if nb_wet {
                        out_passed = pass_f * out_pop;
                        out_bounced = k60 * out_pop;
                        out_drag = (1.0 - k60) * (1.0 - m60) * out_pop;
                    }
                    if wet != nb_wet {
                        let drive = select(nb_film + 0.2 * (nb_p - paper_height), film + 0.2 * (paper_height - nb_p), wet);
                        let pin_x = select(lid.x + 3u, u32(i32(lid.x + 3u) + off.x), wet);
                        let pin_y = select(lid.y + 3u, u32(i32(lid.y + 3u) + off.y), wet);
                        if drive > pin_from_rows(pin_x, pin_y, select(paper_height, nb_p, wet)) {
                            if wet {
                                out_passed = (1.0 - KAPPA_DRY) * out_pop;
                                out_bounced = KAPPA_DRY * out_pop;
                            } else {
                                in_passed = (1.0 - KAPPA_DRY) * in_pop;
                            }
                        }
                    }
                }
                drag += out_drag;
                g_val = in_passed + out_bounced;

                if ((word >> 12u) & 1u) != 0u && ((nb_word >> 12u) & 1u) != 0u {
                    let c_now = st_lds[s_idx];
                    let nb_st = st_lds[n_idx];
                    let carried = carried_flux(c_now, cap, film, wet, nb_st, nb_cap, nb_film, nb_wet, out_passed - in_passed);
                    let room_me = select(vec3<f32>(1.0), unpack_room_u32(room_lds[s_idx]),
                        has_pigment_wg && c_now.x > 0.595 && any(c_now.yzw > vec3<f32>(0.0)) && any(carried > vec3<f32>(0.0)));
                    let room_nb = select(vec3<f32>(1.0), unpack_room_u32(room_lds[n_idx]),
                        has_pigment_wg && nb_st.x > 0.595 && any(nb_st.yzw > vec3<f32>(0.0)) && any(carried < vec3<f32>(0.0)));
                    flux_sum += carried * select(room_nb, room_me, carried > vec3<f32>(0.0));
                }
            }
            g += vec4<f32>(select(0.0, g_val, opp == 0u), select(0.0, g_val, opp == 1u), select(0.0, g_val, opp == 2u), select(0.0, g_val, opp == 3u));
        }

        let rest_new = max(w_me - sum4(pops_lds[s_idx]), 0.0) + drag;
        let rho = rest_new + sum4(g);
        var u = vec2<f32>(g.x - g.z, g.y - g.w) / max(rho, 1e-6);
        let speed = length(u);
        if speed > 0.3 { u *= 0.3 / max(speed, 1e-9); }
        let feq = (rho / 6.0) * (vec4<f32>(1.0) + 3.0 * vec4<f32>(u.x, u.y, -u.x, -u.y));
        let feq0 = rho - sum4(feq);
        let d_dir = feq - g;
        let d0 = feq0 - rest_new;
        let e_mode = (sum4(d_dir) - 4.0 * d0) * 0.05;
        let e_corr = (OMEGA_E - OMEGA) * e_mode;
        let f_dir = max(g + OMEGA * d_dir + vec4<f32>(e_corr), vec4<f32>(0.0));
        let f0 = max(rest_new + OMEGA * d0 - 4.0 * e_corr, 0.0);
        let f_total = f0 + sum4(f_dir);
        let pops = select(vec4<f32>(0.0), f_dir * (rho / max(f_total, 1e-9)), f_total > 1e-9);

        let wet_sides = wet_sides_from_rows(lid.x + 3u, lid.y + 3u);
        let edge = select(0.0, (4.0 - f32(wet_sides)) * 0.25, rho > WET);
        let w2 = max(rho - DT * params.evaporation * EVAPORATION * (1.0 + EDGE_EVAPORATION * edge), 0.0);
        var populations = select(vec4<f32>(0.0), pops * (w2 / max(rho, 1e-30)), w2 >= MOBILE);
        let psum = sum4(populations);
        if psum > w2 { populations *= (w2 / psum) * 0.9999999; }
        let edges = rim(local);
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            textureStore(pops_out, copy_at(index, local, edges, copy), populations);
        }

        let c = st_lds[s_idx];
        let pigment = max(c.yzw - flux_sum, vec3<f32>(0.0));
        let film2 = max(w2 - cap, 0.0);
        let deposit = textureLoad(dep_in, padded(index) + local, 0);
        let lifted = deposit.xyz * clamp(params.relift * clamp(film2 / 0.6, 0.0, 1.0), 0.0, 1.0);
        let m_pre = pigment + lifted;
        let d_pre = max(deposit.xyz - lifted, vec3<f32>(0.0));
        let locked = w2 < SETTLE;
        let m_out = select(m_pre, vec3<f32>(0.0), locked);
        let d_out = select(d_pre, d_pre + m_pre, locked);
        let peak_sat = max(deposit.w, min(w2 / cap, 2.0));
        let state = max(vec4<f32>(w2, m_out), vec4<f32>(0.0));
        let settled = max(vec4<f32>(d_out, peak_sat), vec4<f32>(0.0));
        for (var copy = 0; copy < 4; copy += 1) {
            if !reaches(edges, copy) { continue; }
            let dst = copy_at(index, local, edges, copy);
            textureStore(state_out, dst, state);
            textureStore(dep_out, dst, settled);
        }

        let phi0 = phi_of(c.x, cap);
        let phi1 = phi_of(w2, cap);
        let sf0 = phi0 * (1.0 + WET_DARKENING * clamp(c.x / cap, 0.0, 1.0));
        let sf1 = phi1 * (1.0 + WET_DARKENING * clamp(w2 / cap, 0.0, 1.0));
        let ds = select(m_out * sf1 - c.yzw * sf0, vec3<f32>(0.0), all(m_out == c.yzw) && sf1 == sf0);
        let dd = select((d_out + m_out * (1.0 - phi1)) - (deposit.xyz + c.yzw * (1.0 - phi0)), vec3<f32>(0.0),
            all(d_out == deposit.xyz) && all(m_out == c.yzw) && phi1 == phi0);
        let ext_before = max(deposit.w, min(c.x / cap, 2.0));
        let ext_after = max(peak_sat, min(w2 / cap, 2.0));
        let cov0 = clamp(1.4 * ext_before, 0.0, 1.0);
        let cov1 = clamp(1.4 * ext_after, 0.0, 1.0);
        let change = channel_span(ds) + 1.8 * channel_span(dd)
            + 9.4 * abs(cov1 - cov0) + 4.0 * abs(clamp(ext_after, 0.0, 1.0) - clamp(ext_before, 0.0, 1.0));
        let cov_dirty = cov1 != cov0;
        if cov_dirty { atomicOr(&wg_state, 2u | (border_flags(local) << 8u)); }
        let quiet_flag = select(0u, NOT_QUIET, w2 > WET && (speed >= 2e-3 || change > NOTICED));
        let reached = select(0u, rim_border_flags(local), change > 0.0) | select(0u, border_flags(local), cov_dirty);
        note(w2, select(0u, edge_flags(local), w2 > WET) | quiet_flag, change, reached);
    }
    workgroupBarrier();
    if lane == 0u {
        let st = atomicLoad(&wg_state);
        if (st & 1u) != 0u { report(index); }
        if (st & 2u) != 0u { mark_reach_dirty(index, (st >> 8u) & 255u); }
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
        report_change(index, select(0u, bitcast<u32>(1.0), (packed & GREW) != 0u), packed);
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
        for (var x = 0; x < 4; x += 1) {
            let bit = u32(y * 4 + x);
            let level = level_u32(coverage_at(idx, corner + vec2<f32>(f32(x), f32(y)) + 0.5, row[x]), selected, documented, bit);
            sum_levels += level;
            word = raised(word, level, bit);
        }
    }
    return vec2<u32>(sum_levels, word);
}

@compute @workgroup_size(16, 16)
fn inject(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatched(group.z);
    if !wg_dabs_hit(index, group.xy) { return; }
    if lane == 0u { atomicStore(&wg_state, 0u); }
    workgroupBarrier();

    let local = vec2<i32>(id.xy);
    var state = vec4<f32>(0.0);
    var word = 0u;
    var first = 0.0;
    var selected = 0u;
    var documented = 0u;
    var bits = 0u;
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let centre = dabs[i].center;
        let max_r = max(dabs[i].radii.x, dabs[i].radii.y);
        let low = vec2<f32>((slots[index].tile * SLOT + vec2<i32>(group.xy) * 16) * 4) + 2.0;
        if dabs[i].flow <= 0.0 || length(clamp(centre, low, low + 60.0) - centre) > max_r * 1.07 + 5.0 { continue; }
        let global = global_cell(index, local);
        if length(vec2<f32>(global * 4) + 2.0 - centre) > max_r * 1.07 + 4.0 { continue; }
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
        if res.y != word { bits |= 4u; }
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
    }
    workgroupBarrier();
    if lane == 0u {
        let st = atomicLoad(&wg_state);
        if (st & 1u) != 0u { mark_reach_dirty(index, (st >> 8u) & 255u); }
    }
}

var<workgroup> row_a: array<f32, 74>;
var<workgroup> row_b: array<f32, 74>;
var<workgroup> row_h1: array<f32, 74>;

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

@compute @workgroup_size(64, 1)
fn reach_h(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = reach_slot(gid.z);
    if reach_dirty_ro[index] == 0u { return; }
    let needs_water = reach_slots[3].w != 0u;
    let h = home(index);
    let tile_g = slots[index].tile * SLOT;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let row_y = i32(gid.y) - 5;
    let lo_i = clamp(-tile_g.x + 5, 0, 73);
    let hi_i = clamp(doc_max.x - tile_g.x + 5, 0, 73);
    for (var i = i32(lane); i < 74; i += 64) {
        row_a[i] = extent_at(index, tile_g, doc_max, h, vec2<i32>(i - 5, row_y), needs_water);
    }
    workgroupBarrier();
    let out_x = i32(gid.z & 3u) * PITCH;
    let out_y = i32(gid.z >> 2u) * 74 + i32(gid.y);
    if lo_i == 0 && hi_i == 73 {
        for (var o = i32(lane); o < 66; o += 64) {
            let i = o + 4;
            let h1 = (row_a[i - 1] + 2.0 * row_a[i] + row_a[i + 1]) * 0.25;
            let h4 = (row_a[i - 4] + 8.0 * row_a[i - 3] + 28.0 * row_a[i - 2] + 56.0 * row_a[i - 1]
                + 70.0 * row_a[i] + 56.0 * row_a[i + 1] + 28.0 * row_a[i + 2] + 8.0 * row_a[i + 3] + row_a[i + 4]) / 256.0;
            textureStore(reach_h_out, vec2<i32>(out_x + o, out_y), vec4<u32>(pack2x16unorm(vec2<f32>(h1, h4)), 0u, 0u, 0u));
        }
        return;
    }
    for (var p = 0; p < 2; p += 1) {
        for (var i = i32(lane); i < 74; i += 64) {
            let xc = clamp(i, lo_i, hi_i);
            let v = (row_a[max(xc - 1, lo_i)] + 2.0 * row_a[xc] + row_a[min(xc + 1, hi_i)]) * 0.25;
            row_b[i] = v;
            if p == 0 { row_h1[i] = v; }
        }
        workgroupBarrier();
        for (var i = i32(lane); i < 74; i += 64) {
            let xc = clamp(i, lo_i, hi_i);
            row_a[i] = (row_b[max(xc - 1, lo_i)] + 2.0 * row_b[xc] + row_b[min(xc + 1, hi_i)]) * 0.25;
        }
        workgroupBarrier();
    }
    for (var o = i32(lane); o < 66; o += 64) {
        let i = o + 4;
        textureStore(reach_h_out, vec2<i32>(out_x + o, out_y), vec4<u32>(pack2x16unorm(vec2<f32>(row_h1[i], row_a[i])), 0u, 0u, 0u));
    }
}

@compute @workgroup_size(1, 64)
fn reach_v(@builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = reach_slot(gid.z);
    if reach_dirty_ro[index] == 0u { return; }
    let col_x = i32(gid.x);
    let tile_y = slots[index].tile.y * SLOT;
    let doc_max_y = max(doc_cells().y - 1, 0);
    let lo_i = clamp(-tile_y + 5, 0, 73);
    let hi_i = clamp(doc_max_y - tile_y + 5, 0, 73);
    let in_x = i32(gid.z & 3u) * PITCH + col_x;
    let in_base = i32(gid.z >> 2u) * 74;
    for (var i = i32(lane); i < 74; i += 64) {
        let v = unpack2x16unorm(textureLoad(reach_h_in, vec2<i32>(in_x, in_base + i), 0).x);
        row_h1[i] = v.x;
        row_a[i] = v.y;
    }
    workgroupBarrier();
    let slot_base = place(index) * PITCH;
    if lo_i == 0 && hi_i == 73 {
        for (var o = i32(lane); o < 66; o += 64) {
            let i = o + 4;
            let b1 = (row_h1[i - 1] + 2.0 * row_h1[i] + row_h1[i + 1]) * 0.25;
            let b4 = (row_a[i - 4] + 8.0 * row_a[i - 3] + 28.0 * row_a[i - 2] + 56.0 * row_a[i - 1]
                + 70.0 * row_a[i] + 56.0 * row_a[i + 1] + 28.0 * row_a[i + 2] + 8.0 * row_a[i + 3] + row_a[i + 4]) / 256.0;
            textureStore(reach_out, slot_base + vec2<i32>(col_x, o), vec4<f32>(max(b4, 0.9 * b1), 0.0, 0.0, 0.0));
        }
        return;
    }
    for (var p = 0; p < 2; p += 1) {
        for (var i = i32(lane); i < 74; i += 64) {
            let yc = clamp(i, lo_i, hi_i);
            row_b[i] = (row_a[max(yc - 1, lo_i)] + 2.0 * row_a[yc] + row_a[min(yc + 1, hi_i)]) * 0.25;
        }
        workgroupBarrier();
        for (var i = i32(lane); i < 74; i += 64) {
            let yc = clamp(i, lo_i, hi_i);
            row_a[i] = (row_b[max(yc - 1, lo_i)] + 2.0 * row_b[yc] + row_b[min(yc + 1, hi_i)]) * 0.25;
        }
        workgroupBarrier();
    }
    for (var o = i32(lane); o < 66; o += 64) {
        let yc = clamp(o + 4, lo_i, hi_i);
        let b1 = (row_h1[max(yc - 1, lo_i)] + 2.0 * row_h1[yc] + row_h1[min(yc + 1, hi_i)]) * 0.25;
        textureStore(reach_out, slot_base + vec2<i32>(col_x, o), vec4<f32>(max(row_a[o + 4], 0.9 * b1), 0.0, 0.0, 0.0));
    }
}

@compute @workgroup_size(16)
fn clear_reach_dirty(@builtin(local_invocation_index) lane: u32) {
    if lane < reach_slots[3].z {
        atomicStore(&reach_dirty[reach_slot(lane)], 0u);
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

var<workgroup> bake_dep: array<vec4<f32>, 36>;
var<workgroup> bake_sus: array<vec4<f32>, 36>;
var<workgroup> bake_reach: array<f32, 36>;
var<workgroup> bake_words: array<u32, 16>;

@compute @workgroup_size(16, 16)
fn bake(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) gid: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = baked.x;
    let h = home(index);
    let base_cell = vec2<i32>(gid.xy) * 4;
    if lane == 0u { atomicStore(&wg_state, 0u); }
    workgroupBarrier();
    if lane < 16u {
        let cx = i32(lane & 3u);
        let cy = i32(lane >> 2u);
        let w = textureLoad(words_in, h.at + base_cell + vec2<i32>(cx, cy), 0).x;
        bake_words[lane] = w;
        if w != 0u { atomicOr(&wg_state, 1u); }
    }
    workgroupBarrier();
    let has_paint = atomicLoad(&wg_state) != 0u;
    let doc_max = max(doc_cells() - vec2<i32>(1), vec2<i32>(0));
    let tile_g = slots[index].tile * SLOT;
    let clamp_base = min(base_cell, doc_max - tile_g);
    if has_paint && lane < 36u {
        let cx = i32(lane % 6u);
        let cy = i32(lane / 6u);
        let g = clamp(tile_g + clamp_base + vec2<i32>(cx - 1, cy - 1), vec2<i32>(0), doc_max);
        let cl = g - tile_g;
        let in_pad = cl.x >= -1 && cl.x <= SLOT && cl.y >= -1 && cl.y <= SLOT;
        let c = cell(h, cl);
        if in_pad && c.inside {
            let s = textureLoad(state_in, c.at, 0);
            let d = textureLoad(dep_in, c.at, 0);
            let p = height_of(textureLoad(link, c.at, 0).x);
            let cap = capacity(p);
            let ext = max(d.w, min(s.x / cap, 2.0));
            let wt = clamp(ext, 0.0, 1.0);
            let phi = phi_of(s.x, cap);
            let wet_gain = 1.0 + WET_DARKENING * clamp(s.x / cap, 0.0, 1.0);
            let sus = s.yzw * (phi * wet_gain);
            let dep = d.xyz + s.yzw * (1.0 - phi);
            bake_dep[lane] = vec4<f32>(dep * wt, wt);
            bake_sus[lane] = vec4<f32>(sus * wt, p);
        } else {
            bake_dep[lane] = vec4<f32>(0.0);
            bake_sus[lane] = vec4<f32>(0.0, 0.0, 0.0, absent_cell_height(g));
        }
        bake_reach[lane] = select(0.0, textureLoad(reach_in, h.at + cl, 0).x, in_pad);
    }
    workgroupBarrier();

    let pixel = vec2<i32>(id.xy);
    let cell_in_wg = vec2<u32>(lid.xy) >> vec2<u32>(2u);
    let word = bake_words[cell_in_wg.y * 4u + cell_in_wg.x];
    let within = vec2<i32>(lid.xy & vec2<u32>(3u));
    let level = level_at(word, within);
    var paint = vec4<f32>(0.0);
    if baked.y != 0u || level != 0u {
        var t = vec3<f32>(1.0);
        if level != 0u {
            let position = (vec2<f32>(pixel) + 0.5) / 4.0 - 0.5;
            let gpos = clamp(vec2<f32>(tile_g) + position, vec2<f32>(0.0), vec2<f32>(doc_max));
            let o = vec2<i32>(floor(gpos)) - tile_g;
            let f = gpos - vec2<f32>(tile_g + o);
            let r0 = vec2<u32>(o - clamp_base + vec2<i32>(1));
            let i00 = r0.y * 6u + r0.x;
            let i10 = i00 + 1u;
            let i01 = i00 + 6u;
            let i11 = i01 + 1u;
            let w00 = (1.0 - f.x) * (1.0 - f.y);
            let w10 = f.x * (1.0 - f.y);
            let w01 = (1.0 - f.x) * f.y;
            let w11 = f.x * f.y;
            let cover = w00 * bake_reach[i00] + w10 * bake_reach[i10] + w01 * bake_reach[i01] + w11 * bake_reach[i11];
            let local = base_cell + vec2<i32>(cell_in_wg);
            let pixel_h = paper_pixel(origin(index) + local, within);
            let alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5)) * (f32(level) / 3.0);
            if alpha > 0.0 {
                let d00 = bake_dep[i00];
                let d10 = bake_dep[i10];
                let d01 = bake_dep[i01];
                let d11 = bake_dep[i11];
                let s00 = bake_sus[i00];
                let s10 = bake_sus[i10];
                let s01 = bake_sus[i01];
                let s11 = bake_sus[i11];
                let dep = w00 * d00.xyz + w10 * d10.xyz + w01 * d01.xyz + w11 * d11.xyz;
                let sus = w00 * s00.xyz + w10 * s10.xyz + w01 * s01.xyz + w11 * s11.xyz;
                let wt_sum = w00 * d00.w + w10 * d10.w + w01 * d01.w + w11 * d11.w;
                let p_up = w00 * s00.w + w10 * s10.w + w01 * s01.w + w11 * s11.w;
                let norm = max(wt_sum, 1e-3);
                let gran_g = (GRANULATION * 0.5) * GRAN_RGB;
                let gran = (vec3<f32>(1.0) + gran_g * (0.5 - pixel_h)) / max(vec3<f32>(1.0) + gran_g * (0.5 - p_up), vec3<f32>(1e-3));
                let density = (dep / norm) * gran + (sus / norm);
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
