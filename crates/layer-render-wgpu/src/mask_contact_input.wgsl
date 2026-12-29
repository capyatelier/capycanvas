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
    @location(6) texture_sign: vec2<f32>,
    @location(7) material: vec4<f32>,
    @location(8) previous: vec4<f32>,
    @location(9) contact: vec4<f32>,
    @location(10) previous_contact: vec4<f32>,
    @location(11) metric: vec4<f32>,
    @location(12) invariants: vec4<f32>,
}
