@group(0) @binding(1) var<uniform> seed_params: vec4<u32>;
@group(0) @binding(2) var<storage, read> seed_slots: array<vec4<u32>>;
@group(0) @binding(3) var base_tex: texture_2d<f32>;

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    if wg.z >= seed_params.z {
        return;
    }
    let entry = seed_slots[wg.z];
    let lx = wg.x * 8u + lid.x;
    let ly = wg.y * 8u + lid.y;
    let px = entry.x * 64u + lx;
    let py = entry.y * 64u + ly;
    var val = textureLoad(base_tex, vec2<i32>(i32(px), i32(py)), 0);
    if seed_params.w != 0u {
        if seed_params.w == 2u { val = working_encode(val); }
        let q = quantize_rgba8_c15(val);
        val = vec4<f32>(pack_direct_rgb(q.rgb), 0.0, 0.0, f32(q.w));
    }
    store_color_state(entry.z * 4096u + ly * 64u + lx, val);
}
