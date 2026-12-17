@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

@compute @workgroup_size(4, 16)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let sub_x = job.sub_origin & 0xffffu;
    let sub_y = job.sub_origin >> 16u;
    let side_blocks = job.tile_size >> 4u;
    let lx = (wg.y % side_blocks) * 16u + lid.x * 4u;
    let ly = (wg.y / side_blocks) * 16u + lid.y;
    let gx0 = job.origin_x + lx;
    let gy = job.origin_y + ly;
    if gy >= frame.extent_rule_flags.y || gx0 >= frame.extent_rule_flags.x {
        return;
    }
    let valid_n = min(4u, frame.extent_rule_flags.x - gx0);
    let vidx = job.slot_idx * 1024u + (sub_y + ly) * 16u + ((sub_x + lx) >> 2u);
    var s = vec4<f32>(0.0);
    var hit = vec4<f32>(0.0);
    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = load_compact_dab(i);
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let le = unpack2x16float(cd.ay_packed.w);
        for (var p = 0u; p < valid_n; p += 1u) {
            let world = vec2<f32>(f32(gx0 + p) + 0.5, f32(gy) + 0.5);
            let t = signed_tone(tip_local(world, cd.c_ax.xy, cd.c_ax.zw, ay), le.x, le.y);
            if t.y > 0.0 {
                s[p] = stronger(s[p], t.x);
                hit[p] = 1.0;
            }
        }
    }
    if all(hit == vec4<f32>(0.0)) {
        return;
    }
    var old = vec4<f32>(0.0);
    if (job.flags & 1u) == 0u {
        let raw = stroke_buf[vidx];
        old = vec4<f32>(unpack2x16snorm(raw.x), unpack2x16snorm(raw.y));
    }
    let merged = select(old, vec4<f32>(stronger(old.x, s.x), stronger(old.y, s.y), stronger(old.z, s.z), stronger(old.w, s.w)), hit > vec4<f32>(0.0));
    stroke_buf[vidx] = vec2<u32>(pack2x16snorm(merged.xy), pack2x16snorm(merged.zw));
}
