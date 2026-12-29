struct Params {
    extent: vec2<u32>, origin: vec2<u32>,
    count: u32, mode: u32, fresh: u32, uniform_stroke: u32,
    opacity: f32, gray: f32, enclosed: u32, output_offset: u32,
    gradient_points: vec4<f32>, gradient: vec4<f32>,
}
struct Contacts { values: array<Dab,64> }
struct Output { rect: vec4<u32>, info: vec4<u32>, values: array<atomic<u32>> }
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<uniform> contacts: Contacts;
@group(0) @binding(2) var<storage, read_write> footprint: array<f32>;
@group(0) @binding(3) var<storage, read_write> output: Output;
@group(0) @binding(8) var<uniform> style: Style;
struct GradientRecords {values:array<vec4<f32>,65>}
@group(0) @binding(9) var<uniform> gradient_records:GradientRecords;
fn gradient_record(base:u32,index:u32)->vec4<f32>{return gradient_records.values[index];}

@compute @workgroup_size(64)
fn paint(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= 64u || id.y >= 256u { return; }
    var origin = params.origin;
    var output_offset = params.output_offset;
    if params.fresh == 2u {
        let base_i = id.z * 3u;
        origin = vec2<u32>(bitcast<u32>(footprint[base_i]), bitcast<u32>(footprint[base_i + 1u])) * 256u;
        output_offset = params.output_offset + bitcast<u32>(footprint[base_i + 2u]) * 16384u;
    }
    let start = origin + vec2<u32>(id.x * 4u, id.y);
    var packed = 0u;
    if start.y < params.extent.y && start.x < params.extent.x {
        for (var sample = 0u; sample < 4u; sample++) {
            let pixel = start + vec2<u32>(sample, 0u);
            if pixel.x >= params.extent.x { continue; }
            let p = vec2<f32>(pixel) + .5;
            let index = id.y * 256u + id.x * 4u + sample;
            var base = before_at(p);
            if params.gradient.z > .5 { base = 1. - base; }
            var value = 0.;
            if params.fresh == 0u { value = footprint[index]; }
            let flowing = params.uniform_stroke == 0u;
            let field = contact_field(p);
            var held = 0.;
            for (var i = 0u; i < params.count; i++) {
                let d = contacts.values[i];
                let coverage = brush_footprint(d, p, field);
                let alpha = max(brush_alpha(d, coverage), select(0., held, joins_contact(d)));
                held = alpha;
                if i + 1u < params.count && joins_contact(contacts.values[i + 1u]) { continue; }
                if flowing {
                    value += (1. - value) * alpha;
                } else { value = max(value, alpha); }
            }
            var gray = params.gray;
            var gradient_alpha = 1.;
            if params.gradient.x > 0. {
                let t = gradient_shape(p - params.gradient_points.xy, params.gradient_points.zw - params.gradient_points.xy, u32(params.gradient.x) - 1u, params.gradient.y > .5);
                let sample_g = gradient_scalar(0u, t, p);
                gradient_alpha = sample_g.y;
                gray = select(0., sample_g.x / max(sample_g.y, 1.e-30), sample_g.y > 0.);
            }
            if params.enclosed == 1u {
                let area = enclosed_at(p) * gradient_alpha;
                value = max(value, area);
            }
            if params.fresh < 2u { footprint[index] = value; }
            var covered = value;
            if params.enclosed == 3u || params.enclosed == 4u {
                covered = max(covered, enclosed_at(p));
                if params.enclosed == 4u {
                    covered = select(0., 1., covered > .5);
                }
            }
            var result = covered;
            if params.mode == 2u { result = mix(base, gray, covered * params.opacity); }
            if params.mode == 0u { result = base + (1. - base) * covered * params.opacity; }
            if params.mode == 1u { result = base * (1. - covered * params.opacity); }
            packed |= u32(round(clamp(result, 0., 1.) * 255.)) << (sample * 8u);
        }
    }
    atomicStore(&output.values[output_offset + id.y * 64u + id.x], packed);
}

