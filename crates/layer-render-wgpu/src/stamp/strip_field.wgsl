struct PreviewDab {
    c_ax: vec4<f32>,
    ay_packed: vec4<u32>,
    extra: vec4<f32>,
    grain_xform: vec4<f32>,
    grain_lod: vec4<f32>,
    post: vec4<f32>,
}

@group(0) @binding(1) var<storage, read> hits: array<PreviewDab>;
@group(0) @binding(2) var<storage, read> extents: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> field: array<f32>;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(2) var tip_sampler: sampler;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params.size.x;
    if id.x >= width / 4u || id.y >= params.size.y {
        return;
    }
    let signed = params.size.w == 3u;
    for (var sample = 0u; sample < 4u; sample += 1u) {
        let pixel = vec2<u32>(id.x * 4u + sample, id.y);
        let world = strip_world(pixel);
        var s = 0.0;
        for (var i = 0u; i < params.size.z; i += 1u) {
            let ext = extents[i];
            if any(world < ext.xy) || any(world > ext.zw) {
                continue;
            }
            let hit = hits[i];
            let d = world - hit.c_ax.xy;
            let ay = vec2<f32>(bitcast<f32>(hit.ay_packed.x), bitcast<f32>(hit.ay_packed.y));
            let local = vec2<f32>(dot(d, hit.c_ax.zw), dot(d, ay));
            if signed {
                let tone = signed_tone(local, hit.extra.x, hit.extra.y);
                if tone.y > 0.0 {
                    s = stronger(s, tone.x);
                }
            } else {
                s = max(s, eval_tip(local, hit.extra.x, hit.extra.y, false));
            }
        }
        field[pixel.y * width + pixel.x] = s;
    }
}
