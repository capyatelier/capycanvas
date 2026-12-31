fn shown_texel(index: i32, p: vec2<i32>) -> vec2<i32> {
    let shown = (material_sources.header.w >> u32(index)) & 1u;
    return p >> vec2<u32>(shown * countTrailingZeros(style.operation.z));
}

fn starts_shown() -> bool {
    return (material_sources.header.w & 16u) != 0u;
}

fn starting_paint(p: vec2<i32>) -> vec4<f32> {
    if starts_shown() { return textureLoad(source_11, shown_texel(4, p), 0); }
    return preview_paint(source_11, p);
}

fn averaged_paint(world: vec2<f32>) -> vec4<f32> {
    return starting_paint(vec2<i32>(world - render_target.origin_extent.xy));
}

fn averaged_coverage(p: vec2<i32>) -> f32 {
    if starts_shown() { return textureLoad(stroke_coverage_texture, shown_texel(4, p), 0).r; }
    return preview_average(stroke_coverage_texture, p).r;
}

var<private> block_start: vec4<f32>;
var<private> block_touched_start: vec4<f32>;
var<private> block_touched: f32 = 1.0;

fn block_encoded() -> bool {
    return (brush_blend() & BLEND_PERCEPTUAL) != 0u && !starts_shown();
}

fn block_original(world: vec2<f32>) -> vec4<f32> {
    if BLEND_PAPER { return vec4<f32>(0.0); }
    return averaged_paint(world);
}

fn block_contact(world: vec2<f32>, contact: BlendContact) -> BlendContact {
    var result = contact;
    if !BLEND_PAPER { return result; }
    var pressure = contact.pressure;
    if BLENDER == BLEND_KNIFE { pressure *= exp(-max(contact.travel, 0.0) * blender_scale() * 0.12); }
    let recess = blender_recess() * (1.0 - contact.coverage);
    let first = preview_origin(vec2<i32>(world - render_target.origin_extent.xy));
    let size = preview_size(first);
    var amounts = 0.0;
    var touches = 0.0;
    for (var y = 0; y < size.y; y++) {
        for (var x = 0; x < size.x; x++) {
            let pixel = first + vec2<i32>(x, y);
            var start = textureLoad(source_11, shown_texel(4, pixel), 0);
            if block_encoded() { start = working_encode(start); }
            block_start += start;
            if contact.exposure > 0.0 {
                let paper = paper_at(render_target.origin_extent.xy + vec2<f32>(pixel) + 0.5);
                let touch = paper_contact(paper, pressure, recess);
                let amount = 1.0 - exp(-blender_rate() * contact.exposure * touch);
                block_touched_start += start * amount;
                amounts += amount;
                touches += touch * amount;
            }
        }
    }
    let pixels = f32(max(size.x * size.y, 1));
    let touch = touches / max(amounts, 0.000001);
    block_start /= pixels;
    block_touched_start /= max(amounts, 0.000001);
    result.exposure *= touch;
    result.trace = world - (world - result.trace) * touch;
    block_touched = amounts / (pixels * max(blend_amount(result), 0.000001));
    return result;
}

fn block_paint(original: vec4<f32>, paint: vec4<f32>, influence: f32, kept: f32) -> vec4<f32> {
    if !BLEND_PAPER { return kept * blended_paint(original, paint, influence); }
    let covered = influence * min(working_ratio(paint.a, block_start.a), 1.0);
    var untouched = block_start + (block_start - block_touched_start) * covered / max(1.0 - covered, 0.001);
    if block_encoded() { untouched = working_decode(untouched); }
    return blended_paint(untouched, paint, influence) * (1.0 - (1.0 - kept) * block_touched);
}

fn display_dirty(start: vec2<u32>) -> bool {
    let bounds = material_sources.pages[0];
    return all((start + style.operation.z) > bounds.xy) && all(start < bounds.zw);
}

fn display_result(start: vec2<u32>) -> MaterialOutput {
    let center = vec2<f32>(start) + 0.5 * vec2<f32>(preview_size(vec2<i32>(start)));
    return material_result(vec4<f32>(center, 0.0, 1.0));
}

@compute @workgroup_size(TRANSPORT_WORKGROUP_X, TRANSPORT_WORKGROUP_Y)
fn transport_display(@builtin(global_invocation_id) id: vec3<u32>) {
    let start = id.xy * style.operation.z;
    if display_dirty(start) {
        store_dry_color(id.xy, display_result(start).color);
    } else {
        store_dry_color(id.xy, starting_paint(vec2<i32>(start)));
    }
}

@compute @workgroup_size(TRANSPORT_WORKGROUP_X, TRANSPORT_WORKGROUP_Y)
fn transport_display_coverage(@builtin(global_invocation_id) id: vec3<u32>) {
    let start = id.xy * style.operation.z;
    if display_dirty(start) {
        let result = display_result(start);
        store_dry_color(id.xy, result.color);
        textureStore(material_coverage_output, id.xy, result.coverage);
    } else {
        store_dry_color(id.xy, starting_paint(vec2<i32>(start)));
        textureStore(material_coverage_output, id.xy, vec4<f32>(averaged_coverage(vec2<i32>(start)), 0.0, 0.0, 1.0));
    }
}
