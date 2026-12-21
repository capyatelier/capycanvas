fn ink_breakup_factor(
    strand_field: vec2<f32>, size: f32, reach: f32, pressure: f32, load: f32, seed: f32, breakup: f32,
) -> f32 {
    let variation = strand_noise(vec2<f32>(strand_field.y * style.contact_b.y, strand_field.x * 0.4 + seed));
    let separation = smoothstep(0.12, 0.78, abs(strand_field.y) * size / max(reach, 0.000001));
    if breakup <= 0.0 { return ink_strands(variation, pressure, load, separation); }
    let b = clamp(breakup, 0.0, 1.0);
    let blur = clamp(0.5 * style.contact_b.y / max(style.contact_c.z, 0.01), 0.02, 0.31);
    let middle = 0.41 - pressure * 0.06;
    let fibers = smoothstep(middle - blur, middle + blur, variation);
    let edge_strands = mix(1.0, fibers, style.contact_b.z * (1.0 - pressure * 0.45) * separation);
    let base_supply = mix(1.0, smoothstep(0.08, 0.3, load - variation * 0.65), style.contact_b.z);
    let bundle_freq = clamp(style.contact_b.y * 0.35, 5.0, 12.0);
    let streak_col = strand_field.y * bundle_freq + 23.1;
    let streak_cell = floor(streak_col);
    let streak_f = streak_col - streak_cell;
    let streak_u = streak_f * streak_f * (3.0 - 2.0 * streak_f);
    let streak_reserve = mix(
        contact_hash(vec2<f32>(streak_cell, seed + 71.0)),
        contact_hash(vec2<f32>(streak_cell + 1.0, seed + 71.0)),
        streak_u,
    );
    let onset = clamp(0.02 + 0.40 * streak_reserve - 0.06 * separation, 0.01, 0.42);
    let local_b = clamp((b - onset) / max(1.0 - onset, 0.25), 0.0, 1.0);
    if local_b <= 0.0 { return edge_strands * base_supply; }
    let bundle = strand_noise(vec2<f32>(strand_field.y * bundle_freq + 11.7, strand_field.x * 0.85 + seed + 37.0));
    let catch_wave = contact_noise(vec2<f32>(strand_field.x * 1.45 + seed * 0.37, strand_field.y * 4.2 + 5.3));
    let dry_noise = clamp((variation * 0.50 + bundle * 0.30 + catch_wave * 0.20 - 0.5) * 1.7 + 0.5, 0.0, 1.0);
    let loss = 0.22 * smoothstep(0.0, 0.08, local_b) + 0.50 * local_b + 0.10 * local_b * separation;
    let skip_load = mix(1.0, load, (1.0 - style.contact_b.z) * smoothstep(0.0, 0.2, local_b));
    let skip_base = max(skip_load - loss, skip_load * 0.40) + (pressure - 0.5) * 0.06;
    let skip_edge = clamp(0.02 + 0.07 * blur, 0.02, 0.05);
    let skip = smoothstep(0.14 - skip_edge, 0.14 + skip_edge, skip_base - dry_noise * 0.65);
    return edge_strands * base_supply * skip;
}

fn unpack_breakup_pair(packed: f32) -> vec2<f32> {
    let hi = floor(packed * (1.0 / 2048.0));
    return vec2<f32>(hi, packed - hi * 2048.0) * (1.0 / 2047.0);
}

fn decode_rear_reach(code_f: f32) -> f32 {
    if code_f <= 0.0 { return 0.0; }
    let exp_i = floor(code_f * (1.0 / 128.0));
    let mant = code_f - exp_i * 128.0;
    if exp_i < 1.0 { return mant * (1.0 / 4096.0); }
    return (1.0 + mant * (1.0 / 128.0)) * exp2(exp_i - 6.0);
}

fn eval_rear_breakup(b0: f32, t1: f32, b1: f32, t2: f32, b2: f32, bf: f32, t_in: f32) -> f32 {
    let t = clamp(t_in, 0.0, 1.0);
    if t <= 0.0 { return b0; }
    if t <= t1 { return select(b1, mix(b0, b1, t / max(t1, 1e-6)), t1 > 0.0); }
    if t <= t2 { let dt = t2 - t1; return select(b2, mix(b1, b2, (t - t1) / max(dt, 1e-6)), dt > 0.0); }
    let dt = 1.0 - t2;
    return select(bf, mix(b2, bf, (t - t2) / max(dt, 1e-6)), dt > 0.0);
}

fn sample_rear_breakup(
    start_breakup: f32, rear_r_code: f32, sensors_y: f32, breakup_material: vec4<f32>, back: f32,
) -> f32 {
    if rear_r_code <= 0.0 { return start_breakup; }
    let rear_r = decode_rear_reach(rear_r_code);
    let p1 = unpack_breakup_pair(breakup_material.x);
    let p2 = unpack_breakup_pair(breakup_material.w);
    let bf = (sensors_y - rear_r_code * 2048.0) * (1.0 / 2047.0);
    return eval_rear_breakup(start_breakup, p1.x, p1.y, p2.x, p2.y, bf, back / rear_r);
}

fn apply_rear_strand(
    coverage: vec2<f32>, strand: vec2<f32>, size: f32, reach: f32, pressure: f32, start_pressure: f32,
    load: f32, start_load: f32, seed: f32, b_rear: f32, need_curr: bool, need_start: bool,
) -> vec2<f32> {
    var out = coverage;
    if need_curr && need_start && pressure == start_pressure && load == start_load {
        out *= ink_breakup_factor(strand, size, reach, start_pressure, start_load, seed, b_rear);
    } else {
        if need_curr { out.x *= ink_breakup_factor(strand, size, reach, pressure, load, seed, b_rear); }
        if need_start { out.y *= ink_breakup_factor(strand, size, reach, start_pressure, start_load, seed, b_rear); }
    }
    return out;
}

