fn selection_table_index(size: vec2<u32>, q: vec2<u32>) -> u32 {
    return (q.y >> 8u) * ((size.x + 255u) >> 8u) + (q.x >> 8u);
}
fn selection_word_index(size: vec2<u32>, format: u32, q: vec2<u32>, slot: u32) -> u32 {
    if format >= 3u {
        let pw = (size.x + 255u) >> 8u;
        let ph = (size.y + 255u) >> 8u;
        return pw * ph + (slot - 1u) * 16384u + ((q.y & 255u) << 6u) + ((q.x & 255u) >> 2u);
    }
    let shift = select(3u, 2u, format == 2u);
    let count = 1u << shift;
    return q.y * ((size.x + count - 1u) >> shift) + (q.x >> shift);
}
fn selection_decode_word(format: u32, x: u32, slot: u32, word: u32) -> f32 {
    if format >= 3u && slot == 0u { return select(0., 1., format == 4u); }
    let nibbles = format == 1u;
    let count = select(4u, 8u, nibbles);
    let bits = select(8u, 4u, nibbles);
    let value = (word >> ((x & (count - 1u)) * bits)) & select(255u, 15u, nibbles);
    return select(f32(value) / 255., f32(value) * .25, nibbles);
}
struct BrushSelection { rect: vec4<u32>, info: vec4<u32>, values: array<u32> }
@group(1) @binding(1) var<storage, read> brush_selection: BrushSelection;
fn brush_selection_pixel(q: vec2<i32>) -> f32 {
    let p = q - vec2<i32>(brush_selection.rect.xy);
    if any(p < vec2<i32>(0)) || any(p >= vec2<i32>(brush_selection.rect.zw)) { return 0.; }
    let uq = vec2<u32>(p);
    let format = brush_selection.info.y;
    var slot = 0u;
    if format >= 3u { slot = brush_selection.values[selection_table_index(brush_selection.rect.zw, uq)]; }
    var word = 0u;
    if format < 3u || slot != 0u { word = brush_selection.values[selection_word_index(brush_selection.rect.zw, format, uq, slot)]; }
    return selection_decode_word(format, uq.x, slot, word);
}
fn brush_selection_at(world: vec2<f32>) -> f32 {
    if brush_selection.info.y == 0u { return 1.; }
    let coverage = brush_selection_pixel(vec2<i32>(floor(world - bitcast<vec2<f32>>(brush_selection.info.zw))));
    return select(coverage, 1. - coverage, brush_selection.info.x != 0u);
}
