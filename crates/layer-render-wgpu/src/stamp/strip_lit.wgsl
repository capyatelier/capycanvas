struct LitParams {
    bounds: vec4<f32>,
    color: vec4<f32>,
    light: vec4<f32>,
    size: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: LitParams;

fn strip_world(pixel: vec2<u32>) -> vec2<f32> {
    let size = vec2<f32>(f32(params.size.x), f32(params.size.y));
    return mix(params.bounds.xy, params.bounds.zw, (vec2<f32>(pixel) + 0.5) / size);
}
