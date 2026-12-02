struct CopyParams {
    stride_words: u32,
    pair_count: u32,
    pad0: u32,
    pad1: u32,
}

@group(0) @binding(0) var<uniform> params: CopyParams;
@group(0) @binding(1) var<storage, read> pairs: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> src_buf: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read_write> dst_buf: array<vec4<u32>>;

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = gid.x;
    let pair_idx = gid.y;
    if w >= params.stride_words || pair_idx >= params.pair_count {
        return;
    }
    let pair = pairs[pair_idx];
    if pair.x == 0xffffffffu {
        dst_buf[pair.y * params.stride_words + w] = vec4<u32>(0u);
    } else {
        dst_buf[pair.y * params.stride_words + w] = src_buf[pair.x * params.stride_words + w];
    }
}
