const COVERAGE = 0u;
const LEFT = 1u;
const STEP = 2u;
const MOVED = 3u;

const WINDOW_EASE = 1e-6;
const FAR_WEIGHT = .25;
const FAR_COLOR = .025;
const FAR_LEAST = 1e-4;
const LEAST_EASE = 1e-6;
const SETTLED = 1e-11;
const LEAST_MOVE = 1e-25;

const RAYS = 16u;
const REACH = 140u;
const TAU = 6.283185307179586;
const SAMPLE_FIT = .025;
const SAMPLE_LIKE = .045;
const SAMPLE_APART = .20;
const SURE_LIKE = .028;
const SURE_UNLIKE = .16;
const SURE_REACH = 90.;
const MIXED_WEIGHT = .20;
const SURE_WEIGHT = .90;
const COLORS_FIT = .025;
const COLORS_APART = .04;
const SMALLER_WEIGHT = .02;

const WINDOW = 4u;
const PARTS = 8u;
const SIZE = 0u;
const LENGTH = 1u;
const TURN = 2u;
const TILE_SUMS = 4u;

@group(0) @binding(2) var<storage, read_write> links: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> source_pixels: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> solid: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read_write> work: array<f32>;
@group(0) @binding(4) var<storage, read_write> guide: array<vec2<f32>>;

var<workgroup> products: array<f32, 256>;

fn state_index(slot: u32, part: u32) -> u32 { return slot * PARTS + part; }
fn sum_index(sum: u32) -> u32 { return grid.open_tiles * TILE_PIXELS * PARTS + sum; }
fn source_at(slot: u32) -> vec4<f32> { return bitcast<vec4<f32>>(source_pixels[grid.source_start + slot]); }
fn color_at(p: vec2<u32>) -> vec3<f32> { return stored_pixel(p).rgb; }
fn opened(p: vec2<u32>) -> bool { return is_open(stored_pixel(p).w); }
fn vector_at(p: vec2<u32>) -> f32 {
    let slot = tile_slot(p);
    if slot < grid.open_tiles * TILE_PIXELS { return work[state_index(slot, grid.vector)]; }
    if grid.vector == STEP { return 0.; }
    return coverage_in(stored_pixel(p).w);
}
fn window_start(p: vec2<u32>) -> vec2<u32> { return p - min(p, vec2<u32>(grid.reach)); }
fn window_end(p: vec2<u32>) -> vec2<u32> { return min(p + grid.reach + 1u, grid.size); }
fn far_weight(difference: vec3<f32>) -> f32 {
    let weight = FAR_WEIGHT / f32(grid.step_count * 4u) * exp(-dot(difference, difference) / (2. * FAR_COLOR * FAR_COLOR));
    return select(0., weight, weight > FAR_LEAST);
}
fn far_side(i: u32) -> vec2<i32> {
    let step = i32(grid.steps[i / 8u]);
    let turn = i % 4u;
    let side = select(select(vec2<i32>(0, step), vec2<i32>(step, 0), turn == 0u), select(vec2<i32>(-step, step), vec2<i32>(step, step), turn == 2u), turn >= 2u);
    return select(side, -side, i % 8u >= 4u);
}
fn in_grid(q: vec2<i32>) -> bool { return all(q >= vec2<i32>(0)) && all(q < vec2<i32>(grid.size)); }

@compute @workgroup_size(16, 16)
fn shrink(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = stored_cell(group.xy, local.xy);
    if !cell.inside { return; }
    let span = covered_span(cell.p, grid.size, grid.source_size);
    var total = vec4<f32>(0.);
    var closed = vec2<f32>(0.);
    for (var y = span.start.y; y < span.end.y; y += 1u) {
        for (var x = span.start.x; x < span.end.x; x += 1u) {
            let value = source_at(y * grid.source_size.x + x);
            let weight = span_weight(span, vec2<u32>(x, y));
            total += weight * vec4<f32>(value.rgb, coverage_in(value.w));
            closed += weight * vec2<f32>(vec2<f32>(value.w) == vec2<f32>(1., 0.));
        }
    }
    store(cell.slot, vec4<f32>(total.rgb, stored_coverage(total.w, closed)));
}

