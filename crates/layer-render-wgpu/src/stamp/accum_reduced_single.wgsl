@group(0) @binding(0) var<storage, read_write> stroke_buf: array<vec2<u32>>;

@compute @workgroup_size(4, 16)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let pitch = frame.blend_params.z;
    let coarse_side = 64u / pitch;
    let side_blocks = coarse_side >> 4u;
    let bx = wg.y % side_blocks;
    let by = wg.y / side_blocks;
    let qx0 = bx * 16u + lid.x * 4u;
    let qy = by * 16u + lid.y;
    let vidx = job.slot_idx * 256u + qy * 8u + (qx0 >> 2u);
    let rule = frame.extent_rule_flags.z;
    let fresh = (job.flags & 1u) != 0u;
    let eager_load = !fresh && rule == 1u;

    var s0 = 0.0;
    var s1 = 0.0;
    var s2 = 0.0;
    var s3 = 0.0;
    if eager_load {
        let raw = stroke_buf[vidx];
        let p01 = unpack2x16unorm(raw.x);
        let p23 = unpack2x16unorm(raw.y);
        s0 = p01.x;
        s1 = p01.y;
        s2 = p23.x;
        s3 = p23.y;
    }

    let pf = f32(pitch);
    let half_p = pf * 0.5;
    let wx0 = f32(job.origin_x + qx0 * pitch) + half_p;
    let wy = f32(job.origin_y + qy * pitch) + half_p;

    var before = vec4<f32>(0.0);
    var dirty = false;
    let end = job.dab_start + job.dab_count;
    for (var i = job.dab_start; i < end; i += 1u) {
        let cd = load_compact_dab(i);
        let ax = cd.c_ax.zw;
        let ay = vec2<f32>(bitcast<f32>(cd.ay_packed.x), bitcast<f32>(cd.ay_packed.y));
        let fc = unpack2x16unorm(cd.ay_packed.z);
        let eff_flow = fc.x;
        let cap = fc.y;
        let center = cd.c_ax.xy;
        let joined = joins_contact(cd);
        if !joined { before = vec4<f32>(s0, s1, s2, s3); }

        let t0 = eval_tip(tip_local(vec2<f32>(wx0, wy), center, ax, ay), 0.0, 0.0, false);
        if t0 > 0.0 {
            s0 = lay_contact(rule, before.x, s0, eff_flow * t0, cap, joined);
            dirty = true;
        }
        let t1 = eval_tip(tip_local(vec2<f32>(wx0 + pf, wy), center, ax, ay), 0.0, 0.0, false);
        if t1 > 0.0 {
            s1 = lay_contact(rule, before.y, s1, eff_flow * t1, cap, joined);
            dirty = true;
        }
        let t2 = eval_tip(tip_local(vec2<f32>(wx0 + pf * 2.0, wy), center, ax, ay), 0.0, 0.0, false);
        if t2 > 0.0 {
            s2 = lay_contact(rule, before.z, s2, eff_flow * t2, cap, joined);
            dirty = true;
        }
        let t3 = eval_tip(tip_local(vec2<f32>(wx0 + pf * 3.0, wy), center, ax, ay), 0.0, 0.0, false);
        if t3 > 0.0 {
            s3 = lay_contact(rule, before.w, s3, eff_flow * t3, cap, joined);
            dirty = true;
        }
    }

    if dirty {
        if !fresh && !eager_load {
            let raw = stroke_buf[vidx];
            let p01 = unpack2x16unorm(raw.x);
            let p23 = unpack2x16unorm(raw.y);
            if rule == 2u {
                s0 = max(p01.x, s0);
                s1 = max(p01.y, s1);
                s2 = max(p23.x, s2);
                s3 = max(p23.y, s3);
            } else {
                s0 = p01.x + (1.0 - p01.x) * s0;
                s1 = p01.y + (1.0 - p01.y) * s1;
                s2 = p23.x + (1.0 - p23.x) * s2;
                s3 = p23.y + (1.0 - p23.y) * s3;
            }
        }
        stroke_buf[vidx] = vec2<u32>(
            pack2x16unorm(vec2<f32>(clamp(s0, 0.0, 1.0), clamp(s1, 0.0, 1.0))),
            pack2x16unorm(vec2<f32>(clamp(s2, 0.0, 1.0), clamp(s3, 0.0, 1.0))),
        );
    }
}
