struct Pass {
    inverse_target: vec2<f32>,
    half_texel: vec2<f32>,
    offset: f32,
    turns: f32,
    surface_uv: vec2<f32>,
    reprojection: mat3x2<f32>,
    uv_origin: vec2<f32>,
    bodies: array<vec4<f32>, 6>,
    paper_x: vec4<f32>,
    paper_y: vec4<f32>,
    sample_map: vec4<f32>,
    mirror: vec4<f32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(2) var<uniform> pass_data: Pass;
@group(1) @binding(0) var chrome_tex: texture_2d<f32>;
@group(1) @binding(1) var contrast_body: texture_2d_array<f32>;

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.);
}

fn tap(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(source, linear, uv, 0.);
}

fn upsample(uv: vec2<f32>) -> vec4<f32> {
    let h = pass_data.half_texel * pass_data.offset;
    var sum = tap(uv + vec2<f32>(-2. * h.x, 0.));
    sum += tap(uv + vec2<f32>(-h.x, h.y)) * 2.;
    sum += tap(uv + vec2<f32>(0., 2. * h.y));
    sum += tap(uv + vec2<f32>(h.x, h.y)) * 2.;
    sum += tap(uv + vec2<f32>(2. * h.x, 0.));
    sum += tap(uv + vec2<f32>(h.x, -h.y)) * 2.;
    sum += tap(uv + vec2<f32>(0., -2. * h.y));
    sum += tap(uv + vec2<f32>(-h.x, -h.y)) * 2.;
    return sum / 12.;
}

@fragment
fn down(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = position.xy * pass_data.inverse_target;
    let h = pass_data.half_texel * pass_data.offset;
    var sum = tap(uv) * 4.;
    sum += tap(uv - h);
    sum += tap(uv + h);
    sum += tap(uv + vec2<f32>(h.x, -h.y));
    sum += tap(uv - vec2<f32>(h.x, -h.y));
    return sum / 8.;
}

@fragment
fn up(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return upsample((position.xy + pass_data.uv_origin) * pass_data.inverse_target);
}

fn dither_backdrop(rgb: vec3<f32>, position: vec2<f32>) -> vec3<f32> {
    if !OUTPUT_8BIT { return rgb; }
    let noise = ign_dither(position) / 255.;
    let interior = vec3<bool>((rgb.r > 0. && rgb.r < 1.), (rgb.g > 0. && rgb.g < 1.), (rgb.b > 0. && rgb.b < 1.));
    var step = vec3<f32>(1.);
    if OUTPUT_SRGB { step = max(vec3<f32>(1. / 12.92), 1.8 * sqrt(rgb) + .5 * rgb - .025); }
    return select(rgb, clamp(rgb + noise * step, vec3<f32>(0.), vec3<f32>(1.)), interior);
}

fn chrome_rgb(srgb: vec3<f32>) -> vec3<f32> {
    if !OUTPUT_SRGB && !OUTPUT_P3 { return srgb; }
    let linear_rgb = view_ui_rgb(srgb_code_decode(srgb));
    if OUTPUT_SRGB { return linear_rgb; }
    return sdr_encode(clamp(linear_rgb, vec3<f32>(0.), vec3<f32>(1.)), 0u);
}

fn chrome_texel(p: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
    switch u32(pass_data.turns) % 4u {
        case 1u: { return vec2<i32>(p.y, size.y - 1 - p.x); }
        case 2u: { return vec2<i32>(size.x - 1 - p.x, size.y - 1 - p.y); }
        case 3u: { return vec2<i32>(size.x - 1 - p.y, p.x); }
        default: { return p; }
    }
}

@fragment
fn fill(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let blurred = tap(pass_data.reprojection * vec3<f32>(position.xy, 1.) * pass_data.surface_uv);
    return vec4<f32>(dither_backdrop(blurred.rgb / max(blurred.a, 1e-4), position.xy), 1.);
}

