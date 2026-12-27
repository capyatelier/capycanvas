struct Params {
    size: vec2<u32>,
    picture_size: vec2<u32>,
    before_size: vec2<u32>,
    start: u32,
    before: u32,
    full: u32,
    turn: u32,
    squeezed: u32,
    filling: u32,
    first_row: u32,
    cells_start: u32,
    picture_start: u32,
}
struct Cell { color: vec3<f32>, share: f32, guess: array<vec4<f32>, 2> }

const KNOWN = .015;
const SURE = 50.;
const INSIDE_PULL = .002;
const OUTSIDE_PULL = .08;
const OUTSIDE_FLOOR = .005;
const INSIDE_LINK = 1e-4;
const OUTSIDE_LINK = .015;
const COLOR_SPREAD = .08;
const LEAST_COLOR_LINK = .25;
const SLIVER = 1e-3;

@group(0) @binding(0) var<uniform> level: Params;
@group(0) @binding(1) var<storage, read> picture: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read_write> cells: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read_write> guesses: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read_write> solid: array<vec2<u32>>;

fn packed(color: vec4<f32>) -> vec2<u32> { return vec2<u32>(pack2x16unorm(color.xy), pack2x16unorm(color.zw)); }
fn unpacked(color: vec2<u32>) -> vec4<f32> { return vec4<f32>(unpack2x16unorm(color.x), unpack2x16unorm(color.y)); }
fn index(p: vec2<u32>) -> u32 { return p.y * level.size.x + p.x; }
fn whole() -> bool { return all(level.size == level.picture_size); }

fn picture_pixel(at: u32) -> vec4<f32> { return bitcast<vec4<f32>>(picture[level.picture_start + at]); }
fn cell_index(p: vec2<u32>) -> u32 { return level.cells_start + index(p) * 2u; }

fn full_cell(p: vec2<u32>) -> Cell {
    let at = p.y * level.picture_size.x + p.x;
    let stored = picture_pixel(at);
    let share = select(stored.w, stored.w - 2., stored.w > 1.5);
    let known = vec2<f32>(vec2<bool>(share >= 1. - KNOWN, share <= KNOWN));
    var guess = array<vec4<f32>, 2>(vec4<f32>(0., 0., 0., known.x), vec4<f32>(0., 0., 0., known.y));
    if level.filling == 0u {
        for (var side = 0u; side < 2u; side += 1u) { guess[side] = vec4<f32>(unpacked(guesses[(level.full + at) * 2u + side]).rgb, known[side]); }
    }
    return Cell(stored.rgb, share, guess);
}
fn added(total: Cell, weight: f32, cell: Cell) -> Cell {
    return Cell(total.color + weight * cell.color, total.share + weight * cell.share,
        array<vec4<f32>, 2>(total.guess[0] + weight * cell.guess[0], total.guess[1] + weight * cell.guess[1]));
}
fn span(at: u32, size: u32, covered: u32) -> vec4<f32> {
    let scale = f32(covered) / f32(size);
    let low = f32(at) * scale;
    let high = f32(at + 1u) * scale;
    return vec4<f32>(low, high, floor(low + SLIVER), min(ceil(high - SLIVER), f32(covered)));
}
fn part(along: vec4<f32>, at: u32) -> f32 { return (min(f32(at + 1u), along.y) - max(f32(at), along.x)) / (along.y - along.x); }