@compute @workgroup_size(16, 16)
fn link(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside { return; }
    let start = window_start(cell.p);
    let end = window_end(cell.p);
    var near_open = false;
    var mean = vec3<f32>(0.);
    let center = color_at(cell.p);
    for (var y = start.y; y < end.y; y += 1u) {
        for (var x = start.x; x < end.x; x += 1u) {
            let value = stored_pixel(vec2<u32>(x, y));
            near_open = near_open || is_open(value.w);
            mean += value.rgb - center;
        }
    }
    let at = cell.slot * 3u;
    if !near_open {
        links[at + 1u] = vec4<f32>(0.);
        return;
    }
    let count = f32((end.x - start.x) * (end.y - start.y));
    mean = mean / count;

    var first = vec3<f32>(sqrt(WINDOW_EASE), 0., 0.);
    var second = vec2<f32>(sqrt(WINDOW_EASE), 0.);
    var third = sqrt(WINDOW_EASE);
    for (var y = start.y; y < end.y; y += 1u) {
        for (var x = start.x; x < end.x; x += 1u) {
            let row = color_at(vec2<u32>(x, y)) - center - mean;
            let turn_first = normalize(vec2<f32>(first.x, row.x));
            let rest_first = turn_first.x * row - turn_first.y * first;
            first = turn_first.x * first + turn_first.y * row;
            let turn_second = normalize(vec2<f32>(second.x, rest_first.y));
            let rest_second = turn_second.x * rest_first.yz - turn_second.y * second;
            second = turn_second.x * second + turn_second.y * rest_first.yz;
            third = length(vec2<f32>(third, rest_second.y));
        }
    }
    let a = 1. / first.x;
    let d = 1. / second.x;
    let f = 1. / third;
    let b = -first.y * a * d;
    let e = -second.y * d * f;
    let c = (first.y * second.y - first.z * second.x) * a * d * f;

    var far_total = 0.;
    if opened(cell.p) {
        for (var i = 0u; i < grid.step_count * 8u; i += 1u) {
            let q = vec2<i32>(cell.p) + far_side(i);
            if in_grid(q) { far_total += far_weight(center - color_at(vec2<u32>(q))); }
        }
    }
    links[at] = vec4<f32>(mean + center - .5, count + far_total);
    links[at + 1u] = count * vec4<f32>(a * a + b * b + c * c, b * d + c * e, c * f, d * d + e * e);
    links[at + 2u] = vec4<f32>(count * e * f, count * f * f, 0., 0.);
}

@compute @workgroup_size(16, 16)
fn carry(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside { return; }
    let own = stored_pixel(cell.p).w;
    var coverage = coverage_in(own);
    if grid.source_size.x != 0u && is_open(own) {
        let between = corners_between(cell.p, grid.size, grid.source_size);
        let top = mix(carried(between.low), carried(vec2<u32>(between.high.x, between.low.y)), between.share.x);
        let bottom = mix(carried(vec2<u32>(between.low.x, between.high.y)), carried(between.high), between.share.x);
        coverage = mix(top, bottom, between.share.y);
    }
    work[state_index(cell.slot, COVERAGE)] = coverage;
}
fn carried(p: vec2<u32>) -> f32 {
    var slot = p.y * grid.source_size.x + p.x;
    if grid.source_dense == 0u {
        let tile = p.y / TILE * grid.source_wide + p.x / TILE;
        slot = slot_in_tile(source_pixels[tile / 4u][tile % 4u], p);
    }
    return coverage_in(source_at(slot).w);
}

