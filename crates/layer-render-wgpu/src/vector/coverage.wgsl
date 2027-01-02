struct Params { size: vec2<u32>, tiles: u32, columns: u32, origin: vec2<i32>, flags: u32, checkpoint: u32 }
struct Tile { origin: vec2<i32>, start: u32, end: u32 }
struct Command { header: u32, start: u32, backdrop: i32, color: u32 }

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> tiles: array<Tile>;
@group(0) @binding(2) var<storage, read> commands: array<Command>;
@group(0) @binding(3) var<storage, read> colors: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> pool: array<u32>;
@group(0) @binding(5) var output: texture_storage_2d<rgba32float, write>;
@group(0) @binding(6) var<storage, read_write> spill: array<vec4<f32>>;
@group(0) @binding(7) var sources: texture_2d_array<f32>;

const UNIT: f32 = 1.0 / 2048.0;
const GRID_STEP: f32 = 2.0 * UNIT;
const LANES: vec4<f32> = vec4<f32>(0.0, 1.0, 2.0, 3.0);

var<private> saved: array<array<vec4<f32>, 4>, 3>;

fn area(command: Command, count: u32, even_odd: bool, xy: vec2<f32>) -> vec4<f32> {
    var acc = vec4<f32>(f32(command.backdrop));
    for (var i = 0u; i < count; i++) {
        let w0 = pool[command.start + i * 2u];
        let w1 = pool[command.start + i * 2u + 1u];
        let p0 = vec2<f32>(f32(w0 & 0xffffu), f32(w0 >> 16u)) * UNIT;
        let p1 = vec2<f32>(f32(w1 & 0xffffu), f32(w1 >> 16u)) * UNIT;
        let delta = p1 - p0;
        let y = p0.y - xy.y;
        let y0 = clamp(y, 0.0, 1.0);
        let y1 = clamp(y + delta.y, 0.0, 1.0);
        let dy = y0 - y1;
        if dy != 0.0 {
            let inverse = 1.0 / delta.y;
            let start = p0.x - xy.x;
            let x0 = start + (y0 - y) * inverse * delta.x;
            let x1 = start + (y1 - y) * inverse * delta.x;
            let xmin = min(vec4<f32>(min(x0, x1)) - LANES, vec4<f32>(1.0)) - 1.0e-6;
            let xmax = vec4<f32>(max(x0, x1)) - LANES;
            let b = min(xmax, vec4<f32>(1.0));
            let c = max(b, vec4<f32>(0.0));
            let d = max(xmin, vec4<f32>(0.0));
            acc += (b + 0.5 * (d * d - c * c) - xmin) / (xmax - xmin) * dy;
        }
        var edge = 1.0e9;
        if (w0 & 0xffffu) == 0u { edge = p0.y; } else if (w1 & 0xffffu) == 0u { edge = p1.y; }
        acc += vec4<f32>(sign(delta.x) * clamp(xy.y - edge + 1.0, 0.0, 1.0));
    }
    return select(min(abs(acc), vec4<f32>(1.0)), abs(acc - 2.0 * round(0.5 * acc)), even_odd);
}

fn point_inside(command: Command, count: u32, even_odd: bool, pt: vec2<f32>) -> bool {
    var acc = f32(command.backdrop);
    for (var i = 0u; i < count; i++) {
        let w0 = pool[command.start + i * 2u];
        let w1 = pool[command.start + i * 2u + 1u];
        let p0 = vec2<f32>(f32(w0 & 0xffffu), f32(w0 >> 16u)) * UNIT;
        let p1 = vec2<f32>(f32(w1 & 0xffffu), f32(w1 >> 16u)) * UNIT;
        let delta = p1 - p0;
        if (p0.y <= pt.y) != (p1.y <= pt.y) {
            let x = p0.x + (pt.y - p0.y) * (delta.x / delta.y);
            if x < pt.x {
                acc += select(-1.0, 1.0, delta.y < 0.0);
            }
        }
        if (w0 & 0xffffu) == 0u {
            if pt.y >= p0.y && delta.x != 0.0 {
                acc += sign(delta.x);
            }
        } else if (w1 & 0xffffu) == 0u {
            if pt.y >= p1.y && delta.x != 0.0 {
                acc += sign(delta.x);
            }
        }
    }
    if even_odd {
        return abs(acc - 2.0 * round(0.5 * acc)) > 0.5;
    }
    return abs(acc) > 0.5;
}

fn point(index: u32) -> vec3<f32> { return vec3<f32>(bitcast<f32>(pool[index]), bitcast<f32>(pool[index + 1u]), bitcast<f32>(pool[index + 2u])); }