@compute @workgroup_size(8, 8)
fn squeeze(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = vec2<u32>(group.x, group.y + level.first_row) * 8u + local.xy;
    if p.x >= level.size.x || p.y >= level.picture_size.y { return; }
    let along = span(p.x, level.size.x, level.picture_size.x);
    var total = Cell();
    for (var x = u32(along.z); x < u32(along.w); x += 1u) { total = added(total, part(along, x), full_cell(vec2<u32>(x, p.y))); }
    let at = index(p) * 3u;
    cells[at] = bitcast<vec4<u32>>(vec4<f32>(total.color, total.share));
    cells[at + 1u] = bitcast<vec4<u32>>(total.guess[0]);
    cells[at + 2u] = bitcast<vec4<u32>>(total.guess[1]);
}
fn averaged(p: vec2<u32>) -> Cell {
    if whole() { return full_cell(p); }
    let down = span(p.y, level.size.y, level.picture_size.y);
    var total = Cell();
    if level.squeezed != 0u {
        for (var y = u32(down.z); y < u32(down.w); y += 1u) {
            let at = index(vec2<u32>(p.x, y)) * 3u;
            let row = bitcast<vec4<f32>>(cells[at]);
            total = added(total, part(down, y), Cell(row.rgb, row.w, array<vec4<f32>, 2>(bitcast<vec4<f32>>(cells[at + 1u]), bitcast<vec4<f32>>(cells[at + 2u]))));
        }
        return total;
    }
    let along = span(p.x, level.size.x, level.picture_size.x);
    for (var y = u32(down.z); y < u32(down.w); y += 1u) {
        for (var x = u32(along.z); x < u32(along.w); x += 1u) {
            total = added(total, part(down, y) * part(along, x), full_cell(vec2<u32>(x, y)));
        }
    }
    return total;
}
struct Corners { low: vec2<u32>, high: vec2<u32>, share: vec2<f32> }
fn corners(p: vec2<u32>) -> Corners {
    let last = max(level.before_size, vec2<u32>(1u)) - 1u;
    let at = clamp((vec2<f32>(p) + .5) * vec2<f32>(level.before_size) / vec2<f32>(level.size) - .5, vec2<f32>(0.), vec2<f32>(last));
    let low = vec2<u32>(at);
    return Corners(low, min(low + 1u, last), fract(at));
}
fn before_index(x: u32, y: u32, side: u32) -> u32 { return (level.before + y * level.before_size.x + x) * 2u + side; }

@compute @workgroup_size(8, 8)
fn fill_start(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = vec2<u32>(group.x, group.y + level.first_row) * 8u + local.xy;
    if any(p >= level.size) { return; }
    let cell = averaged(p);
    let at = corners(p);
    for (var side = 0u; side < 2u; side += 1u) {
        let known = cell.guess[side].w > .5;
        var color = cell.color;
        if !known {
            color = vec3<f32>(0.);
            if level.before_size.x != 0u {
                let top = mix(unpacked(guesses[before_index(at.low.x, at.low.y, side)]), unpacked(guesses[before_index(at.high.x, at.low.y, side)]), at.share.x);
                let bottom = mix(unpacked(guesses[before_index(at.low.x, at.high.y, side)]), unpacked(guesses[before_index(at.high.x, at.high.y, side)]), at.share.x);
                color = mix(top, bottom, at.share.y).rgb;
            }
        }
        guesses[(level.start + index(p)) * 2u + side] = packed(vec4<f32>(color, f32(known)));
    }
}
fn beside(p: vec2<u32>, side: u32) -> vec2<u32> {
    switch side {
        case 0u: { return vec2<u32>(p.x - min(p.x, 1u), p.y); }
        case 1u: { return vec2<u32>(min(p.x + 1u, level.size.x - 1u), p.y); }
        case 2u: { return vec2<u32>(p.x, p.y - min(p.y, 1u)); }
        default: { return vec2<u32>(p.x, min(p.y + 1u, level.size.y - 1u)); }
    }
}
@compute @workgroup_size(8, 8)
fn fill_sweep(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = vec2<u32>(group.x, group.y + level.first_row) * 8u + local.xy;
    if any(p >= level.size) || ((p.x + p.y) & 1u) != level.turn { return; }
    for (var side = 0u; side < 2u; side += 1u) {
        let at = (level.start + index(p)) * 2u + side;
        if unpacked(guesses[at]).w > .5 { continue; }
        var total = vec4<f32>(0.);
        for (var way = 0u; way < 4u; way += 1u) { total += unpacked(guesses[(level.start + index(beside(p, way))) * 2u + side]); }
        guesses[at] = packed(vec4<f32>(total.rgb / 4., 0.));
    }
}

