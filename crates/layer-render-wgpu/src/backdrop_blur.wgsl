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
    held_paper_x: array<vec4<f32>, 4>,
    held_paper_y: array<vec4<f32>, 4>,
    held_paper_weights: vec4<f32>,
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
    @location(5) @interpolate(flat) clip_shape: u32,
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
    @location(9) @interpolate(flat) clip_shape: u32,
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
                cov = convex_coverage(p, box_rect, radii, shape.x <= 2.5);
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
    @location(8) clip_shape: u32,
    @location(9) area: vec4<f32>,
) -> Region {
    return Region(region_position(index, area), bounds, radii, shape, clip_rect, clip_radii, clip_shape);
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
    @location(8) clip_shape: u32,
    @location(9) area: vec4<f32>,
) -> ContrastRegion {
    var options = contrast_options;
    var direction = contrast_direction(bounds, probe, radii, shape, contrast, options);
    var paper_t = vec2<f32>(0.0);
    if options.y > 2.5 && options.y < 3.5 {
        let w = pass_data.held_paper_weights;
        if w.x + w.y + w.z + w.w <= 0.0 {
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
        } else {
            let pixel = region_pixel(index, area);
            paper_t = glass_contrast_paper_t(pass_data.reprojection * vec3<f32>(pixel, 1.0), pass_data.paper_x, pass_data.paper_y);
        }
    }
    return ContrastRegion(region_position(index, area), bounds, radii, shape, contrast, options, direction, paper_t, clip_rect, clip_radii, clip_shape);
}

fn corner_norm(v: vec2<f32>, is_circle: bool) -> f32 {
    return select(pnl_norm(v), length(v), is_circle);
}

fn convex_coverage(p: vec2<f32>, bounds: vec4<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let half = bounds.zw * .5;
    let q = p - (bounds.xy + half);
    let r = max(select(select(radii.w, radii.z, q.x > 0.), select(radii.x, radii.y, q.x > 0.), q.y < 0.), 0.);
    let d = abs(q) - half + vec2<f32>(r);
    var distance = max(d.x, d.y) - r;
    if d.x > 0. && d.y > 0. {
        distance = select(length(d), corner_norm(d, is_circle) - r, r > 0.);
    }
    return clamp(.5 - distance, 0., 1.);
}

fn concave_coverage(p: vec2<f32>, corner: vec2<f32>, radius: f32, is_circle: bool) -> f32 {
    if radius >= 0. {
        return 1.;
    }
    let r = -radius;
    return clamp(.5 + corner_norm(p - corner, is_circle) - r, 0., 1.);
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

const CLIP_SHAPE_SQUIRCLE: u32 = 0u;
const CLIP_SHAPE_SUPERELLIPSE: u32 = 2u;

fn clip_coverage(p: vec2<f32>, clip_rect: vec4<f32>, clip_radii: vec4<f32>, clip_shape: u32) -> f32 {
    if clip_rect.z <= 0. || clip_rect.w <= 0. {
        return 1.;
    }
    switch clip_shape {
        case CLIP_SHAPE_SUPERELLIPSE: {
            return superellipse_coverage(p, clip_rect);
        }
        default: {
            return convex_coverage(p, clip_rect, clip_radii, false);
        }
    }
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

fn superellipse_coverage(p: vec2<f32>, b: vec4<f32>) -> f32 {
    let hs = max(b.zw * 0.5, vec2<f32>(1e-4));
    return clamp(0.5 - superellipse_sdf(p - (b.xy + hs), hs), 0.0, 1.0);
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
    } else if n < -1.0 && n > -1.25 {
        coverage = superellipse_coverage(p, b);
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
    let is_circle = n <= 2.5;
    return convex_coverage(p, b, radii, is_circle)
        * concave_coverage(p, b.xy, radii.x, is_circle)
        * concave_coverage(p, b.xy + vec2<f32>(b.z, 0.), radii.y, is_circle)
        * concave_coverage(p, b.xy + b.zw, radii.z, is_circle)
        * concave_coverage(p, b.xy + vec2<f32>(0., b.w), radii.w, is_circle);
}

@fragment
fn region_fragment(in: Region) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii, in.clip_shape);
    let blurred = tap(backdrop_uv(p));
    let color = dither_backdrop(blurred.rgb / max(blurred.a, 1e-4), p);
    return vec4<f32>(color, 1.) * coverage * in.shape.y;
}