fn stroke(command: Command, count: u32, first: vec2<f32>, coverage: vec4<f32>) -> vec4<f32> {
    var result = coverage;
    var a = point(command.start);
    for (var i = 0u; i < count; i++) {
        let b = point(command.start + (i + 1u) * 3u);
        let reach = max(max(a.z, b.z), 0.5) + 1.0;
        let low = min(a.xy, b.xy) - reach;
        let high = max(a.xy, b.xy) + reach;
        if high.x < first.x - 0.5 || low.x > first.x + 3.5 || high.y < first.y - 0.5 || low.y > first.y + 0.5 { a = b; continue; }
        let span = b.xy - a.xy;
        let span_length = sqrt(dot(span, span));
        let u = select(vec2<f32>(1.0, 0.0), span / span_length, span_length > 0.0);
        let ra = max(a.z, 0.5);
        let rb = max(b.z, 0.5);
        let thin = min(a.z + b.z, 1.0);
        let s = select(0.0, clamp((ra - rb) / span_length, -1.0, 1.0), span_length > 0.0);
        let c = sqrt(max(1.0 - s * s, 0.0));
        let end = span_length * c;
        let dx = vec4<f32>(first.x - a.x) + LANES;
        let dy = first.y - a.y;
        let x = dx * u.x + dy * u.y;
        let y = abs(dx * u.y - dy * u.x);
        let along = x * c - y * s;
        let far = along > vec4<f32>(end);
        let near = x - select(vec4<f32>(0.0), vec4<f32>(span_length), far);
        let round = sqrt(near * near + y * y) - select(vec4<f32>(ra), vec4<f32>(rb), far);
        let side = (along >= vec4<f32>(0.0)) & !far;
        var distance = select(round, x * s + y * c - ra, side);
        if span_length <= abs(ra - rb) {
            let center = select(vec4<f32>(0.0), vec4<f32>(span_length), rb > ra);
            let local = x - center;
            distance = sqrt(local * local + y * y) - max(ra, rb);
        }
        result = max(result, clamp(0.5 - distance, vec4<f32>(0.0), vec4<f32>(1.0)) * thin);
        a = b;
    }
    return result;
}

fn stroke_point(command: Command, count: u32, sample: vec2<f32>, coverage: f32) -> f32 {
    var result = coverage;
    var a = point(command.start);
    for (var i = 0u; i < count; i++) {
        let b = point(command.start + (i + 1u) * 3u);
        let reach = max(max(a.z, b.z), 0.5) + 1.0;
        let low = min(a.xy, b.xy) - reach;
        let high = max(a.xy, b.xy) + reach;
        if high.x < sample.x || low.x > sample.x || high.y < sample.y || low.y > sample.y { a = b; continue; }
        let span = b.xy - a.xy;
        let span_length = sqrt(dot(span, span));
        let u = select(vec2<f32>(1.0, 0.0), span / span_length, span_length > 0.0);
        let ra = max(a.z, 0.5);
        let rb = max(b.z, 0.5);
        let thin = min(a.z + b.z, 1.0);
        let s = select(0.0, clamp((ra - rb) / span_length, -1.0, 1.0), span_length > 0.0);
        let c = sqrt(max(1.0 - s * s, 0.0));
        let end = span_length * c;
        let dx = sample.x - a.x;
        let dy = sample.y - a.y;
        let x = dx * u.x + dy * u.y;
        let y = abs(dx * u.y - dy * u.x);
        let along = x * c - y * s;
        let far = along > end;
        let near = x - select(0.0, span_length, far);
        let round = sqrt(near * near + y * y) - select(ra, rb, far);
        let side = (along >= 0.0) && !far;
        var distance = select(round, x * s + y * c - ra, side);
        if span_length <= abs(ra - rb) {
            let center = select(0.0, span_length, rb > ra);
            let local = x - center;
            distance = sqrt(local * local + y * y) - max(ra, rb);
        }
        result = max(result, select(0.0, thin, distance <= 0.0));
        a = b;
    }
    return result;
}

fn over(color: vec4<f32>, paint: vec4<f32>, coverage: f32) -> vec4<f32> {
    let source = paint * coverage;
    return source + color * (1.0 - source.a);
}

fn rich_color(index: u32) -> vec4<f32> {
    let raw = commands[index];
    return vec4<f32>(
        bitcast<f32>(raw.header),
        bitcast<f32>(raw.start),
        bitcast<f32>(u32(raw.backdrop)),
        bitcast<f32>(raw.color),
    );
}

fn srgb_encode_component(x: f32) -> f32 {
    let s = sign(x);
    let a = abs(x);
    let encoded = select(1.055 * pow(a, 1.0 / 2.4) - 0.055, 12.92 * a, a <= 0.0031308);
    return s * encoded;
}

fn srgb_decode_component(x: f32) -> f32 {
    let s = sign(x);
    let a = abs(x);
    let linear = select(pow((a + 0.055) / 1.055, 2.4), a / 12.92, a <= 0.04045);
    return s * linear;
}

fn encode_working_component(x: f32, space: u32) -> f32 {
    let a = abs(x);
    if a <= 0.0 {
        return 0.0;
    }
    let s = sign(x);
    if space == 2u {
        return s * pow(a, 256.0 / 563.0);
    }
    if space == 3u {
        let encoded = select(pow(a, 1.0 / 1.8), a * 16.0, a <= (1.0 / 512.0));
        return s * encoded;
    }
    return srgb_encode_component(x);
}

