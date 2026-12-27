fn unpacked_color(packed: vec2<u32>) -> vec4<f32> { return vec4<f32>(unpack2x16unorm(packed.x), unpack2x16unorm(packed.y)); }
fn solid_at(p: vec2<u32>, side: u32) -> vec3<f32> {
    return unpacked_color(solid[(grid.solid_start + p.y * grid.source_size.x + p.x) * 2u + side]).rgb;
}
fn solid_between(between: Corners, side: u32) -> vec3<f32> {
    let top = mix(solid_at(between.low, side), solid_at(vec2<u32>(between.high.x, between.low.y), side), between.share.x);
    let bottom = mix(solid_at(vec2<u32>(between.low.x, between.high.y), side), solid_at(between.high, side), between.share.x);
    return mix(top, bottom, between.share.y);
}
