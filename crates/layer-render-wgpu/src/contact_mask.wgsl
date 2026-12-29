struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) center: vec2<f32>,
    @location(1) @interpolate(flat) radii: vec2<f32>,
    @location(2) @interpolate(flat) rotation: vec2<f32>,
    @location(3) @interpolate(flat) motion: vec2<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
    @location(5) @interpolate(flat) flow_hardness: vec2<f32>,
    @location(6) @interpolate(flat) texture_sign: vec2<f32>,
    @location(7) @interpolate(flat) material: vec4<f32>,
    @location(8) @interpolate(flat) previous: vec4<f32>,
    @location(9) @interpolate(flat) contact: vec4<f32>,
    @location(10) @interpolate(flat) previous_contact: vec4<f32>,
    @location(11) @interpolate(flat) metric: vec4<f32>,
    @location(12) @interpolate(flat) invariants: vec4<f32>,
}

@vertex
fn vertex_main(input: VertexInput) -> VertexOutput {
    let corner = vec2<f32>(f32(input.vertex_index & 1u), f32(input.vertex_index >> 1u));
    let radius = max(max(input.radii.x, input.radii.y), max(input.previous.x, input.previous.y)) * 1.5 + 1.0;
    let start = input.center - input.motion;
    let world = mix(min(start, input.center) - radius, max(start, input.center) + radius, corner);
    let page = (world - render_target.origin_extent.xy) / render_target.origin_extent.zw;
    return VertexOutput(
        vec4<f32>(page.x * 2.0 - 1.0, 1.0 - page.y * 2.0, 0.0, 1.0),
        input.center, input.radii, input.rotation, input.motion, input.color, input.flow_hardness,
        input.texture_sign, input.material, input.previous, input.contact, input.previous_contact, input.metric, input.invariants,
    );
}

fn laid_coverage(dab: Dab, world: vec2<f32>) -> f32 {
    let footprint = evolving_contact(dab, world, contact_field(world));
    let before = brush_alpha(dab, footprint.y);
    return clamp((brush_alpha(dab, footprint.x) - before) / max(1.0 - before, 0.000001), 0.0, 1.0);
}

@fragment
fn contact_fragment(input: VertexOutput) -> @location(0) vec4<f32> {
    let dab = Dab(
        input.center, input.radii, input.rotation, input.motion, input.color,
        input.flow_hardness.x, input.flow_hardness.y, input.texture_sign, input.material,
        input.previous, input.contact, input.previous_contact, input.metric, input.invariants,
    );
    let world = render_target.origin_extent.xy + input.position.xy;
    let coverage = laid_coverage(dab, world);
    if coverage <= 0.0 { discard; }
    var claims = 1.0;
    for (var k = 1u; k < symmetry_sections(style.guide); k += 1u) {
        claims += symmetry_claim(laid_coverage(dab, symmetry_image(style.guide, k, world)) - coverage);
    }
    let alpha = (1.0 - pow(1.0 - coverage * style.canvas_opacity.z, 1.0 / claims)) * brush_selection_at(world);
    return vec4<f32>(input.color.rgb * alpha, alpha);
}