fn to_perceptual_space(premul: vec4<f32>, space: u32) -> vec4<f32> {
    if premul.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let inv_a = 1.0 / premul.a;
    let rgb = vec3<f32>(
        encode_working_component(premul.r * inv_a, space),
        encode_working_component(premul.g * inv_a, space),
        encode_working_component(premul.b * inv_a, space),
    );
    return vec4<f32>(rgb * premul.a, premul.a);
}

fn to_perceptual(premul: vec4<f32>) -> vec4<f32> {
    return to_perceptual_space(premul, 0u);
}

fn gradient_records(desc_idx: u32) -> array<Command, 4> {
    return array<Command, 4>(commands[desc_idx], commands[desc_idx + 1u], commands[desc_idx + 2u], commands[desc_idx + 3u]);
}

fn sample_gradient_pixel(desc_idx: u32, records: array<Command, 4>, sample_xy: vec2<f32>) -> vec4<f32> {
    let g0 = records[0];
    let g1 = records[1];
    let g2 = records[2];
    let g3 = records[3];
    let inv_a = bitcast<f32>(g0.header);
    let inv_b = bitcast<f32>(g0.start);
    let inv_c = bitcast<f32>(u32(g0.backdrop));
    let inv_d = bitcast<f32>(g0.color);
    let inv_tx = bitcast<f32>(g1.header);
    let inv_ty = bitcast<f32>(g1.start);
    let p0 = vec2<f32>(bitcast<f32>(u32(g1.backdrop)), bitcast<f32>(g1.color));
    let p1 = vec2<f32>(bitcast<f32>(g2.header), bitcast<f32>(g2.start));
    let r0 = bitcast<f32>(u32(g2.backdrop));
    let s = bitcast<f32>(g2.color);
    let flags = g3.header;
    let stop_count = flags >> 8u;
    let stop_base = u32(g3.backdrop);
    let space_code = (flags >> 6u) & 3u;
    let twist = vec2<f32>(bitcast<f32>(g3.start), bitcast<f32>(g3.color));
    if stop_count == 0u {
        return vec4<f32>(0.0);
    }
    let p = vec2<f32>(
        (inv_a + twist.x * sample_xy.y) * sample_xy.x + inv_c * sample_xy.y + inv_tx,
        (inv_b + twist.y * sample_xy.y) * sample_xy.x + inv_d * sample_xy.y + inv_ty,
    );
    var t = 0.0;
    if (flags & 1u) == 0u {
        t = dot(p - p0, p1);
    } else {
        let v = p - p0;
        let big_a = dot(p1, p1) - s * s;
        let big_b = dot(v, p1) + r0 * s;
        let big_c = dot(v, v) - r0 * r0;
        let m = max(max(abs(big_a), abs(big_b)), abs(big_c));
        if m <= 1.0e-24 {
            t = select(-r0 / s, 1.0, s >= 0.0);
        } else {
            let a = big_a / m;
            let b = big_b / m;
            let c = big_c / m;
            if abs(a) <= 1.0e-7 {
                if abs(b) <= 1.0e-12 {
                    if abs(c) <= 1.0e-12 {
                        t = select(-r0 / s, 1.0, s >= 0.0);
                    } else {
                        return vec4<f32>(0.0);
                    }
                } else {
                    t = 0.5 * c / b;
                    if r0 + s * t < -1.0e-6 * max(r0, abs(s * t)) {
                        return vec4<f32>(0.0);
                    }
                }
            } else {
                var disc = b * b - a * c;
                if disc < -1.0e-6 {
                    return vec4<f32>(0.0);
                }
                if disc < 0.0 {
                    disc = 0.0;
                }
                let sd = sqrt(disc);
                let q = b + select(-sd, sd, b >= 0.0);
                var ta = 0.0;
                var tb = 0.0;
                if abs(q) > 0.0 {
                    ta = q / a;
                    tb = c / q;
                }
                let thi = max(ta, tb);
                let tlo = min(ta, tb);
                if r0 + s * thi >= -1.0e-6 * max(r0, abs(s * thi)) {
                    t = thi;
                } else if r0 + s * tlo >= -1.0e-6 * max(r0, abs(s * tlo)) {
                    t = tlo;
                } else {
                    return vec4<f32>(0.0);
                }
            }
        }
    }
    let spread = (flags >> 1u) & 3u;
    if spread == 0u {
        t = clamp(t, 0.0, 1.0);
    } else if spread == 1u {
        t = t - floor(t);
    } else {
        let period = t - 2.0 * floor(t * 0.5);
        t = select(2.0 - period, period, period <= 1.0);
    }
    var premul = vec4<f32>(0.0);
    let first_off = bitcast<f32>(commands[stop_base].header);
    if t < first_off || stop_count == 1u {
        premul = rich_color(stop_base + 1u);
    } else {
        var lo = 0u;
        var hi = stop_count;
        for (var halving = 0u; halving < 32u && lo < hi; halving++) {
            let mid = lo + ((hi - lo) >> 1u);
            let moff = bitcast<f32>(commands[stop_base + mid * 2u].header);
            if moff <= t {
                lo = mid + 1u;
            } else {
                hi = mid;
            }
        }
        if lo >= stop_count {
            premul = rich_color(stop_base + (stop_count - 1u) * 2u + 1u);
        } else {
            let idx0 = lo - 1u;
            let idx1 = lo;
            let off0 = bitcast<f32>(commands[stop_base + idx0 * 2u].header);
            let off1 = bitcast<f32>(commands[stop_base + idx1 * 2u].header);
            let col0 = rich_color(stop_base + idx0 * 2u + 1u);
            let col1 = rich_color(stop_base + idx1 * 2u + 1u);
            let span = off1 - off0;
            let u = select(0.0, clamp((t - off0) / span, 0.0, 1.0), span > 0.0);
            premul = mix(col0, col1, u);
        }
    }
    if (flags & 8u) != 0u {
        if premul.a <= 0.0 {
            return vec4<f32>(0.0);
        }
        let inv_a = 1.0 / premul.a;
        var lin = vec3<f32>(
            srgb_decode_component(premul.r * inv_a),
            srgb_decode_component(premul.g * inv_a),
            srgb_decode_component(premul.b * inv_a),
        );
        if (flags & 32u) != 0u {
            let m0 = rich_color(desc_idx + 4u);
            let m1 = rich_color(desc_idx + 5u);
            let m2 = rich_color(desc_idx + 6u);
            lin = vec3<f32>(dot(m0.xyz, lin), dot(m1.xyz, lin), dot(m2.xyz, lin));
        }
        premul = vec4<f32>(lin * premul.a, premul.a);
    }
    if (flags & 16u) != 0u {
        return to_perceptual_space(premul, space_code);
    }
    return premul;
}

