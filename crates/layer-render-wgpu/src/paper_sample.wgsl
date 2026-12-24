fn canvas_grain_uv(point: vec2<f32>, tile: vec4<f32>, axes: vec4<f32>) -> vec2<f32> {
    let p = point + tile.zw;
    return vec2<f32>(dot(axes.xz, p), dot(axes.yw, p)) / tile.xy;
}

fn dab_grain_uv(dp: vec2<f32>, xform: vec4<f32>, origin: vec2<f32>, extra_off: vec2<f32>) -> vec2<f32> {
    return (vec2<f32>(dot(dp, xform.xy), dot(dp, xform.zw)) + origin) + extra_off;
}

fn paper_sample(image: texture_2d<f32>, sampling: sampler, point: vec2<f32>, grain: vec4<f32>, axes: vec4<f32>) -> f32 {
    return textureSampleLevel(image, sampling, canvas_grain_uv(point, grain, axes), 0.0).r;
}