@compute @workgroup_size(8, 8)
fn pair_start(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = vec2<u32>(group.x, group.y + level.first_row) * 8u + local.xy;
    if any(p >= level.size) { return; }
    var cell = Cell();
    if !whole() || level.before_size.x == 0u {
        cell = averaged(p);
        cells[cell_index(p)] = bitcast<vec4<u32>>(vec4<f32>(cell.color, cell.share));
        cells[cell_index(p) + 1u] = vec4<u32>(packed(vec4<f32>(cell.guess[0].rgb, f32(cell.guess[0].w > .95))), packed(vec4<f32>(cell.guess[1].rgb, f32(cell.guess[1].w > .95))));
    }
    let at = corners(p);
    for (var side = 0u; side < 2u; side += 1u) {
        var color = cell.guess[side];
        if level.before_size.x != 0u {
            let top = mix(unpacked(solid[before_index(at.low.x, at.low.y, side)]), unpacked(solid[before_index(at.high.x, at.low.y, side)]), at.share.x);
            let bottom = mix(unpacked(solid[before_index(at.low.x, at.high.y, side)]), unpacked(solid[before_index(at.high.x, at.high.y, side)]), at.share.x);
            color = mix(top, bottom, at.share.y);
        }
        solid[(level.start + index(p)) * 2u + side] = packed(vec4<f32>(color.rgb, 0.));
    }
}
fn picture_at(p: vec2<u32>) -> vec4<f32> {
    if !whole() { return bitcast<vec4<f32>>(cells[cell_index(p)]); }
    let stored = picture_pixel(index(p));
    return vec4<f32>(stored.rgb, select(stored.w, stored.w - 2., stored.w > 1.5));
}
@compute @workgroup_size(8, 8)
fn pair_sweep(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = vec2<u32>(group.x, group.y + level.first_row) * 8u + local.xy;
    if any(p >= level.size) || ((p.x + p.y) & 1u) != level.turn { return; }
    let own = picture_at(p);
    var guess = array<vec4<f32>, 2>();
    if whole() { guess = full_cell(p).guess; }
    else {
        let stored = cells[cell_index(p) + 1u];
        guess = array<vec4<f32>, 2>(unpacked(stored.xy), unpacked(stored.zw));
    }
    let share = own.w;
    let ours = guess[0].w > .5;
    let theirs = guess[1].w > .5;
    let pull = vec2<f32>(select(INSIDE_PULL * (1. - share), SURE, ours), select(OUTSIDE_PULL * share + OUTSIDE_FLOOR, SURE, theirs));
    var inside = share * own.rgb + pull.x * select(guess[0].rgb, own.rgb, ours);
    var outside = (1. - share) * own.rgb + pull.y * select(guess[1].rgb, own.rgb, theirs);
    var weights = pull;
    for (var way = 0u; way < 4u; way += 1u) {
        let q = beside(p, way);
        let there = picture_at(q);
        let change = abs(share - there.w);
        let difference = own.rgb - there.rgb;
        let same = exp(-dot(difference, difference) / COLOR_SPREAD);
        let link = vec2<f32>(INSIDE_LINK + change * (LEAST_COLOR_LINK + (1. - LEAST_COLOR_LINK) * same), OUTSIDE_LINK + change);
        let at = (level.start + index(q)) * 2u;
        inside += link.x * unpacked(solid[at]).rgb;
        outside += link.y * unpacked(solid[at + 1u]).rgb;
        weights += link;
    }
    let first = share * share + weights.x;
    let both = share * (1. - share);
    let second = (1. - share) * (1. - share) + weights.y;
    let scale = 1. / max(first * second - both * both, 1e-12);
    let at = (level.start + index(p)) * 2u;
    solid[at] = packed(vec4<f32>(clamp((second * inside - both * outside) * scale, vec3<f32>(0.), vec3<f32>(1.)), 0.));
    solid[at + 1u] = packed(vec4<f32>(clamp((first * outside - both * inside) * scale, vec3<f32>(0.), vec3<f32>(1.)), 0.));
}
