struct WetPickupDab {
    center_radii: vec4<f32>,
    rot_fresh_kept: vec4<f32>,
    fg_hold: vec4<f32>,
    tip_fade: vec4<f32>,
    evened: vec4<f32>,
    load_pose: vec4<f32>,
}

struct WetPickupUniform {
    grid_origin_dims: vec4<i32>,
    extent_count_flags: vec4<u32>,
    wet_params: vec4<f32>,
    dabs: array<WetPickupDab, 4>,
    second: vec4<f32>,
}

@group(0) @binding(1) var<uniform> pickup: WetPickupUniform;
@group(0) @binding(2) var<storage, read> slot_grid: array<i32>;
@group(0) @binding(3) var<storage, read_write> tap_buf: array<vec4<f32>>;

fn turned(turn: vec2<f32>, v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(turn.x * v.x - turn.y * v.y, turn.y * v.x + turn.x * v.y);
}

@compute @workgroup_size(8, 8)
fn gather_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 64u { return; }
    let count = pickup.extent_count_flags.z;
    let ex = i32(pickup.extent_count_flags.x);
    let ey = i32(pickup.extent_count_flags.y);
    let gw = pickup.grid_origin_dims.z;
    let gh = pickup.grid_origin_dims.w;
    let u = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / 64.0 * 2.0 - vec2<f32>(1.0);
    for (var d = 0u; d < count; d += 1u) {
        let dab = pickup.dabs[d];
        let offset = turned(dab.load_pose.xy, u * dab.load_pose.zw);
        let world = dab.center_radii.xy + offset;
        let p0 = vec2<i32>(floor(world - vec2<f32>(0.5)));
        let base = (d * 4096u + id.y * 64u + id.x) * 4u;
        for (var i = 0; i < 4; i += 1) {
            let p = p0 + vec2<i32>(i & 1, i >> 1);
            if p.x < 0 || p.y < 0 || p.x >= ex || p.y >= ey { continue; }
            let sx = (p.x >> 6) - pickup.grid_origin_dims.x;
            let sy = (p.y >> 6) - pickup.grid_origin_dims.y;
            if sx < 0 || sy < 0 || sx >= gw || sy >= gh { continue; }
            let slot = slot_grid[sy * gw + sx];
            if slot < 0 { continue; }
            tap_buf[base + u32(i)] = load_work_state(u32(slot) * 4096u + u32(p.y & 63) * 64u + u32(p.x & 63));
        }
    }
}
