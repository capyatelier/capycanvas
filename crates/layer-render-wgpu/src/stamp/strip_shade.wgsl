@group(0) @binding(2) var<storage, read> field: array<f32>;
@group(0) @binding(3) var<storage, read_write> output: array<u32>;
@group(0) @binding(4) var<storage, read> coverage: array<u32>;

fn field_at(x: i32, y: i32) -> f32 {
    let width = i32(params.size.x);
    if x < 0 || y < 0 || x >= width || y >= i32(params.size.y) {
        return 0.0;
    }
    return field[u32(y * width + x)];
}

fn strip_shading(p: vec2<i32>) -> f32 {
    let k = params.light.x;
    if params.size.w == 3u {
        return clamp(k * field_at(p.x, p.y), -1.0, 1.0);
    }
    let slope = params.light.z * vec2<f32>(
        field_at(p.x + 1, p.y) - field_at(p.x - 1, p.y),
        field_at(p.x, p.y + 1) - field_at(p.x, p.y - 1),
    );
    return second_relief(slope, vec2<f32>(cos(params.light.y), sin(params.light.y)), k, params.size.w == 6u);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params.size.x;
    if id.x >= width / 4u || id.y >= params.size.y {
        return;
    }
    let packed = coverage[id.y * (width / 4u) + id.x];
    for (var sample = 0u; sample < 4u; sample += 1u) {
        let x = id.x * 4u + sample;
        let a = f32((packed >> (sample * 8u)) & 255u) / 255.0;
        var paint = params.color.rgb;
        if a > 0.0 {
            paint = second_tone(paint, strip_shading(vec2<i32>(i32(x), i32(id.y))));
        }
        let encoded = sdr_encode(clamp(paint, vec3<f32>(0.0), vec3<f32>(1.0)), WORKING_SPACE);
        output[id.y * width + x] = pack4x8unorm(vec4<f32>(encoded * a, a));
    }
}
