@group(0) @binding(1) var<storage, read> jobs: array<TileJob>;
@group(0) @binding(2) var<storage, read> dab_buf: array<vec4<u32>>;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(2) var tip_sampler: sampler;
@group(1) @binding(4) var<uniform> frame: AccumUniform;

fn load_compact_dab(i: u32) -> CompactDab {
    return CompactDab(bitcast<vec4<f32>>(dab_buf[i * 2u]), dab_buf[i * 2u + 1u]);
}
fn load_dab_extra(i: u32) -> DabExtra {
    let b = frame.grain_sharp.w + i * 5u;
    let w4 = dab_buf[b + 4u];
    return DabExtra(
        bitcast<vec4<f32>>(dab_buf[b]), bitcast<vec4<f32>>(dab_buf[b + 1u]),
        bitcast<vec4<f32>>(dab_buf[b + 2u]), bitcast<vec4<f32>>(dab_buf[b + 3u]), bitcast<vec3<f32>>(w4.xyz), w4.w,
    );
}

fn tilt_fade(d: vec2<f32>, fade: vec2<f32>) -> f32 {
    return clamp(1.0 - dot(d, fade), 0.0, 1.0);
}

fn tip_local(world: vec2<f32>, center: vec2<f32>, ax: vec2<f32>, ay: vec2<f32>) -> vec2<f32> {
    let d = world - center;
    return vec2<f32>(dot(d, ax), dot(d, ay));
}