fn pf(i: u32) -> f32 { return bitcast<f32>(pool[i]); }
fn srgba(s: u32) -> vec4<f32> { return vec4<f32>(pf(s + 1u), pf(s + 2u), pf(s + 3u), pf(s + 4u)); }
fn map_ink_point(h: u32, p: vec2<f32>) -> vec2<f32> {
    let f = pool[h + 3u];
    if (f & 4u) == 0u { return p; }
    let mode = (f >> 3u) & 3u;
    let a = pf(h + 4u); let b = pf(h + 5u); let c = pf(h + 6u); let d = pf(h + 7u);
    let tx = pf(h + 8u); let ty = pf(h + 9u); let t0 = pf(h + 10u); let t1 = pf(h + 11u);
    if mode == 0u { return vec2<f32>((a + t0 * p.y) * p.x + c * p.y + tx, (b + t1 * p.y) * p.x + d * p.y + ty); }
    var w = t0 * p.x + t1 * p.y + 1.0;
    if mode == 2u { w = p.x + t0 * p.y + t1; } else if mode == 3u { w = t0 * p.x + p.y + t1; }
    let s = select(0.0, 1.0 / w, abs(w) > 1.0e-12);
    return vec2<f32>(a * p.x + c * p.y + tx, b * p.x + d * p.y + ty) * s;
}
fn sample_ink_pixel(command: Command, p: vec2<f32>) -> vec4<f32> {
    let h = command.start;
    let run_start = h - pool[h + 1u];
    let run_count = pool[h + 2u];
    if run_count == 0u { return vec4<f32>(0.0); }
    let q = map_ink_point(h, p);
    var best_cov = false;
    var best_base = 0u;
    var best_u = 0.0;
    var best_d2 = -1.0;
    for (var r = 0u; r < run_count; r++) {
        let base0 = run_start - pool[run_start + r * 2u];
        let count = pool[run_start + r * 2u + 1u];
        for (var j = 0u; j < count; j++) {
            let base = base0 + j * 8u;
            let a = point(base);
            let b = point(base + 3u);
            let tag = pool[base + 7u];
            let ab = b.xy - a.xy;
            let len2 = dot(ab, ab);
            let proj = dot(q - a.xy, ab);
            let u = select(0.0, clamp(proj / len2, 0.0, 1.0), len2 > 0.0);
            let d = q - (a.xy + ab * u);
            let d2 = dot(d, d);
            let rad = mix(a.z, b.z, u);
            var cov = d2 <= rad * rad;
            if len2 == 0.0 {
                let cap = (tag >> 1u) & 3u;
                cov = (cap == 0u && cov) || (cap == 2u && max(abs(d.x), abs(d.y)) <= a.z);
            } else if proj < 0.0 || proj > len2 {
                let cap = select((tag >> 3u) & 3u, (tag >> 1u) & 3u, proj < 0.0);
                if cap == 3u {
                    if proj > len2 {
                        let na = point(base + 8u).xy;
                        cov = cov && dot(q - na, point(base + 11u).xy - na) <= 0.0;
                    } else { cov = false; }
                } else if cap == 2u {
                    let ov = select(proj - len2, proj, proj < 0.0);
                    let c = d.x * ab.y - d.y * ab.x;
                    let r2l = rad * rad * len2;
                    cov = ov * ov <= r2l && c * c <= r2l;
                } else if cap == 1u { cov = false; }
            }
            if best_d2 < 0.0 || (cov && !best_cov) || (cov == best_cov && d2 < best_d2) {
                best_cov = cov; best_base = base; best_u = u; best_d2 = d2;
            }
        }
    }
    let stop_base = best_base - pool[best_base + 6u];
    let tag = pool[best_base + 7u];
    let stop_count = tag >> 5u;
    let last_s = stop_base + (stop_count - 1u) * 6u;
    let t0 = pf(stop_base);
    let t1 = pf(last_s);
    var t = select(select(mix(t0, t1, best_u), t1, best_u >= 1.0), t0, best_u <= 0.0);
    if (tag & 1u) != 0u && t1 > t0 && best_u > 0.0 && best_u < 1.0 {
        let f = mix(t0 * t0 * (3.0 - 2.0 * t0), t1 * t1 * (3.0 - 2.0 * t1), best_u);
        t = clamp(0.5 - sin(asin(clamp(1.0 - 2.0 * f, -1.0, 1.0)) / 3.0), t0, t1);
    }
    var lo = 0u;
    var hi = stop_count;
    for (var halving = 0u; halving < 32u && lo < hi; halving++) {
        let mid = lo + ((hi - lo) >> 1u);
        if pf(stop_base + mid * 6u) <= t { lo = mid + 1u; } else { hi = mid; }
    }
    var rgba = srgba(last_s);
    var flow = pf(last_s + 5u);
    if lo > 0u && lo < stop_count {
        let s0 = stop_base + (lo - 1u) * 6u;
        let s1 = stop_base + lo * 6u;
        let off0 = pf(s0);
        let span = pf(s1) - off0;
        let w = select(0.0, clamp((t - off0) / span, 0.0, 1.0), span > 0.0);
        rgba = mix(srgba(s0), srgba(s1), w);
        flow = mix(pf(s0 + 5u), pf(s1 + 5u), w);
    }
    let m0 = rich_color(command.color); let m1 = rich_color(command.color + 1u); let m2 = rich_color(command.color + 2u);
    let lin = vec3<f32>(dot(m0.xyz, rgba.rgb), dot(m1.xyz, rgba.rgb), dot(m2.xyz, rgba.rgb));
    let a = rgba.a * flow;
    let premul = vec4<f32>(lin * a, a);
    if m1.w > 0.5 { return to_perceptual_space(premul, u32(m0.w + 0.5)); }
    return premul;
}

