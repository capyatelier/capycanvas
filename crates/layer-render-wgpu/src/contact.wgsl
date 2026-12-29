fn contact_edge_aa(local: vec2<f32>, axes: vec2<f32>, radius: f32) -> f32 {
    return min(max(length(local / axes) / max(radius, 0.0001), 1.0 / max(axes.x, axes.y)), 1.0);
}

fn contact_box_limit(local: vec2<f32>, axes: vec2<f32>, boundary: f32) -> f32 {
    let outside = (abs(local) - vec2<f32>(boundary)) * axes;
    return clamp(0.5 - max(outside.x, outside.y), 0.0, 1.0);
}

fn rectangular_contact() -> bool {
    return contact_feature(262144u, style.contact_d.z > 0.5);
}

fn across(direction: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(-direction.y, direction.x);
}

struct SoftRectangle { half: vec2<f32>, ramp: f32 }

fn soft_rectangle(axes: vec2<f32>, softness: f32, boundary: f32) -> SoftRectangle {
    let short_side = min(axes.x, axes.y);
    return SoftRectangle(axes + 0.5 + (boundary - 1.0) * short_side, 0.5 + max(softness * short_side, 1.0));
}

fn rectangle_depth(rectangle: SoftRectangle, normal: vec2<f32>, point: vec2<f32>) -> f32 {
    return (dot(abs(normal), rectangle.half) - dot(normal, point)) / ((abs(normal.x) + abs(normal.y)) * rectangle.ramp);
}

struct RectangleHull { end: SoftRectangle, start: SoftRectangle, point: vec2<f32>, travel: vec2<f32>, turn: vec2<f32> }

fn hull_depth(hull: RectangleHull, normal: vec2<f32>) -> f32 {
    return max(rectangle_depth(hull.end, normal, hull.point),
        rectangle_depth(hull.start, rotate(normal, hull.turn.x, -hull.turn.y), rotate(hull.point + hull.travel, hull.turn.x, -hull.turn.y)));
}

fn middle_corner(rectangle: SoftRectangle, normal: vec2<f32>) -> vec2<f32> {
    let middle = max(rectangle.half - 0.5 * rectangle.ramp, vec2<f32>(0.0));
    return select(-middle, middle, normal >= vec2<f32>(0.0));
}

fn hull_side(hull: RectangleHull, side: vec2<f32>) -> vec2<f32> {
    var normal = side;
    for (var i = 0; i < 2; i += 1) {
        let start_corner = middle_corner(hull.start, rotate(normal, hull.turn.x, -hull.turn.y));
        let edge = across(hull.travel + middle_corner(hull.end, normal) - rotate(start_corner, hull.turn.x, hull.turn.y));
        if dot(edge, edge) <= 0.000001 { return normal; }
        normal = edge * select(-1.0, 1.0, dot(edge, side) >= 0.0);
    }
    return normal;
}

fn swept_rectangle_depth(end: SoftRectangle, start: SoftRectangle, offset: vec2<f32>, motion: vec2<f32>, orientation: vec2<f32>, start_orientation: vec2<f32>) -> f32 {
    let point = rotate(offset, orientation.x, -orientation.y);
    let travel = rotate(motion, orientation.x, -orientation.y);
    let moving = abs(travel.x) + abs(travel.y) > 0.001;
    let turned = any(start_orientation != orientation);
    if !turned && all(start.half == end.half) {
        let faces = (end.half + abs(travel) * 0.5 - abs(point + travel * 0.5)) / end.ramp;
        let depth = min(faces.x, faces.y);
        if !moving { return depth; }
        return min(depth, min(rectangle_depth(end, across(travel), point), rectangle_depth(end, -across(travel), point)));
    }
    let hull = RectangleHull(end, start, point, travel, rotate(start_orientation, orientation.x, -orientation.y));
    var depth = 1.0;
    for (var way = -1.0; way < 2.0; way += 2.0) {
        depth = min(depth, min(hull_depth(hull, vec2<f32>(way, 0.0)), hull_depth(hull, vec2<f32>(0.0, way))));
        if turned { depth = min(depth, min(hull_depth(hull, hull.turn * way), hull_depth(hull, across(hull.turn) * way))); }
        if moving { depth = min(depth, hull_depth(hull, hull_side(hull, across(travel) * way))); }
    }
    return depth;
}