fn apply_ink_breakup(
    coverage: vec2<f32>, world: vec2<f32>, start: vec2<f32>, center: vec2<f32>, motion: vec2<f32>,
    distance2: f32, travel: f32, progress: f32, axes: vec2<f32>, orientation: vec2<f32>,
    start_axes: vec2<f32>, start_orientation: vec2<f32>, rotation: vec2<f32>,
    sensors: vec4<f32>, previous_sensors: vec4<f32>, pressure: f32, start_pressure: f32,
    load: f32, start_load: f32, breakup_material: vec4<f32>, texture_sign: vec2<f32>,
    start_edge: f32, rough_boundary: f32,
) -> vec2<f32> {
    let start_breakup = breakup_material.z;
    let curr_breakup = mix(breakup_material.z, breakup_material.y, progress);
    let rear_r_code = floor(sensors.y * (1.0 / 2048.0));
    let has_rear = rear_r_code > 0.0;
    let need_curr = (style.contact_b.z > 0.0 || curr_breakup > 0.0 || start_breakup > 0.0 || has_rear) && sensors.z > 0.0;
    let need_start = contact_uniform() && distance2 > 0.000001 && previous_sensors.z > 0.0
        && (style.contact_b.z > 0.0 || start_breakup > 0.0 || has_rear);
    if !need_curr && !need_start { return coverage; }
    let size = max(style.contact_c.z, 0.01);
    let incoming = dot(previous_sensors.yw, previous_sensors.yw) > 0.5;
    let end_heading = select(select(rotation, previous_sensors.yw, incoming), motion / travel, travel > 0.000001);
    let start_heading = select(end_heading, previous_sensors.yw, incoming);
    let start_normal = vec2<f32>(-start_heading.y, start_heading.x);
    let delta_start = world - start;
    if texture_sign.x >= 8388608.0 {
        let raw_x = u32(round(texture_sign.x));
        let raw_y = u32(round(texture_sign.y));
        let theta = f32((raw_x >> 11u) & 4095u) * (6.28318530718 / 4096.0);
        let u_perp = (f32(raw_x & 2047u) * (1.0 / 2046.0)) * 2.0 - 1.0;
        let scale = size * exp2(f32((raw_y >> 20u) & 15u) - 4.0);
        let u_along = f32((raw_y >> 10u) & 1023u) * (1.0 / 1023.0);
        let u_reach = f32(raw_y & 1023u) * (1.0 / 1023.0);
        let leg_vec = start_heading * (u_along * scale) + start_normal * (u_perp * scale);
        let delta_c = world - (start - leg_vec);
        if dot(delta_c, start_heading) < 0.0 && dot(delta_c, end_heading) <= 0.0 {
            let old_heading = vec2<f32>(cos(theta), sin(theta));
            let old_local = rotate(delta_c, old_heading.x, -old_heading.y);
            let leg_ds = length(leg_vec) / size;
            let s_c = max(previous_sensors.z - leg_ds, 0.0);
            let clamped_x = clamp(old_local.x, -s_c * size, 0.0);
            let corner_reach = u_reach * scale * 2.0;
            if length(old_local - vec2<f32>(clamped_x, 0.0)) <= corner_reach * rough_boundary {
                let back_old = max(-old_local.x / size, 0.0);
                let b_rear = sample_rear_breakup(start_breakup, rear_r_code, sensors.y, breakup_material, leg_ds + back_old);
                let old_strand = vec2<f32>(s_c, 0.0) + old_local / size;
                let old_load = ink_load(max(s_c - back_old, 0.0));
                return apply_rear_strand(
                    coverage, old_strand, size, corner_reach,
                    pressure, start_pressure, old_load, old_load, sensors.w, b_rear, need_curr, need_start,
                );
            }
        }
    }
    let start_local = rotate(delta_start, start_heading.x, -start_heading.y);
    let start_field = vec2<f32>(previous_sensors.z * size, 0.0) + start_local;
    let start_reach = length(vec2<f32>(
        dot(start_normal, start_orientation) * start_axes.x,
        (start_normal.y * start_orientation.x - start_normal.x * start_orientation.y) * start_axes.y,
    ));
    if start_edge > 0.0 && start_local.x < 0.0 && dot(delta_start, end_heading) <= 0.0 {
        let back = max(-start_local.x / size, 0.0);
        let b_rear = sample_rear_breakup(start_breakup, rear_r_code, sensors.y, breakup_material, back);
        return apply_rear_strand(
            coverage, start_field / size, size, start_reach,
            pressure, start_pressure, load, start_load, sensors.w, b_rear, need_curr, need_start,
        );
    }
    var out = coverage;
    let end_field = vec2<f32>(sensors.z * size, 0.0) + rotate(world - center, end_heading.x, -end_heading.y);
    let reversed = dot(start_heading, end_heading) <= -0.5;
    if need_curr {
        let strand_field = select(mix(start_field, end_field, progress), end_field, reversed) / size;
        let blend = mix(start_heading, end_heading, progress);
        let heading = select(select(end_heading, normalize(blend), dot(blend, blend) > 0.000001), end_heading, reversed);
        let normal = vec2<f32>(-heading.y, heading.x);
        let reach = length(vec2<f32>(
            dot(normal, orientation) * axes.x,
            (normal.y * orientation.x - normal.x * orientation.y) * axes.y,
        ));
        out.x *= ink_breakup_factor(strand_field, size, reach, pressure, load, sensors.w, curr_breakup);
    }
    if need_start {
        out.y *= ink_breakup_factor(start_field / size, size, start_reach, start_pressure, start_load, sensors.w, start_breakup);
    }
    return out;
}
