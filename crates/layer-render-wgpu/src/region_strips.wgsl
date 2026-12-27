struct StripParams {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: StripParams;
@group(0) @binding(1) var<storage, read> strip_rows: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> strip_blocks: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> strip_out: array<vec4<f32>>;
@group(0) @binding(5) var strip_page: texture_2d<f32>;

fn strip_lab_curve(t: vec3<f32>) -> vec3<f32> {
    return select((7.787 * t) + vec3<f32>(16.0 / 116.0), pow(max(t, vec3<f32>(0.000001)), vec3<f32>(1.0 / 3.0)), t > vec3<f32>(0.008856));
}

fn strip_color(at: vec2<u32>) -> vec4<f32> {
    let color = textureLoad(strip_page, vec2<i32>(at), 0);
    let opacity = clamp(color.a, 0.0, 1.0);
    let light = clamp(working_to_srgb(color.rgb) + vec3<f32>(1.0 - opacity), vec3<f32>(0.0), vec3<f32>(1.0));
    let xyz = vec3<f32>(
        dot(light, vec3<f32>(0.412453, 0.357580, 0.180423)) / 0.950456,
        dot(light, vec3<f32>(0.212671, 0.715160, 0.072169)),
        dot(light, vec3<f32>(0.019334, 0.119193, 0.950227)) / 1.088754);
    let curve = strip_lab_curve(xyz);
    let lightness = select(903.3 * xyz.y, (116.0 * curve.y) - 16.0, xyz.y > 0.008856);
    return vec4<f32>(lightness, 500.0 * (curve.x - curve.y), 200.0 * (curve.y - curve.z), 100.0 * opacity);
}

@compute @workgroup_size(8, 8, 1)
fn shrink_page(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = params.size.xy;
    if any(id.xy >= count) {
        return;
    }
    let side = params.aux.x;
    let low = id.xy * side;
    let high = min(low + vec2<u32>(side), params.size.zw);
    var sum = vec4<f32>(0.0);
    for (var y = low.y; y < high.y; y = y + 1u) {
        for (var x = low.x; x < high.x; x = x + 1u) {
            sum = sum + strip_color(vec2<u32>(x, y));
        }
    }
    let area = (high - low);
    strip_out[(id.y * count.x) + id.x] = sum / f32(area.x * area.y);
}

@compute @workgroup_size(8, 8, 1)
fn gather_strip(@builtin(global_invocation_id) id: vec3<u32>) {
    let row = id.y + params.aux.z;
    let columns = u32(params.weights.x);
    if id.x >= columns || row >= params.aux.w {
        return;
    }
    let count = vec2<i32>(params.size.xy);
    let origin = vec2<i32>(params.size.zw);
    let last = vec2<f32>(params.aux.xy) - vec2<f32>(1.0);
    let line = strip_rows[row];
    let away = (f32(id.x) - (0.5 * f32(columns - 1u))) * params.values.x;
    let at = clamp(((line.xy + (line.zw * away) + vec2<f32>(0.5)) / params.values.y) - vec2<f32>(0.5), vec2<f32>(0.0), last);
    let low = floor(at);
    let share = at - low;
    var sum = vec4<f32>(0.0);
    for (var corner = 0u; corner < 4u; corner = corner + 1u) {
        let step = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
        let block = vec2<i32>(min(low + step, last)) - origin;
        if any(block < vec2<i32>(0)) || any(block >= count) {
            continue;
        }
        let weight = mix(vec2<f32>(1.0) - share, share, step);
        sum = sum + (strip_blocks[u32((block.y * count.x) + block.x)] * (weight.x * weight.y));
    }
    let index = (row * columns) + id.x;
    strip_out[index] = strip_out[index] + sum;
}