fn sample_paint(command: Command, sample_xy: vec2<f32>, world_xy: vec2<f32>) -> vec4<f32> {
    if (command.header & 128u) != 0u { return sample_gradient_pixel(command.color, gradient_records(command.color), sample_xy); }
    if (command.header & 32u) != 0u { return sample_ink_pixel(command, world_xy); }
    return rich_color(command.color);
}

fn fetch_source_texel(tx: i32, ty: i32, pages_x: u32, pages_y: u32, table_idx: u32) -> vec4<f32> {
    let px = u32(tx) >> 8u;
    let py = u32(ty) >> 8u;
    if px >= pages_x || py >= pages_y {
        return vec4<f32>(0.0);
    }
    let flat = py * pages_x + px;
    let entry = commands[table_idx + (flat >> 2u)];
    let lane = flat & 3u;
    var slice = entry.header;
    if lane == 1u {
        slice = entry.start;
    } else if lane == 2u {
        slice = u32(entry.backdrop);
    } else if lane == 3u {
        slice = entry.color;
    }
    if slice == 0xffffffffu {
        return vec4<f32>(0.0);
    }
    return textureLoad(sources, vec2<i32>(tx & 255, ty & 255), i32(slice), 0);
}

fn image_records(desc_idx: u32) -> array<Command, 3> {
    return array<Command, 3>(commands[desc_idx], commands[desc_idx + 1u], commands[desc_idx + 2u]);
}

fn sample_image_pixel(records: array<Command, 3>, sample_xy: vec2<f32>) -> vec4<f32> {
    let d0 = records[0];
    let d1 = records[1];
    let d2 = records[2];
    let inv_a = bitcast<f32>(d0.header);
    let inv_b = bitcast<f32>(d0.start);
    let inv_c = bitcast<f32>(u32(d0.backdrop));
    let inv_d = bitcast<f32>(d0.color);
    let inv_tx = bitcast<f32>(d1.header);
    let inv_ty = bitcast<f32>(d1.start);
    let width = i32(d1.backdrop);
    let height = i32(d1.color);
    let flags = d2.header;
    let pages_x = d2.start;
    let pages_y = u32(d2.backdrop);
    let table_idx = d2.color;
    let sx = inv_a * sample_xy.x + inv_c * sample_xy.y + inv_tx;
    let sy = inv_b * sample_xy.x + inv_d * sample_xy.y + inv_ty;
    var sampled = vec4<f32>(0.0);
    if (flags & 1u) != 0u {
        let fx = sx - 0.5;
        let fy = sy - 0.5;
        let ix0 = i32(floor(fx));
        let iy0 = i32(floor(fy));
        let tx = clamp(fx - f32(ix0), 0.0, 1.0);
        let ty = clamp(fy - f32(iy0), 0.0, 1.0);
        let x0 = clamp(ix0, 0, width - 1);
        let x1 = clamp(ix0 + 1, 0, width - 1);
        let y0 = clamp(iy0, 0, height - 1);
        let y1 = clamp(iy0 + 1, 0, height - 1);
        let c00 = fetch_source_texel(x0, y0, pages_x, pages_y, table_idx);
        let c10 = fetch_source_texel(x1, y0, pages_x, pages_y, table_idx);
        let c01 = fetch_source_texel(x0, y1, pages_x, pages_y, table_idx);
        let c11 = fetch_source_texel(x1, y1, pages_x, pages_y, table_idx);
        sampled = mix(mix(c00, c10, tx), mix(c01, c11, tx), ty);
    } else {
        let ix = clamp(i32(floor(sx)), 0, width - 1);
        let iy = clamp(i32(floor(sy)), 0, height - 1);
        sampled = fetch_source_texel(ix, iy, pages_x, pages_y, table_idx);
    }
    if (flags & 2u) != 0u {
        return to_perceptual_space(sampled, (flags >> 2u) & 3u);
    }
    return sampled;
}

