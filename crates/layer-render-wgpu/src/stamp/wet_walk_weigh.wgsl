@group(0) @binding(0) var<uniform> walk: WetWalkUniform;
@group(0) @binding(1) var<storage, read_write> walk_weights: array<vec4<u32>>;
@group(0) @binding(2) var tip_tex: texture_2d_array<f32>;
@group(0) @binding(3) var tip_sampler: sampler;

fn excluded_levels(x: u32, y: u32) -> u32 {
    let a = x ^ (y >> 1u) ^ (x >> 2u) ^ (y >> 2u) ^ (y >> 4u) ^ (x >> 8u) ^ (y >> 8u) ^ (x >> 16u);
    let b = y ^ (x >> 1u) ^ (y >> 1u) ^ (x >> 2u) ^ (x >> 4u) ^ (y >> 4u) ^ (x >> 8u) ^ (y >> 16u);
    return a | b;
}

fn turned(t: vec2<f32>, v: vec2<f32>) -> vec2<f32> { return vec2<f32>(t.x * v.x - t.y * v.y, t.y * v.x + t.x * v.y); }

fn walk_tip_hit(local: vec2<f32>, df: vec2<f32>, dmax: vec2<i32>, layer: i32, disk_clip: bool, no_aa: bool) -> f32 {
    if abs(local.x) >= 1.0 || abs(local.y) >= 1.0 || (disk_clip && dot(local, local) >= 1.0) { return 0.0; }
    let v = textureLoad(tip_tex, clamp(vec2<i32>(floor((local * 0.5 + vec2<f32>(0.5)) * df)), vec2<i32>(0), dmax), layer, 0).r;
    return select(0.0, 1.0, select(v > 0.0, v >= 0.5, no_aa));
}

fn walk_pickup_weight(dab: WetWalkDab, world: vec2<f32>, c: vec2<f32>, inv_rot: vec2<f32>, inv_r: vec2<f32>, no_aa: bool) -> f32 {
    if dab.tip_fade.x < 0.0 { return select(0.0, 1.0, dot(c, c) < 1.0 && eval_tip(c, dab.tip_fade.x, dab.tip_fade.y, no_aa) > 0.0); }
    let sub_r = dab.sub_r;
    let spacing = f32(dab.step) / f32(sub_r);
    let ux = turned(inv_rot, vec2<f32>(spacing, 0.0)) * inv_r;
    let uy = turned(inv_rot, vec2<f32>(0.0, spacing)) * inv_r;
    let half = 0.5 * f32(sub_r);
    let reach = half * (abs(ux) + abs(uy));
    if abs(c.x) >= 1.0 + reach.x || abs(c.y) >= 1.0 + reach.y { return 0.0; }
    let dims = textureDimensions(tip_tex, 0);
    let df = vec2<f32>(dims);
    let dmax = vec2<i32>(dims) - vec2<i32>(1);
    let layer = i32(tip_layer(dab.tip_fade.y));
    let disk_clip = dab.tip_fade.y < 0.0;
    let base = c - half * (ux + uy);
    let px_u = u32(floor(world.x)) * sub_r;
    let py_u = u32(floor(world.y)) * sub_r;
    let shift = countTrailingZeros(sub_r);
    let mask = sub_r - 1u;
    let total = sub_r * sub_r;
    var hits = 0.0;
    for (var i = 0u; i < total; i += 1u) {
        let ox = i & mask;
        let oy = i >> shift;
        let ix = f32((px_u + ox) & 1023u);
        let iy = f32((py_u + oy) & 1023u);
        let jx = fract(ix * 0.75487766 + iy * 0.56984029);
        let jy = fract(ix * 0.56984029 + iy * 0.75487766);
        hits += walk_tip_hit(base + (f32(ox) + jx) * ux + (f32(oy) + jy) * uy, df, dmax, layer, disk_clip, no_aa);
    }
    return hits / f32(total);
}

fn walk_weigh_site(dab: WetWalkDab, idx: u32, sample_count: u32, gw: u32, need_dep: bool, no_aa: bool) -> u32 {
    if idx >= sample_count { return 0u; }
    let p = balanced_site(walk.site_box.x + (idx % gw), walk.site_box.y + (idx / gw), walk.extent_step_count.z);
    if p.x >= walk.extent_step_count.x || p.y >= walk.extent_step_count.y { return 0u; }
    let world = vec2<f32>(f32(p.x) + 0.5, f32(p.y) + 0.5);
    let sel = brush_selection_at(world);
    if sel <= 0.0 { return 0u; }
    let offset = world - dab.center_radii.xy;
    let fade = clamp(1.0 - dot(offset, dab.tip_fade.zw), 0.0, 1.0);
    if fade <= 0.0 { return 0u; }
    let inv_rot = vec2<f32>(1.0, -1.0) * dab.rot_fresh_kept.xy;
    let inv_r = vec2<f32>(1.0) / dab.center_radii.zw;
    let c = turned(inv_rot, offset) * inv_r;
    var pickup = 0.0;
    if (excluded_levels(p.x, p.y) & (dab.step - 1u)) == 0u {
        pickup = walk_pickup_weight(dab, world, c, inv_rot, inv_r, no_aa) * sel;
    }
    var dep = 0.0;
    if need_dep {
        dep = eval_tip(c, dab.tip_fade.x, dab.tip_fade.y, no_aa) * fade;
    }
    return pack2x16unorm(vec2<f32>(pickup, dep));
}

@compute @workgroup_size(64, 1, 1)
fn weigh_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let d = gid.y;
    let dab_count = walk.extent_step_count.w;
    if gid.x >= 512u || d >= dab_count { return; }
    let half = gid.x >> 8u;
    let lane = gid.x & 255u;
    let gw = walk.site_box.z;
    let sample_count = gw * walk.site_box.w;
    let no_aa = (walk.flags.x & 512u) != 0u;
    let dab = walk.dabs[d];
    let need_dep = d + 1u < dab_count;
    let base_idx = lane + half * 1024u;
    let p0 = walk_weigh_site(dab, base_idx, sample_count, gw, need_dep, no_aa);
    let p1 = walk_weigh_site(dab, base_idx + 256u, sample_count, gw, need_dep, no_aa);
    let p2 = walk_weigh_site(dab, base_idx + 512u, sample_count, gw, need_dep, no_aa);
    let p3 = walk_weigh_site(dab, base_idx + 768u, sample_count, gw, need_dep, no_aa);
    walk_weights[(d * 256u + lane) * 2u + half] = vec4<u32>(p0, p1, p2, p3);
}
