struct Packed { rect: vec4<u32>, info: vec4<u32>, values: array<u32> }
@group(0) @binding(2) var<storage, read> opening: Packed;
@group(0) @binding(3) var<storage, read> open_area: Packed;
@group(0) @binding(4) var<storage, read_write> output: array<u32>;
@group(0) @binding(5) var page: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> solid: array<vec2<u32>>;
@group(0) @binding(5) var painted: texture_storage_2d<rgba32float, write>;

fn opening_at(p: vec2<u32>) -> f32 {
    let q = vec2<i32>(floor(vec2<f32>(p) + .5 - bitcast<vec2<f32>>(opening.info.zw))) - vec2<i32>(opening.rect.xy);
    var value = 0.;
    if opening.info.y != 0u && all(q >= vec2<i32>(0)) && all(q < vec2<i32>(opening.rect.zw)) {
        let uq = vec2<u32>(q);
        let format = opening.info.y;
        var slot = 0u;
        if format >= 3u { slot = opening.values[selection_table_index(opening.rect.zw, uq)]; }
        var word = 0u;
        if format < 3u || slot != 0u { word = opening.values[selection_word_index(opening.rect.zw, format, uq, slot)]; }
        value = selection_decode_word(format, uq.x, slot, word);
    }
    return select(value, 1. - value, opening.info.x != 0u);
}
fn opened_at(p: vec2<u32>) -> bool {
    let q = vec2<i32>(floor(vec2<f32>(p) + .5 - bitcast<vec2<f32>>(open_area.info.zw))) - vec2<i32>(open_area.rect.xy);
    var value = 0.;
    if open_area.info.y != 0u && all(q >= vec2<i32>(0)) && all(q < vec2<i32>(open_area.rect.zw)) {
        let uq = vec2<u32>(q);
        let format = open_area.info.y;
        var slot = 0u;
        if format >= 3u { slot = open_area.values[selection_table_index(open_area.rect.zw, uq)]; }
        var word = 0u;
        if format < 3u || slot != 0u { word = open_area.values[selection_word_index(open_area.rect.zw, format, uq, slot)]; }
        value = selection_decode_word(format, uq.x, slot, word);
    }
    return select(value, 1. - value, open_area.info.x != 0u) > 0.;
}

@compute @workgroup_size(8, 8)
fn locate(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let tile = (grid.first + group.xy) * 8u + local.xy;
    if any(tile >= grid.size) { return; }
    let corner = grid.crop.xy + tile * TILE;
    let end = min(corner + TILE, grid.crop.xy + grid.crop.zw) - corner;
    var low = vec2<u32>(TILE);
    var high = vec2<u32>(0u);
    for (var y = 0u; y < end.y; y += 1u) {
        for (var x = 0u; x < end.x; x += 1u) {
            if opened_at(corner + vec2<u32>(x, y)) {
                low = min(low, vec2<u32>(x, y));
                high = max(high, vec2<u32>(x, y));
            }
        }
    }
    let found = low.x < TILE;
    output[tile.y * grid.size.x + tile.x] = select(0u, (1u << 16u) | low.x | (low.y << 4u) | (high.x << 8u) | (high.y << 12u), found);
}

@compute @workgroup_size(8, 8)
fn gather(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = grid.first + group.xy * 8u + local.xy;
    if any(p >= grid.size) { return; }
    let slot = pixel_slot(p);
    if slot == ABSENT { return; }
    let span = covered_span(p, grid.size, grid.crop.zw);
    let start = max(span.start, grid.page.xy);
    let end = min(span.end, grid.page.xy + grid.page.zw);
    var total = vec3<f32>(0.);
    for (var y = start.y; y < end.y; y += 1u) {
        for (var x = start.x; x < end.x; x += 1u) {
            let color = textureLoad(page, vec2<i32>(vec2<u32>(x, y) - grid.page.xy), 0);
            let over_white = working_to_srgb(color.rgb) + (1. - clamp(color.a, 0., 1.));
            total += sdr_encode(clamp(over_white, vec3<f32>(0.), vec3<f32>(1.)), 0u) * span_weight(span, vec2<u32>(x, y));
        }
    }
    store(slot, stored_at(slot) + vec4<f32>(total, 0.));
}

@compute @workgroup_size(16, 16)
fn mark(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let cell = stored_cell(group.xy, local.xy);
    if !cell.inside { return; }
    let span = covered_span(cell.p, grid.size, grid.crop.zw);
    var coverage = 0.;
    var closed = vec2<f32>(0.);
    for (var y = span.start.y; y < span.end.y; y += 1u) {
        for (var x = span.start.x; x < span.end.x; x += 1u) {
            let p = grid.crop.xy + vec2<u32>(x, y);
            let weight = span_weight(span, vec2<u32>(x, y));
            let value = opening_at(p);
            if opened_at(p) { coverage += weight * value; }
            else if value > .5 { coverage += weight; closed.x += weight; }
            else { closed.y += weight; }
        }
    }
    pixels[grid.start + cell.slot].w = bitcast<u32>(stored_coverage(coverage, closed));
}

fn refined_at(p: vec2<u32>) -> f32 {
    let between = corners_between(p, grid.crop.zw, grid.size);
    if all(between.share == vec2<f32>(0.)) { return coverage_in(stored_pixel(between.low).w); }
    let top = mix(coverage_in(stored_pixel(between.low).w), coverage_in(stored_pixel(vec2<u32>(between.high.x, between.low.y)).w), between.share.x);
    let bottom = mix(coverage_in(stored_pixel(vec2<u32>(between.low.x, between.high.y)).w), coverage_in(stored_pixel(between.high).w), between.share.x);
    return mix(top, bottom, between.share.y);
}
@compute @workgroup_size(8, 8)
fn cover(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let word = (grid.first + group.xy) * 8u + local.xy;
    let extent = grid.page.xy;
    let stride = (extent.x + 3u) / 4u;
    if word.x >= stride || word.y >= extent.y { return; }
    var bytes = 0u;
    for (var i = 0u; i < 4u; i += 1u) {
        let p = vec2<u32>(word.x * 4u + i, word.y);
        if p.x >= extent.x { break; }
        var value = opening_at(p);
        if opened_at(p) { value = refined_at(p - grid.crop.xy); }
        bytes |= u32(round(clamp(value, 0., 1.) * 255.)) << (i * 8u);
    }
    output[8u + word.y * stride + word.x] = bytes;
}

@compute @workgroup_size(8, 8)
fn paint(@builtin(global_invocation_id) local: vec3<u32>) {
    let p = grid.page.xy + local.xy;
    var color = vec4<f32>(0.);
    if all(p >= grid.crop.xy) && all(p < grid.crop.xy + grid.crop.zw) && opened_at(p) {
        let between = corners_between(p - grid.crop.xy, grid.crop.zw, grid.source_size);
        color = vec4<f32>(working_from_srgb(sdr_decode(solid_between(between, 0u), 0u)), 1.);
    }
    textureStore(painted, vec2<i32>(local.xy), color);
}
