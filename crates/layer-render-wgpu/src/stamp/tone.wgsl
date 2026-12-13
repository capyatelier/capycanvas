fn signed_tone(local: vec2<f32>, lod: f32, edge: f32) -> vec2<f32> {
    if abs(local.x) >= 1.0 || abs(local.y) >= 1.0 || (edge < 0.0 && dot(local, local) >= 1.0) {
        return vec2<f32>(0.0);
    }
    let layers = max(textureNumLayers(tip_tex), 1u);
    let layer = min(u32(max(edge, 0.0) + 0.5), layers - 1u);
    let q = textureSampleLevel(tip_tex, tip_sampler, local * 0.5 + vec2<f32>(0.5), layer, max(lod, 0.0)).r;
    let v = 255.0 * q - 128.0;
    return vec2<f32>(round(clamp(v / select(127.0, 128.0, v < 0.0), -1.0, 1.0) * 32767.0) / 32767.0, 1.0);
}

fn stronger(earlier: f32, later: f32) -> f32 {
    return select(earlier, later, abs(later) >= abs(earlier));
}
