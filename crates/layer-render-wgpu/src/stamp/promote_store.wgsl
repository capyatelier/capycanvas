fn write_promoted_color(dst_slot: u32, px: u32, dst_mode: u32, v: vec4<f32>) {
    if dst_mode == 1u {
        let base = (dst_slot * 4096u + px) * 2u;
        dst_buf[base] = pack2x16unorm(clamp(v.xy, vec2<f32>(0.0), vec2<f32>(1.0)));
        dst_buf[base + 1u] = pack2x16unorm(clamp(v.zw, vec2<f32>(0.0), vec2<f32>(1.0)));
    } else if dst_mode == 2u {
        let base = (dst_slot * 4096u + px) * 2u;
        let b_bits = pack2x16float(vec2<f32>(v.z, 0.0)) & 0xffffu;
        let a_bits = u32(clamp(v.w, 0.0, 1.0) * 65535.0 + 0.5) << 16u;
        dst_buf[base] = pack2x16float(v.xy);
        dst_buf[base + 1u] = b_bits | a_bits;
    } else {
        let base = (dst_slot * 4096u + px) * 4u;
        dst_buf[base] = bitcast<u32>(v.x);
        dst_buf[base + 1u] = bitcast<u32>(v.y);
        dst_buf[base + 2u] = bitcast<u32>(v.z);
        dst_buf[base + 3u] = bitcast<u32>(v.w);
    }
}