fn contrast_output(blurred: vec4<f32>, rule: vec4<f32>, options: vec4<f32>, direction: f32, step_weight: f32) -> vec3<f32> {
    let backdrop = backdrop_linear_srgb(blurred.rgb / max(blurred.a, 1e-4));
    return backdrop_from_linear_srgb(glass_contrast_body(backdrop, rule, options.x, options.z, direction, step_weight, glass_contrast_limit(rule, options.w)));
}

fn surround_step_weight_blended(p: vec2<f32>, pt: vec2<f32>, reproject: bool) -> f32 {
    let weights = pass_data.held_paper_weights;
    let held_sum = weights.x + weights.y + weights.z + weights.w;
    if held_sum <= 0.0 {
        return glass_contrast_surround_weight_t(pt, vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w));
    }
    let pixel = select(p, pass_data.reprojection * vec3<f32>(p, 1.0), reproject);
    var w = max(1.0 - held_sum, 0.0) * glass_contrast_surround_weight_t(pt, vec2<f32>(pass_data.paper_x.w, pass_data.paper_y.w));
    for (var i = 0u; i < 4u; i += 1u) {
        let wi = weights[i];
        if wi > 0.0 {
            let hx = pass_data.held_paper_x[i];
            let hy = pass_data.held_paper_y[i];
            let held_pt = glass_contrast_paper_t(pixel, hx, hy);
            w += wi * glass_contrast_surround_weight_t(held_pt, vec2<f32>(hx.w, hy.w));
        }
    }
    return w;
}

@fragment
fn region_contrast_fragment(in: ContrastRegion) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii, in.clip_shape);
    let uv = backdrop_uv(p);
    var rgb: vec3<f32>;
    if in.contrast_options.y > 3.5 {
        let body = textureSampleLevel(contrast_body, linear, uv, i32(round(in.contrast_options.y - 4.)), 0.);
        rgb = body.rgb / max(body.a, 1e-4);
    } else {
        var step_weight = 1.0;
        if in.contrast_options.y > 2.5 {
            step_weight = surround_step_weight_blended(p, in.paper_t, true);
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
        step_weight = surround_step_weight_blended(pixel, pt, false);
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
    @location(6) @interpolate(flat) target_size: vec4<f32>,
    @location(7) @interpolate(flat) clip_shape: u32,
};

@vertex
fn fallback_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) radii: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(6) clip_rect: vec4<f32>,
    @location(7) clip_radii: vec4<f32>,
    @location(8) clip_shape: u32,
    @location(9) color: vec4<f32>,
    @location(10) target_size: vec4<f32>,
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
    out.target_size = target_size;
    out.clip_shape = clip_shape;
    return out;
}

@fragment
fn fallback_fragment(in: Fallback) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape)
        * clip_coverage(p, in.clip_rect, in.clip_radii, in.clip_shape)
        * in.shape.y;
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
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii, in.clip_shape);
    let blurred = tap(backdrop_uv(p));
    return vec4<f32>(blurred.rgb / max(blurred.a, 1e-4), 1.) * coverage * in.shape.y;
}