@fragment
fn fill_chrome(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(chrome_tex));
    let texel = chrome_texel(vec2<i32>(position.xy), size);
    var sample = vec4<f32>(0.);
    if all(texel >= vec2<i32>(0)) && all(texel < size) {
        sample = textureLoad(chrome_tex, texel, 0);
    }
    if sample.a >= 1. {
        return vec4<f32>(chrome_rgb(sample.rgb), 1.);
    }
    let blurred = tap(pass_data.reprojection * vec3<f32>(position.xy, 1.) * pass_data.surface_uv);
    var rgb = blurred.rgb / max(blurred.a, 1e-4);
    if sample.a > 0. {
        let fg = chrome_rgb(sample.rgb / sample.a) * sample.a;
        rgb = fg + rgb * (1. - sample.a);
    }
    return vec4<f32>(dither_backdrop(rgb, vec2<f32>(texel)), 1.);
}

struct Region {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) radii: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) clip_rect: vec4<f32>,
    @location(4) @interpolate(flat) clip_radii: vec4<f32>,
};

struct ContrastRegion {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) radii: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) contrast: vec4<f32>,
    @location(4) @interpolate(flat) contrast_options: vec4<f32>,
    @location(5) @interpolate(flat) direction: f32,
    @location(6) paper_t: vec2<f32>,
    @location(7) @interpolate(flat) clip_rect: vec4<f32>,
    @location(8) @interpolate(flat) clip_radii: vec4<f32>,
};

const CONTRAST_TAP_STRIDE: f32 = 8.0;

fn backdrop_uv(p: vec2<f32>) -> vec2<f32> {
    return pass_data.reprojection * vec3<f32>(p, 1.) * pass_data.surface_uv;
}

fn backdrop_linear_srgb(rgb: vec3<f32>) -> vec3<f32> {
    if OUTPUT_PQ {
        return view_bt2020_srgb(vec3<f32>(hdr_sdr_pq_decode(rgb.r), hdr_sdr_pq_decode(rgb.g), hdr_sdr_pq_decode(rgb.b)) / 203.);
    }
    if OUTPUT_LINEAR { return view_ui_srgb(rgb / OUTPUT_WHITE_SCALE); }
    return view_ui_srgb(sdr_decode(rgb, 0u));
}

fn backdrop_from_linear_srgb(linear_rgb: vec3<f32>) -> vec3<f32> {
    if OUTPUT_PQ {
        let nits = max(view_srgb_bt2020(linear_rgb) * 203., vec3<f32>(0.));
        return vec3<f32>(hdr_sdr_pq_encode(nits.r), hdr_sdr_pq_encode(nits.g), hdr_sdr_pq_encode(nits.b));
    }
    let rgb = view_ui_rgb(linear_rgb);
    if OUTPUT_LINEAR { return rgb * OUTPUT_WHITE_SCALE; }
    return sdr_encode(clamp(rgb, vec3<f32>(0.), vec3<f32>(1.)), 0u);
}

fn contrast_direction(bounds: vec4<f32>, probe: vec4<f32>, radii: vec4<f32>, shape: vec4<f32>, rule: vec4<f32>, options: vec4<f32>) -> f32 {
    let fixed = glass_contrast_fixed_direction(rule, options.y);
    if fixed != 0. || rule.w == 0. {
        return fixed;
    }
    let has_probe = probe.z > 0. && probe.w > 0.;
    let box_rect = select(bounds, probe, has_probe);
    let size = max(box_rect.zw, vec2<f32>(1.));
    let grid = select(vec2<f32>(16., 8.), vec2<f32>(8., 16.), (u32(pass_data.turns) & 1u) == 1u);
    let counts = clamp(ceil(size / CONTRAST_TAP_STRIDE), vec2<f32>(1.), grid);
    let limit = glass_contrast_limit(rule, options.w);
    var spread = glass_contrast_spread();
    for (var row = 0.; row < counts.y; row += 1.) {
        for (var column = 0.; column < counts.x; column += 1.) {
            let p = box_rect.xy + (vec2<f32>(column, row) + .5) / counts * size;
            var cov = 1.;
            if shape.x < 0.5 {
                if !has_probe {
                    cov = region_coverage(p, bounds, radii, shape);
                }
            } else {
                cov = convex_coverage(p, box_rect, radii, shape.x);
            }
            if cov < 1. {
                continue;
            }
            let blurred = tap(backdrop_uv(p));
            let lightness = dot(glass_contrast_roots(backdrop_linear_srgb(blurred.rgb / max(blurred.a, 1e-4))), GLASS_CONTRAST_L);
            let resting = glass_contrast_resting(lightness, rule);
            let settled = glass_contrast_settled(resting, rule, limit);
            if settled != 0.0 {
                return settled;
            }
            spread = glass_contrast_include(spread, resting);
        }
    }
    return glass_contrast_direction(spread, rule, limit);
}