var<workgroup> bounds_values: array<vec4<u32>, 64>;
var<workgroup> bounds_flags: array<u32, 64>;
@compute @workgroup_size(64)
fn bounds(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let page_count = output.rect.x;
    let page_idx = params.origin.x + wid.x;
    let row = wid.y;
    let entry = page_idx * 8u;
    var rect = vec4<u32>(params.extent, 0u, 0u);
    var flags = 0u;
    if page_idx < page_count && row < 256u {
        let slot = atomicLoad(&output.values[entry + 7u]);
        let word = enclosed.values[output.rect.y + slot * 16384u + row * 64u + lane];
        atomicStore(&output.values[page_count * 8u + page_idx * 16384u + row * 64u + lane], word);
        let x0 = atomicLoad(&output.values[entry + 5u]) * 256u + lane * 4u;
        let y = atomicLoad(&output.values[entry + 6u]) * 256u + row;
        if y < params.extent.y && x0 < params.extent.x {
            let valid = min(params.extent.x - x0, 4u);
            let valid_mask = select((1u << (valid * 8u)) - 1u, 0xffffffffu, valid == 4u);
            var original = 0u;
            for (var i = 0u; i < valid; i++) {
                var bv = before_at(vec2<f32>(f32(x0 + i) + .5, f32(y) + .5));
                if params.gradient.z > .5 { bv = 1. - bv; }
                original |= u32(floor(clamp(bv, 0., 1.) * 255. + .5)) << (i * 8u);
            }
            if original != word { flags |= 1u; }
            if word != 0u {
                rect = vec4<u32>(
                    x0 + countTrailingZeros(word) / 8u,
                    y,
                    x0 + 4u - countLeadingZeros(word) / 8u,
                    y + 1u,
                );
                flags |= 2u;
            }
            if word != (output.rect.z & valid_mask) {
                flags |= 4u;
            }
        }
    }
    bounds_values[lane] = rect;
    bounds_flags[lane] = flags;
    workgroupBarrier();
    for (var step = 32u; step > 0u; step /= 2u) {
        if lane < step {
            let a = bounds_values[lane];
            let b = bounds_values[lane + step];
            bounds_values[lane] = vec4<u32>(min(a.xy, b.xy), max(a.zw, b.zw));
            bounds_flags[lane] |= bounds_flags[lane + step];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let all_flags = bounds_flags[0];
        if all_flags != 0u {
            atomicOr(&output.values[entry + 4u], all_flags);
        }
        if (all_flags & 2u) != 0u {
            let area = bounds_values[0];
            atomicMin(&output.values[entry], area.x);
            atomicMin(&output.values[entry + 1u], area.y);
            atomicMax(&output.values[entry + 2u], area.z);
            atomicMax(&output.values[entry + 3u], area.w);
        }
    }
}

@compute @workgroup_size(64)
fn resolve_base(@builtin(global_invocation_id) id: vec3<u32>) {
    let stride = (params.extent.x + 3u) / 4u;
    if id.x >= stride || id.y >= params.extent.y { return; }
    let inv = params.gradient_points;
    let inv_t = params.gradient.xy;
    var packed = 0u;
    for (var i = 0u; i < 4u; i++) {
        let x = id.x * 4u + i;
        if x >= params.extent.x { break; }
        let p = vec2<f32>(f32(x) + .5, f32(id.y) + .5);
        let local = vec2<f32>(dot(inv.xz, p), dot(inv.yw, p)) + inv_t;
        var covered = 0.;
        if params.mode != 0u {
            let q = local - .5;
            let b = vec2<i32>(floor(q));
            let f = fract(q);
            covered = mix(
                mix(before_pixel(b), before_pixel(b + vec2<i32>(1, 0)), f.x),
                mix(before_pixel(b + vec2<i32>(0, 1)), before_pixel(b + vec2<i32>(1, 1)), f.x),
                f.y,
            );
        } else {
            covered = before_pixel(vec2<i32>(floor(local)));
        }
        let v = select(covered, 1. - covered, params.fresh != 0u);
        packed |= min(255u, u32(floor(clamp(v, 0., 1.) * 255. + .5))) << (i * 8u);
    }
    atomicStore(&output.values[id.y * stride + id.x], packed);
}