@fragment
fn region_contrast_fragment_quarter(in: ContrastRegion) -> @location(0) vec4<f32> {
    let p = target_pixel(in.position.xy);
    let coverage = region_coverage(p, in.bounds, in.radii, in.shape) * clip_coverage(p, in.clip_rect, in.clip_radii, in.clip_shape);
    let uv = backdrop_uv(p);
    var rgb: vec3<f32>;
    if in.contrast_options.y > 3.5 {
        let body = textureSampleLevel(contrast_body, linear, uv, i32(round(in.contrast_options.y - 4.)), 0.);
        rgb = body.rgb / max(body.a, 1e-4);
    } else {
        var step_weight = 1.0;
        if in.contrast_options.y > 2.5 {
            let pixel = pass_data.reprojection * vec3<f32>(p, 1.0);
            let pt = glass_contrast_paper_t(pixel, pass_data.paper_x, pass_data.paper_y);
            step_weight = surround_step_weight_blended(pixel, pt, false);
        }
        rgb = contrast_output(tap(uv), in.contrast, in.contrast_options, in.direction, step_weight);
    }
    return vec4<f32>(rgb, 1.) * coverage * in.shape.y;
}

struct RailGlassUniform {
    params0: vec4<f32>,
    params1: vec4<f32>,
    strip: vec4<f32>,
    blur_map: vec4<f32>,
    rail0: vec4<f32>,
    rail1: vec4<f32>,
    meta0: vec4<f32>,
    meta1: vec4<f32>,
    clip_rect0: vec4<f32>,
    clip_radii0: vec4<f32>,
    clip_rect1: vec4<f32>,
    clip_radii1: vec4<f32>,
    quad0: vec4<f32>,
    quad1: vec4<f32>,
    thumb_shape: vec4<f32>,
    clip_shapes: vec4<u32>,
};

@group(0) @binding(3) var rail_sharp: texture_2d<f32>;
@group(0) @binding(4) var<uniform> rail_u: RailGlassUniform;

const RAIL_IOR: f32 = 1.65;
const RAIL_THICK: f32 = 2.7;
const RAIL_BEZEL: f32 = 1.0;
const RAIL_SPEC: f32 = 0.6;
const RAIL_TINT: f32 = 0.13;
const RAIL_MAG: f32 = 1.45;
const RAIL_SAT: f32 = 1.1;
const RAIL_S_MAX: f32 = 0.20;
const RAIL_V_STAR: f32 = 0.05;
const RAIL_K_TEX: f32 = 0.5;
const RAIL_RIM_DL: f32 = 0.005;
const RAIL_TINT_LO: f32 = 0.42;
const RAIL_TINT_HI: f32 = 0.72;
const RAIL_LIFT: f32 = 0.05;
const RAIL_SH_SIGMA: f32 = 6.0;
const RAIL_SH_OFF: vec2<f32> = vec2<f32>(0.72, 0.96);
const RAIL_CAUSTIC: f32 = 0.10;
const RAIL_ADAPT_TAP: f32 = 8.0;
const RAIL_RAW_SRGB_VIEWS: bool = OUTPUT_SRGB && !OUTPUT_P3 && !OUTPUT_PQ;

struct RailGlassOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn rail_glass_vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> RailGlassOut {
    let quad = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let c = vec2<f32>(f32(quad[index] & 1u), f32((quad[index] >> 1u) & 1u));
    let area = select(rail_u.quad0, rail_u.quad1, instance != 0u);
    let pixel = area.xy + c * area.zw;
    return RailGlassOut(vec4<f32>(pixel * rail_u.params0.xy * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.));
}

fn rail_phys_to_logical_px(phys: vec2<f32>) -> vec2<f32> {
    let buf = rail_u.params1.xy;
    switch u32(rail_u.params0.w) % 4u {
        case 1u: { return vec2<f32>(phys.y, buf.x - phys.x); }
        case 2u: { return buf - phys; }
        case 3u: { return vec2<f32>(buf.y - phys.y, phys.x); }
        default: { return phys; }
    }
}

fn rail_logical_px_to_phys(log_px: vec2<f32>) -> vec2<f32> {
    let buf = rail_u.params1.xy;
    switch u32(rail_u.params0.w) % 4u {
        case 1u: { return vec2<f32>(buf.x - log_px.y, log_px.x); }
        case 2u: { return buf - log_px; }
        case 3u: { return vec2<f32>(log_px.y, buf.y - log_px.x); }
        default: { return log_px; }
    }
}

fn rail_to_lin(c: vec3<f32>) -> vec3<f32> {
    return mix(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, step(c, vec3<f32>(0.04045)));
}

