const SLOT: i32 = 64;
const SIDE: i32 = SLOT + 2;
const RING: u32 = u32(4 * SIDE - 4);
const ATLAS_SLOTS: u32 = 32u;
const MISSING: u32 = 0xffffffffu;
const CLOSED_LINK: u32 = 63u;
const CLOSED_AXES: u32 = (CLOSED_LINK << 8u) | (CLOSED_LINK << 14u) | (CLOSED_LINK << 20u) | (CLOSED_LINK << 26u);

const CAP: f32 = 0.3;
const WET: f32 = 0.002;
const MOBILE: f32 = 6.1035156e-5;
const EVAPORATION: f32 = 0.09;
const EDGE_EVAPORATION: f32 = 12.0;
const DEPOSIT: f32 = 0.25;
const GRANULATION: f32 = 1.4;
const WET_GRANULATION: f32 = 0.5;
const PAPER_BLOCKING: f32 = 0.3;
const LIFT: f32 = 1.5;
const SETTLE: f32 = 0.012;
const GAIN_CAP: f32 = 16.0;
const WET_DARKENING: f32 = 0.35;
const K_W: f32 = WET_DARKENING / CAP;
const NOTICED: f32 = 1.0 / 16384.0;
const EDGE_REACH: i32 = 8;
const ACTIVITY: u32 = 4u;
const BORDERS: u32 = 255u << 8u;
const GREW: u32 = 1u << 16u;

struct Slot { tile: vec2<i32>, present: u32, pad: u32, axis: vec4<u32>, diagonal: vec4<u32> }

struct Params {
    dt: f32,
    blocking: f32,
    evaporation: f32,
    deposit: f32,
    wet_edge: f32,
    rim_decay: f32,
    lift: f32,
    pin: f32,
    wick: f32,
    extent: vec2<u32>,
    spread: f32,
    grain: vec4<f32>,
    axes: vec4<f32>,
    finish: vec4<f32>,
    luma: vec4<f32>,
}

struct Dab { center: vec2<f32>, radii: vec2<f32>, rotation: vec2<f32>, hardness: f32, water: f32, absorbance: vec3<f32>, pickup: f32, flow: f32, pad0: f32, pad1: f32, pad2: f32 }

@group(0) @binding(0) var<storage, read> slots: array<Slot>;
@group(0) @binding(1) var<storage, read> dispatch: array<u32>;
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