var<private> ours: array<vec4<f32>, RAYS>;
var<private> theirs: array<vec4<f32>, RAYS>;
fn only(like: f32, unlike: f32, nearest: f32) -> f32 {
    let alike = like / SURE_LIKE;
    let apart = unlike / SURE_UNLIKE;
    return select(0., exp(-alike * alike) * (1. - exp(-apart * apart)), nearest < SURE_REACH);
}
@compute @workgroup_size(16, 16)
fn try_pairs(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside || !opened(cell.p) { return; }
    let color = color_at(cell.p);
    let phase = f32(cell.p.y % 3u * 3u + cell.p.x % 3u) / 9.;
    var nearest = vec2<f32>(f32(ABSENT));
    var likeness = vec2<f32>(1e9);
    var seen = vec2<u32>(0u);
    for (var ray = 0u; ray < RAYS; ray += 1u) {
        let angle = (phase + f32(ray)) * TAU / f32(RAYS);
        let way = vec2<f32>(cos(angle), sin(angle));
        var inside = vec4<f32>(0.);
        var outside = vec4<f32>(0.);
        for (var step = 1u; step <= REACH && (inside.w == 0. || outside.w == 0.); step += select(select(4u, 2u, step < 64u), 1u, step < 20u)) {
            let q = vec2<i32>(round(vec2<f32>(cell.p) + way * f32(step)));
            if !in_grid(q) { break; }
            let there = stored_pixel(vec2<u32>(q));
            if there.w == 1. && inside.w == 0. { inside = vec4<f32>(there.rgb, f32(step)); }
            if there.w == 0. && outside.w == 0. { outside = vec4<f32>(there.rgb, f32(step)); }
        }
        if inside.w > 0. {
            ours[seen.x] = inside;
            seen.x += 1u;
            nearest.x = min(nearest.x, inside.w);
            likeness.x = min(likeness.x, distance(color, inside.rgb));
        }
        if outside.w > 0. {
            theirs[seen.y] = outside;
            seen.y += 1u;
            nearest.y = min(nearest.y, outside.w);
            likeness.y = min(likeness.y, distance(color, outside.rgb));
        }
    }
    var cost = 1e30;
    var share = .5;
    var miss = 1.;
    var apart = 0.;
    for (var i = 0u; i < seen.x; i += 1u) {
        let our = ours[i];
        for (var j = 0u; j < seen.y; j += 1u) {
            let their = theirs[j];
            let between = our.rgb - their.rgb;
            let square = dot(between, between);
            let mixed = clamp(dot(color - their.rgb, between) / max(square, 1e-5), 0., 1.);
            let error = length(color - their.rgb - mixed * between);
            let far = (1. + .08 * our.w / max(nearest.x, 1.)) * (1. + .08 * their.w / max(nearest.y, 1.));
            let total = (error + .015 * exp(-square / .015)) * far;
            if total < cost {
                cost = total;
                share = mixed;
                miss = error;
                apart = sqrt(square);
            }
        }
    }
    var wanted = share;
    var trust = 0.;
    if all(seen >= vec2<u32>(2u)) {
        let alike = exp(-(likeness / SAMPLE_LIKE) * (likeness / SAMPLE_LIKE));
        let clear = clamp(1. - 2. * min(alike.x, alike.y) / (max(alike.x, alike.y) + 1e-4), 0., 1.);
        let fit = miss / SAMPLE_FIT;
        let gap = apart / SAMPLE_APART;
        let mixed = exp(-fit * fit) * (1. - exp(-gap * gap)) * clear;
        let inside = only(likeness.x, likeness.y, nearest.x) * clear;
        let outside = only(likeness.y, likeness.x, nearest.y) * clear;
        trust = MIXED_WEIGHT * mixed;
        if inside > max(mixed / 2., outside) {
            wanted = 1.;
            trust = SURE_WEIGHT * inside;
        } else if outside > mixed / 2. {
            wanted = 0.;
            trust = SURE_WEIGHT * outside;
        }
    }
    guide[pixel_slot(cell.p)] = vec2<f32>(wanted, trust);
}

@compute @workgroup_size(16, 16)
fn guide_sampled(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside || !opened(cell.p) { return; }
    let span = covered_span(cell.p, grid.size, grid.source_size);
    var total = vec2<f32>(0.);
    for (var y = span.start.y; y < span.end.y; y += 1u) {
        for (var x = span.start.x; x < span.end.x; x += 1u) {
            let at = y * grid.source_size.x + x;
            let stored = source_at(at).w;
            total += span_weight(span, vec2<u32>(x, y)) * select(vec2<f32>(coverage_in(stored), 0.), guide[at], is_open(stored));
        }
    }
    links[cell.slot * 3u + 2u] = vec4<f32>(links[cell.slot * 3u + 2u].xy, total);
}

