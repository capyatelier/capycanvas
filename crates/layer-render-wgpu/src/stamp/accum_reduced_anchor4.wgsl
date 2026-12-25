@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let pitch = frame.blend_params.z;
    let coarse_side = 64u / pitch;
    let side_blocks = coarse_side >> 3u;
    let bx = wg.y % side_blocks;
    let by = wg.y / side_blocks;
    let qx = bx * 8u + lid.x;
    let qy = by * 8u + lid.y;
    let idx = job.slot_idx * 1024u + qy * 32u + qx;
    let rule = frame.extent_rule_flags.z;
    let fresh = (job.flags & 1u) != 0u;
    let eager_load = !fresh && rule == 1u;

    var s0 = 0.0;
    var s1 = 0.0;
    var s2 = 0.0;
    var s3 = 0.0;
    if eager_load {
        let raw = stroke_buf[idx];
        let p01 = unpack2x16unorm(raw.x);
        let p23 = unpack2x16unorm(raw.y);
        s0 = p01.x;
        s1 = p01.y;
        s2 = p23.x;
        s3 = p23.y;
    }

    let pf = f32(pitch);
    let half_p = pf * 0.5;
    let world = vec2<f32>(
        f32(job.origin_x + qx * pitch) + half_p,
        f32(job.origin_y + qy * pitch) + half_p,
    );
    let d = clamp(frame.grain_params.x, 0.0, 1.0);
    let g0 = 1.0 - d;
    let g1 = 1.0 - d * (2.0 / 3.0);
    let g2 = 1.0 - d * (1.0 / 3.0);
    let g3 = 1.0;

    var before = vec4<f32>(0.0);
    var dirty = false;
    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = load_compact_dab(i);
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let fc = unpack2x16unorm(cd.ay_packed.z);
        let loc = tip_local(world, cd.c_ax.xy, ax, ay);
        let tip = eval_tip(loc, 0.0, 0.0, false);
        let joined = joins_contact(cd);
        if !joined { before = vec4<f32>(s0, s1, s2, s3); }
        if tip > 0.0 {
            let b = fc.x * tip;
            let cap = fc.y;
            s0 = lay_contact(rule, before.x, s0, b * g0, cap, joined);
            s1 = lay_contact(rule, before.y, s1, b * g1, cap, joined);
            s2 = lay_contact(rule, before.z, s2, b * g2, cap, joined);
            s3 = lay_contact(rule, before.w, s3, b * g3, cap, joined);
            dirty = true;
        }
    }

    if dirty {
        if !fresh && !eager_load {
            let raw = stroke_buf[idx];
            let p01 = unpack2x16unorm(raw.x);
            let p23 = unpack2x16unorm(raw.y);
            s0 = p01.x + (1.0 - p01.x) * s0;
            s1 = p01.y + (1.0 - p01.y) * s1;
            s2 = p23.x + (1.0 - p23.x) * s2;
            s3 = p23.y + (1.0 - p23.y) * s3;
        }
        stroke_buf[idx] = vec2<u32>(
            pack2x16unorm(vec2<f32>(clamp(s0, 0.0, 1.0), clamp(s1, 0.0, 1.0))),
            pack2x16unorm(vec2<f32>(clamp(s2, 0.0, 1.0), clamp(s3, 0.0, 1.0))),
        );
    }
}