fn replay_cut_pixel(
    begin_cmd: u32,
    end_cmd: u32,
    cut_cmd: Command,
    cut_count: u32,
    cut_eo: bool,
    pixel_xy: vec2<f32>,
    texel_xy: vec2<f32>,
    world_pixel: vec2<f32>,
) -> vec4<f32> {
    var accum = vec4<f32>(0.0);
    for (var sy = 0u; sy < 4u; sy++) {
        for (var sx = 0u; sx < 4u; sx++) {
            let off = vec2<f32>((f32(sx) + 0.5) * 0.25, (f32(sy) + 0.5) * 0.25);
            let sub_local = pixel_xy + off;
            if !point_inside(cut_cmd, cut_count, cut_eo, sub_local) {
                continue;
            }
            let sub_texel = texel_xy + off;
            let sub_world = world_pixel + off;
            var cur = vec4<f32>(0.0);
            var st: array<vec4<f32>, 8>;
            var sd = 0u;
            var scov = 0.0;
            for (var j = begin_cmd + 1u; j < end_cmd; j++) {
                let cmd = commands[j];
                let kind = cmd.header & 15u;
                let cnt = cmd.header >> 8u;
                if kind == 4u {
                    if sd < 8u {
                        st[sd] = cur;
                    }
                    sd += 1u;
                    cur = vec4<f32>(0.0);
                } else if kind == 5u {
                    if sd > 0u {
                        sd -= 1u;
                    }
                    let cm = (cmd.header >> 5u) & 3u;
                    var inside_inner = true;
                    var op = bitcast<f32>(cmd.color);
                    if cm != 0u {
                        let end_info = commands[cmd.color];
                        op = bitcast<f32>(end_info.header);
                        inside_inner = point_inside(cmd, cnt, cm == 2u, sub_local);
                    }
                    let parent = select(vec4<f32>(0.0), st[min(sd, 7u)], sd < 8u);
                    let factor = select(0.0, op, inside_inner);
                    cur = over(parent, cur, factor);
                } else if kind == 6u {
                    let cm = (cmd.header >> 5u) & 3u;
                    let inside_img = cm == 0u || point_inside(cmd, cnt, false, sub_local);
                    if inside_img {
                        cur = over(cur, sample_image_pixel(image_records(cmd.color), sub_texel), 1.0);
                    }
                } else {
                    var cov_cmd = cmd;
                    if (cmd.header & 32u) != 0u { cov_cmd.start = cmd.start - pool[cmd.start]; }
                    if kind == 3u {
                        scov = stroke_point(cov_cmd, cnt, sub_world, scov);
                        if (cmd.header & 16u) != 0u { continue; }
                        if scov > 0.0 { cur = over(cur, sample_paint(cmd, sub_texel, sub_world), scov); }
                        scov = 0.0;
                    } else if kind == 0u || point_inside(cov_cmd, cnt, kind == 2u, sub_local) {
                        cur = over(cur, sample_paint(cmd, sub_texel, sub_world), 1.0);
                    }
                }
            }
            accum += cur;
        }
    }
    return accum * (1.0 / 16.0);
}

fn texel_inside(texel: vec2<i32>) -> bool { return all(texel >= vec2<i32>(0)) && all(vec2<u32>(texel) < params.size); }