@compute @workgroup_size(16, 16)
fn guide_kept(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside || !opened(cell.p) { return; }
    links[cell.slot * 3u + 2u] = vec4<f32>(links[cell.slot * 3u + 2u].xy, guide[pixel_slot(cell.p)]);
}

@compute @workgroup_size(16, 16)
fn guide_solid(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside || !opened(cell.p) { return; }
    let color = color_at(cell.p);
    let at = corners_between(cell.p, grid.size, grid.source_size);
    let theirs = solid_between(at, 1u);
    let between = solid_between(at, 0u) - theirs;
    let square = dot(between, between);
    let share = clamp(dot(color - theirs, between) / max(square, 1e-4), 0., 1.);
    let miss = length(color - theirs - share * between) / COLORS_FIT;
    let more = grid.weight * exp(-miss * miss) * (1. - exp(-square / COLORS_APART));
    var before = vec2<f32>(work[state_index(cell.slot, COVERAGE)], SMALLER_WEIGHT);
    if grid.dense != 0u { before = links[cell.slot * 3u + 2u].zw; }
    let together = max(before.y + more, 1e-9);
    links[cell.slot * 3u + 2u] = vec4<f32>(links[cell.slot * 3u + 2u].xy, (before.y * before.x + more * share) / together, together);
}

@compute @workgroup_size(16, 16)
fn average(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    let at = cell.slot * 3u;
    let inverse = links[at + 1u];
    if !cell.inside || inverse.x == 0. { return; }
    let start = window_start(cell.p);
    let end = window_end(cell.p);
    let mean = links[at].xyz;
    let center = vector_at(cell.p);
    var total = 0.;
    var together = vec3<f32>(0.);
    for (var y = start.y; y < end.y; y += 1u) {
        for (var x = start.x; x < end.x; x += 1u) {
            let difference = vector_at(vec2<u32>(x, y)) - center;
            total += difference;
            together += (color_at(vec2<u32>(x, y)) - .5 - mean) * difference;
        }
    }
    let count = f32((end.x - start.x) * (end.y - start.y));
    together /= count;
    let rest = links[at + 2u].xy;
    let slope = vec3<f32>(dot(inverse.xyz, together), dot(vec3<f32>(inverse.yw, rest.x), together), dot(vec3<f32>(inverse.z, rest), together));
    let window = vec4<f32>(slope, center + total / count - dot(slope, mean));
    for (var i = 0u; i < 4u; i += 1u) { work[state_index(cell.slot, WINDOW + i)] = window[i]; }
}

fn window_at(slot: u32) -> vec4<f32> {
    let at = state_index(slot, WINDOW);
    return vec4<f32>(work[at], work[at + 1u], work[at + 2u], work[at + 3u]);
}
fn applied(cell: Cell) -> f32 {
    let value = vector_at(cell.p);
    let color = color_at(cell.p);
    let start = window_start(cell.p);
    let end = window_end(cell.p);
    var total = vec4<f32>(0.);
    for (var y = start.y; y < end.y; y += 1u) {
        for (var x = start.x; x < end.x; x += 1u) { total += window_at(tile_slot(vec2<u32>(x, y))); }
    }
    let count = f32((end.x - start.x) * (end.y - start.y));
    var result = count * value - dot(total.xyz, color - .5) - total.w;
    for (var i = 0u; i < grid.step_count * 8u; i += 1u) {
        let q = vec2<i32>(cell.p) + far_side(i);
        if in_grid(q) {
            let weight = far_weight(color - color_at(vec2<u32>(q)));
            if weight > 0. { result += weight * (value - vector_at(vec2<u32>(q))); }
        }
    }
    return result + links[cell.slot * 3u + 2u].w * value;
}
fn ease_at(slot: u32) -> f32 { return max(links[slot * 3u].w + links[slot * 3u + 2u].w, LEAST_EASE); }
fn keep_total(group: u32, index: u32) {
    if index != 0u { return; }
    var total = 0.;
    for (var i = 0u; i < 256u; i += 1u) { total += products[i]; }
    work[sum_index(TILE_SUMS + grid.first.x + group)] = total;
}