fn region_pixel(index: u32, area: vec4<f32>) -> vec2<f32> {
    let quad = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let c = vec2<f32>(f32(quad[index] & 1u), f32((quad[index] >> 1u) & 1u));
    return area.xy + c * area.zw;
}

fn region_position(index: u32, area: vec4<f32>) -> vec4<f32> {
    let pixel = region_pixel(index, area) * pass_data.mirror.xy + pass_data.mirror.zw + vec2<f32>(pass_data.sample_map.y);
    return vec4<f32>(pixel * pass_data.inverse_target * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.);
}

@vertex
fn region_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) radii: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(6) clip_rect: vec4<f32>,
    @location(7) clip_radii: vec4<f32>,
    @location(8) area: vec4<f32>,
) -> Region {
    return Region(region_position(index, area), bounds, radii, shape, clip_rect, clip_radii);
}

@vertex
fn region_contrast_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) radii: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(3) contrast: vec4<f32>,
    @location(4) contrast_options: vec4<f32>,
    @location(5) probe: vec4<f32>,
    @location(6) clip_rect: vec4<f32>,
    @location(7) clip_radii: vec4<f32>,
    @location(8) area: vec4<f32>,
) -> ContrastRegion {
    var options = contrast_options;
    var direction = contrast_direction(bounds, probe, radii, shape, contrast, options);
    var paper_t = vec2<f32>(0.0);
    if options.y > 2.5 && options.y < 3.5 {
        let half = vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w);
        let t00 = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(area.xy, 1.0), pass_data.paper_x, pass_data.paper_y);
        let t10 = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(area.xy + vec2<f32>(area.z, 0.0), 1.0), pass_data.paper_x, pass_data.paper_y);
        let t01 = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(area.xy + vec2<f32>(0.0, area.w), 1.0), pass_data.paper_x, pass_data.paper_y);
        let t11 = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(area.xy + area.zw, 1.0), pass_data.paper_x, pass_data.paper_y);
        let state = glass_contrast_paper_quad_state(t00, t10, t01, t11, half);
        if state == 0 {
            options.y = 2.0;
        } else if state == 2 {
            options.y = 1.0;
            options.z = 0.0;
            direction = 0.0;
        } else {
            let pixel = region_pixel(index, area);
            paper_t = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(pixel, 1.0), pass_data.paper_x, pass_data.paper_y);
        }
    }
    return ContrastRegion(region_position(index, area), bounds, radii, shape, contrast, options, direction, paper_t, clip_rect, clip_radii);
}

fn superellipse(v: vec2<f32>, n: f32) -> f32 {
    let a = abs(v);
    return pow(pow(a.x, n) + pow(a.y, n), 1. / n);
}

fn convex_coverage(p: vec2<f32>, bounds: vec4<f32>, radii: vec4<f32>, n: f32) -> f32 {
    let half = bounds.zw * .5;
    let q = p - (bounds.xy + half);
    let r = max(select(select(radii.w, radii.z, q.x > 0.), select(radii.x, radii.y, q.x > 0.), q.y < 0.), 0.);
    let d = abs(q) - half + vec2<f32>(r);
    var distance = max(d.x, d.y) - r;
    if d.x > 0. && d.y > 0. {
        distance = select(length(d), (superellipse(d / r, n) - 1.) * r, r > 0.);
    }
    return clamp(.5 - distance, 0., 1.);
}

fn concave_coverage(p: vec2<f32>, corner: vec2<f32>, radius: f32, n: f32) -> f32 {
    if radius >= 0. {
        return 1.;
    }
    let r = -radius;
    return clamp(.5 + (superellipse((p - corner) / r, n) - 1.) * r, 0., 1.);
}