fn strand_line(column: f32, along: f32) -> f32 {
    let shifted = along + contact_hash(vec2<f32>(column, -1.0));
    let cell = floor(shifted);
    let f = shifted - cell;
    return mix(contact_hash(vec2<f32>(column, cell)), contact_hash(vec2<f32>(column, cell + 1.0)), f * f * (3.0 - 2.0 * f));
}

fn strand_noise(p: vec2<f32>) -> f32 {
    let column = floor(p.x);
    let f = p.x - column;
    return mix(strand_line(column, p.y), strand_line(column + 1.0, p.y), f * f * (3.0 - 2.0 * f));
}

fn ink_strands(variation: f32, pressure: f32, load: f32, separation: f32) -> f32 {
    let blur = clamp(0.5 * style.contact_b.y / max(style.contact_c.z, 0.01), 0.02, 0.31);
    let middle = 0.41 - pressure * 0.06;
    let fibers = smoothstep(middle - blur, middle + blur, variation);
    let supply = smoothstep(0.08, 0.3, load - variation * 0.65);
    return mix(1.0, fibers, style.contact_b.z * (1.0 - pressure * 0.45) * separation) * mix(1.0, supply, style.contact_b.z);
}

const CRISP_INK_RADIUS: f32 = 11.0;
const CONTACT_REACH: f32 = 1.45;
const BLOT_EASING: f32 = 0.15;

fn blots_within_reach(boundaries: vec2<f32>, aa: vec2<f32>) -> vec2<f32> {
    let knee = CONTACT_REACH - aa - BLOT_EASING;
    let eased = knee + BLOT_EASING * tanh((boundaries - knee) / BLOT_EASING);
    return select(boundaries, eased, boundaries > knee);
}

fn edge_softness(hardness: f32, axes: vec2<f32>) -> f32 {
    let softness = 1.0 - hardness;
    if relative_blots() { return softness * min(1.0, CRISP_INK_RADIUS / max(axes.x, axes.y)); }
    return softness;
}

fn contact_boundary(roughness: f32, pressure: f32) -> f32 {
    if contact_feature(4u, style.contact_a.w > 0.0) {
        return 1.0 + (roughness - 0.5) * style.contact_a.w * (1.5 - pressure * 0.5);
    }
    return 1.0;
}

fn contact_boundaries(roughness: f32, pressures: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(contact_boundary(roughness, pressures.x), contact_boundary(roughness, pressures.y));
}

var<private> placed_blots: vec3<f32> = vec3<f32>(0.0, 0.0, -1.0);

fn blots_at(world: vec2<f32>) -> f32 {
    if placed_blots.z < 0.0 || any(placed_blots.xy != world) {
        placed_blots = vec3<f32>(world, ink_blots(world, -style.contact_b.x));
    }
    return placed_blots.z;
}

fn blots_shape_edge(radii: vec2<f32>, pressures: vec2<f32>, feather: vec2<f32>, aa: vec2<f32>, half_pixel: vec2<f32>) -> bool {
    if !contact_uniform() || rectangular_contact() || contact_feature(131072u, style.contact_d.w > 0.0) { return true; }
    let solid = blots_within_reach(contact_boundaries(0.0, pressures), aa) - feather - half_pixel;
    let bare = contact_boundaries(1.0, pressures) + aa * 0.5;
    return any((radii > solid) & (radii < bare));
}

