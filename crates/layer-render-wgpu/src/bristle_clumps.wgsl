fn bristle_clumps_enabled() -> bool {
    return contact_feature(1024u, style.bristle_clumps.x > 0.5);
}

fn bristle_clump_hash(seed: f32, index: i32, salt: u32) -> f32 {
    var h = (bitcast<u32>(index) * 2654435761u) ^ (u32(seed) * 2246822519u) ^ salt;
    h = (h ^ (h >> 15u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32((h ^ (h >> 16u)) >> 8u) / 16777216.0;
}

fn bristle_clump_noise(seed: f32, index: i32, salt: u32, at: f32) -> f32 {
    let cell = floor(at);
    let f = at - cell;
    let lattice = index + 16 * i32(cell);
    return mix(bristle_clump_hash(seed, lattice, salt), bristle_clump_hash(seed, lattice + 16, salt), f * f * (3.0 - 2.0 * f));
}

fn bristle_clump_uneven() -> f32 {
    return 0.5 + 0.5 * style.bristle_clumps.z;
}

struct BristleClumpSpan {
    groups: i32,
    first: i32,
    last: i32,
    across: f32,
    smear: f32,
    pixel: f32,
}

fn bristle_clump_span(point: vec2<f32>, lens: BristleLens) -> BristleClumpSpan {
    var span: BristleClumpSpan;
    span.groups = i32(style.bristle_clumps.x + 0.5);
    let ratio = lens.depth / lens.half_width;
    let lengthwise = select(min(lens.heading.y, -0.05), max(lens.heading.y, 0.05), lens.heading.y >= 0.0);
    let oblique = lens.heading.x / lengthwise;
    span.across = point.x - point.y * ratio * oblique;
    span.smear = ratio * abs(oblique);
    span.pixel = f32(style.operation.z) / (lens.half_width * abs(lengthwise));
    let nearest = clamp(i32(floor((span.across + 1.0) * 0.5 * f32(span.groups))), 0, span.groups - 1);
    span.first = max(nearest - 1, 0);
    span.last = min(nearest + 1, span.groups - 1);
    return span;
}

fn bristle_clump_edge(seed: f32, index: i32, groups: i32, travel: f32) -> f32 {
    if index <= 0 { return -1.0; }
    if index >= groups { return 1.0; }
    let offset = 0.16 * bristle_clump_hash(seed, index, 0x68e31da4u) - 0.08;
    let wander = 2.0 * bristle_clump_noise(seed, index, 0x5bd1e995u, travel * 0.33) - 1.0;
    let wobble = 0.02 * (2.0 * bristle_clump_noise(seed, index, 0x61c88647u, travel * 6.0) - 1.0);
    return -1.0 + 2.0 * (f32(index) + offset + 0.42 * bristle_clump_uneven() * wander) / f32(groups) + wobble;
}

fn bristle_clump_gap(seed: f32, index: i32, groups: i32, travel: f32, press: f32) -> f32 {
    let closing = mix(0.55, 1.0, bristle_clump_hash(seed, index, 0x165667b1u));
    let opening = clamp((bristle_clump_noise(seed, index, 0x27d4eb2fu, travel * 1.1) - 0.2) / 0.5, 0.0, 1.0) * 1.5;
    return style.bristle_clumps.y * 2.0 / f32(groups) * opening * (1.0 - 0.9 * smoothstep(0.1, closing, press));
}

fn bristle_clump_front(across: f32, lens: BristleLens) -> f32 {
    return lens.depth * sqrt(max(1.0 - across * across, 0.0)) + 1.5;
}

fn bristle_clump_straggle(seed: f32, index: i32, salt: u32, travel: f32) -> f32 {
    return 0.015 * bristle_clump_noise(seed, index, salt, travel * 6.0);
}

fn bristle_clump_fringe(seed: f32, index: i32, across: f32, centre: f32, half: f32, along: f32, front: f32,
    smear: f32, pixel: f32) -> f32 {
    let strands = 3 + i32(4.0 * bristle_clump_hash(seed, index, 0x1b873593u));
    let width = 2.0 * half / f32(strands);
    let left = centre - half;
    let length = 1.0 - 0.5 * bristle_clump_uneven() * bristle_clump_hash(seed, index, 0x4f1bbcdbu);
    let skew = 0.8 * bristle_clump_uneven() * (bristle_clump_hash(seed, index, 0x7feb352du) - 0.5);
    let nearest = clamp(i32(floor((across - left) / width)), 0, strands - 1);
    var cover = 0.0;
    for (var strand = max(nearest - 1, 0); strand <= min(nearest + 1, strands - 1); strand += 1) {
        let hair = index * 8 + strand;
        let side = (f32(strand) + 0.5) / f32(strands) - 0.5;
        let trailing = select(0.0, 0.5, bristle_clump_hash(seed, hair, 0x9e3779b9u) > 0.8);
        let share = length * (1.0 + skew * side * 2.0) * (0.25 + 0.75 * bristle_clump_hash(seed, hair, 0x85ebca6bu)) + trailing;
        let taper = clamp(1.0 - max(along, 0.0) / (front * clamp(share, 0.05, 1.0)), 0.0, 1.0);
        let lean = (1.0 - taper) * width * 1.2 * (bristle_clump_hash(seed, hair, 0x27220a95u) - 0.5);
        let reach = 0.55 * width * pow(taper, 0.6) + smear * taper;
        let inside = clamp(0.5 + (reach - abs(across - (left + (f32(strand) + 0.5) * width + lean))) / pixel, 0.0, 1.0);
        cover = max(cover, inside * min(1.0, 2.0 * reach / pixel));
    }
    return cover;
}

fn bristle_clump_strays(seed: f32, index: i32, across: f32, left: f32, right: f32, travel: f32, pixel: f32) -> f32 {
    var cover = 0.0;
    for (var side = 0; side < 2; side += 1) {
        let beyond = select(left - across, across - right, side == 1);
        if beyond <= 0.02 - 0.85 * pixel || beyond >= 0.045 + 0.85 * pixel { continue; }
        let salt = select(0x3c6ef372u, 0xa54ff53au, side == 1);
        let present = smoothstep(0.7, 0.8, bristle_clump_noise(seed, index, salt, travel * 2.5));
        let offset = 0.02 + 0.025 * bristle_clump_hash(seed, index, salt ^ 0x510e527fu);
        let position = select(left - offset, right + offset, side == 1);
        let inside = clamp(0.5 + (0.35 * pixel - abs(across - position)) / pixel, 0.0, 1.0);
        cover = max(cover, 0.8 * present * inside);
    }
    return cover;
}

fn bristle_clump_sample(span: BristleClumpSpan, point: vec2<f32>, lens: BristleLens, seed: f32, press: f32,
    travel: f32, tips: f32) -> f32 {
    let middle = span.groups / 2;
    let stray = 0.045 + 0.85 * span.pixel;
    var low = bristle_clump_edge(seed, span.first, span.groups, travel);
    var low_gap = -1.0;
    var clump = 0.0;
    for (var index = span.first; index <= span.last; index += 1) {
        let high = bristle_clump_edge(seed, index + 1, span.groups, travel);
        let fringe = select(0.0, 0.22 * (high - low + 0.03), tips != 0.0);
        let margin = 0.015 + max(span.smear + 0.5 * span.pixel + fringe, stray);
        if span.across <= low - margin || span.across >= high + margin {
            low = high;
            low_gap = -1.0;
            continue;
        }
        if low_gap < 0.0 { low_gap = bristle_clump_gap(seed, index, span.groups, travel, press); }
        let high_gap = bristle_clump_gap(seed, index + 1, span.groups, travel, press);
        let anchor = (index == middle && low <= 0.0) || (index == middle - 1 && high > 0.0);
        let lift = select(style.bristle_clumps.z * 0.8 * (0.15 + 0.85 * bristle_clump_hash(seed, index, 0x2c1b3c6du)), 0.0, anchor);
        let landing = smoothstep(lift - 0.12, lift, press);
        let inner = low + 0.5 * low_gap;
        let outer = high - 0.5 * high_gap;
        if landing > 0.0 && outer - inner > -0.03 {
            let smear = span.smear * landing;
            let least = 0.5 * (outer - inner) * landing;
            if tips == 0.0 && least > 0.0 && least + smear - abs(span.across - 0.5 * (inner + outer)) - 0.0075 >= 0.5 * span.pixel {
                return 1.0;
            }
            let left = inner - bristle_clump_straggle(seed, index, 0x2f8a1d07u, travel);
            let right = outer + bristle_clump_straggle(seed, index, 0x7a646e4du, travel);
            let half = 0.5 * (right - left) * landing;
            if half > 0.0 {
                let centre = 0.5 * (left + right);
                if tips != 0.0 {
                    clump = max(clump, bristle_clump_fringe(seed, index, span.across, centre, half,
                        point.y * lens.depth * tips, bristle_clump_front(point.x, lens), smear, span.pixel));
                } else {
                    let reach = half + smear;
                    let inside = clamp(0.5 + (reach - abs(span.across - centre)) / span.pixel, 0.0, 1.0);
                    clump = max(clump, inside * min(1.0, 2.0 * reach / span.pixel));
                }
                if clump >= 1.0 { return 1.0; }
                if clump < 0.8 * landing {
                    clump = max(clump, landing * bristle_clump_strays(seed, index, span.across, centre - half, centre + half, travel, span.pixel));
                }
            }
        }
        low = high;
        low_gap = high_gap;
    }
    return clump;
}

fn bristle_clump(point: vec2<f32>, lens: BristleLens, seed: f32, press: f32, tips: f32) -> f32 {
    if !bristle_clumps_enabled() { return 1.0; }
    return bristle_clump_sample(bristle_clump_span(point, lens), point, lens, seed, press, max(lens.distance, 0.0), tips);
}

fn bristle_clump_held(point: vec2<f32>, lens: BristleLens, seed: f32, press: f32, above: f32) -> f32 {
    if !bristle_clumps_enabled() { return 1.0; }
    let span = bristle_clump_span(point, lens);
    var clump = 1.0;
    for (var k = 0; k < 3 && clump > above; k += 1) {
        clump = min(clump, bristle_clump_sample(span, point, lens, seed, press, max(lens.distance + 0.2 * f32(k), 0.0), 0.0));
    }
    return clump;
}

fn bristle_clump_tips(point: vec2<f32>, lens: BristleLens, margin: f32, tips: f32) -> f32 {
    if !bristle_clumps_enabled() || tips == 0.0 { return margin; }
    let along = point.y * lens.depth * tips;
    let beside = lens.half_width * (1.0 - abs(point.x));
    return max(margin, min(min(along, bristle_clump_front(point.x, lens) - along), beside));
}