fn arc_coverage(p: vec2<f32>, arc: vec4<f32>, shape: vec4<f32>) -> f32 {
    let v = p - arc.xy;
    let r_mid = arc.z;
    let half_w = arc.w;
    var d = abs(length(v) - r_mid) - half_w;
    if shape.w < 6.2831853 - 1e-4 {
        let mid = shape.z + shape.w * 0.5;
        let half_sweep = shape.w * 0.5;
        let cm = cos(mid);
        let sm = sin(mid);
        let sc = vec2<f32>(cos(half_sweep), sin(half_sweep));
        let q = vec2<f32>(v.x * cm + v.y * sm, abs(-v.x * sm + v.y * cm));
        let cross_val = sc.x * q.y - sc.y * q.x;
        if shape.x > -0.25 {
            let cap_d = length(q - sc * r_mid) - half_w;
            d = select(cap_d, abs(length(q) - r_mid) - half_w, cross_val < 0.0);
        } else if cross_val <= 0.0 {
            d = max(abs(length(q) - r_mid) - half_w, cross_val);
        } else {
            let radial = clamp(dot(q, sc), max(r_mid - half_w, 0.0), r_mid + half_w);
            d = length(q - sc * radial);
        }
    }
    return select(clamp(1.0 - (d + half_w), 0.0, 1.0) * (2.0 * half_w), clamp(0.5 - d, 0.0, 1.0), half_w >= 0.5);
}

fn clip_coverage(p: vec2<f32>, clip_rect: vec4<f32>, clip_radii: vec4<f32>) -> f32 {
    if clip_rect.z <= 0. || clip_rect.w <= 0. {
        return 1.;
    }
    return convex_coverage(p, clip_rect, clip_radii, 4.);
}

fn color_bubble_coverage(p: vec2<f32>, bounds: vec4<f32>, radii: vec4<f32>, axis: vec2<f32>) -> f32 {
    let center = bounds.xy + bounds.zw * .5 - axis * ((radii.y + radii.z - radii.x) * .5);
    let v = p - center;
    let q = vec2<f32>(dot(v, vec2<f32>(axis.y, -axis.x)), dot(v, axis));
    let angle = clamp(atan2(max(q.y, 0.), q.x), radii.w, 3.14159265 - radii.w);
    let arc_distance = length(q - vec2<f32>(cos(angle), sin(angle)) * radii.y) - radii.z;
    let distance = min(arc_distance, length(q) - radii.x);
    return clamp(.5 - distance, 0., 1.);
}

fn region_coverage(p: vec2<f32>, b: vec4<f32>, radii: vec4<f32>, shape: vec4<f32>) -> f32 {
    let n = shape.x;
    var coverage: f32;
    if n <= -2. {
        let points=array<vec2<f32>,3>(radii.xy,radii.zw,shape.zw);
        let flags=u32(round((-n-2.)*8.));
        coverage=1.;
        for (var i=0u;i<3u;i++) {
            let a=points[i];let edge=points[(i+1u)%3u]-a;let v=p-a;
            let distance=(edge.x*v.y-edge.y*v.x)/max(length(edge),0.0001);
            if (flags&(1u<<i))==0u {if distance< -0.0001 {coverage=0.;}}
            else {
                let along=clamp(dot(v,edge)/max(dot(edge,edge),0.00000001),0.,1.);
                let boundary=length(v-along*edge)*select(-1.,1.,distance>=0.);
                coverage=min(coverage,clamp(.5+boundary,0.,1.));
            }
        }
    } else if n == -1. {
        coverage = color_bubble_coverage(p, b, radii, shape.zw);
    } else if n > -0.75 && n < 0.5 {
        coverage = arc_coverage(p, radii, shape);
    } else {
        coverage = rounded_coverage(p, b, radii, n);
    }
    return coverage;
}

fn rounded_coverage(p: vec2<f32>, b: vec4<f32>, radii: vec4<f32>, n: f32) -> f32 {
    return convex_coverage(p, b, radii, n)
        * concave_coverage(p, b.xy, radii.x, n)
        * concave_coverage(p, b.xy + vec2<f32>(b.z, 0.), radii.y, n)
        * concave_coverage(p, b.xy + b.zw, radii.z, n)
        * concave_coverage(p, b.xy + vec2<f32>(0., b.w), radii.w, n);
}