fn tooth_contact(tooth: f32, pressure: f32) -> f32 {
    let penetration = clamp(pressure * style.contact_c.x, 0.0, 1.0);
    var contact = smoothstep(0.5 - penetration * 0.5, 0.85 - penetration * 0.35, tooth)
        * (0.3 + penetration * 0.7);
    if contact_uniform() {
        let threshold = 0.62 - penetration * 0.3;
        contact = smoothstep(threshold - 0.08, threshold + 0.08, tooth);
    }
    return mix(1.0, contact, style.contact_a.y);
}

fn ink_load(distance: f32) -> f32 {
    if contact_feature(32u, style.contact_c.y > 0.0) { return exp(-style.contact_c.y * distance); }
    return 1.0;
}

fn within_pixel(offset: vec2<f32>) -> f32 {
    return select(0.0, 1.0, all(offset > vec2<f32>(-0.5)) && all(offset <= vec2<f32>(0.5)));
}

fn hairline(from_start: vec2<f32>, motion: vec2<f32>) -> f32 {
    let steep = abs(motion.y) > abs(motion.x);
    let length = select(motion.x, motion.y, steep);
    let along = select(from_start.x, from_start.y, steep) / select(length, 1.0, length == 0.0);
    return max(within_pixel(from_start - motion * clamp(along, 0.0, 1.0)), within_pixel(from_start - motion));
}

fn carries_incoming_motion() -> bool {
    return CONTACT_HARD && !contact_feature(8u, style.contact_b.z > 0.0);
}

