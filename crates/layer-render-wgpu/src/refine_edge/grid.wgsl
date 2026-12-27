struct Params {
    size: vec2<u32>,
    wide: u32,
    list: u32,
    first: vec2<u32>,
    open_tiles: u32,
    dense: u32,
    source_size: vec2<u32>,
    source_wide: u32,
    source_dense: u32,
    crop: vec4<u32>,
    page: vec4<u32>,
    steps: vec4<u32>,
    step_count: u32,
    reach: u32,
    vector: u32,
    weight: f32,
    solid_start: u32,
    start: u32,
    source_start: u32,
}
struct Cell { p: vec2<u32>, slot: u32, inside: bool }

const TILE = 16u;
const TILE_PIXELS = 256u;
const ABSENT = 0xffffffffu;
const OPEN = 2.;
const SLIVER = 1e-3;

@group(0) @binding(0) var<uniform> grid: Params;
@group(0) @binding(1) var<storage, read_write> pixels: array<vec4<u32>>;

fn is_open(stored: f32) -> bool { return stored > 1.5; }
fn coverage_in(stored: f32) -> f32 { return select(stored, stored - OPEN, is_open(stored)); }
fn stored_at(slot: u32) -> vec4<f32> { return bitcast<vec4<f32>>(pixels[grid.start + slot]); }
fn store(slot: u32, value: vec4<f32>) { pixels[grid.start + slot] = bitcast<vec4<u32>>(value); }
fn tile_word(at: u32) -> u32 { return pixels[at / 4u][at % 4u]; }
fn slot_in_tile(tile: u32, p: vec2<u32>) -> u32 {
    return select((tile - 1u) * TILE_PIXELS + p.y % TILE * TILE + p.x % TILE, ABSENT, tile == 0u);
}
fn tile_slot(p: vec2<u32>) -> u32 {
    return slot_in_tile(tile_word(p.y / TILE * grid.wide + p.x / TILE), p);
}
fn pixel_slot(p: vec2<u32>) -> u32 {
    if grid.dense != 0u { return p.y * grid.size.x + p.x; }
    return tile_slot(p);
}
fn stored_pixel(p: vec2<u32>) -> vec4<f32> { return stored_at(pixel_slot(p)); }
fn listed_cell(group: u32, local: vec2<u32>) -> Cell {
    let tile = grid.first.x + group;
    let corner = tile_word(grid.list + tile);
    let p = vec2<u32>(corner & 65535u, corner >> 16u) * TILE + local;
    return Cell(p, tile * TILE_PIXELS + local.y * TILE + local.x, all(p < grid.size));
}
fn stored_cell(group: vec2<u32>, local: vec2<u32>) -> Cell {
    if grid.dense == 0u { return listed_cell(group.x, local); }
    let p = (grid.first + group) * TILE + local;
    return Cell(p, p.y * grid.size.x + p.x, all(p < grid.size));
}
struct Span { low: vec2<f32>, high: vec2<f32>, start: vec2<u32>, end: vec2<u32> }
fn covered_span(p: vec2<u32>, size: vec2<u32>, covered: vec2<u32>) -> Span {
    let scale = vec2<f32>(covered) / vec2<f32>(size);
    let low = vec2<f32>(p) * scale;
    let high = vec2<f32>(p + 1u) * scale;
    return Span(low, high, vec2<u32>(low + SLIVER), min(vec2<u32>(ceil(high - SLIVER)), covered));
}
fn span_weight(span: Span, q: vec2<u32>) -> f32 {
    let sides = (min(vec2<f32>(q + 1u), span.high) - max(vec2<f32>(q), span.low)) / (span.high - span.low);
    return sides.x * sides.y;
}
struct Corners { low: vec2<u32>, high: vec2<u32>, share: vec2<f32> }
fn corners_between(p: vec2<u32>, size: vec2<u32>, source: vec2<u32>) -> Corners {
    let at = clamp((vec2<f32>(p) + .5) * vec2<f32>(source) / vec2<f32>(size) - .5, vec2<f32>(0.), vec2<f32>(source - 1u));
    let low = vec2<u32>(at);
    return Corners(low, min(low + 1u, source - 1u), fract(at));
}
fn stored_coverage(coverage: f32, closed: vec2<f32>) -> f32 {
    if closed.x > .99 { return 1.; }
    return select(clamp(coverage, 0., 1.) + OPEN, 0., closed.y > .99);
}
