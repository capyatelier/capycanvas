const SLOT: i32 = 64;
const ATLAS_SLOTS: u32 = 32u;
const MISSING: u32 = 0xffffffffu;
const CLOSED_LINK: u32 = 63u;

const CAP: f32 = 0.3;
const WET: f32 = 0.002;
const MOBILE: f32 = 6.1035156e-5;
const EVAPORATION: f32 = 0.09;
const EDGE_EVAPORATION: f32 = 12.0;
const DEPOSIT: f32 = 0.55;
const GRANULATION: f32 = 1.4;
const LIFT: f32 = 1.5;
const SETTLE: f32 = 0.012;
const GAIN_CAP: f32 = 16.0;
const WET_DARKENING: f32 = 0.35;
const EDGE_REACH: i32 = 8;
const ACTIVITY: u32 = 4u;

struct Slot { tile: vec2<i32>, pad: vec2<u32>, axis: vec4<u32>, diagonal: vec4<u32> }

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
    serial: u32,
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
@group(0) @binding(9) var state_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var pops_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(11) var dep_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var words_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(13) var link_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(14) var paper_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(15) var<storage, read_write> activity: array<atomic<u32>>;
@group(0) @binding(16) var<storage, read> dabs: array<Dab>;
@group(0) @binding(17) var base: texture_2d<f32>;
@group(0) @binding(18) var paint_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(19) var paper_source: texture_2d<f32>;
@group(0) @binding(20) var paper_sampler: sampler;

fn origin(index: u32) -> vec2<i32> { return vec2<i32>(i32(index % ATLAS_SLOTS), i32(index / ATLAS_SLOTS)) * SLOT; }
fn global_cell(index: u32, local: vec2<i32>) -> vec2<i32> { return slots[index].tile * SLOT + local; }
fn in_document(pixel: vec2<i32>) -> bool { return all(pixel >= vec2<i32>(0)) && all(pixel < vec2<i32>(params.extent)); }
fn selected_level(pixel: vec2<i32>) -> u32 { return u32(floor(clamp(brush_selection_at(vec2<f32>(pixel) + 0.5), 0.0, 1.0) * 3.0)); }

fn neighbour(slot: Slot, step: vec2<i32>) -> u32 {
    if step.y == 0 { return select(slot.axis.z, slot.axis.x, step.x > 0); }
    if step.x == 0 { return select(slot.axis.w, slot.axis.y, step.y > 0); }
    if step.y > 0 { return select(slot.diagonal.y, slot.diagonal.x, step.x > 0); }
    return select(slot.diagonal.z, slot.diagonal.w, step.x > 0);
}

struct Cell { at: vec2<i32>, inside: bool }

fn cell(index: u32, local: vec2<i32>) -> Cell {
    let step = vec2<i32>(select(0, -1, local.x < 0) + select(0, 1, local.x >= SLOT), select(0, -1, local.y < 0) + select(0, 1, local.y >= SLOT));
    if all(step == vec2<i32>(0)) { return Cell(origin(index) + local, true); }
    let other = neighbour(slots[index], step);
    if other == MISSING { return Cell(origin(index) + clamp(local, vec2<i32>(0), vec2<i32>(SLOT - 1)), false); }
    return Cell(origin(other) + local - step * SLOT, true);
}

fn covered(word: u32) -> u32 { return countOneBits(word & 0x55555555u) + 2u * countOneBits(word & 0xAAAAAAAAu); }
fn gate_of(word: u32) -> f32 { return select(0.0, 1.0, covered(word) >= 12u); }
fn level_at(word: u32, pixel: vec2<i32>) -> u32 { return (word >> (2u * u32(pixel.y * 4 + pixel.x))) & 3u; }
fn own_code(word: u32) -> u32 { return word & 255u; }
fn link_code(word: u32, direction: u32) -> u32 { return (word >> (6u * direction + 8u)) & 63u; }
fn height_of(word: u32) -> f32 { return 1.0 - f32(own_code(word)) / 255.0; }
fn blocking_code(code: u32) -> u32 { return min(code >> 2u, CLOSED_LINK - 1u); }
fn kappa(code: u32) -> f32 { return 1.0 - min(1.0, params.spread * (1.0 - clamp(params.blocking * (0.7 + 0.6 * f32(code) / 63.0), 0.0, 0.95))); }
fn capacity(paper_height: f32) -> f32 { return CAP * (0.6 + 0.8 * (1.0 - paper_height)); }
fn conc_of(s: vec4<f32>) -> vec3<f32> { return s.yzw / max(s.x, 1e-5); }

fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}
fn dither(global: vec2<i32>) -> vec4<f32> {
    let a = pcg(pcg(u32(global.x) | (u32(global.y) << 16u)) ^ params.serial);
    let b = pcg(a);
    let c = pcg(b);
    return vec4<f32>(vec4<u32>(a, b, c, pcg(c))) * 2.3283064e-10 + 1.1641532e-10;
}
fn spacing(v: vec4<f32>) -> vec4<u32> { return max((bitcast<vec4<u32>>(v) >> vec4<u32>(23u)) & vec4<u32>(255u), vec4<u32>(113u)) - vec4<u32>(10u); }
fn in_units(v: vec4<f32>, exponent: vec4<u32>) -> vec4<f32> { return v * bitcast<vec4<f32>>((vec4<u32>(254u) - exponent) << vec4<u32>(23u)); }
fn unit(exponent: vec4<u32>) -> vec4<f32> { return bitcast<vec4<f32>>(exponent << vec4<u32>(23u)); }
fn stored(v: vec4<f32>, r: vec4<f32>) -> vec4<f32> {
    let exponent = spacing(v);
    let x = in_units(v, exponent);
    let whole = floor(x);
    return (whole + select(vec4<f32>(0.0), vec4<f32>(1.0), r < x - whole)) * unit(exponent);
}
fn stored_sum(base: vec4<f32>, delta: vec4<f32>, end: vec4<f32>, r: vec4<f32>) -> vec4<f32> {
    let falling = delta < vec4<f32>(0.0);
    let exponent = spacing(select(end, min(end, base * 0.99975586), falling));
    let x = in_units(base, exponent);
    let step = in_units(delta, exponent);
    let whole = floor(x);
    let part = x - whole + step;
    let down = select(vec4<f32>(0.0), vec4<f32>(1.0), (part < vec4<f32>(0.0)) & (r < -part));
    let up = select(vec4<f32>(0.0), vec4<f32>(1.0), (part >= vec4<f32>(0.0)) & (r < fract(part)));
    let near = (whole + floor(max(part, vec4<f32>(0.0))) + up - down) * unit(exponent);
    return select(stored(end, r), near, abs(step) < vec4<f32>(1.0));
}
fn truncated(v: vec4<f32>) -> vec4<f32> {
    let exponent = spacing(v);
    return floor(in_units(v, exponent)) * unit(exponent);
}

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
fn paper_code(c: Cell) -> u32 { return u32(round((1.0 - cell_paper_mean(c.at)) * 255.0)); }
fn neighbour_code(index: u32, local: vec2<i32>, offset: vec2<i32>) -> u32 {
    let c = cell(index, local + offset);
    if !c.inside || excluded(global_cell(index, local) + offset) { return CLOSED_LINK; }
    return blocking_code(paper_code(c));
}

