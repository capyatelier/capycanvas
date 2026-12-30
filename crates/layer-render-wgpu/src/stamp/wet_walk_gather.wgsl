@group(0) @binding(1) var<uniform> walk: WetWalkUniform;
@group(0) @binding(2) var<storage, read> slot_grid: array<i32>;
@group(0) @binding(3) var<storage, read_write> tap_buf: array<vec4<f32>>;

@compute @workgroup_size(256)
fn walk_gather_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let gw = walk.site_box.z;
    if id.x >= gw * walk.site_box.w { return; }
    let p = balanced_site(walk.site_box.x + (id.x % gw), walk.site_box.y + (id.x / gw), walk.extent_step_count.z);
    if p.x >= walk.extent_step_count.x || p.y >= walk.extent_step_count.y { return; }
    let sx = i32(p.x >> 6u) - walk.grid_origin_dims.x;
    let sy = i32(p.y >> 6u) - walk.grid_origin_dims.y;
    let sgw = walk.grid_origin_dims.z;
    if sx < 0 || sy < 0 || sx >= sgw || sy >= walk.grid_origin_dims.w { return; }
    let slot = slot_grid[sy * sgw + sx];
    if slot >= 0 { tap_buf[id.x] = load_work_state(u32(slot) * 4096u + (p.y & 63u) * 64u + (p.x & 63u)); }
}