fn rail_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return mix(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, step(x, vec3<f32>(0.0031308)));
}

fn rail_decode_sample(rgb: vec3<f32>) -> vec3<f32> {
    if OUTPUT_P3 || OUTPUT_PQ || (OUTPUT_LINEAR && !RAIL_RAW_SRGB_VIEWS) {
        return rail_to_srgb(backdrop_linear_srgb(rgb));
    }
    return rgb;
}

fn rail_encode_output(col: vec3<f32>) -> vec3<f32> {
    if RAIL_RAW_SRGB_VIEWS {
        return rail_to_lin(col);
    }
    if OUTPUT_P3 || OUTPUT_PQ || OUTPUT_LINEAR {
        return backdrop_from_linear_srgb(rail_to_lin(col));
    }
    return col;
}

fn rail_canvas_at(p: vec2<f32>) -> vec3<f32> {
    let phys = rail_logical_px_to_phys(p * rail_u.params0.z);
    let local_px = clamp(phys - rail_u.strip.xy, vec2<f32>(0.5), max(rail_u.strip.zw - vec2<f32>(0.5), vec2<f32>(0.5)));
    let sample = textureSampleLevel(rail_sharp, linear, local_px * rail_u.blur_map.xy, 0.0);
    return rail_decode_sample(sample.rgb);
}

fn rail_blurred_at(p: vec2<f32>) -> vec3<f32> {
    let phys = rail_logical_px_to_phys(p * rail_u.params0.z);
    let clamped = clamp(phys, vec2<f32>(0.0), rail_u.params1.xy);
    let sample = textureSampleLevel(source, linear, clamped * rail_u.blur_map.zw, 0.0);
    return rail_decode_sample(sample.rgb / max(sample.a, 1e-4));
}

fn rail_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn rail_cov(d: f32) -> f32 {
    return clamp(0.5 - d * rail_u.params0.z, 0.0, 1.0);
}

fn rail_sd_ell(p: vec2<f32>, r: vec2<f32>) -> f32 {
    let k0 = length(p / r);
    if k0 < 1e-4 {
        return -min(r.x, r.y);
    }
    let k1 = length(p / (r * r));
    return k0 * (k0 - 1.0) / max(k1, 1e-4);
}

