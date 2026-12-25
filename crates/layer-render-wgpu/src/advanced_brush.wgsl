@group(0) @binding(0)
var<uniform> style: Style;

struct Target {
    origin_extent: vec4<f32>,
    document_extent: vec4<f32>,
}

@group(1) @binding(0)
var<uniform> render_target: Target;

@group(2) @binding(1)
var grain_texture: texture_2d<f32>;
@group(2) @binding(2)
var brush_sampler: sampler;

struct VertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) center: vec2<f32>,
    @location(1) radii: vec2<f32>,
    @location(2) rotation: vec2<f32>,
    @location(3) motion: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) flow_hardness: vec2<f32>,
    @location(6) texture_sign: vec2<f32>,
    @location(7) material: vec4<f32>,
    @location(8) previous: vec4<f32>,
    @location(9) contact: vec4<f32>,
    @location(10) previous_contact: vec4<f32>,
    @location(11) metric: vec4<f32>,
    @location(12) invariants: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) flow_hardness: vec2<f32>,
    @location(1) min_radius: f32,
    @location(2) color: vec4<f32>,
    @location(3) texture_sign: vec2<f32>,
    @location(4) world: vec2<f32>,
    @location(5) material: vec4<f32>,
    @location(6) center: vec2<f32>,
    @location(7) @interpolate(flat) previous: vec4<f32>,
    @location(8) @interpolate(flat) contact: vec4<f32>,
    @location(9) @interpolate(flat) previous_contact: vec4<f32>,
    @location(10) @interpolate(flat) geometry: vec4<f32>,
    @location(11) @interpolate(flat) motion: vec2<f32>,
    @location(12) @interpolate(flat) cached_material: vec4<f32>,
    @location(13) @interpolate(flat) contact_sign: vec2<f32>,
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
    let radius = max(max(input.radii.x, input.radii.y), max(input.previous.x, input.previous.y)) * 1.5 + 1.0;
    let start = input.center - input.motion;
    let world = mix(
        min(start, input.center) - vec2<f32>(radius),
        max(start, input.center) + vec2<f32>(radius),
        local * 0.5 + vec2<f32>(0.5),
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
    output.flow_hardness = vec2<f32>(abs(input.flow_hardness.x), input.invariants.z);
    output.min_radius = input.invariants.w;
    output.color = input.color;
    output.texture_sign = input.invariants.xy;
    output.world = world;
    output.material = input.metric;
    output.center = input.center;
    output.previous = input.previous;
    output.contact = input.contact;
    output.previous_contact = input.previous_contact;
    output.geometry = vec4<f32>(input.radii, input.rotation);
    output.motion = input.motion;
    output.cached_material = input.material;
    output.contact_sign = input.texture_sign;
    return output;
}

@fragment
fn coverage_fragment(input: VertexOutput) -> @location(0) vec4<f32> {
    let paper = contact_paper(input.world);
    let dab = Dab(
        input.center,
        input.geometry.xy,
        input.geometry.zw,
        input.motion,
        input.color,
        input.flow_hardness.x,
        1.0,
        input.contact_sign,
        input.cached_material,
        input.previous,
        input.contact,
        input.previous_contact,
        input.material,
        vec4<f32>(input.texture_sign, input.flow_hardness.y, input.min_radius),
    );
    let coverage = relief_contact(dab, input.world, paper, 0.0, true).x;
    if coverage <= 0.0 { discard; }
    var claims = 1.0;
    for (var k = 1u; k < symmetry_sections(style.guide); k += 1u) {
        claims += symmetry_claim(relief_contact(dab, symmetry_image(style.guide, k, input.world), paper, 0.0, true).x - coverage);
    }
    let alpha = (1.0 - exp(-coverage / claims * input.flow_hardness.x * input.color.a * 6.0 * style.canvas_opacity.z))
        * brush_selection_at(input.world);
    return vec4<f32>(input.color.rgb * alpha, alpha);
}
