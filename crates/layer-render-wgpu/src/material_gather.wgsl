fn donor_slot(page: vec2<u32>) -> u32 {
    let donors = material_sources.pages[1].z;
    for (var slot = 0u; slot < donors; slot += 1u) {
        let pair = material_sources.pages[2u + slot / 2u];
        if all(page == select(pair.xy, pair.zw, slot % 2u == 1u)) { return slot; }
    }
    return donors;
}

fn donor_load(slot: u32, position: vec2<f32>) -> vec4<f32> {
    return load_neighborhood(i32(slot), vec2<i32>(floor(position)) - vec2<i32>(vec2<u32>(floor(position / 256.0)) * 256u));
}

fn outside_drawing(position: vec2<f32>) -> bool {
    return any(position < vec2<f32>(0.0)) || any(position >= render_target.document_extent.xy);
}

fn store_donated(at: vec2<u32>, position: vec2<f32>) {
    if outside_drawing(position) {
        if material_sources.header.w != 0u { store_dry_color(at, vec4<f32>(0.0)); }
        return;
    }
    let slot = donor_slot(vec2<u32>(floor(position / 256.0)));
    if slot < material_sources.pages[1].z {
        store_dry_color(at, donor_load(slot, position));
    }
}

fn gathered_page_tap(fragment_position: vec2<f32>, row: u32, tap: u32) -> vec4<f32> {
    return textureLoad(source_00, vec2<i32>(floor(fragment_position)) + vec2<i32>(i32(tap), i32(row)) * 256, 0);
}

fn pickup_tap_position(position: vec2<f32>, tap: u32) -> vec2<f32> {
    let radius = pickup_radius();
    var offsets = array<vec2<f32>, 5>(
        vec2<f32>(0.0), vec2<f32>(radius, 0.0), vec2<f32>(-radius, 0.0), vec2<f32>(0.0, radius), vec2<f32>(0.0, -radius),
    );
    return position + offsets[tap];
}

fn pulled_pickup(fragment_position: vec2<f32>, world: vec2<f32>, dab: Dab, row: u32) -> vec4<f32> {
    if pickup_radius() < 0.01 {
        return gathered_page_tap(fragment_position, row, 0u);
    }
    return (gathered_page_tap(fragment_position, row, 0u) * 4.0
        + gathered_page_tap(fragment_position, row, 1u)
        + gathered_page_tap(fragment_position, row, 2u)
        + gathered_page_tap(fragment_position, row, 3u)
        + gathered_page_tap(fragment_position, row, 4u)) / 8.0;
}

@compute @workgroup_size(TRANSPORT_WORKGROUP_X, TRANSPORT_WORKGROUP_Y)
fn transport_gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let bounds = material_sources.pages[0];
    let size = bounds.zw - bounds.xy;
    if id.x >= size.x || id.y >= size.y * material_sources.header.z { return; }
    let row = id.y / size.y;
    let pixel = bounds.xy + vec2<u32>(id.x, id.y % size.y);
    let position = pulled_position(vec2<f32>(material_sources.pages[1].xy * 256u + pixel) + 0.5, dabs[style.operation.x + row]);
    for (var tap = 0u; tap < material_sources.header.y; tap += 1u) {
        store_donated(pixel + vec2<u32>(tap, row) * 256u, pickup_tap_position(position, tap));
    }
}