fn rail_sd_rbox(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn rail_data(i: u32) -> vec4<f32> {
    return select(rail_u.rail1, rail_u.rail0, i == 0u);
}

fn rail_meta(i: u32) -> vec4<f32> {
    return select(rail_u.meta1, rail_u.meta0, i == 0u);
}

fn rail_wb(i: u32) -> f32 {
    let m = rail_meta(i);
    return select(8.0 * m.x, 2.5 * m.x, m.y > 0.5);
}

fn rail_half_w(y: f32, i: u32) -> f32 {
    let r = rail_data(i);
    let sc = rail_meta(i).x;
    let yt = r.y + 3.0 * sc;
    return mix(8.0 * sc, rail_wb(i), clamp((y - yt) / max(r.z - yt, 1e-4), 0.0, 1.0));
}

fn rail_sd_rail(p: vec2<f32>, i: u32) -> f32 {
    let r = rail_data(i);
    let sc = rail_meta(i).x;
    let wb = rail_wb(i);
    let yt = r.y + 3.0 * sc;
    let yb = r.z;
    let x = abs(p.x - r.x);
    if p.y < yt {
        return rail_sd_ell(vec2<f32>(x, p.y - yt), vec2<f32>(8.0 * sc, 4.0 * sc));
    }
    if p.y > yb {
        return rail_sd_ell(vec2<f32>(x, p.y - yb), vec2<f32>(wb, 3.0 * sc));
    }
    return x - mix(8.0 * sc, wb, clamp((p.y - yt) / max(yb - yt, 1e-4), 0.0, 1.0));
}

fn rail_n(p: vec2<f32>, i: u32) -> vec2<f32> {
    let e = 0.3;
    let g = vec2<f32>(
        rail_sd_rail(p + vec2<f32>(e, 0.0), i) - rail_sd_rail(p - vec2<f32>(e, 0.0), i),
        rail_sd_rail(p + vec2<f32>(0.0, e), i) - rail_sd_rail(p - vec2<f32>(0.0, e), i),
    );
    return g / max(length(g), 1e-5);
}

fn rail_thumb_c(i: u32) -> vec2<f32> {
    let r = rail_data(i);
    return vec2<f32>(r.x, r.w);
}

fn rail_sd_thumb(p: vec2<f32>, i: u32) -> f32 {
    let sc = rail_meta(i).x;
    return rail_sd_rbox(p - rail_thumb_c(i), rail_u.thumb_shape.xy * sc, rail_u.thumb_shape.z * sc);
}

fn rail_slope_at(x: f32) -> f32 {
    let t = 1.0 - clamp(x, 0.0, 1.0);
    let k = max(1.0 - t * t * t * t, 1e-4);
    return min(t * t * t / pow(k, 0.75), 6.0);
}

fn rail_height_at(x: f32) -> f32 {
    let t = 1.0 - clamp(x, 0.0, 1.0);
    return sqrt(sqrt(max(1.0 - t * t * t * t, 0.0)));
}

fn rail_bend(n2: vec2<f32>, s: f32, bz: f32) -> vec3<f32> {
    let x = s / max(bz, 0.25);
    let sl = rail_slope_at(x) * RAIL_THICK;
    let nn = normalize(vec3<f32>(n2 * sl, 1.0));
    let r = refract(vec3<f32>(0.0, 0.0, -1.0), nn, 1.0 / RAIL_IOR);
    let h = rail_height_at(x) * RAIL_THICK * bz;
    return vec3<f32>(r.xy * (h / max(-r.z, 0.1)), sl);
}

fn rail_tint_tone(lb: f32) -> f32 {
    return 1.0 - smoothstep(RAIL_TINT_LO, RAIL_TINT_HI, lb);
}

fn rail_surface(c: vec3<f32>, p: vec2<f32>, n2: vec2<f32>, sl: f32, out_dp: f32) -> vec3<f32> {
    let nn = normalize(vec3<f32>(n2 * sl, 1.0));
    let lb = rail_luma(rail_blurred_at(p));
    let tone = rail_tint_tone(lb);
    var g = min(c * (1.0 + RAIL_LIFT * tone), vec3<f32>(1.0));
    g = mix(vec3<f32>(rail_luma(g)), g, RAIL_SAT);
    g = mix(g, vec3<f32>(tone), RAIL_TINT);
    let fr = 0.04 + 0.96 * pow(max(1.0 - nn.z, 0.0), 5.0);
    g = mix(g, rail_blurred_at(p + n2 * out_dp) * 1.08, fr);
    let ld = normalize(vec2<f32>(-0.6, -0.8));
    let edge = pow(max(1.0 - nn.z, 0.0), 2.0);
    let sp = (pow(max(dot(n2, ld), 0.0), 1.5) + 0.45 * pow(max(dot(n2, -ld), 0.0), 1.5)) * edge * RAIL_SPEC;
    return g + (vec3<f32>(1.0) - g) * clamp(sp, 0.0, 1.0);
}

fn rail_layer_d(col: vec3<f32>, p: vec2<f32>, i: u32, d: f32) -> vec3<f32> {
    let n2 = rail_n(p, i);
    let bz = RAIL_BEZEL * rail_half_w(p.y, i);
    let b = rail_bend(n2, max(-d, 0.5 / rail_u.params0.z), bz);
    return mix(col, rail_surface(rail_canvas_at(p + b.xy), p, n2, b.z, 3.0), rail_cov(d));
}

fn rail_layer(col: vec3<f32>, p: vec2<f32>, i: u32) -> vec3<f32> {
    let d = rail_sd_rail(p, i);
    if d > 1.0 {
        return col;
    }
    return rail_layer_d(col, p, i, d);
}

fn rail_scene_at(q: vec2<f32>) -> vec3<f32> {
    var c = rail_canvas_at(q);
    c = rail_layer(c, q, 0u);
    if rail_u.params1.z > 1.5 {
        c = rail_layer(c, q, 1u);
    }
    return c;
}

fn rail_knob_e(p: vec2<f32>, i: u32) -> vec3<f32> {
    let hs = rail_u.thumb_shape.xy * rail_meta(i).x;
    return superellipse_e_grad(p - rail_thumb_c(i), hs);
}

fn rail_thumb_layer_k(col: vec3<f32>, p: vec2<f32>, i: u32, k: vec3<f32>, d: f32) -> vec3<f32> {
    let c0 = rail_thumb_c(i);
    let sc = rail_meta(i).x;
    let bz = rail_u.thumb_shape.z * sc;
    let n2 = k.yz / max(length(k.yz), 1e-5);
    let xb = clamp(max(1.0 - k.x, 0.5 * length(k.yz) / rail_u.params0.z), 0.0, 1.0);
    let sl = min(rail_slope_at(xb) * RAIL_THICK * bz * length(k.yz), 6.0);
    let nn = normalize(vec3<f32>(n2 * sl, 1.0));
    let r = refract(vec3<f32>(0.0, 0.0, -1.0), nn, 1.0 / RAIL_IOR);
    let h = rail_height_at(xb) * RAIL_THICK * bz;
    let q = c0 + (p - c0) / RAIL_MAG + r.xy * (h / max(-r.z, 0.1));
    return mix(col, rail_surface(rail_scene_at(q), p, n2, sl, 4.0), rail_cov(d));
}

fn rail_oklab(c: vec3<f32>) -> vec3<f32> {
    let lms = vec3<f32>(
        dot(c, vec3<f32>(0.4122214708, 0.5363325363, 0.0514459929)),
        dot(c, vec3<f32>(0.2119034982, 0.6806995451, 0.1073969566)),
        dot(c, vec3<f32>(0.0883024619, 0.2817188376, 0.6299787005)),
    );
    let q = pow(max(lms, vec3<f32>(0.0)), vec3<f32>(1.0 / 3.0));
    return vec3<f32>(
        dot(q, vec3<f32>(0.2104542553, 0.7936177850, -0.0040720468)),
        dot(q, vec3<f32>(1.9779984951, -2.4285922050, 0.4505937099)),
        dot(q, vec3<f32>(0.0259040371, 0.7827717662, -0.8086757660)),
    );
}

fn rail_oklab_inv(l: vec3<f32>) -> vec3<f32> {
    let q = vec3<f32>(
        l.x + 0.3963377774 * l.y + 0.2158037573 * l.z,
        l.x - 0.1055613458 * l.y - 0.0638541728 * l.z,
        l.x - 0.0894841775 * l.y - 1.2914855480 * l.z,
    );
    let m = q * q * q;
    return vec3<f32>(
        dot(m, vec3<f32>(4.0767416621, -3.3077115913, 0.2309699292)),
        dot(m, vec3<f32>(-1.2684380046, 2.6097574011, -0.3413193965)),
        dot(m, vec3<f32>(-0.0041960863, -0.7034186147, 1.7076147010)),
    );
}

fn rail_multibounce(v: f32, rho: vec3<f32>) -> vec3<f32> {
    let a = 2.0404 * rho - 0.3324;
    let b = 4.7951 * rho - 0.6417;
    let c = 2.7552 * rho + 0.6903;
    return max(vec3<f32>(v), ((a * v - b) * v + c) * v);
}

fn rail_shade(col: vec3<f32>, bc: vec3<f32>, dim: f32) -> vec3<f32> {
    let v = pow(1.0 - dim, 2.2);
    let lin = rail_to_lin(col);
    let mbl = lin * rail_multibounce(v, rail_to_lin(bc));
    let lab = rail_oklab(lin);
    return rail_to_srgb(rail_oklab_inv(vec3<f32>(rail_oklab(mbl).x, lab.y, lab.z)));
}

fn rail_glass_sd(p: vec2<f32>) -> f32 {
    var d = min(rail_sd_rail(p, 0u), rail_sd_thumb(p, 0u));
    if rail_u.params1.z > 1.5 {
        d = min(d, min(rail_sd_rail(p, 1u), rail_sd_thumb(p, 1u)));
    }
    return d;
}

fn rail_lin1(x: f32) -> f32 {
    return select(pow((x + 0.055) / 1.055, 2.4), x / 12.92, x <= 0.04045);
}

fn rail_ok_l(e: f32) -> f32 {
    return pow(max(rail_lin1(e), 0.0), 1.0 / 3.0);
}

fn rail_glass_dl(lb: f32) -> f32 {
    let g = mix(mix(min(lb * (1.0 + RAIL_LIFT * rail_tint_tone(lb)), 1.0), rail_tint_tone(lb), RAIL_TINT), lb * 1.08, 0.04);
    return abs(rail_ok_l(g) - rail_ok_l(lb) + RAIL_RIM_DL);
}

fn rail_shadow_dl(lb: f32) -> f32 {
    let rho = rail_lin1(lb);
    let v = pow(1.0 - RAIL_S_MAX, 2.2);
    let g = max(v, (((2.0404 * rho - 0.3324) * v - (4.7951 * rho - 0.6417)) * v + 2.7552 * rho + 0.6903) * v);
    return rail_ok_l(lb) * (1.0 - pow(g, 1.0 / 3.0));
}

fn rail_shadow_weight(lb: f32, range: f32) -> f32 {
    return clamp((RAIL_V_STAR - rail_glass_dl(lb) - RAIL_K_TEX * range) / max(rail_shadow_dl(lb), 1e-4), 0.0, 1.0);
}

fn rail_shadow_at(col: vec3<f32>, p: vec2<f32>, ds: f32) -> vec3<f32> {
    let bc = rail_blurred_at(p);
    let lb = rail_luma(bc);
    let l1 = rail_luma(rail_blurred_at(p + vec2<f32>(RAIL_ADAPT_TAP, 0.0)));
    let l2 = rail_luma(rail_blurred_at(p - vec2<f32>(RAIL_ADAPT_TAP, 0.0)));
    let l3 = rail_luma(rail_blurred_at(p + vec2<f32>(0.0, RAIL_ADAPT_TAP)));
    let l4 = rail_luma(rail_blurred_at(p - vec2<f32>(0.0, RAIL_ADAPT_TAP)));
    let range = max(max(max(l1, l2), max(l3, l4)), lb) - min(min(min(l1, l2), min(l3, l4)), lb);
    let w = rail_shadow_weight(lb, range);
    let d = max(ds, 0.0);
    let lit = rail_shade(col, bc, RAIL_S_MAX * w * exp(-(d * d) / (2.0 * RAIL_SH_SIGMA * RAIL_SH_SIGMA)));
    let glow = RAIL_CAUSTIC * w * exp(-(ds + 1.0) * (ds + 1.0) * 0.5);
    return lit + (vec3<f32>(1.0) - lit) * glow;
}

fn rail_mask_alpha(phys: vec2<f32>, two: bool, d0: f32, d1: f32) -> f32 {
    let a0 = rail_u.meta0.z * clip_coverage(phys, rail_u.clip_rect0, rail_u.clip_radii0, rail_u.clip_shapes.x);
    if !two {
        return a0;
    }
    let a1 = rail_u.meta1.z * clip_coverage(phys, rail_u.clip_rect1, rail_u.clip_radii1, rail_u.clip_shapes.y);
    return select(a1, a0, d0 <= d1);
}

@fragment
fn rail_shadow_fragment(in: RailGlassOut) -> @location(0) vec4<f32> {
    let phys = in.position.xy;
    let px_per_dp = rail_u.params0.z;
    let p = rail_phys_to_logical_px(phys) / px_per_dp;
    let two = rail_u.params1.z > 1.5;
    let k0 = rail_knob_e(p, 0u);
    let d0 = min(rail_sd_rail(p, 0u), (k0.x - 1.0) / max(length(k0.yz), 1e-4));
    var d1 = 1e6;
    if two {
        let k1 = rail_knob_e(p, 1u);
        d1 = min(rail_sd_rail(p, 1u), (k1.x - 1.0) / max(length(k1.yz), 1e-4));
    }
    if min(d0, d1) * px_per_dp < 0.5 { return vec4<f32>(0.0); }
    let alpha = rail_mask_alpha(phys, two, d0, d1);
    if alpha <= 0.0 { return vec4<f32>(0.0); }
    let ds = rail_glass_sd(p - RAIL_SH_OFF);
    if ds > 3.2 * RAIL_SH_SIGMA { return vec4<f32>(0.0); }
    let canvas_col = rail_canvas_at(p);
    let c_enc = rail_encode_output(canvas_col);
    let s_enc = rail_encode_output(rail_shadow_at(canvas_col, p, ds));
    let drop_rgb = max(c_enc - s_enc, vec3<f32>(0.0));
    let eff_a = clamp(max(drop_rgb.r / max(c_enc.r, 1e-6), max(drop_rgb.g / max(c_enc.g, 1e-6), drop_rgb.b / max(c_enc.b, 1e-6))), 0.0, 1.0);
    let src_rgb = max(s_enc - c_enc * (1.0 - eff_a), vec3<f32>(0.0));
    if eff_a <= 0.0 && all(src_rgb <= vec3<f32>(1e-6)) { return vec4<f32>(0.0); }
    return vec4<f32>(src_rgb * alpha, eff_a * alpha);
}

@fragment
fn rail_glass_fragment(in: RailGlassOut) -> @location(0) vec4<f32> {
    let phys = in.position.xy;
    let px_per_dp = rail_u.params0.z;
    let p = rail_phys_to_logical_px(phys) / px_per_dp;
    let two = rail_u.params1.z > 1.5;

    let d_r0 = rail_sd_rail(p, 0u);
    let k0 = rail_knob_e(p, 0u);
    let d_t0 = (k0.x - 1.0) / max(length(k0.yz), 1e-4);
    let d0 = min(d_r0, d_t0);
    var min_d = d0;
    var min_thumb_d = d_t0;
    var d_r1 = 1e6;
    var d_t1 = 1e6;
    var d1 = 1e6;
    var k1 = vec3<f32>(2.0, 0.0, 0.0);
    var glass_cov = max(rail_cov(d_r0), rail_cov(d_t0));
    if two {
        d_r1 = rail_sd_rail(p, 1u);
        k1 = rail_knob_e(p, 1u);
        d_t1 = (k1.x - 1.0) / max(length(k1.yz), 1e-4);
        d1 = min(d_r1, d_t1);
        min_d = min(min_d, d1);
        min_thumb_d = min(min_thumb_d, d_t1);
        glass_cov = max(glass_cov, max(rail_cov(d_r1), rail_cov(d_t1)));
    }
    if glass_cov <= 0.0 { return vec4<f32>(0.0); }
    let alpha = rail_mask_alpha(phys, two, d0, d1);
    if alpha <= 0.0 { return vec4<f32>(0.0); }

    let full_glass = min_d * px_per_dp <= -0.5;
    var col = vec3<f32>(0.0);
    if !full_glass {
        col = rail_canvas_at(p);
        let ds = rail_glass_sd(p - RAIL_SH_OFF);
        if ds <= 3.2 * RAIL_SH_SIGMA { col = rail_shadow_at(col, p, ds); }
    }
    if min_thumb_d * px_per_dp > -0.5 {
        if d_r0 <= 1.0 { col = rail_layer_d(col, p, 0u, d_r0); }
        if two && d_r1 <= 1.0 { col = rail_layer_d(col, p, 1u, d_r1); }
    }
    if d_t0 <= 1.0 { col = rail_thumb_layer_k(col, p, 0u, k0, d_t0); }
    if two && d_t1 <= 1.0 { col = rail_thumb_layer_k(col, p, 1u, k1, d_t1); }
    return vec4<f32>(rail_encode_output(col) * alpha, alpha);
}
