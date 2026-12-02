struct PromoteParams {
    constant_rgb: vec4<f32>,
    modes_count: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: PromoteParams;
@group(0) @binding(1) var<storage, read> pairs: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> src_buf: array<u32>;
@group(0) @binding(3) var<storage, read_write> dst_buf: array<u32>;

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let px = gid.x;
    let pair_idx = gid.y;
    if px >= 4096u || pair_idx >= params.modes_count.z {
        return;
    }
    let pair = pairs[pair_idx];
    let src_mode = params.modes_count.x;
    let dst_mode = params.modes_count.y;

    var v = vec4<f32>(0.0);
    if src_mode == 0u {
        let word = src_buf[pair.x * 2048u + (px >> 1u)];
        let pair_f = unpack2x16unorm(word);
        let a = select(pair_f.x, pair_f.y, (px & 1u) != 0u);
        v = vec4<f32>(params.constant_rgb.rgb * a, a);
    } else if src_mode == 1u {
        let base = (pair.x * 4096u + px) * 2u;
        let rg = unpack2x16unorm(src_buf[base]);
        let ba = unpack2x16unorm(src_buf[base + 1u]);
        v = vec4<f32>(rg.x, rg.y, ba.x, ba.y);
    } else if src_mode == 2u {
        let base = (pair.x * 4096u + px) * 2u;
        let rg = unpack2x16float(src_buf[base]);
        let w1 = src_buf[base + 1u];
        let b = unpack2x16float(w1 & 0xffffu).x;
        let a = f32(w1 >> 16u) / 65535.0;
        v = vec4<f32>(rg.x, rg.y, b, a);
    } else {
        let base = (pair.x * 4096u + px) * 4u;
        v = vec4<f32>(
            bitcast<f32>(src_buf[base]),
            bitcast<f32>(src_buf[base + 1u]),
            bitcast<f32>(src_buf[base + 2u]),
            bitcast<f32>(src_buf[base + 3u]),
        );
    }

    write_promoted_color(pair.y, px, dst_mode, v);
}