@compute @workgroup_size(16, 16)
fn begin(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let cell = listed_cell(group.x, local.xy);
    var product = 0.;
    if cell.inside {
        var left = 0.;
        var step = 0.;
        if opened(cell.p) {
            let wanted = links[cell.slot * 3u + 2u].zw;
            left = wanted.y * wanted.x - applied(cell);
            step = left / ease_at(cell.slot);
        }
        work[state_index(cell.slot, LEFT)] = left;
        work[state_index(cell.slot, STEP)] = step;
        work[state_index(cell.slot, MOVED)] = 0.;
        product = left * step;
    }
    products[index] = product;
    workgroupBarrier();
    keep_total(group.x, index);
}

@compute @workgroup_size(16, 16)
fn move_along(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let cell = listed_cell(group.x, local.xy);
    var product = 0.;
    if cell.inside && opened(cell.p) {
        let moved = applied(cell);
        work[state_index(cell.slot, MOVED)] = moved;
        product = moved * work[state_index(cell.slot, STEP)];
    }
    products[index] = product;
    workgroupBarrier();
    keep_total(group.x, index);
}

@compute @workgroup_size(16, 16)
fn advance(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let slot = (grid.first.x + group.x) * TILE_PIXELS + local.y * TILE + local.x;
    let length = work[sum_index(LENGTH)];
    work[state_index(slot, COVERAGE)] += length * work[state_index(slot, STEP)];
    let left = work[state_index(slot, LEFT)] - length * work[state_index(slot, MOVED)];
    work[state_index(slot, LEFT)] = left;
    products[index] = select(0., left * left / ease_at(slot), left != 0.);
    workgroupBarrier();
    keep_total(group.x, index);
}

@compute @workgroup_size(16, 16)
fn aim(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let slot = (grid.first.x + group.x) * TILE_PIXELS + local.y * TILE + local.x;
    let left = work[state_index(slot, LEFT)];
    if left == 0. && work[state_index(slot, STEP)] == 0. { return; }
    work[state_index(slot, STEP)] = left / ease_at(slot) + work[sum_index(TURN)] * work[state_index(slot, STEP)];
}

fn tiles_total(index: u32) {
    var total = 0.;
    for (var tile = index; tile < grid.open_tiles; tile += 256u) { total += work[sum_index(TILE_SUMS + tile)]; }
    products[index] = total;
}
fn products_total() -> f32 {
    var total = 0.;
    for (var i = 0u; i < 256u; i += 1u) { total += products[i]; }
    return total;
}
@compute @workgroup_size(256)
fn measure_first(@builtin(local_invocation_index) index: u32) {
    tiles_total(index);
    workgroupBarrier();
    if index == 0u { work[sum_index(SIZE)] = products_total(); }
}
@compute @workgroup_size(256)
fn measure_length(@builtin(local_invocation_index) index: u32) {
    tiles_total(index);
    workgroupBarrier();
    if index == 0u { work[sum_index(LENGTH)] = select(work[sum_index(SIZE)] / max(products_total(), LEAST_MOVE), 0., work[sum_index(SIZE)] <= SETTLED); }
}
@compute @workgroup_size(256)
fn measure_turn(@builtin(local_invocation_index) index: u32) {
    tiles_total(index);
    workgroupBarrier();
    if index == 0u {
        let before = work[sum_index(SIZE)];
        let size = products_total();
        if before > SETTLED {
            work[sum_index(SIZE)] = size;
            work[sum_index(TURN)] = size / before;
        }
    }
}

@compute @workgroup_size(16, 16)
fn keep(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = listed_cell(group.x, local.xy);
    if !cell.inside || !opened(cell.p) { return; }
    let coverage = clamp(work[state_index(cell.slot, COVERAGE)], 0., 1.);
    work[state_index(cell.slot, COVERAGE)] = coverage;
    pixels[grid.start + pixel_slot(cell.p)].w = bitcast<u32>(coverage + OPEN);
}