@compute @workgroup_size(16, 16)
fn links(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let own = cell(index, local);
    var word = paper_code(own);
    word |= neighbour_code(index, local, vec2<i32>(1, 0)) << 8u;
    word |= neighbour_code(index, local, vec2<i32>(0, 1)) << 14u;
    word |= neighbour_code(index, local, vec2<i32>(-1, 0)) << 20u;
    word |= neighbour_code(index, local, vec2<i32>(0, -1)) << 26u;
    textureStore(link_out, own.at, vec4<u32>(word, 0u, 0u, 0u));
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

fn dry_count(e: Neighbour, n: Neighbour, w: Neighbour, s: Neighbour) -> f32 {
    let wet = vec4<f32>(select(0.0, 1.0, e.inside && e.state.x > WET), select(0.0, 1.0, n.inside && n.state.x > WET),
        select(0.0, 1.0, w.inside && w.state.x > WET), select(0.0, 1.0, s.inside && s.state.x > WET));
    return dot(vec4<f32>(1.0) - wet, vec4<f32>(1.0));
}

fn edge_flags(local: vec2<i32>) -> u32 {
    return select(0u, 1u, local.x >= SLOT - EDGE_REACH) | select(0u, 2u, local.y >= SLOT - EDGE_REACH)
        | select(0u, 4u, local.x < EDGE_REACH) | select(0u, 8u, local.y < EDGE_REACH);
}

@compute @workgroup_size(16, 16)
fn step(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let me = cell(index, local);
    let c = textureLoad(state_in, me.at, 0);
    let own = textureLoad(pops_in, me.at, 0);
    let word = textureLoad(link, me.at, 0).x;
    let ce = cell(index, local + vec2<i32>(1, 0));
    let cn = cell(index, local + vec2<i32>(0, 1));
    let cw = cell(index, local - vec2<i32>(1, 0));
    let cs = cell(index, local - vec2<i32>(0, 1));
    let e = neighbour_state(ce);
    let n = neighbour_state(cn);
    let w = neighbour_state(cw);
    let s = neighbour_state(cs);
    let pe = textureLoad(pops_in, ce.at, 0).z;
    let pn = textureLoad(pops_in, cn.at, 0).w;
    let pw = textureLoad(pops_in, cw.at, 0).x;
    let ps = textureLoad(pops_in, cs.at, 0).y;
    let gates = vec4<f32>(gate_of(textureLoad(words_in, ce.at, 0).x), gate_of(textureLoad(words_in, cn.at, 0).x),
        gate_of(textureLoad(words_in, cw.at, 0).x), gate_of(textureLoad(words_in, cs.at, 0).x));
    let own_gate = gate_of(textureLoad(words_in, me.at, 0).x);
    let open = (vec4<u32>(link_code(word, 0u), link_code(word, 1u), link_code(word, 2u), link_code(word, 3u)) != vec4<u32>(CLOSED_LINK))
        & vec4<bool>(!excluded(global_cell(index, local)));
    let wet = c.x > WET;
    let k = kappa(blocking_code(own_code(word)));
    let m1 = select(0.0, receive(wet, pw, k), w.inside && open.z);
    let m2 = select(0.0, receive(wet, ps, k), s.inside && open.w);
    let m3 = select(0.0, receive(wet, pe, k), e.inside && open.x);
    let m4 = select(0.0, receive(wet, pn, k), n.inside && open.y);
    let b1 = send_back(e, open.x, own.x, kappa(link_code(word, 0u)));
    let b2 = send_back(n, open.y, own.y, kappa(link_code(word, 1u)));
    let b3 = send_back(w, open.z, own.z, kappa(link_code(word, 2u)));
    let b4 = send_back(s, open.w, own.w, kappa(link_code(word, 3u)));
    let rest = c.x - dot(own, vec4<f32>(1.0));
    let sent = dot(own - vec4<f32>(b1, b2, b3, b4), gates);
    let arriving = m1 * conc_of(w.state) + m2 * conc_of(s.state) + m3 * conc_of(e.state) + m4 * conc_of(n.state);
    let transport = own_gate * arriving - sent * conc_of(c);
    let pigment = max(c.yzw + transport, vec3<f32>(0.0));
    let g = vec4<f32>(m1 + b3, m2 + b4, m3 + b1, m4 + b2);
    let streamed = rest + dot(g, vec4<f32>(1.0));
    var u = vec2<f32>(g.x - g.z, g.y - g.w) / max(streamed, 1e-5);
    let speed = length(u);
    if speed > 0.3 { u *= 0.3 / max(speed, 1e-9); }
    let pops = (streamed / 6.0) * (vec4<f32>(1.0) + 3.0 * vec4<f32>(u.x, u.y, -u.x, -u.y));

    let deposit = textureLoad(dep_in, me.at, 0);
    let paper_height = height_of(word);
    let edge = select(0.0, dry_count(e, n, w, s) / 4.0, streamed > WET);
    let w2 = max(streamed - params.dt * params.evaporation * EVAPORATION * (1.0 + EDGE_EVAPORATION * edge), 0.0);
    let cap = capacity(paper_height);
    let film = max(w2 - cap, 0.0);
    let thin = clamp(1.0 - film / (CAP * 0.6), 0.08, 1.0);
    let arrival = clamp((w2 - c.x) / CAP, 0.0, 1.0) * select(0.0, 1.0, film <= 0.02);
    let decayed = deposit.w * params.rim_decay;
    let base_rate = clamp(params.dt * params.deposit * DEPOSIT * thin * (1.0 + GRANULATION * (0.5 - paper_height)), 0.0, 1.0);
    let rate = 1.0 - (1.0 - base_rate) * exp(-params.wet_edge * decayed);
    let moved = select(pigment * rate, pigment, w2 < SETTLE);
    let lift = deposit.xyz * clamp(params.dt * LIFT * params.lift * clamp(film / CAP, 0.0, 1.0), 0.0, 1.0);
    let r = dither(global_cell(index, local));
    let suspended = select(transport + lift - moved, lift - c.yzw, w2 < SETTLE);
    let water = stored_sum(c, vec4<f32>(w2 - c.x, suspended), vec4<f32>(w2, c.yzw + suspended), r);
    textureStore(state_out, me.at, max(water, vec4<f32>(0.0)));
    textureStore(pops_out, me.at, select(vec4<f32>(0.0), truncated(pops * (w2 / max(streamed, 1e-30))), water.x >= MOBILE));
    let laid_down = vec4<f32>(moved - lift, arrival - decayed);
    textureStore(dep_out, me.at, max(stored_sum(deposit, laid_down, deposit + laid_down, r.zwxy), vec4<f32>(0.0)));
    if w2 > 0.0 { atomicMax(&activity[index * ACTIVITY], bitcast<u32>(w2)); }
    if w2 > WET { atomicOr(&activity[index * ACTIVITY + 1u], edge_flags(local)); }
}

fn grown_pixel(word: u32, pixel: vec2<i32>, global: vec2<i32>, c: f32, wx: f32, wy: f32, height: f32, scale: f32) -> u32 {
    let o = abs(2.0 * vec2<f32>(pixel) - 3.0) / 8.0;
    let wp = c + o.x * (wx - c) + o.y * (wy - c);
    let joins = wp * scale + 0.5 * (height - 0.5) > 1.0 && in_document(global * 4 + pixel);
    let shift = 2u * u32(pixel.y * 4 + pixel.x);
    let level = max((word >> shift) & 3u, selected_level(global * 4 + pixel));
    return select(word, (word & ~(3u << shift)) | (level << shift), joins);
}

@compute @workgroup_size(16, 16)
fn grow(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let me = cell(index, local);
    let word = textureLoad(words_in, me.at, 0).x;
    let c = textureLoad(state_in, me.at, 0).x;
    let e = textureLoad(state_in, cell(index, local + vec2<i32>(1, 0)).at, 0).x;
    let n = textureLoad(state_in, cell(index, local + vec2<i32>(0, 1)).at, 0).x;
    let w = textureLoad(state_in, cell(index, local - vec2<i32>(1, 0)).at, 0).x;
    let s = textureLoad(state_in, cell(index, local - vec2<i32>(0, 1)).at, 0).x;
    let scale = 1.0 / (0.7 * capacity(height_of(textureLoad(link, me.at, 0).x)));
    let global = global_cell(index, local);
    var out = word;
    if word != 0xFFFFFFFFu && max(c, max(max(e, n), max(w, s))) * scale + 0.25 > 1.0 {
        for (var y = 0; y < 4; y += 1) {
            let row = paper_row(me.at, y);
            let wy = select(s, n, y >= 2);
            out = grown_pixel(out, vec2<i32>(0, y), global, c, w, wy, row.x, scale);
            out = grown_pixel(out, vec2<i32>(1, y), global, c, w, wy, row.y, scale);
            out = grown_pixel(out, vec2<i32>(2, y), global, c, e, wy, row.z, scale);
            out = grown_pixel(out, vec2<i32>(3, y), global, c, e, wy, row.w, scale);
        }
    }
    textureStore(words_out, me.at, vec4<u32>(out, 0u, 0u, 0u));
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
fn inject(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = dispatch[id.z];
    let local = vec2<i32>(id.xy);
    let at = origin(index) + local;
    var state = textureLoad(state_in, at, 0);
    let pops = textureLoad(pops_in, at, 0);
    var word = textureLoad(words_in, at, 0).x;
    let global = global_cell(index, local);
    let first = state.x;
    var kept = first >= MOBILE;
    let corner = vec2<f32>(global * 4);
    for (var i = 0u; i < arrayLength(&dabs); i += 1u) {
        let d = dabs[i];
        if d.flow <= 0.0 || length(corner + 2.0 - d.center) > max(d.radii.x, d.radii.y) * 1.07 + 4.0 { continue; }
        var sum = 0.0;
        for (var y = 0; y < 4; y += 1) {
            let row = paper_row(at, y);
            for (var x = 0; x < 4; x += 1) {
                let pixel = global * 4 + vec2<i32>(x, y);
                let level = select(0.0, min(coverage_at(d, corner + vec2<f32>(f32(x), f32(y)) + 0.5, row[x]), f32(selected_level(pixel)) / 3.0), in_document(pixel));
                sum += level;
                let shift = 2u * u32(y * 4 + x);
                word = (word & ~(3u << shift)) | (max((word >> shift) & 3u, u32(round(level * 3.0))) << shift);
            }
        }
        let c = sum / 16.0 * d.flow;
        if c <= 0.0 { continue; }
        let water = max(state.x + (d.water - state.x) * c, 0.0);
        let added = max(water - state.x, 0.0) * d.absorbance;
        let exchanged = (d.absorbance * water - state.yzw) * c;
        let pigment = max(state.yzw + select(max(exchanged, added), exchanged * d.pickup, exchanged < vec3<f32>(0.0)), vec3<f32>(0.0));
        kept = kept && water >= MOBILE;
        state = vec4<f32>(water, pigment);
    }
    let injected = stored(state, dither(global).wzyx);
    let carried = select(vec4<f32>(injected.x / 6.0), pops * (injected.x / max(first, MOBILE)), kept);
    textureStore(state_out, at, injected);
    textureStore(pops_out, at, select(vec4<f32>(0.0), truncated(carried), injected.x >= MOBILE));
    textureStore(words_out, at, vec4<u32>(word, 0u, 0u, 0u));
}

struct Values { state: vec4<f32>, deposit: vec3<f32>, gran_c: f32, norm: f32 }

fn bilinear(index: u32, pixel: vec2<f32>) -> Values {
    let position = (pixel + 0.5) / 4.0 - 0.5;
    let o = vec2<i32>(floor(position));
    let f = position - vec2<f32>(o);
    let c00 = cell(index, o);
    let c10 = cell(index, o + vec2<i32>(1, 0));
    let c01 = cell(index, o + vec2<i32>(0, 1));
    let c11 = cell(index, o + vec2<i32>(1, 1));
    let weights = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y)
        * vec4<f32>(vec4<bool>(c00.inside, c10.inside, c01.inside, c11.inside));
    let state = weights.x * textureLoad(state_in, c00.at, 0) + weights.y * textureLoad(state_in, c10.at, 0)
        + weights.z * textureLoad(state_in, c01.at, 0) + weights.w * textureLoad(state_in, c11.at, 0);
    let deposit = weights.x * textureLoad(dep_in, c00.at, 0).xyz + weights.y * textureLoad(dep_in, c10.at, 0).xyz
        + weights.z * textureLoad(dep_in, c01.at, 0).xyz + weights.w * textureLoad(dep_in, c11.at, 0).xyz;
    let heights = vec4<f32>(height_of(textureLoad(link, c00.at, 0).x), height_of(textureLoad(link, c10.at, 0).x),
        height_of(textureLoad(link, c01.at, 0).x), height_of(textureLoad(link, c11.at, 0).x));
    let cover = weights * vec4<f32>(f32(covered(textureLoad(words_in, c00.at, 0).x)), f32(covered(textureLoad(words_in, c10.at, 0).x)),
        f32(covered(textureLoad(words_in, c01.at, 0).x)), f32(covered(textureLoad(words_in, c11.at, 0).x))) / 48.0;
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
    let index = dispatch[0];
    let pixel = vec2<i32>(id.xy);
    let local = pixel / 4;
    let me = cell(index, local);
    let v = bilinear(index, vec2<f32>(pixel));
    let within = pixel - local * 4;
    let mask = f32(level_at(textureLoad(words_in, me.at, 0).x, within)) / 3.0;
    let t = exp(-absorbance(v, mask, paper_pixel(me.at, within)));
    let under = textureLoad(base, pixel, 0);
    var paint = laid(under, t, min(t.r, min(t.g, t.b)));
    if params.finish.z != 0.0 { paint = vec4<f32>(select(vec3<f32>(0.0), paint.rgb / paint.a, paint.a >= 1.17549435e-38) * under.a, under.a); }
    textureStore(paint_out, pixel, layer_color(paint, params.luma.rgb, params.finish.x, params.finish.y));
}