@fragment
fn region_fragment(in: Region) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii);
    let blurred = tap(backdrop_uv(p));
    let color = dither_backdrop(blurred.rgb / max(blurred.a, 1e-4), p);
    return vec4<f32>(color, 1.) * coverage * in.shape.y;
}

fn contrast_output(blurred: vec4<f32>, rule: vec4<f32>, options: vec4<f32>, direction: f32, step_weight: f32) -> vec3<f32> {
    let backdrop = backdrop_linear_srgb(blurred.rgb / max(blurred.a, 1e-4));
    return backdrop_from_linear_srgb(glass_contrast_body(backdrop, rule, options.x, options.z, direction, step_weight, glass_contrast_limit(rule, options.w)));
}

@fragment
fn region_contrast_fragment(in: ContrastRegion) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii);
    let uv = backdrop_uv(p);
    var rgb: vec3<f32>;
    if in.contrast_options.y > 3.5 {
        let body = textureSampleLevel(contrast_body, linear, uv, i32(round(in.contrast_options.y - 4.)), 0.);
        rgb = body.rgb / max(body.a, 1e-4);
    } else {
        var step_weight = 1.0;
        if in.contrast_options.y > 2.5 {
            step_weight = glass_contrast_surround_weight_t(in.paper_t, vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w));
        }
        rgb = contrast_output(tap(uv), in.contrast, in.contrast_options, in.direction, step_weight);
    }
    return vec4<f32>(dither_backdrop(rgb, p), 1.) * coverage * in.shape.y;
}

struct BlurAndBodies {
    @location(0) blurred: vec4<f32>,
    @location(1) first: vec4<f32>,
    @location(2) second: vec4<f32>,
    @location(3) third: vec4<f32>,
};

fn contrast_body_of(blurred: vec4<f32>, slot: u32, pixel: vec2<f32>) -> vec4<f32> {
    let rule = pass_data.bodies[2u * slot];
    let options = pass_data.bodies[2u * slot + 1u];
    if options.y < 0.5 {
        return vec4<f32>(0.);
    }
    let direction = glass_contrast_fixed_direction(rule, options.y);
    var step_weight = 1.0;
    if options.y > 2.5 {
        let pt = glass_contrast_paper_t(pixel, pass_data.paper_x, pass_data.paper_y);
        step_weight = glass_contrast_surround_weight_t(pt, vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w));
    }
    return vec4<f32>(contrast_output(blurred, rule, options, direction, step_weight) * blurred.a, blurred.a);
}

@fragment
fn up_bodies(@builtin(position) position: vec4<f32>) -> BlurAndBodies {
    let blurred = upsample((position.xy + pass_data.uv_origin) * pass_data.inverse_target);
    let pixel = position.xy * 4.0;
    return BlurAndBodies(blurred, contrast_body_of(blurred, 0u, pixel), contrast_body_of(blurred, 1u, pixel), contrast_body_of(blurred, 2u, pixel));
}

struct Fallback {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) radii: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) clip_rect: vec4<f32>,
    @location(5) @interpolate(flat) clip_radii: vec4<f32>,
};

@vertex
fn fallback_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) radii: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(6) clip_rect: vec4<f32>,
    @location(7) clip_radii: vec4<f32>,
    @location(8) color: vec4<f32>,
    @location(9) target_size: vec4<f32>,
) -> Fallback {
    let quad = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let c = vec2<f32>(f32(quad[index] & 1u), f32((quad[index] >> 1u) & 1u));
    let pixel = bounds.xy - vec2<f32>(1.) + c * (bounds.zw + vec2<f32>(2.));
    var out: Fallback;
    out.position = vec4<f32>(pixel * target_size.xy * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.);
    out.bounds = bounds;
    out.radii = radii;
    out.shape = shape;
    out.color = color;
    out.clip_rect = clip_rect;
    out.clip_radii = clip_radii;
    return out;
}