fn evolving_contact_prepared(
    world: vec2<f32>, center: vec2<f32>, radii: vec2<f32>, rotation: vec2<f32>,
    motion: vec2<f32>, previous: vec4<f32>, sensors: vec4<f32>,
    previous_sensors: vec4<f32>, hardness: f32, field: vec2<f32>,
    metric: vec4<f32>, invariants: vec2<f32>,
) -> vec2<f32> {
    let distance2 = dot(motion, motion);
    let start = center - motion;
    let nib_motion = vec2<f32>(dot(motion, metric.xy), dot(motion, metric.zw));
    let nib_offset = vec2<f32>(dot(world - start, metric.xy), dot(world - start, metric.zw));
    let projected = dot(nib_offset, nib_motion) / max(dot(nib_motion, nib_motion), 0.000001);
    var progress = select(1.0, clamp(projected, 0.0, 1.0), distance2 > 0.000001);
    if distance2 > 0.000001 && any(abs(previous.xy - radii) > vec2<f32>(0.000001)) {
        let middle_axes = max((previous.xy + radii) * 0.5, vec2<f32>(0.005));
        let relative_start = previous.xy / middle_axes;
        let relative_end = radii / middle_axes;
        let r0 = max((relative_start.x + relative_start.y) * 0.5, 0.000001);
        let r1 = max((relative_end.x + relative_end.y) * 0.5, 0.000001);
        let slope = r1 - r0;
        let a = dot(nib_offset, nib_motion);
        let b = dot(nib_motion, nib_motion);
        let c = dot(nib_offset, nib_offset);
        let denominator = b * r0 + slope * a;
        if denominator > 0.000001 {
            progress = clamp((a * r0 + slope * c) / denominator, 0.0, 1.0);
        } else {
            progress = select(0.0, 1.0, (c - 2.0 * a + b) / (r1 * r1) < c / (r0 * r0));
        }
    }
    var axes = max(radii, vec2<f32>(0.005));
    var orientation = rotation;
    if any(previous != vec4<f32>(radii, rotation)) {
        axes = max(mix(previous.xy, radii, progress), vec2<f32>(0.005));
        let angle = mix(previous.zw, rotation, progress);
        orientation = select(rotation, angle / max(length(angle), 0.00001), dot(angle, angle) > 0.00001);
    }
    let local = rotate(world - mix(start, center, progress), orientation.x, -orientation.y) / axes;
    let radius = length(local);
    var line = vec2<f32>(0.0);
    var incoming = vec2<f32>(0.0);
    if carries_incoming_motion() { incoming = previous_sensors.yw; }
    if CONTACT_HARD { line = vec2<f32>(hairline(world - start, motion), hairline(world - start + incoming, incoming)); }
    if !rectangular_contact() && radius > CONTACT_REACH && line.x == 0.0 { return vec2<f32>(0.0); }
    let input = mix(previous_sensors, sensors, progress);
    let pressure = clamp(input.x, 0.0, 1.0);
    let start_pressure = clamp(previous_sensors.x, 0.0, 1.0);
    let aa = contact_edge_aa(local, axes, radius);

    let start_orientation = select(rotation, previous.zw / max(length(previous.zw), 0.00001),
        dot(previous.zw, previous.zw) > 0.00001);
    let start_axes = max(previous.xy, vec2<f32>(0.005));
    var start_local = rotate(world - start, start_orientation.x, -start_orientation.y) / start_axes;
    if carries_incoming_motion() {
        let nib_incoming = rotate(incoming, start_orientation.x, -start_orientation.y) / start_axes;
        start_local += nib_incoming * clamp(-dot(start_local, nib_incoming) / max(dot(nib_incoming, nib_incoming), 0.000001), 0.0, 1.0);
    }
    let start_radius = length(start_local);
    let radii_from = vec2<f32>(radius, start_radius);
    let edge_aa = vec2<f32>(aa, contact_edge_aa(start_local, start_axes, start_radius));
    let softness = vec2<f32>(edge_softness(hardness, axes), edge_softness(hardness, start_axes));
    let feather = max(softness, edge_aa);
    let pressures = vec2<f32>(pressure, select(pressure, start_pressure, contact_uniform()));
    var boundaries = contact_boundaries(field.x, pressures);
    if relative_blots() {
        let half_pixel = 0.5 / vec2<f32>(min(axes.x, axes.y), min(start_axes.x, start_axes.y));
        if blots_shape_edge(radii_from, pressures, feather, edge_aa, half_pixel) {
            boundaries = contact_boundaries(blots_at(world), pressures);
        }
        boundaries = blots_within_reach(boundaries, edge_aa);
    }
    let boundary = boundaries.x;
    var edge = 1.0 - smoothstep(boundaries - feather, boundaries + edge_aa * 0.5, radii_from);
    if contact_feature(256u, style.contact_c.w > 0.5) {
        edge = clamp((boundaries - radii_from) / feather, vec2<f32>(0.0), vec2<f32>(1.0));
    }
    if rectangular_contact() {
        let end_rectangle = soft_rectangle(max(radii, vec2<f32>(0.005)), edge_softness(hardness, radii), boundary);
        let start_rectangle = soft_rectangle(start_axes, softness.y, boundaries.y);
        let start_faces = (start_rectangle.half - abs(start_local) * start_axes) / start_rectangle.ramp;
        var start_depth = min(start_faces.x, start_faces.y);
        if carries_incoming_motion() {
            start_depth = swept_rectangle_depth(start_rectangle, start_rectangle, world - start, incoming, start_orientation, start_orientation);
        }
        edge = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), vec2<f32>(
            swept_rectangle_depth(end_rectangle, start_rectangle, world - center, motion, rotation, start_orientation),
            start_depth));
    } else {
        edge = min(edge, vec2<f32>(contact_box_limit(local, axes, boundary), contact_box_limit(start_local, start_axes, boundaries.y)));
    }
    if CONTACT_HARD {
        edge = step(vec2<f32>(0.5), edge);
        line = max(line - edge, vec2<f32>(0.0));
        edge += line;
    }
    var coverage = vec2<f32>(edge.x, select(0.0, edge.y, contact_uniform() && distance2 > 0.000001));
    if !contact_uniform() {
        var integral_motion = nib_motion;
        var integral_offset = nib_offset;
        if any(previous != vec4<f32>(radii, rotation)) {
            integral_motion = rotate(motion, orientation.x, -orientation.y) / axes;
            integral_offset = rotate(world - start, orientation.x, -orientation.y) / axes;
        }
        let integral_projected = dot(integral_offset, integral_motion)
            / max(dot(integral_motion, integral_motion), 0.000001);
        let travel = length(integral_motion);
        let sweep_aa = min(sqrt(distance2) / max(axes.x * axes.y * travel, 0.000001), 1.0);
        let across_travel = integral_offset - integral_motion * integral_projected;
        var q = max(boundary * boundary - dot(across_travel, across_travel), 0.0);
        if CONTACT_HARD {
            let rim = boundary - 0.5 * feather.x + 0.25 * aa;
            q = max(rim * rim - dot(across_travel, across_travel) * (1.0 - line.x), 0.0);
        }
        let reach = sqrt(q);
        let a = clamp(-integral_projected * travel, -reach, reach);
        let b = clamp((1.0 - integral_projected) * travel, -reach, reach);
        let parabolic = max(q * (b - a) - (b*b*b - a*a*a) / 3.0, 0.0);
        let firmness = invariants.y;
        let hard_weight = firmness * 0.7;
        var integral = mix(parabolic, b - a, hard_weight);
        let normalization = invariants.x / max(travel * 2.0 * sqrt(axes.x * axes.y), 0.000001);
        let section = 2.0 * reach * mix(q * (2.0 / 3.0), 1.0, hard_weight);
        let feed = mix(1.0, 1.0 / max(section, 0.001), firmness);
        let directional_feed = mix(normalization, 1.0, firmness);
        coverage.x = integral * directional_feed * feed * smoothstep(0.0, sweep_aa * 2.0, q);
        if distance2 <= 0.000001 {
            coverage.x = 0.08 * max(1.0 - radius * radius, 0.0);
        }
        if CONTACT_HARD {
            coverage.x = edge.x * select(integral * directional_feed * feed, 0.08, distance2 <= 0.000001);
        }
    }
    if coverage.x <= 0.0 { return vec2<f32>(0.0); }

    if contact_feature(2u, style.contact_a.y > 0.0) {
        coverage.x *= tooth_contact(field.y, pressure);
        if contact_uniform() { coverage.y *= tooth_contact(field.y, start_pressure); }
    }

    let load = ink_load(input.z);
    var start_load = load;
    if contact_uniform() { start_load = ink_load(previous_sensors.z); }
    coverage *= mix(vec2<f32>(1.0), vec2<f32>(load, start_load), 0.85 * (1.0 - style.contact_b.z));
    if contact_feature(8u, style.contact_b.z > 0.0) && sensors.z > 0.0 {
        let size = max(style.contact_c.z, 0.01);
        let incoming = dot(previous_sensors.yw, previous_sensors.yw) > 0.5;
        let end_heading = select(select(rotation, previous_sensors.yw, incoming), motion / invariants.x, invariants.x > 0.000001);
        let start_heading = select(end_heading, previous_sensors.yw, incoming);
        let start_field = vec2<f32>(previous_sensors.z * size, 0.0) + rotate(world - start, start_heading.x, -start_heading.y);
        let end_field = vec2<f32>(sensors.z * size, 0.0) + rotate(world - center, end_heading.x, -end_heading.y);
        let strand_field = mix(start_field, end_field, progress) / size;
        let blend = mix(start_heading, end_heading, progress);
        let heading = select(end_heading, normalize(blend), dot(blend, blend) > 0.000001);
        let normal = vec2<f32>(-heading.y, heading.x);
        let reach = length(vec2<f32>(dot(normal, orientation) * axes.x, (normal.y * orientation.x - normal.x * orientation.y) * axes.y));
        let variation = strand_noise(vec2<f32>(strand_field.y * style.contact_b.y, strand_field.x * 0.4 + sensors.w));
        let separation = smoothstep(0.12, 0.78, abs(strand_field.y) * size / max(reach, 0.000001));
        coverage.x *= ink_strands(variation, pressure, load, separation);
        if contact_uniform() && previous_sensors.z > 0.0 { coverage.y *= ink_strands(variation, start_pressure, start_load, separation); }
    }
    return clamp(coverage, vec2<f32>(0.0), vec2<f32>(1.0));
}
