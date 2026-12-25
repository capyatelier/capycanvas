struct Style {
    color: vec4<f32>,
    canvas_opacity: vec4<f32>,
    guide: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> style: Style;

struct Target {
    origin_extent: vec4<f32>,
    document_extent: vec4<f32>,
}

@group(1) @binding(0)
var<uniform> render_target: Target;

struct VertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) center: vec2<f32>,
    @location(1) radii: vec2<f32>,
    @location(2) rotation: vec2<f32>,
    @location(3) motion: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) flow_hardness: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) flow_hardness: vec2<f32>,
    @location(2) min_radius: f32,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) pose: vec4<f32>,
    @location(5) @interpolate(flat) radii: vec2<f32>,
}

@vertex
fn vertex_main(input: VertexInput) -> VertexOutput {
    var corners = array<vec2<f32>, 4>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0,  1.0),
    );
    let local = corners[input.vertex_index];
    let scaled = local * input.radii;
    let world = input.center + vec2<f32>(
        scaled.x * input.rotation.x - scaled.y * input.rotation.y,
        scaled.x * input.rotation.y + scaled.y * input.rotation.x,
    );
    let origin = render_target.origin_extent.xy;
    let extent = render_target.origin_extent.zw;

    var output: VertexOutput;
    output.position = vec4<f32>(
        (world.x - origin.x) / extent.x * 2.0 - 1.0,
        1.0 - (world.y - origin.y) / extent.y * 2.0,
        0.0,
        1.0,
    );
    output.local = local;
    output.flow_hardness = vec2<f32>(abs(input.flow_hardness.x), input.flow_hardness.y);
    output.pose = vec4<f32>(input.center, input.rotation);
    output.radii = input.radii;
    output.min_radius = min(input.radii.x, input.radii.y);
    output.color = input.color;
    return output;
}

@fragment
fn analytic_fragment(input: VertexOutput) -> @location(0) vec4<f32> {
    let coverage = analytic_coverage(input.local, input.flow_hardness.y, input.min_radius);
    if coverage <= 0. { discard; }
    let world = render_target.origin_extent.xy + input.position.xy;
    var claims = 1.0;
    for (var k = 1u; k < symmetry_sections(style.guide); k += 1u) {
        let offset = symmetry_image(style.guide, k, world) - input.pose.xy;
        let turned = vec2<f32>(dot(offset, input.pose.zw), input.pose.z * offset.y - input.pose.w * offset.x);
        claims += symmetry_claim(analytic_coverage(turned / input.radii, input.flow_hardness.y, input.min_radius) - coverage);
    }
    var alpha = clamp(
        coverage * brush_selection_at(world)
            * input.flow_hardness.x * style.canvas_opacity.z * input.color.a,
        0.0,
        1.0,
    );
    if claims > 1.0 { alpha = 1.0 - pow(1.0 - alpha, 1.0 / claims); }
    return vec4<f32>(input.color.rgb * alpha, alpha);
}