@compute @workgroup_size(4, 16)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let index = group.x + group.y * params.columns;
    if index >= params.tiles { return; }
    let tile = tiles[index];
    let local_origin = vec2<i32>(i32(local.x * 4u), i32(local.y));
    let xy = vec2<f32>(local_origin);
    let texel = tile.origin + local_origin;
    let first = vec2<f32>(texel + params.origin) + 0.5;
    var c0 = vec4<f32>(0.0);
    var c1 = vec4<f32>(0.0);
    var c2 = vec4<f32>(0.0);
    var c3 = vec4<f32>(0.0);
    var coverage = vec4<f32>(0.0);
    for (var i = tile.start; i < tile.end; i++) {
        let command = commands[i];
        let kind = command.header & 15u;
        let count = command.header >> 8u;
        if kind == 3u {
            coverage = stroke(command, count, first, coverage);
            if (command.header & 16u) != 0u { continue; }
        } else if kind == 0u {
            coverage = vec4<f32>(1.0);
        } else {
            coverage = area(command, count, kind == 2u, xy);
        }
        coverage *= step(vec4<f32>(GRID_STEP), coverage);
        let paint = colors[command.color];
        c0 = over(c0, paint, coverage.x);
        c1 = over(c1, paint, coverage.y);
        c2 = over(c2, paint, coverage.z);
        c3 = over(c3, paint, coverage.w);
        coverage = vec4<f32>(0.0);
    }
    if texel_inside(texel) { textureStore(output, texel, c0); }
    if texel_inside(texel + vec2<i32>(1, 0)) { textureStore(output, texel + vec2<i32>(1, 0), c1); }
    if texel_inside(texel + vec2<i32>(2, 0)) { textureStore(output, texel + vec2<i32>(2, 0), c2); }
    if texel_inside(texel + vec2<i32>(3, 0)) { textureStore(output, texel + vec2<i32>(3, 0), c3); }
}

