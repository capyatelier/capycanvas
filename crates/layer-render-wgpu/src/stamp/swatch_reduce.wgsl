struct ReduceParams {
    src_dst: vec4<u32>,
    scale_off: vec4<f32>,
    flags: vec4<u32>,
    to_srgb0: vec4<f32>,
    to_srgb1: vec4<f32>,
    to_srgb2: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: ReduceParams;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> output: array<u32>;

fn srgb_encode_channel(c: f32) -> f32 {
    let v = clamp(c, 0.0, 1.0);
    if v <= 0.0031308 { return 12.92 * v; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn sample_area(p: vec2<f32>) -> vec4<f32> {
    let a = (p - params.scale_off.zw) * params.scale_off.xy;
    let b = (p + 1.0 - params.scale_off.zw) * params.scale_off.xy;
    let lo = max(vec2<i32>(floor(a)), vec2<i32>(0));
    let hi = min(vec2<i32>(ceil(b)), vec2<i32>(params.src_dst.xy));
    var sum = vec4<f32>(0.0);
    for (var sy = lo.y; sy < hi.y; sy += 1) {
        let wy = max(min(f32(sy) + 1.0, b.y) - max(f32(sy), a.y), 0.0);
        for (var sx = lo.x; sx < hi.x; sx += 1) {
            let wx = max(min(f32(sx) + 1.0, b.x) - max(f32(sx), a.x), 0.0);
            sum += textureLoad(src_tex, vec2<i32>(sx, sy), 0) * (wx * wy);
        }
    }
    return sum / max(params.scale_off.x * params.scale_off.y, 1e-12);
}

fn pack_byte(v: f32) -> u32 { return u32(round(clamp(v, 0.0, 1.0) * 255.0)); }

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let dst = params.src_dst.zw;
    if id.y >= dst.y { return; }
    if params.flags.x != 0u {
        if id.x >= dst.x { return; }
        let avg = sample_area(vec2<f32>(f32(id.x), f32(id.y)));
        let a = clamp(avg.a, 0.0, 1.0);
        var packed = pack_byte(a) << 24u;
        if a > 1e-5 {
            let w = avg.rgb / a;
            let r = srgb_encode_channel(dot(params.to_srgb0.xyz, w)) * a;
            let g = srgb_encode_channel(dot(params.to_srgb1.xyz, w)) * a;
            let b = srgb_encode_channel(dot(params.to_srgb2.xyz, w)) * a;
            packed |= pack_byte(r) | (pack_byte(g) << 8u) | (pack_byte(b) << 16u);
        }
        output[id.y * dst.x + id.x] = packed;
        return;
    }
    let cols = (dst.x + 3u) / 4u;
    if id.x >= cols { return; }
    var packed = 0u;
    for (var s = 0u; s < 4u; s += 1u) {
        let px = id.x * 4u + s;
        if px < dst.x { packed |= pack_byte(sample_area(vec2<f32>(f32(px), f32(id.y))).a) << (s * 8u); }
    }
    output[id.y * cols + id.x] = packed;
}