fn place(index: u32) -> vec2<i32> { return vec2<i32>(i32(index % ATLAS_SLOTS), i32(index / ATLAS_SLOTS)); }
fn origin(index: u32) -> vec2<i32> { return place(index) * SLOT; }
fn padded(index: u32) -> vec2<i32> { return place(index) * PITCH + 1; }
fn global_cell(index: u32, local: vec2<i32>) -> vec2<i32> { return slots[index].tile * SLOT + local; }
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
    let side = vec2<u32>(local >= vec2<i32>(0)) + vec2<u32>(local >= vec2<i32>(SLOT));
    return Cell(home.at + local, ((home.present >> (side.y * 3u + side.x)) & 1u) != 0u);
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
    let index = dispatch[id.z];
    let edge = source(index, ring(id.x));
    textureStore(state_out, vec2<u32>(id.x, index), textureLoad(state_in, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_values(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatch[id.z];
    textureStore(state_out, padded(index) + ring(id.x), textureLoad(state_in, vec2<u32>(id.x, index), 0));
}

@compute @workgroup_size(64)
fn border_words(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatch[id.z];
    let edge = source(index, ring(id.x));
    textureStore(words_out, vec2<u32>(id.x, index), textureLoad(words_in, padded(edge.slot) + edge.local, 0));
}

@compute @workgroup_size(64)
fn halo_words(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= RING { return; }
    let index = dispatch[id.z];
    textureStore(words_out, padded(index) + ring(id.x), textureLoad(words_in, vec2<u32>(id.x, index), 0));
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
fn gate_of(word: u32) -> f32 { return select(0.0, 1.0, covered(word) >= 12u); }
fn level_at(word: u32, pixel: vec2<i32>) -> u32 { return (word >> (2u * u32(pixel.y * 4 + pixel.x))) & 3u; }
fn own_code(word: u32) -> u32 { return word & 255u; }
fn link_code(word: u32, direction: u32) -> u32 { return (word >> (6u * direction + 8u)) & 63u; }
fn height_of(word: u32) -> f32 { return 1.0 - f32(own_code(word)) / 255.0; }
fn blocking_code(code: u32) -> u32 { return min(code >> 2u, CLOSED_LINK - 1u); }
fn kappa(code: u32) -> f32 { return 1.0 - min(1.0, params.spread * (1.0 - clamp(params.blocking * (1.0 + PAPER_BLOCKING * (f32(code) / 63.0 - 0.5)), 0.0, 0.95))); }
fn capacity(paper_height: f32) -> f32 { return CAP * (0.6 + 0.8 * (1.0 - paper_height)); }
fn conc_of(s: vec4<f32>) -> vec3<f32> { return s.yzw / max(s.x, 1e-5); }

fn paper_row(at: vec2<i32>, row: i32) -> vec4<f32> { return textureLoad(paper, vec2<i32>(at.x * 4 + row, at.y), 0); }
fn paper_pixel(at: vec2<i32>, pixel: vec2<i32>) -> f32 { return paper_row(at, pixel.y)[pixel.x]; }
fn cell_paper_mean(at: vec2<i32>) -> f32 {
    return dot(paper_row(at, 0) + paper_row(at, 1) + paper_row(at, 2) + paper_row(at, 3), vec4<f32>(1.0)) / 16.0;
}

@compute @workgroup_size(16, 16)
fn fill_paper(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let texel = vec2<i32>(id.xy);
    let local = vec2<i32>(texel.x / 4, texel.y);
    let row = vec2<f32>(global_cell(index, local) * 4) + vec2<f32>(0.5, f32(texel.x % 4) + 0.5);
    var heights = vec4<f32>(0.0);
    for (var i = 0; i < 4; i += 1) {
        heights[i] = paper_sample(paper_source, paper_sampler, row + vec2<f32>(f32(i), 0.0), params.grain, params.axes);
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
fn paper_code(at: vec2<i32>) -> u32 { return u32(round((1.0 - cell_paper_mean(at)) * 255.0)); }
fn neighbour_code(index: u32, local: vec2<i32>, offset: vec2<i32>) -> u32 {
    let c = source(index, local + offset);
    if !c.inside || excluded(global_cell(index, local) + offset) { return CLOSED_LINK; }
    return blocking_code(paper_code(origin(c.slot) + c.local));
}

@compute @workgroup_size(16, 16)
fn links(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    var word = paper_code(origin(index) + local);
    if excluded(global_cell(index, local)) {
        word |= CLOSED_AXES;
    } else {
        word |= neighbour_code(index, local, vec2<i32>(1, 0)) << 8u;
        word |= neighbour_code(index, local, vec2<i32>(0, 1)) << 14u;
        word |= neighbour_code(index, local, vec2<i32>(-1, 0)) << 20u;
        word |= neighbour_code(index, local, vec2<i32>(0, -1)) << 26u;
    }
    textureStore(link_out, padded(index) + local, vec4<u32>(word, 0u, 0u, 0u));
}

struct Neighbour { state: vec4<f32>, inside: bool }

fn neighbour_state(c: Cell) -> Neighbour { return Neighbour(textureLoad(state_in, c.at, 0), c.inside); }

fn receive(own_wet: bool, incoming: f32, k_own: f32) -> f32 {
    return (1.0 - select(k_own, 1.0 - params.wick, !own_wet && incoming <= params.pin / 6.0)) * incoming;
}

fn send_back(n: Neighbour, open: bool, outgoing: f32, k_receiver: f32) -> f32 {
    if !(n.inside && open) { return outgoing; }
    return select(k_receiver, 1.0 - params.wick, !(n.state.x > WET) && outgoing <= params.pin / 6.0) * outgoing;
}

fn edge_flags(local: vec2<i32>) -> u32 {
    return select(0u, 1u, local.x >= SLOT - EDGE_REACH) | select(0u, 2u, local.y >= SLOT - EDGE_REACH)
        | select(0u, 4u, local.x < EDGE_REACH) | select(0u, 8u, local.y < EDGE_REACH);
}

fn border_flags(local: vec2<i32>) -> u32 {
    let r = rim(local);
    let corner = select(select(3u, 2u, r.x < 0), select(0u, 1u, r.x < 0), r.y > 0);
    return select(0u, 1u, r.x > 0) | select(0u, 2u, r.y > 0) | select(0u, 4u, r.x < 0) | select(0u, 8u, r.y < 0)
        | select(0u, 16u << corner, all(r != vec2<i32>(0)));
}

fn largest(v: vec4<f32>) -> f32 { return max(max(v.x, v.y), max(v.z, v.w)); }

var<workgroup> wettest: atomic<u32>;
var<workgroup> changed: atomic<u32>;
var<workgroup> flags: atomic<u32>;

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

override STEP_X: u32;
override STEP_Y: u32;

fn plain_deposit(v: vec3<f32>) -> bool {
    let b = bitcast<vec3<u32>>(v);
    return all((b == vec3<u32>(0u)) | ((b >= vec3<u32>(0x00800000u)) & (b < vec3<u32>(0x7F800000u))));
}

fn incoming_quiet(h: Home, local: vec2<i32>) -> bool {
    let cw = cell(h, local - vec2<i32>(1, 0));
    if cw.inside && bitcast<u32>(textureLoad(pops_in, cw.at, 0).x) != 0u { return false; }
    let cs = cell(h, local - vec2<i32>(0, 1));
    if cs.inside && bitcast<u32>(textureLoad(pops_in, cs.at, 0).y) != 0u { return false; }
    let ce = cell(h, local + vec2<i32>(1, 0));
    if ce.inside && bitcast<u32>(textureLoad(pops_in, ce.at, 0).z) != 0u { return false; }
    let cn = cell(h, local + vec2<i32>(0, 1));
    return !(cn.inside && bitcast<u32>(textureLoad(pops_in, cn.at, 0).w) != 0u);
}

@compute @workgroup_size(STEP_X, STEP_Y)
fn step(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let h = home(index);
    let me = cell(h, local);
    let c = textureLoad(state_in, me.at, 0);
    let own = textureLoad(pops_in, me.at, 0);
    var state = vec4<f32>(0.0);
    var populations = vec4<f32>(0.0);
    var settled = vec4<f32>(0.0);
    var bypass = false;
    if all((bitcast<vec4<u32>>(c) | bitcast<vec4<u32>>(own)) == vec4<u32>(0u)) {
        let deposit = textureLoad(dep_in, me.at, 0);
        if bitcast<u32>(deposit.w) == 0u && plain_deposit(deposit.xyz) && incoming_quiet(h, local) {
            settled = deposit;
            bypass = true;
        }
    }
    if !bypass {
        let word = textureLoad(link, me.at, 0).x;
        let open = vec4<u32>(link_code(word, 0u), link_code(word, 1u), link_code(word, 2u), link_code(word, 3u)) != vec4<u32>(CLOSED_LINK);
        let wet = c.x > WET;
        let k = kappa(blocking_code(own_code(word)));
        let cw = cell(h, local - vec2<i32>(1, 0));
        let w = neighbour_state(cw);
        let m1 = select(0.0, receive(wet, textureLoad(pops_in, cw.at, 0).x, k), w.inside && open.z);
        let b3 = send_back(w, open.z, own.z, kappa(link_code(word, 2u)));
        let wet_w = select(0.0, 1.0, w.inside && w.state.x > WET);
        let conc_w = conc_of(w.state);
        let cs = cell(h, local - vec2<i32>(0, 1));
        let s = neighbour_state(cs);
        let m2 = select(0.0, receive(wet, textureLoad(pops_in, cs.at, 0).y, k), s.inside && open.w);
        let b4 = send_back(s, open.w, own.w, kappa(link_code(word, 3u)));
        let wet_s = select(0.0, 1.0, s.inside && s.state.x > WET);
        let conc_s = conc_of(s.state);
        let ce = cell(h, local + vec2<i32>(1, 0));
        let e = neighbour_state(ce);
        let m3 = select(0.0, receive(wet, textureLoad(pops_in, ce.at, 0).z, k), e.inside && open.x);
        let b1 = send_back(e, open.x, own.x, kappa(link_code(word, 0u)));
        let wet_e = select(0.0, 1.0, e.inside && e.state.x > WET);
        let conc_e = conc_of(e.state);
        let cn = cell(h, local + vec2<i32>(0, 1));
        let n = neighbour_state(cn);
        let m4 = select(0.0, receive(wet, textureLoad(pops_in, cn.at, 0).w, k), n.inside && open.y);
        let b2 = send_back(n, open.y, own.y, kappa(link_code(word, 1u)));
        let wet_n = select(0.0, 1.0, n.inside && n.state.x > WET);
        let conc_n = conc_of(n.state);
        let size = vec2<f32>(textureDimensions(words_in));
        let low = textureGather(0, words_in, gather_sampler, vec2<f32>(me.at) / size);
        let high = textureGather(0, words_in, gather_sampler, vec2<f32>(me.at + 1) / size);
        let gates = vec4<f32>(gate_of(high.z), gate_of(high.x), gate_of(low.x), gate_of(low.z));
        let own_gate = gate_of(low.y);
        let rest = c.x - dot(own, vec4<f32>(1.0));
        let sent = dot(own - vec4<f32>(b1, b2, b3, b4), gates);
        let arriving = m1 * conc_w + m2 * conc_s + m3 * conc_e + m4 * conc_n;
        let transport = own_gate * arriving - sent * conc_of(c);
        let g = vec4<f32>(m1 + b3, m2 + b4, m3 + b1, m4 + b2);
        let streamed = rest + dot(g, vec4<f32>(1.0));
        var u = vec2<f32>(g.x - g.z, g.y - g.w) / max(streamed, 1e-5);
        let speed = length(u);
        if speed > 0.3 { u *= 0.3 / max(speed, 1e-9); }
        let pigment = max(c.yzw + transport, vec3<f32>(0.0));
        let pops = (streamed / 6.0) * (vec4<f32>(1.0) + 3.0 * vec4<f32>(u.x, u.y, -u.x, -u.y));
        let dry = dot(vec4<f32>(1.0) - vec4<f32>(wet_e, wet_n, wet_w, wet_s), vec4<f32>(1.0));
        let deposit = textureLoad(dep_in, me.at, 0);
        let paper_height = height_of(word);
        let edge = select(0.0, dry / 4.0, streamed > WET);
        let w2 = max(streamed - params.dt * params.evaporation * EVAPORATION * (1.0 + EDGE_EVAPORATION * edge), 0.0);
        let cap = capacity(paper_height);
        let film = max(w2 - cap, 0.0);
        let thin = clamp(1.0 - film / (CAP * 0.6), 0.08, 1.0);
        let arrival = clamp((w2 - c.x) / CAP, 0.0, 1.0) * select(0.0, 1.0, film <= 0.02);
        let decayed = deposit.w * params.rim_decay;
        let base_rate = clamp(params.dt * params.deposit * DEPOSIT * thin * (1.0 + WET_GRANULATION * (0.5 - paper_height)), 0.0, 1.0);
        let rate = 1.0 - (1.0 - base_rate) * exp(-params.wet_edge * decayed);
        let moved = select(pigment * rate, pigment, w2 < SETTLE);
        let lift = deposit.xyz * clamp(params.dt * LIFT * params.lift * clamp(film / CAP, 0.0, 1.0), 0.0, 1.0);
        let suspended = select(transport + lift - moved, lift - c.yzw, w2 < SETTLE);
        state = max(vec4<f32>(w2, c.yzw + suspended), vec4<f32>(0.0));
        populations = select(vec4<f32>(0.0), pops * (w2 / max(streamed, 1e-30)), w2 >= MOBILE);
        settled = max(deposit + vec4<f32>(moved - lift, arrival - decayed), vec4<f32>(0.0));
        let change = max(largest(abs(state - c) * vec4<f32>(K_W, 1.0, 1.0, 1.0)), largest(abs(settled - deposit)));
        note(w2, select(0u, edge_flags(local), w2 > WET), change, select(0u, border_flags(local), change > NOTICED));
    }
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if !reaches(edges, copy) { continue; }
        let at = copy_at(index, local, edges, copy);
        textureStore(state_out, at, state);
        textureStore(pops_out, at, populations);
        textureStore(dep_out, at, settled);
    }
    workgroupBarrier();
    if lane == 0u { report(index); }
}

fn joins(pixel: vec2<i32>, first: vec2<i32>, c: f32, wx: f32, wy: f32, height: f32, scale: f32) -> u32 {
    let o = abs(2.0 * vec2<f32>(pixel) - 3.0) / 8.0;
    let wp = c + o.x * (wx - c) + o.y * (wy - c);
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
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let h = home(index);
    let me = cell(h, local);
    let word = textureLoad(words_in, me.at, 0).x;
    var out = word;
    if word != 0xFFFFFFFFu {
        let c = textureLoad(state_in, me.at, 0).x;
        let e = textureLoad(state_in, cell(h, local + vec2<i32>(1, 0)).at, 0).x;
        let n = textureLoad(state_in, cell(h, local + vec2<i32>(0, 1)).at, 0).x;
        let w = textureLoad(state_in, cell(h, local - vec2<i32>(1, 0)).at, 0).x;
        let s = textureLoad(state_in, cell(h, local - vec2<i32>(0, 1)).at, 0).x;
        let scale = 1.0 / (0.7 * capacity(height_of(textureLoad(link, me.at, 0).x)));
        let first = global_cell(index, local) * 4;
        var joined = 0u;
        if max(c, max(max(e, n), max(w, s))) * scale + 0.25 > 1.0 {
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

    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if reaches(edges, copy) { textureStore(words_out, copy_at(index, local, edges, copy), vec4<u32>(out, 0u, 0u, 0u)); }
    }
    if out != word { atomicOr(&flags, GREW | (border_flags(local) << 8u)); }
    workgroupBarrier();
    if lane == 0u {
        let packed = atomicLoad(&flags);
        report_change(index, select(0u, bitcast<u32>(1.0), (packed & GREW) != 0u), packed);
    }
}

fn coverage_at(d: Dab, point: vec2<f32>, height: f32) -> f32 {
    let p = point - d.center;
    let local = vec2<f32>(dot(p, d.rotation), dot(p, vec2<f32>(-d.rotation.y, d.rotation.x)));
    let distance = length(local / max(d.radii, vec2<f32>(1e-3)));
    let sharpness = min(1.0 / max(1.0 - d.hardness, 1e-6), 10.0);
    let dryness = clamp((0.45 - d.water) / 0.3, 0.0, 1.0);
    let raw = clamp((1.0 - distance + 0.12 * (height - 0.5)) * sharpness, 0.0, 1.0) * clamp(1.0 - dryness * (1.6 - 2.4 * height), 0.0, 1.0);
    return round(raw * 3.0) / 3.0;
}

@compute @workgroup_size(16, 16)
fn spare(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = padded(dispatch[id.z]) + vec2<i32>(id.xy);
    textureStore(state_out, at, textureLoad(state_in, at, 0));
    textureStore(pops_out, at, textureLoad(pops_in, at, 0));
    textureStore(words_out, at, textureLoad(words_in, at, 0));
}

fn reach(d: Dab) -> f32 { return max(d.radii.x, d.radii.y) * 1.07 + 4.0; }
fn full_core(d: Dab, centre: vec2<f32>) -> bool {
    let radius = min(max(d.radii.x, 1e-3), max(d.radii.y, 1e-3)) / length(d.rotation);
    let sharpness = min(1.0 / max(1.0 - d.hardness, 1e-6), 10.0);
    return d.water >= 0.45 && (0.94 - (length(centre - d.center) + 2.13) / radius) * sharpness >= 0.85;
}

fn level_of(coverage: f32, selected: u32, documented: u32, bit: u32) -> f32 {
    return select(0.0, min(coverage, f32((selected >> (2u * bit)) & 3u) / 3.0), ((documented >> bit) & 1u) != 0u);
}
fn raised(word: u32, level: f32, bit: u32) -> u32 {
    let shift = 2u * bit;
    return (word & ~(3u << shift)) | (max((word >> shift) & 3u, u32(round(level * 3.0))) << shift);
}

@compute @workgroup_size(16, 16)
fn inject(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let at = padded(index) + local;
    var state = textureLoad(state_in, at, 0);
    var word = textureLoad(words_in, at, 0).x;
    let global = global_cell(index, local);
    let first = state.x;
    var kept = first >= MOBILE;
    let corner = vec2<f32>(global * 4);
    let paper_at = origin(index) + local;
    var selected = 0u;
    var documented = 0u;
    var reached = false;
    let low = vec2<f32>((slots[index].tile * SLOT + vec2<i32>(group.xy) * 16) * 4) + 2.0;
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let centre = dabs[i].center;
        if dabs[i].flow <= 0.0 || length(clamp(centre, low, low + 60.0) - centre) > max(dabs[i].radii.x, dabs[i].radii.y) * 1.07 + 5.0 { continue; }
        let d = dabs[i];
        if length(corner + 2.0 - d.center) > reach(d) { continue; }
        if !reached {
            reached = true;
            let unselected = brush_selection.info.y == 0u;
            let whole = in_document(global * 4) && in_document(global * 4 + 3);
            selected = select(0u, 0xFFFFFFFFu, unselected);
            documented = select(0u, 0xFFFFu, whole);
            for (var p = 0; p < 16; p += 1) {
                let pixel = global * 4 + vec2<i32>(p % 4, p / 4);
                if !unselected { selected |= selected_level(pixel) << (2u * u32(p)); }
                if !whole { documented |= u32(in_document(pixel)) << u32(p); }
            }
        }
        var sum = 0.0;
        if full_core(d, corner + 2.0) && selected == 0xFFFFFFFFu && documented == 0xFFFFu {
            sum = 16.0;
            word = 0xFFFFFFFFu;
        } else if full_core(d, corner + 2.0) {
            for (var bit = 0u; bit < 16u; bit += 1u) {
                let level = level_of(1.0, selected, documented, bit);
                sum += level;
                word = raised(word, level, bit);
            }
        } else {
            for (var y = 0; y < 4; y += 1) {
                let row = paper_row(paper_at, y);
                for (var x = 0; x < 4; x += 1) {
                    let bit = u32(y * 4 + x);
                    let level = level_of(coverage_at(d, corner + vec2<f32>(f32(x), f32(y)) + 0.5, row[x]), selected, documented, bit);
                    sum += level;
                    word = raised(word, level, bit);
                }
            }
        }
        let c = sum / 16.0 * dabs[i].flow;
        if c <= 0.0 { continue; }
        let absorbance = dabs[i].absorbance;
        let water = max(state.x + (dabs[i].water - state.x) * c, 0.0);
        let added = max(water - state.x, 0.0) * absorbance;
        let exchanged = (absorbance * water - state.yzw) * c;
        let pigment = max(state.yzw + select(max(exchanged, added), exchanged * dabs[i].pickup, exchanged < vec3<f32>(0.0)), vec3<f32>(0.0));
        kept = kept && water >= MOBILE;
        state = vec4<f32>(water, pigment);
    }
    let carried = select(vec4<f32>(state.x / 6.0), textureLoad(pops_in, at, 0) * (state.x / max(first, MOBILE)), kept);
    let populations = select(vec4<f32>(0.0), carried, state.x >= MOBILE);
    let edges = rim(local);
    for (var copy = 0; copy < 4; copy += 1) {
        if !reaches(edges, copy) { continue; }
        let written = copy_at(index, local, edges, copy);
        textureStore(state_out, written, state);
        textureStore(pops_out, written, populations);
        textureStore(words_out, written, vec4<u32>(word, 0u, 0u, 0u));
    }
}

struct Values { state: vec4<f32>, deposit: vec3<f32>, gran_c: f32, norm: f32 }

fn bilinear(h: Home, position: vec2<f32>, o: vec2<i32>, words: vec4<u32>, links: vec4<u32>) -> Values {
    let f = position - vec2<f32>(o);
    let c00 = cell(h, o);
    let c10 = cell(h, o + vec2<i32>(1, 0));
    let c01 = cell(h, o + vec2<i32>(0, 1));
    let c11 = cell(h, o + vec2<i32>(1, 1));
    let weights = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y)
        * vec4<f32>(vec4<bool>(c00.inside, c10.inside, c01.inside, c11.inside));
    let state = weights.x * textureLoad(state_in, c00.at, 0) + weights.y * textureLoad(state_in, c10.at, 0)
        + weights.z * textureLoad(state_in, c01.at, 0) + weights.w * textureLoad(state_in, c11.at, 0);
    let deposit = weights.x * textureLoad(dep_in, c00.at, 0).xyz + weights.y * textureLoad(dep_in, c10.at, 0).xyz
        + weights.z * textureLoad(dep_in, c01.at, 0).xyz + weights.w * textureLoad(dep_in, c11.at, 0).xyz;
    let heights = vec4<f32>(height_of(links.w), height_of(links.z), height_of(links.x), height_of(links.y));
    let cover = weights * vec4<f32>(f32(covered(words.w)), f32(covered(words.z)), f32(covered(words.x)), f32(covered(words.y))) / 48.0;
    let norm = dot(cover, vec4<f32>(1.0));
    return Values(state, deposit, 1.0 + GRANULATION * 0.5 * (0.5 - dot(cover, heights) / max(norm, 1e-6)), norm);
}

fn absorbance(v: Values, mask: f32, height: f32) -> vec3<f32> {
    let gain = clamp(mask / max(v.norm, 0.05), 0.0, GAIN_CAP);
    let gran = 1.0 + GRANULATION * 0.5 * (0.5 - height);
    return v.deposit * (gain * gran / max(v.gran_c, 1e-3)) + v.state.yzw * gain * (1.0 + WET_DARKENING * clamp(v.state.x / CAP, 0.0, 1.0));
}

fn laid(existing: vec4<f32>, transmittance: vec3<f32>, minimum: f32) -> vec4<f32> {
    let clear = 1.0 - existing.a;
    return vec4<f32>(existing.rgb * transmittance + clear * (transmittance - vec3<f32>(minimum)), existing.a + clear * (1.0 - minimum));
}

@compute @workgroup_size(16, 16)
fn bake(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = baked.x;
    let pixel = vec2<i32>(id.xy);
    let local = pixel / 4;
    let h = home(index);
    let within = pixel - local * 4;
    let position = (vec2<f32>(pixel) + 0.5) / 4.0 - 0.5;
    let o = vec2<i32>(floor(position));
    let corner = vec2<f32>(h.at + o + 1);
    let words = textureGather(0, words_in, gather_sampler, corner / vec2<f32>(textureDimensions(words_in)));
    let word = select(select(words.w, words.z, within.x < 2), select(words.x, words.y, within.x < 2), within.y < 2);
    let level = level_at(word, within);
    var paint = vec4<f32>(0.0);
    if baked.y != 0u || level != 0u {
        var t = vec3<f32>(1.0);
        if level != 0u {
            let links = textureGather(0, link, gather_sampler, corner / vec2<f32>(textureDimensions(link)));
            t = exp(-absorbance(bilinear(h, position, o, words, links), f32(level) / 3.0, paper_pixel(origin(index) + local, within)));
        }
        var under = vec4<f32>(0.0);
        if baked.y != 0u { under = textureLoad(base, pixel, 0); }
        paint = laid(under, t, min(t.r, min(t.g, t.b)));
        if params.finish.z != 0.0 { paint = vec4<f32>(select(vec3<f32>(0.0), paint.rgb / paint.a, paint.a >= 1.17549435e-38) * under.a, under.a); }
        paint = layer_color(paint, params.luma.rgb, params.finish.x, params.finish.y);
    }
    textureStore(paint_out, pixel, paint);
}