@compute @workgroup_size(4, 16)
fn rich(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let index = group.x + group.y * params.columns;
    if index >= params.tiles { return; }
    let tile = tiles[index];
    let local_origin = vec2<i32>(i32(local.x * 4u), i32(local.y));
    let xy = vec2<f32>(local_origin);
    let texel = tile.origin + local_origin;
    let texel_f = vec2<f32>(texel);
    let world_origin = vec2<f32>(texel + params.origin);
    let first = world_origin + 0.5;
    let px = local.y * 16u + local.x * 4u;
    var c0 = vec4<f32>(0.0);
    var c1 = vec4<f32>(0.0);
    var c2 = vec4<f32>(0.0);
    var c3 = vec4<f32>(0.0);
    var coverage = vec4<f32>(0.0);
    var depth = 0u;
    if (params.flags & 1u) != 0u {
        let base = params.checkpoint & 0xffffu;
        c0 = spill[base + px];
        c1 = spill[base + px + 1u];
        c2 = spill[base + px + 2u];
        c3 = spill[base + px + 3u];
        depth = (params.flags >> 8u) & 255u;
        let saved_levels = min(depth, 3u);
        for (var l = 0u; l < saved_levels; l++) {
            let sbase = base + (l + 1u) * 256u + px;
            saved[l] = array<vec4<f32>, 4>(spill[sbase], spill[sbase + 1u], spill[sbase + 2u], spill[sbase + 3u]);
        }
    }
    for (var i = tile.start; i < tile.end; i++) {
        let command = commands[i];
        let kind = command.header & 15u;
        let count = command.header >> 8u;
        if kind == 4u {
            if depth < 3u {
                saved[depth] = array<vec4<f32>, 4>(c0, c1, c2, c3);
            } else {
                let sbase = command.start + px;
                spill[sbase] = c0;
                spill[sbase + 1u] = c1;
                spill[sbase + 2u] = c2;
                spill[sbase + 3u] = c3;
            }
            depth += 1u;
            c0 = vec4<f32>(0.0);
            c1 = vec4<f32>(0.0);
            c2 = vec4<f32>(0.0);
            c3 = vec4<f32>(0.0);
            coverage = vec4<f32>(0.0);
            continue;
        }
        if kind == 5u {
            if depth > 0u {
                depth -= 1u;
            }
            let cut_mode = (command.header >> 5u) & 3u;
            var opacity = bitcast<f32>(command.color);
            var spill_base = command.start;
            var begin_cmd = i;
            var cut_cov = vec4<f32>(1.0);
            if cut_mode != 0u {
                let end_info = commands[command.color];
                opacity = bitcast<f32>(end_info.header);
                begin_cmd = end_info.start;
                spill_base = u32(end_info.backdrop);
                cut_cov = area(command, count, cut_mode == 2u, xy);
                cut_cov *= step(vec4<f32>(GRID_STEP), cut_cov);
            }
            var p0 = vec4<f32>(0.0);
            var p1 = vec4<f32>(0.0);
            var p2 = vec4<f32>(0.0);
            var p3 = vec4<f32>(0.0);
            if depth < 3u {
                p0 = saved[depth][0];
                p1 = saved[depth][1];
                p2 = saved[depth][2];
                p3 = saved[depth][3];
            } else {
                let sbase = spill_base + px;
                p0 = spill[sbase];
                p1 = spill[sbase + 1u];
                p2 = spill[sbase + 2u];
                p3 = spill[sbase + 3u];
            }
            if cut_mode != 0u && count > 0u {
                for (var lane = 0u; lane < 4u; lane++) {
                    let at = vec2<f32>(f32(lane), 0.0);
                    var pixel = c0 * cut_cov.x;
                    if cut_cov.x > 0.0 && cut_cov.x < 1.0 && c0.a > 0.0 {
                        pixel = replay_cut_pixel(begin_cmd, i, command, count, cut_mode == 2u, xy + at, texel_f + at, world_origin + at);
                    }
                    c0 = c1;
                    c1 = c2;
                    c2 = c3;
                    c3 = pixel;
                    cut_cov = cut_cov.yzwx;
                }
            } else {
                c0 *= cut_cov.x;
                c1 *= cut_cov.y;
                c2 *= cut_cov.z;
                c3 *= cut_cov.w;
            }
            c0 = over(p0, c0, opacity);
            c1 = over(p1, c1, opacity);
            c2 = over(p2, c2, opacity);
            c3 = over(p3, c3, opacity);
            coverage = vec4<f32>(0.0);
            continue;
        }
        if kind == 6u {
            let cut_mode = (command.header >> 5u) & 3u;
            var icov = vec4<f32>(1.0);
            if cut_mode != 0u {
                icov = area(command, count, false, xy);
                icov *= step(vec4<f32>(GRID_STEP), icov);
            }
            let records = image_records(command.color);
            for (var lane = 0u; lane < 4u; lane++) {
                var pixel = c0;
                if icov.x > 0.0 {
                    pixel = over(c0, sample_image_pixel(records, texel_f + vec2<f32>(f32(lane) + 0.5, 0.5)), icov.x);
                }
                c0 = c1;
                c1 = c2;
                c2 = c3;
                c3 = pixel;
                icov = icov.yzwx;
            }
            coverage = vec4<f32>(0.0);
            continue;
        }
        let ink = (command.header & 32u) != 0u;
        var cov_cmd = command;
        if ink { cov_cmd.start = command.start - pool[command.start]; }
        if kind == 3u {
            coverage = stroke(cov_cmd, count, first, coverage);
            if (command.header & 16u) != 0u { continue; }
        } else if kind == 0u {
            coverage = vec4<f32>(1.0);
        } else {
            coverage = area(cov_cmd, count, kind == 2u, xy);
        }
        coverage *= step(vec4<f32>(GRID_STEP), coverage);
        let grad = (command.header & 128u) != 0u;
        if grad || ink {
            var records: array<Command, 4>;
            if grad { records = gradient_records(command.color); }
            for (var lane = 0u; lane < 4u; lane++) {
                var pixel = c0;
                if coverage.x > 0.0 {
                    var paint = vec4<f32>(0.0);
                    if grad { paint = sample_gradient_pixel(command.color, records, texel_f + vec2<f32>(f32(lane) + 0.5, 0.5)); }
                    else { paint = sample_ink_pixel(command, first + vec2<f32>(f32(lane), 0.0)); }
                    pixel = over(c0, paint, coverage.x);
                }
                c0 = c1;
                c1 = c2;
                c2 = c3;
                c3 = pixel;
                coverage = coverage.yzwx;
            }
        } else {
            let paint = rich_color(command.color);
            c0 = over(c0, paint, coverage.x);
            c1 = over(c1, paint, coverage.y);
            c2 = over(c2, paint, coverage.z);
            c3 = over(c3, paint, coverage.w);
        }
        coverage = vec4<f32>(0.0);
    }
    if (params.flags & 2u) != 0u {
        let base = params.checkpoint & 0xffffu;
        spill[base + px] = c0;
        spill[base + px + 1u] = c1;
        spill[base + px + 2u] = c2;
        spill[base + px + 3u] = c3;
        let saved_levels = min(depth, 3u);
        for (var l = 0u; l < saved_levels; l++) {
            let sbase = base + (l + 1u) * 256u + px;
            spill[sbase] = saved[l][0];
            spill[sbase + 1u] = saved[l][1];
            spill[sbase + 2u] = saved[l][2];
            spill[sbase + 3u] = saved[l][3];
        }
        return;
    }
    if (params.flags & 4u) != 0u {
        let sx0 = (params.checkpoint >> 16u) & 15u;
        let sy0 = (params.checkpoint >> 20u) & 15u;
        let sx1 = ((params.checkpoint >> 24u) & 15u) + 1u;
        let sy1 = ((params.checkpoint >> 28u) & 15u) + 1u;
        if local.y < sy0 || local.y >= sy1 { return; }
        let lx = local.x * 4u;
        if lx >= sx0 && lx < sx1 && texel_inside(texel) { textureStore(output, texel, c0); }
        if lx + 1u >= sx0 && lx + 1u < sx1 && texel_inside(texel + vec2<i32>(1, 0)) { textureStore(output, texel + vec2<i32>(1, 0), c1); }
        if lx + 2u >= sx0 && lx + 2u < sx1 && texel_inside(texel + vec2<i32>(2, 0)) { textureStore(output, texel + vec2<i32>(2, 0), c2); }
        if lx + 3u >= sx0 && lx + 3u < sx1 && texel_inside(texel + vec2<i32>(3, 0)) { textureStore(output, texel + vec2<i32>(3, 0), c3); }
        return;
    }
    if texel_inside(texel) { textureStore(output, texel, c0); }
    if texel_inside(texel + vec2<i32>(1, 0)) { textureStore(output, texel + vec2<i32>(1, 0), c1); }
    if texel_inside(texel + vec2<i32>(2, 0)) { textureStore(output, texel + vec2<i32>(2, 0), c2); }
    if texel_inside(texel + vec2<i32>(3, 0)) { textureStore(output, texel + vec2<i32>(3, 0), c3); }
}
