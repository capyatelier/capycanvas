struct Params {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<u32>;
@group(0) @binding(2) var<storage, read> in1: array<u32>;
@group(0) @binding(3) var<storage, read_write> out0: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> out1: array<atomic<u32>>;

fn mask_bit_in1(plane: u32, stride: u32, x: u32, y: u32) -> bool {
    let w = in1[plane + (y * stride) + (x >> 5u)];
    return ((w >> (x & 31u)) & 1u) != 0u;
}

@compute @workgroup_size(8, 8, 1)
fn edge_hist_accum_coarse(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = p.size.x;
    let h = p.size.y;
    let stride = p.size.z;
    let plane = p.size.w;
    let x = gid.x;
    let y = gid.y;
    if x >= w || y >= h {
        return;
    }
    if !mask_bit_in1(plane * 2u, stride, x, y) {
        return;
    }
    let is_inside = mask_bit_in1(plane, stride, x, y);
    let is_near = mask_bit_in1(0u, stride, x, y);
    if !is_inside && is_near {
        return;
    }
    let packed = in0[(y * w) + x];
    let r_bin = (packed & 255u) >> 4u;
    let g_bin = ((packed >> 8u) & 255u) >> 4u;
    let b_bin = ((packed >> 16u) & 255u) >> 4u;
    let bin = (r_bin << 8u) | (g_bin << 4u) | b_bin;
    if is_inside {
        atomicAdd(&out0[bin], 1u);
        atomicAdd(&out0[8192u], 1u);
    } else {
        atomicAdd(&out0[4096u + bin], 1u);
        atomicAdd(&out0[8193u], 1u);
    }
}