@fragment
fn fallback_fragment(in: Fallback) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii) * in.shape.y;
    return vec4<f32>(backdrop_from_linear_srgb(sdr_decode(in.color.rgb, 0u)), 1.) * in.color.a * coverage;
}

fn target_pixel(pos: vec2<f32>) -> vec2<f32> {
    let p = pos * pass_data.sample_map.x - vec2<f32>(pass_data.sample_map.y);
    let extent = pass_data.sample_map.zw;
    return clamp(extent - abs(extent - abs(p)), vec2<f32>(0.), extent);
}

fn logical_chrome_uv(phys: vec2<f32>, tex_size: vec2<f32>) -> vec2<f32> {
    let extent = pass_data.sample_map.zw;
    let m = clamp(extent - abs(extent - abs(phys)), vec2<f32>(0.), extent);
    var log_p: vec2<f32>;
    var log_extent: vec2<f32>;
    switch u32(pass_data.turns) % 4u {
        case 1u: { log_p = vec2<f32>(m.y, extent.x - m.x); log_extent = extent.yx; }
        case 2u: { log_p = extent - m; log_extent = extent; }
        case 3u: { log_p = vec2<f32>(extent.y - m.y, m.x); log_extent = extent.yx; }
        default: { log_p = m; log_extent = extent; }
    }
    return clamp(log_p, vec2<f32>(0.5), max(log_extent - vec2<f32>(0.5), vec2<f32>(0.5))) / tex_size;
}

@fragment
fn chrome_quarter(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let phys = position.xy * pass_data.sample_map.x - vec2<f32>(pass_data.sample_map.y);
    let tex_size = vec2<f32>(textureDimensions(chrome_tex));
    var sum = textureSampleLevel(chrome_tex, linear, logical_chrome_uv(phys + vec2<f32>(-1., -1.), tex_size), 0.);
    sum += textureSampleLevel(chrome_tex, linear, logical_chrome_uv(phys + vec2<f32>(1., -1.), tex_size), 0.);
    sum += textureSampleLevel(chrome_tex, linear, logical_chrome_uv(phys + vec2<f32>(-1., 1.), tex_size), 0.);
    sum += textureSampleLevel(chrome_tex, linear, logical_chrome_uv(phys + vec2<f32>(1., 1.), tex_size), 0.);
    let sample = sum * 0.25;
    if sample.a <= 1e-5 { return vec4<f32>(0.); }
    let rgb = sample.rgb / sample.a;
    let encoded = select(
        backdrop_from_linear_srgb(sdr_decode(rgb, 0u)),
        rgb,
        !OUTPUT_SRGB && !OUTPUT_P3 && !OUTPUT_LINEAR && !OUTPUT_PQ,
    );
    return vec4<f32>(encoded * sample.a, sample.a);
}

@fragment
fn fill_quarter(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let blurred = tap(backdrop_uv(target_pixel(position.xy)));
    return vec4<f32>(blurred.rgb / max(blurred.a, 1e-4), 1.);
}

@fragment
fn region_fragment_quarter(in: Region) -> @location(0) vec4<f32> {
    let p = target_pixel(in.position.xy);
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii);
    let blurred = tap(backdrop_uv(p));
    return vec4<f32>(blurred.rgb / max(blurred.a, 1e-4), 1.) * coverage * in.shape.y;
}

@fragment
fn region_contrast_fragment_quarter(in: ContrastRegion) -> @location(0) vec4<f32> {
    let p = target_pixel(in.position.xy);
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii);
    let uv = backdrop_uv(p);
    var rgb: vec3<f32>;
    if in.contrast_options.y > 3.5 {
        let body = textureSampleLevel(contrast_body, linear, uv, i32(round(in.contrast_options.y - 4.)), 0.);
        rgb = body.rgb / max(body.a, 1e-4);
    } else {
        var step_weight = 1.0;
        if in.contrast_options.y > 2.5 {
            let pt = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(p, 1.0), pass_data.paper_x, pass_data.paper_y);
            step_weight = glass_contrast_surround_weight_t(pt, vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w));
        }
        rgb = contrast_output(tap(uv), in.contrast, in.contrast_options, in.direction, step_weight);
    }
    return vec4<f32>(rgb, 1.) * coverage * in.shape.y;
}
