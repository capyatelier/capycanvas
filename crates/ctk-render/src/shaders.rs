use std::sync::{Arc, OnceLock};

use ctk_scene::CustomNodeId;

use crate::custom::PrewarmQueue;

pub const SRGB_TO_DISPLAY_P3: [[f64; 3]; 3] = [
    [0.822461968714362, 0.17753803128563772, 0.0],
    [0.033194198850961525, 0.9668058011490379, 0.0],
    [0.01708263072112003, 0.07239744066396339, 0.9105199286149165],
];

pub const SRGB_TO_BT2020: [[f64; 3]; 3] = [
    [0.6274038959346989, 0.3292830383778837, 0.04331306568741724],
    [0.06909728935823196, 0.919540395075459, 0.011362315566309178],
    [0.016391438875150217, 0.08801330787722574, 0.895595253247624],
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceColorSpace {
    #[default]
    Srgb,
    DisplayP3,
    ExtendedLinearSrgb,
    ExtendedSrgb,
    WindowsScrgb,
    Bt2100Pq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PipelineKind {
    QuadSdf,
    QuadHollow,
    QuadSolid,
    QuadSolidOpaque,
    PunchHole,
    ShadowSdf,
    ShadowBlit,
    Glass,
    GlassHollow,
    GlassInterior,
    Glyph,
    Image,
    CachedLayer,
    CustomDirect(CustomNodeId),
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GlobalsUniform {
    pub(crate) viewport_and_blur: [f32; 4],
    pub(crate) reproj_linear: [f32; 4],
    pub(crate) reproj_offset: [f32; 4],
    pub(crate) window_clip: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct QuadInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) fill: [f32; 4],
    pub(crate) border_color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
    pub(crate) draw_rect: [f32; 4],
    pub(crate) aabb_clip: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ShadowInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
    pub(crate) hole_rect: [f32; 4],
    pub(crate) outer_rect: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GlassInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) tint: [f32; 4],
    pub(crate) border_color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GlyphInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) uv: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ImageInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) uv: [f32; 4],
    pub(crate) tint: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
}

pub(crate) fn slice_as_bytes<T: Copy>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

fn format_matrix(name: &str, m: [[f64; 3]; 3]) -> String {
    format!(
        "fn {name}(rgb: vec3<f32>) -> vec3<f32> {{\n    return vec3<f32>(\n        dot(vec3<f32>({:.10}, {:.10}, {:.10}), rgb),\n        dot(vec3<f32>({:.10}, {:.10}, {:.10}), rgb),\n        dot(vec3<f32>({:.10}, {:.10}, {:.10}), rgb)\n    );\n}}\n",
        m[0][0], m[0][1], m[0][2],
        m[1][0], m[1][1], m[1][2],
        m[2][0], m[2][1], m[2][2],
    )
}

fn color_prelude(format: wgpu::TextureFormat, color_space: SurfaceColorSpace) -> String {
    let output_linear = format.is_srgb()
        || matches!(
            color_space,
            SurfaceColorSpace::ExtendedLinearSrgb | SurfaceColorSpace::WindowsScrgb
        );
    let output_pq = color_space == SurfaceColorSpace::Bt2100Pq;
    let output_p3 = color_space == SurfaceColorSpace::DisplayP3;
    if !output_linear && !output_pq && !output_p3 {
        return SDR_PASSTHROUGH_WGSL.to_owned();
    }
    let white_scale = if color_space == SurfaceColorSpace::WindowsScrgb {
        2.5375_f32
    } else {
        1.0_f32
    };
    format!(
        "const OUTPUT_LINEAR: bool = {output_linear};\n\
const OUTPUT_PQ: bool = {output_pq};\n\
const OUTPUT_P3: bool = {output_p3};\n\
const OUTPUT_WHITE_SCALE: f32 = {white_scale:.6};\n\
{}\
{}\
{COLOR_TRANSFORM_WGSL}",
        format_matrix("srgb_to_p3", SRGB_TO_DISPLAY_P3),
        format_matrix("srgb_to_bt2020", SRGB_TO_BT2020),
    )
}

fn shared_prelude(color: &str) -> String {
    format!("{color}\n{COMMON_WGSL}")
}

const SDR_PASSTHROUGH_WGSL: &str = r#"
struct Globals {
    viewport_and_blur: vec4<f32>,
    reproj_linear: vec4<f32>,
    reproj_offset: vec4<f32>,
    window_clip: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

fn sdr_decode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.04045 {
        return v / 12.92;
    }
    return sign(v) * pow((m + 0.055) / 1.055, 2.4);
}

fn sdr_encode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.0031308 {
        return v * 12.92;
    }
    let p = pow(m, 1.0 / 2.4);
    return sign(v) * (p + 0.055 * (p - 1.0));
}

fn sdr_decode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_decode_c(rgb.r), sdr_decode_c(rgb.g), sdr_decode_c(rgb.b));
}

fn sdr_encode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_encode_c(rgb.r), sdr_encode_c(rgb.g), sdr_encode_c(rgb.b));
}

fn encode_ui_rgb(srgb: vec3<f32>) -> vec3<f32> {
    return srgb;
}

fn ui_to_output(rgba: vec4<f32>) -> vec4<f32> {
    let a = clamp(rgba.a, 0.0, 1.0);
    return vec4<f32>(rgba.rgb * a, a);
}

fn linear_srgb_to_output(linear_rgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    let enc = sdr_encode(clamp(linear_rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    return vec4<f32>(enc * a, a);
}

fn ui_premul_to_output(premul: vec4<f32>) -> vec4<f32> {
    let a = clamp(premul.a, 0.0, 1.0);
    return vec4<f32>(premul.rgb, a);
}

fn pixel_to_ndc(pixel: vec2<f32>) -> vec4<f32> {
    let uv = pixel * globals.viewport_and_blur.xy;
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn quad_corner(vertex: u32) -> vec2<f32> {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    return corners[vertex];
}

fn unpack_vec4_f16(p: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(unpack2x16float(p.x), unpack2x16float(p.y));
}
"#;

const COLOR_TRANSFORM_WGSL: &str = r#"
struct Globals {
    viewport_and_blur: vec4<f32>,
    reproj_linear: vec4<f32>,
    reproj_offset: vec4<f32>,
    window_clip: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

fn sdr_decode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.04045 {
        return v / 12.92;
    }
    return sign(v) * pow((m + 0.055) / 1.055, 2.4);
}

fn sdr_encode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.0031308 {
        return v * 12.92;
    }
    let p = pow(m, 1.0 / 2.4);
    return sign(v) * (p + 0.055 * (p - 1.0));
}

fn sdr_decode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_decode_c(rgb.r), sdr_decode_c(rgb.g), sdr_decode_c(rgb.b));
}

fn sdr_encode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_encode_c(rgb.r), sdr_encode_c(rgb.g), sdr_encode_c(rgb.b));
}

fn pq_encode(linear_2020: vec3<f32>) -> vec3<f32> {
    let p = pow(clamp(linear_2020 * 0.0203, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2610.0 / 16384.0));
    return pow((vec3<f32>(3424.0 / 4096.0) + (2413.0 / 128.0) * p) / (vec3<f32>(1.0) + (2392.0 / 128.0) * p), vec3<f32>(2523.0 / 32.0));
}

fn encode_ui_rgb(srgb: vec3<f32>) -> vec3<f32> {
    if !OUTPUT_LINEAR && !OUTPUT_PQ && !OUTPUT_P3 {
        return srgb;
    }
    var lin = sdr_decode(srgb);
    if OUTPUT_P3 {
        lin = srgb_to_p3(lin);
    }
    if OUTPUT_PQ {
        return pq_encode(srgb_to_bt2020(lin));
    }
    if OUTPUT_LINEAR {
        return lin * OUTPUT_WHITE_SCALE;
    }
    return sdr_encode(lin);
}

fn ui_to_output(rgba: vec4<f32>) -> vec4<f32> {
    let a = clamp(rgba.a, 0.0, 1.0);
    return vec4<f32>(encode_ui_rgb(rgba.rgb) * a, a);
}

fn linear_srgb_to_output(linear_rgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    if OUTPUT_PQ {
        return vec4<f32>(pq_encode(srgb_to_bt2020(max(linear_rgb, vec3<f32>(0.0)))) * a, a);
    }
    var lin = linear_rgb;
    if OUTPUT_P3 {
        lin = srgb_to_p3(lin);
    }
    if OUTPUT_LINEAR {
        return vec4<f32>(lin * OUTPUT_WHITE_SCALE * a, a);
    }
    return vec4<f32>(sdr_encode(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0))) * a, a);
}

fn ui_premul_to_output(premul: vec4<f32>) -> vec4<f32> {
    let a = clamp(premul.a, 0.0, 1.0);
    if a <= 0.00001 {
        return vec4<f32>(0.0);
    }
    if !OUTPUT_LINEAR && !OUTPUT_PQ && !OUTPUT_P3 {
        return vec4<f32>(premul.rgb, a);
    }
    return vec4<f32>(encode_ui_rgb(premul.rgb / a) * a, a);
}

fn pixel_to_ndc(pixel: vec2<f32>) -> vec4<f32> {
    let uv = pixel * globals.viewport_and_blur.xy;
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn quad_corner(vertex: u32) -> vec2<f32> {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    return corners[vertex];
}

fn unpack_vec4_f16(p: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(unpack2x16float(p.x), unpack2x16float(p.y));
}
"#;

const COMMON_WGSL: &str = r#"
fn pnl_norm(v: vec2<f32>) -> f32 {
    let q = v * v;
    return sqrt(sqrt(dot(q, q)));
}

fn pnl_radii(bounds: vec4<f32>, radii: vec4<f32>) -> vec4<f32> {
    let size = vec4<f32>(bounds.z, bounds.z, bounds.w, bounds.w);
    let sums = vec4<f32>(radii.x + radii.y, radii.z + radii.w, radii.x + radii.w, radii.y + radii.z);
    let factors = size / max(sums, vec4<f32>(0.0001));
    return max(radii, vec4<f32>(0.0)) * min(1.0, min(min(factors.x, factors.y), min(factors.z, factors.w)));
}

fn pack_half_u16(v: vec2<f32>) -> u32 {
    let a = u32(round(clamp(v.x, 0.0, 8191.0) * 8.0)) & 0xffffu;
    let b = u32(round(clamp(v.y, 0.0, 8191.0) * 8.0)) & 0xffffu;
    return a | (b << 16u);
}

fn unpack_half_u16(p: u32) -> vec2<f32> {
    return vec2<f32>(f32(p & 0xffffu), f32(p >> 16u)) * 0.125;
}

fn shape_norm(v: vec2<f32>, is_circle: bool) -> f32 {
    if is_circle {
        return length(v);
    }
    return pnl_norm(v);
}

fn local_shape_sdf(q: vec2<f32>, half: vec2<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let r_top = select(radii.x, radii.y, q.x > 0.0);
    let r_bot = select(radii.w, radii.z, q.x > 0.0);
    let r = select(r_top, r_bot, q.y > 0.0);
    let d = abs(q) - half + vec2<f32>(r);
    if r > 0.0 && d.x > 0.0 && d.y > 0.0 {
        return shape_norm(d, is_circle) - r;
    }
    return max(d.x, d.y) - r;
}
"#;

const SCISSOR_CLEAR_WGSL: &str = r#"
@vertex
fn vs_clear(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_clear() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
"#;

const QUAD_SOLID_WGSL: &str = r#"
struct QuadInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    fill: vec4<f32>,
    border_color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
    draw_rect: vec4<f32>,
    aabb_clip: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<QuadInstance>;

struct SolidOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) fill_packed: vec2<u32>,
};

@vertex
fn vs_solid(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> SolidOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = mix(inst.draw_rect.xy, inst.draw_rect.zw, c);
    let fill_out = ui_to_output(inst.fill);
    return SolidOut(
        pixel_to_ndc(pixel),
        vec2<u32>(pack2x16float(fill_out.rg), pack2x16float(fill_out.ba)),
    );
}

@fragment
fn fs_solid(in: SolidOut) -> @location(0) vec4<f32> {
    return unpack_vec4_f16(in.fill_packed);
}
"#;

const GLASS_INTERIOR_WGSL: &str = r#"
struct GlassInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    tint: vec4<f32>,
    border_color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<GlassInstance>;
@group(2) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(2) @binding(1) var backdrop_sampler: sampler;

struct GlassInteriorOut {
    @builtin(position) position: vec4<f32>,
    @location(0) backdrop_uv: vec2<f32>,
    @location(1) @interpolate(flat) tint_and_opacity: vec3<u32>,
};

@vertex
fn vs_interior(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> GlassInteriorOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = mix(inst.clip_radii.xy, inst.clip_radii.zw, c);
    let tf = globals.reproj_linear;
    let off = globals.reproj_offset.xy;
    let uv = (vec2<f32>(tf.x * pixel.x + tf.z * pixel.y, tf.y * pixel.x + tf.w * pixel.y) + off)
        * globals.viewport_and_blur.zw;
    let tint_out = ui_to_output(inst.tint);
    let sample_backdrop = inst.params.y > 0.5 && globals.reproj_offset.z > 0.5;
    let opacity_q = u32(round(clamp(inst.params.z, 0.0, 1.0) * 255.0)) & 0xffu;
    let flags = select(0u, 1u, sample_backdrop) | (opacity_q << 8u);
    return GlassInteriorOut(
        pixel_to_ndc(pixel),
        uv,
        vec3<u32>(pack2x16float(tint_out.rg), pack2x16float(tint_out.ba), flags),
    );
}

@fragment
fn fs_interior(in: GlassInteriorOut) -> @location(0) vec4<f32> {
    let flags = in.tint_and_opacity.z;
    let tint_out = unpack_vec4_f16(in.tint_and_opacity.xy);
    var body = tint_out;
    if (flags & 1u) != 0u {
        let blurred = textureSampleLevel(backdrop_tex, backdrop_sampler, in.backdrop_uv, 0.0);
        let blur_rgb = blurred.rgb / max(blurred.a, 0.0001);
        body = vec4<f32>(tint_out.rgb + blur_rgb * (1.0 - tint_out.a), 1.0);
    }
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);
    return body * opacity;
}
"#;

const QUAD_SDF_WGSL: &str = r#"
struct QuadInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    fill: vec4<f32>,
    border_color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
    draw_rect: vec4<f32>,
    aabb_clip: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<QuadInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) @interpolate(flat) shape_packed: vec4<u32>,
    @location(2) @interpolate(flat) colors_packed: vec4<u32>,
    @location(3) clip_p: vec2<f32>,
    @location(4) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let strip = vertex / 6u;
    let c = quad_corner(vertex % 6u);
    let hollow = inst.params.z > 0.5;
    var s_min = inst.bounds.xy - vec2<f32>(1.0);
    var s_max = inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0);
    if hollow {
        let ex_min = floor(s_min);
        let ex_max = ceil(s_max);
        let in_min = inst.draw_rect.xy;
        let in_max = inst.draw_rect.zw;
        if strip == 0u {
            s_min = ex_min;
            s_max = vec2<f32>(ex_max.x, in_min.y);
        } else if strip == 1u {
            s_min = vec2<f32>(ex_min.x, in_max.y);
            s_max = ex_max;
        } else if strip == 2u {
            s_min = vec2<f32>(ex_min.x, in_min.y);
            s_max = vec2<f32>(in_min.x, in_max.y);
        } else {
            s_min = vec2<f32>(in_max.x, in_min.y);
            s_max = vec2<f32>(ex_max.x, in_max.y);
        }
    }
    if inst.aabb_clip.z > inst.aabb_clip.x {
        s_min = max(s_min, inst.aabb_clip.xy);
        s_max = min(s_max, inst.aabb_clip.zw);
        if s_max.x <= s_min.x || s_max.y <= s_min.y {
            s_max = s_min;
        }
    }
    let pixel = s_min + c * (s_max - s_min);
    let half = inst.bounds.zw * 0.5;
    let local_p = pixel - (inst.bounds.xy + half);
    let radii = pnl_radii(inst.bounds, inst.radii);
    let fill_out = ui_to_output(inst.fill);
    let border_out = ui_to_output(inst.border_color);
    let has_clip = inst.clip_rect.z >= 0.0;
    let has_border = inst.params.x > 0.0 && border_out.a > 0.0;
    let is_circle = inst.params.y > 0.5;
    let flags = (select(0u, 1u, is_circle))
        | (select(0u, 2u, has_clip))
        | (select(0u, 4u, has_border))
        | ((u32(round(clamp(inst.params.x, 0.0, 255.0) * 16.0)) & 0xfffu) << 16u);
    let clip_half_xy = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half_xy);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    return VertexOut(
        pixel_to_ndc(pixel),
        local_p,
        vec4<u32>(
            pack_half_u16(half),
            pack2x16float(radii.xy),
            pack2x16float(radii.zw),
            flags,
        ),
        vec4<u32>(
            pack2x16float(fill_out.rg),
            pack2x16float(fill_out.ba),
            pack2x16float(border_out.rg),
            pack2x16float(border_out.ba),
        ),
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.shape_packed.w;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    let d = local_shape_sdf(in.local_p, half, radii, (flags & 1u) != 0u);
    var outer = clamp(0.5 - d, 0.0, 1.0);
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        outer *= clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    let fill_out = unpack_vec4_f16(in.colors_packed.xy);
    var out_color = fill_out;
    if (flags & 4u) != 0u {
        let border_w = f32((flags >> 16u) & 0xfffu) * 0.0625;
        let inner = clamp(0.5 - (d + border_w), 0.0, 1.0);
        let border_c = unpack_vec4_f16(in.colors_packed.zw) * (1.0 - inner);
        out_color = border_c + fill_out * (1.0 - border_c.a);
    }
    return out_color * outer;
}
"#;

const SHADOW_SDF_WGSL: &str = r#"
struct ShadowInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
    hole_rect: vec4<f32>,
    outer_rect: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<ShadowInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_and_shadow_p: vec4<f32>,
    @location(1) @interpolate(flat) shape_packed: vec4<u32>,
    @location(2) @interpolate(flat) color_and_flags: vec3<u32>,
    @location(3) clip_p: vec2<f32>,
    @location(4) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let strip = vertex / 6u;
    let c = quad_corner(vertex % 6u);
    let radii = pnl_radii(inst.bounds, inst.radii);
    let blur = max(inst.params.z, 0.0);
    let min_p = inst.outer_rect.xy;
    let max_p = inst.outer_rect.zw;
    let in_min = clamp(inst.hole_rect.xy, min_p, max_p);
    let in_max = clamp(inst.hole_rect.zw, min_p, max_p);
    let hollow = in_max.x > in_min.x && in_max.y > in_min.y;
    var s_min = min_p;
    var s_max = min_p;
    if !hollow {
        if strip == 0u {
            s_min = min_p;
            s_max = max_p;
        }
    } else if strip == 0u {
        s_min = min_p;
        s_max = vec2<f32>(max_p.x, in_min.y);
    } else if strip == 1u {
        s_min = vec2<f32>(min_p.x, in_max.y);
        s_max = max_p;
    } else if strip == 2u {
        s_min = vec2<f32>(min_p.x, in_min.y);
        s_max = vec2<f32>(in_min.x, in_max.y);
    } else {
        s_min = vec2<f32>(in_max.x, in_min.y);
        s_max = vec2<f32>(max_p.x, in_max.y);
    }
    let pixel = s_min + c * (s_max - s_min);
    let half = inst.bounds.zw * 0.5;
    let center = inst.bounds.xy + half;
    let local_p = pixel - center;
    let shadow_p = pixel - (center + inst.params.xy);
    let inv_denom = select(1.0 / max(0.5 * blur * blur, 0.0001), -1.0, blur <= 0.001);
    let has_clip = inst.clip_rect.z >= 0.0;
    let flags = select(0u, 1u, inst.params.w > 0.5) | select(0u, 2u, has_clip);
    let clip_half_xy = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half_xy);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    let col = vec4<f32>(encode_ui_rgb(inst.color.rgb), clamp(inst.color.a, 0.0, 1.0));
    return VertexOut(
        pixel_to_ndc(pixel),
        vec4<f32>(local_p, shadow_p),
        vec4<u32>(
            pack_half_u16(half),
            pack2x16float(radii.xy),
            pack2x16float(radii.zw),
            bitcast<u32>(inv_denom),
        ),
        vec3<u32>(pack2x16float(col.rg), pack2x16float(col.ba), flags),
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.color_and_flags.z;
    let is_circle = (flags & 1u) != 0u;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    let out_panel = abs(in.local_and_shadow_p.xy) - half;
    var mask = 1.0;
    if max(out_panel.x, out_panel.y) < 0.5 {
        let panel_d = local_shape_sdf(in.local_and_shadow_p.xy, half, radii, is_circle);
        mask = 1.0 - clamp(0.5 - panel_d, 0.0, 1.0);
    }
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        mask *= clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    if mask <= 0.0 {
        discard;
    }
    let shadow_d = max(local_shape_sdf(in.local_and_shadow_p.zw, half, radii, is_circle), 0.0);
    let inv_denom = bitcast<f32>(in.shape_packed.w);
    let falloff = select(
        select(exp(-(shadow_d * shadow_d) * inv_denom), 1.0, shadow_d <= 0.0),
        select(0.0, 1.0, shadow_d <= 0.5),
        inv_denom < 0.0,
    );
    let color_out = unpack_vec4_f16(in.color_and_flags.xy);
    let alpha = clamp(color_out.a * falloff * mask, 0.0, 1.0);
    return vec4<f32>(color_out.rgb * alpha, alpha);
}

@fragment
fn fs_mask(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.color_and_flags.z;
    let is_circle = (flags & 1u) != 0u;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    let out_panel = abs(in.local_and_shadow_p.xy) - half;
    var mask = 1.0;
    if max(out_panel.x, out_panel.y) < 0.5 {
        let panel_d = local_shape_sdf(in.local_and_shadow_p.xy, half, radii, is_circle);
        mask = 1.0 - clamp(0.5 - panel_d, 0.0, 1.0);
    }
    if mask <= 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let shadow_d = max(local_shape_sdf(in.local_and_shadow_p.zw, half, radii, is_circle), 0.0);
    let inv_denom = bitcast<f32>(in.shape_packed.w);
    let falloff = select(
        select(exp(-(shadow_d * shadow_d) * inv_denom), 1.0, shadow_d <= 0.0),
        select(0.0, 1.0, shadow_d <= 0.5),
        inv_denom < 0.0,
    );
    return vec4<f32>(clamp(falloff * mask, 0.0, 1.0), 0.0, 0.0, 1.0);
}
"#;

const GLASS_WGSL: &str = r#"
struct GlassInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    tint: vec4<f32>,
    border_color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<GlassInstance>;
@group(2) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(2) @binding(1) var backdrop_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) @interpolate(flat) shape_packed: vec4<u32>,
    @location(2) @interpolate(flat) colors_packed: vec4<u32>,
    @location(3) backdrop_uv: vec2<f32>,
    @location(4) clip_p: vec2<f32>,
    @location(5) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let strip = vertex / 6u;
    let c = quad_corner(vertex % 6u);
    let hollow = inst.clip_rect.z < -1.5;
    var s_min = inst.bounds.xy - vec2<f32>(1.0);
    var s_max = inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0);
    if hollow {
        let ex_min = floor(s_min);
        let ex_max = ceil(s_max);
        let in_min = inst.clip_radii.xy;
        let in_max = inst.clip_radii.zw;
        if strip == 0u {
            s_min = ex_min;
            s_max = vec2<f32>(ex_max.x, in_min.y);
        } else if strip == 1u {
            s_min = vec2<f32>(ex_min.x, in_max.y);
            s_max = ex_max;
        } else if strip == 2u {
            s_min = vec2<f32>(ex_min.x, in_min.y);
            s_max = vec2<f32>(in_min.x, in_max.y);
        } else {
            s_min = vec2<f32>(in_max.x, in_min.y);
            s_max = vec2<f32>(ex_max.x, in_max.y);
        }
    }
    let pixel = s_min + c * (s_max - s_min);
    let half = inst.bounds.zw * 0.5;
    let local_p = pixel - (inst.bounds.xy + half);
    let radii = pnl_radii(inst.bounds, inst.radii);
    let tf = globals.reproj_linear;
    let off = globals.reproj_offset.xy;
    let uv = (vec2<f32>(tf.x * pixel.x + tf.z * pixel.y, tf.y * pixel.x + tf.w * pixel.y) + off)
        * globals.viewport_and_blur.zw;
    let tint_out = ui_to_output(inst.tint);
    let border_out = ui_to_output(inst.border_color);
    let sample_backdrop = inst.params.y > 0.5 && globals.reproj_offset.z > 0.5;
    let has_clip = inst.clip_rect.z >= 0.0;
    let has_border = inst.params.x > 0.0 && border_out.a > 0.0;
    let opacity_q = u32(round(clamp(inst.params.z, 0.0, 1.0) * 255.0)) & 0xffu;
    let border_q = u32(round(clamp(inst.params.x, 0.0, 255.0) * 16.0)) & 0xfffu;
    let flags = select(0u, 1u, sample_backdrop)
        | select(0u, 2u, has_clip)
        | select(0u, 4u, has_border)
        | (opacity_q << 8u)
        | (border_q << 16u);
    let clip_half_xy = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half_xy);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    return VertexOut(
        pixel_to_ndc(pixel),
        local_p,
        vec4<u32>(
            pack_half_u16(half),
            pack2x16float(radii.xy),
            pack2x16float(radii.zw),
            flags,
        ),
        vec4<u32>(
            pack2x16float(tint_out.rg),
            pack2x16float(tint_out.ba),
            pack2x16float(border_out.rg),
            pack2x16float(border_out.ba),
        ),
        uv,
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.shape_packed.w;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    let d = local_shape_sdf(in.local_p, half, radii, false);
    var outer = clamp(0.5 - d, 0.0, 1.0);
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        outer *= clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    let tint_out = unpack_vec4_f16(in.colors_packed.xy);
    var body = tint_out;
    if (flags & 1u) != 0u {
        let blurred = textureSampleLevel(
            backdrop_tex,
            backdrop_sampler,
            clamp(in.backdrop_uv, vec2<f32>(0.0), vec2<f32>(1.0)),
            0.0,
        );
        let blur_rgb = blurred.rgb / max(blurred.a, 0.0001);
        body = vec4<f32>(tint_out.rgb + blur_rgb * (1.0 - tint_out.a), 1.0);
    }
    if (flags & 4u) != 0u {
        let border_w = f32((flags >> 16u) & 0xfffu) * 0.0625;
        let inner = clamp(0.5 - (d + border_w), 0.0, 1.0);
        let border_c = unpack_vec4_f16(in.colors_packed.zw) * (1.0 - inner);
        body = border_c + body * (1.0 - border_c.a);
    }
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);
    return body * (outer * opacity);
}
"#;

const GLYPH_WGSL: &str = r#"
struct GlyphInstance {
    bounds: vec4<f32>,
    uv: vec4<f32>,
    color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<GlyphInstance>;
@group(2) @binding(0) var alpha_atlas: texture_2d<f32>;
@group(2) @binding(1) var color_atlas: texture_2d<f32>;
@group(2) @binding(2) var atlas_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color_and_flags: vec3<u32>,
    @location(2) clip_p: vec2<f32>,
    @location(3) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = inst.bounds.xy + c * inst.bounds.zw;
    let uv = mix(inst.uv.xy, inst.uv.zw, c);
    let has_clip = inst.clip_rect.z >= 0.0;
    let flags = select(0u, 1u, inst.params.x > 0.5) | select(0u, 2u, has_clip);
    let clip_half_xy = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half_xy);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    let col = vec4<f32>(encode_ui_rgb(inst.color.rgb), clamp(inst.color.a, 0.0, 1.0));
    return VertexOut(
        pixel_to_ndc(pixel),
        uv,
        vec3<u32>(pack2x16float(col.rg), pack2x16float(col.ba), flags),
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.color_and_flags.z;
    var clip = 1.0;
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        clip *= clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    let color_out = unpack_vec4_f16(in.color_and_flags.xy);
    if (flags & 1u) != 0u {
        let sample = textureSampleLevel(color_atlas, atlas_sampler, in.uv, 0.0);
        return ui_premul_to_output(sample) * (color_out.a * clip);
    }
    let alpha = textureSampleLevel(alpha_atlas, atlas_sampler, in.uv, 0.0).r;
    let cov = alpha * color_out.a * clip;
    return vec4<f32>(color_out.rgb * cov, cov);
}
"#;

const IMAGE_WGSL: &str = r#"
struct ImageInstance {
    bounds: vec4<f32>,
    uv: vec4<f32>,
    tint: vec4<f32>,
    radii: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<ImageInstance>;
@group(2) @binding(0) var image_tex: texture_2d<f32>;
@group(2) @binding(1) var image_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint_and_flags: vec3<u32>,
    @location(2) local_p: vec2<f32>,
    @location(3) @interpolate(flat) shape_packed: vec3<u32>,
    @location(4) clip_p: vec2<f32>,
    @location(5) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = inst.bounds.xy + c * inst.bounds.zw;
    let uv = mix(inst.uv.xy, inst.uv.zw, c);
    let half = inst.bounds.zw * 0.5;
    let local_p = pixel - (inst.bounds.xy + half);
    let raw_output = inst.radii.x < -0.5;
    let radii = select(pnl_radii(inst.bounds, inst.radii), vec4<f32>(0.0), raw_output);
    let has_radii = !raw_output && max(max(radii.x, radii.y), max(radii.z, radii.w)) > 0.0;
    let has_clip = inst.clip_rect.z >= 0.0;
    let flags = select(0u, 1u, has_radii) | select(0u, 2u, has_clip) | select(0u, 4u, raw_output);
    let clip_half_xy = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half_xy);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    let tint = vec4<f32>(inst.tint.rgb * inst.tint.a, inst.tint.a);
    return VertexOut(
        pixel_to_ndc(pixel),
        uv,
        vec3<u32>(pack2x16float(tint.rg), pack2x16float(tint.ba), flags),
        local_p,
        vec3<u32>(
            pack_half_u16(half),
            pack2x16float(radii.xy),
            pack2x16float(radii.zw),
        ),
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.tint_and_flags.z;
    var cov = 1.0;
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        cov *= clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    if (flags & 1u) != 0u {
        let half = unpack_half_u16(in.shape_packed.x);
        let radii = unpack_vec4_f16(in.shape_packed.yz);
        cov *= clamp(0.5 - local_shape_sdf(in.local_p, half, radii, false), 0.0, 1.0);
    }
    let tint = unpack_vec4_f16(in.tint_and_flags.xy);
    let sample = textureSampleLevel(image_tex, image_sampler, in.uv, 0.0);
    if (flags & 4u) != 0u {
        return sample * (tint.a * cov);
    }
    let premul = vec4<f32>(sample.rgb * tint.rgb, sample.a * tint.a);
    return ui_premul_to_output(premul) * cov;
}
"#;

const PUNCH_HOLE_WGSL: &str = r#"
struct QuadInstance {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    fill: vec4<f32>,
    border_color: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    params: vec4<f32>,
    draw_rect: vec4<f32>,
    aabb_clip: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<QuadInstance>;

struct PunchOut {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_p: vec2<f32>,
    @location(1) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_punch(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> PunchOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = inst.bounds.xy + c * inst.bounds.zw;
    let has_clip = inst.clip_rect.z >= 0.0;
    let clip_half = max(inst.clip_rect.zw, vec2<f32>(0.0)) * 0.5;
    let clip_p = pixel - (inst.clip_rect.xy + clip_half);
    let clip_r = pnl_radii(inst.clip_rect, inst.clip_radii);
    return PunchOut(
        pixel_to_ndc(pixel),
        clip_p,
        vec4<u32>(
            pack_half_u16(clip_half),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
            select(0u, 1u, has_clip),
        ),
    );
}

@fragment
fn fs_punch(in: PunchOut) -> @location(0) vec4<f32> {
    if in.clip_packed.w != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        if local_shape_sdf(in.clip_p, clip_half, clip_radii, false) > 0.0 {
            discard;
        }
    }
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
"#;

const WINDOW_CORNER_MASK_WGSL: &str = r#"
struct Globals {
    viewport_and_blur: vec4<f32>,
    reproj_linear: vec4<f32>,
    reproj_offset: vec4<f32>,
    window_clip: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct CornerOut {
    @builtin(position) position: vec4<f32>,
    @location(0) q: vec2<f32>,
    @location(1) @interpolate(flat) radius: f32,
};

@vertex
fn vs_window_corner(@builtin(vertex_index) vertex: u32) -> CornerOut {
    let corner = vertex / 6u;
    let v = vertex % 6u;
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[v];
    let w = globals.window_clip.x;
    let h = globals.window_clip.y;
    let r = min(globals.window_clip.z, 0.5 * min(w, h));
    let span_x = min(ceil(r) + 1.0, w * 0.5);
    let span_y = min(ceil(r) + 1.0, h * 0.5);
    let is_right = (corner & 1u) != 0u;
    let is_bottom = (corner & 2u) != 0u;
    let x0 = select(0.0, w - span_x, is_right);
    let x1 = select(span_x, ceil(w), is_right);
    let y0 = select(0.0, h - span_y, is_bottom);
    let y1 = select(span_y, ceil(h), is_bottom);
    let pixel = vec2<f32>(mix(x0, x1, c.x), mix(y0, y1, c.y));
    let qx = select(r - pixel.x, pixel.x - (w - r), is_right);
    let qy = select(r - pixel.y, pixel.y - (h - r), is_bottom);
    let uv = pixel * globals.viewport_and_blur.xy;
    let ndc = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return CornerOut(ndc, vec2<f32>(qx, qy), r);
}

@fragment
fn fs_window_corner(in: CornerOut) -> @location(0) vec4<f32> {
    let d = length(max(in.q, vec2<f32>(0.0))) + min(max(in.q.x, in.q.y), 0.0) - in.radius;
    let cov = clamp(0.5 - d, 0.0, 1.0);
    return vec4<f32>(0.0, 0.0, 0.0, cov);
}
"#;

pub(crate) struct UiPipelines {
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) shader_prelude: Arc<str>,
    pub(crate) saved_cache: Option<wgpu::PipelineCache>,
    layout_storage_only: wgpu::PipelineLayout,
    pub(crate) globals_layout: wgpu::BindGroupLayout,
    pub(crate) storage_layout: wgpu::BindGroupLayout,
    pub(crate) frag_storage_layout: wgpu::BindGroupLayout,
    pub(crate) tex_sampler_layout: wgpu::BindGroupLayout,
    pub(crate) glyph_atlas_layout: wgpu::BindGroupLayout,
    pub(crate) quad_sdf: wgpu::RenderPipeline,
    pub(crate) quad_solid: wgpu::RenderPipeline,
    pub(crate) quad_solid_opaque: wgpu::RenderPipeline,
    pub(crate) punch_hole: wgpu::RenderPipeline,
    pub(crate) scissor_clear: wgpu::RenderPipeline,
    pub(crate) window_corner_mask: wgpu::RenderPipeline,
    shadow_sdf: Arc<OnceLock<wgpu::RenderPipeline>>,
    shadow_sdf_prewarm_queued: bool,
    pub(crate) shadow_mask: wgpu::RenderPipeline,
    pub(crate) glass: wgpu::RenderPipeline,
    pub(crate) glass_interior: wgpu::RenderPipeline,
    pub(crate) glyph: wgpu::RenderPipeline,
    pub(crate) image: wgpu::RenderPipeline,
}

impl UiPipelines {
    pub(crate) fn compile(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        color_space: SurfaceColorSpace,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let color = color_prelude(format, color_space);
        let prelude = shared_prelude(&color);

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<GlobalsUniform>() as u64,
                    ),
                },
                count: None,
            }],
        });

        let storage_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui instance storage layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let frag_storage_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ui fragment storage layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let tex_sampler_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ui texture sampler layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let glyph_atlas_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ui glyph atlas layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let layout_storage_only =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ui storage pipeline layout"),
                bind_group_layouts: &[Some(&globals_layout), Some(&storage_layout)],
                immediate_size: 0,
            });
        let layout_textured = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui textured pipeline layout"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&storage_layout),
                Some(&tex_sampler_layout),
            ],
            immediate_size: 0,
        });
        let layout_glyph = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui glyph pipeline layout"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&storage_layout),
                Some(&glyph_atlas_layout),
            ],
            immediate_size: 0,
        });
        let layout_clear = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui scissor clear layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let layout_globals_only = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui globals only layout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });

        let build_module = |label: &str, body: &str| {
            let source = format!("{prelude}\n{body}");
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let build_light_module = |label: &str, body: &str| {
            let source = format!("{color}\n{body}");
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };

        let make_pipeline_with_format = |label: &str,
                                         layout: &wgpu::PipelineLayout,
                                         module: &wgpu::ShaderModule,
                                         vs: &str,
                                         fs: &str,
                                         target_format: wgpu::TextureFormat,
                                         blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache,
            })
        };
        let make_pipeline = |label: &str,
                             layout: &wgpu::PipelineLayout,
                             module: &wgpu::ShaderModule,
                             vs: &str,
                             fs: &str,
                             blend: wgpu::BlendState| {
            make_pipeline_with_format(label, layout, module, vs, fs, format, blend)
        };

        let premul = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let compile_group_a = || {
            let quad_module = build_module("ui quad_sdf", QUAD_SDF_WGSL);
            let quad_sdf = make_pipeline(
                "ui quad_sdf",
                &layout_storage_only,
                &quad_module,
                "vs_main",
                "fs_main",
                premul,
            );
            let quad_solid_module = build_light_module("ui quad_solid", QUAD_SOLID_WGSL);
            let quad_solid = make_pipeline(
                "ui quad_solid",
                &layout_storage_only,
                &quad_solid_module,
                "vs_solid",
                "fs_solid",
                premul,
            );
            let quad_solid_opaque = make_pipeline(
                "ui quad_solid_opaque",
                &layout_storage_only,
                &quad_solid_module,
                "vs_solid",
                "fs_solid",
                wgpu::BlendState::REPLACE,
            );
            let punch_hole_module = build_module("ui punch_hole", PUNCH_HOLE_WGSL);
            let punch_hole = make_pipeline(
                "ui punch_hole",
                &layout_storage_only,
                &punch_hole_module,
                "vs_punch",
                "fs_punch",
                wgpu::BlendState::REPLACE,
            );
            let clear_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ui scissor_clear"),
                source: wgpu::ShaderSource::Wgsl(SCISSOR_CLEAR_WGSL.into()),
            });
            let scissor_clear = make_pipeline(
                "ui scissor_clear",
                &layout_clear,
                &clear_module,
                "vs_clear",
                "fs_clear",
                wgpu::BlendState::REPLACE,
            );
            let corner_mask_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ui window_corner_mask"),
                source: wgpu::ShaderSource::Wgsl(WINDOW_CORNER_MASK_WGSL.into()),
            });
            let corner_mask_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::SrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::SrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };
            let window_corner_mask = make_pipeline(
                "ui window_corner_mask",
                &layout_globals_only,
                &corner_mask_module,
                "vs_window_corner",
                "fs_window_corner",
                corner_mask_blend,
            );
            let image_module = build_module("ui image", IMAGE_WGSL);
            let image = make_pipeline(
                "ui image",
                &layout_textured,
                &image_module,
                "vs_main",
                "fs_main",
                premul,
            );
            (
                quad_sdf,
                quad_solid,
                quad_solid_opaque,
                punch_hole,
                scissor_clear,
                window_corner_mask,
                image,
            )
        };
        let compile_group_b = || {
            let shadow_module = build_module("ui shadow_sdf", SHADOW_SDF_WGSL);
            let shadow_mask = make_pipeline_with_format(
                "ui shadow_mask",
                &layout_storage_only,
                &shadow_module,
                "vs_main",
                "fs_mask",
                wgpu::TextureFormat::R8Unorm,
                wgpu::BlendState::REPLACE,
            );
            let glass_module = build_module("ui glass", GLASS_WGSL);
            let glass = make_pipeline(
                "ui glass",
                &layout_textured,
                &glass_module,
                "vs_main",
                "fs_main",
                premul,
            );
            let glass_interior_module =
                build_light_module("ui glass_interior", GLASS_INTERIOR_WGSL);
            let glass_interior = make_pipeline(
                "ui glass_interior",
                &layout_textured,
                &glass_interior_module,
                "vs_interior",
                "fs_interior",
                premul,
            );
            let glyph_module = build_module("ui glyph", GLYPH_WGSL);
            let glyph = make_pipeline(
                "ui glyph",
                &layout_glyph,
                &glyph_module,
                "vs_main",
                "fs_main",
                premul,
            );
            (shadow_mask, glass, glass_interior, glyph)
        };

        #[cfg(not(target_arch = "wasm32"))]
        let (
            (
                quad_sdf,
                quad_solid,
                quad_solid_opaque,
                punch_hole,
                scissor_clear,
                window_corner_mask,
                image,
            ),
            (shadow_mask, glass, glass_interior, glyph),
        ) = std::thread::scope(|scope| {
            let handle = scope.spawn(compile_group_b);
            let a = compile_group_a();
            let b = handle.join().expect("ui shader compile worker panicked");
            (a, b)
        });

        #[cfg(target_arch = "wasm32")]
        let (
            (
                quad_sdf,
                quad_solid,
                quad_solid_opaque,
                punch_hole,
                scissor_clear,
                window_corner_mask,
                image,
            ),
            (shadow_mask, glass, glass_interior, glyph),
        ) = (compile_group_a(), compile_group_b());

        Self {
            format,
            shader_prelude: Arc::from(prelude),
            saved_cache: cache.cloned(),
            layout_storage_only,
            globals_layout,
            storage_layout,
            frag_storage_layout,
            tex_sampler_layout,
            glyph_atlas_layout,
            quad_sdf,
            quad_solid,
            quad_solid_opaque,
            punch_hole,
            scissor_clear,
            window_corner_mask,
            shadow_sdf: Arc::new(OnceLock::new()),
            shadow_sdf_prewarm_queued: false,
            shadow_mask,
            glass,
            glass_interior,
            glyph,
            image,
        }
    }

    pub(crate) fn enqueue_shadow_sdf_prewarm(
        &mut self,
        device: &wgpu::Device,
        queue: &mut PrewarmQueue,
    ) {
        if self.shadow_sdf_prewarm_queued || self.shadow_sdf.get().is_some() {
            return;
        }
        self.shadow_sdf_prewarm_queued = true;

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (device, queue);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let device = device.clone();
            let layout = self.layout_storage_only.clone();
            let prelude = Arc::clone(&self.shader_prelude);
            let format = self.format;
            let cache = self.saved_cache.clone();
            let weak = Arc::downgrade(&self.shadow_sdf);
            queue.push(move || {
                let Some(slot) = weak.upgrade() else {
                    return;
                };
                let _ = slot.get_or_init(|| {
                    compile_shadow_sdf(&device, &layout, &prelude, format, cache.as_ref())
                });
            });
        }
    }

    pub(crate) fn ensure_shadow_sdf(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.shadow_sdf.get_or_init(|| {
            compile_shadow_sdf(
                device,
                &self.layout_storage_only,
                &self.shader_prelude,
                self.format,
                self.saved_cache.as_ref(),
            )
        })
    }

    pub(crate) fn shadow_sdf(&self) -> Option<&wgpu::RenderPipeline> {
        self.shadow_sdf.get()
    }
}

fn compile_shadow_sdf(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader_prelude: &str,
    format: wgpu::TextureFormat,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let source = format!("{shader_prelude}\n{SHADOW_SDF_WGSL}");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ui shadow_sdf"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ui shadow_sdf"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_fragment_shaders_omit_window_coverage_and_keep_globals_vertex_only() {
        for (format, space) in [
            (wgpu::TextureFormat::Bgra8Unorm, SurfaceColorSpace::Srgb),
            (wgpu::TextureFormat::Bgra8UnormSrgb, SurfaceColorSpace::Srgb),
            (wgpu::TextureFormat::Bgra8Unorm, SurfaceColorSpace::DisplayP3),
            (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::ExtendedLinearSrgb),
            (wgpu::TextureFormat::Rgb10a2Unorm, SurfaceColorSpace::Bt2100Pq),
        ] {
            let color = color_prelude(format, space);
            let prelude = shared_prelude(&color);
            assert!(!color.contains("window_coverage"));
            assert!(!prelude.contains("window_coverage"));
            for body in [QUAD_SOLID_WGSL, GLASS_INTERIOR_WGSL] {
                let src = format!("{color}\n{body}");
                assert!(!src.contains("window_coverage"));
                let (_, frag) = body.split_once("@fragment").unwrap();
                assert!(!frag.contains("globals."));
            }
            for body in [
                QUAD_SDF_WGSL,
                SHADOW_SDF_WGSL,
                GLASS_WGSL,
                GLYPH_WGSL,
                IMAGE_WGSL,
            ] {
                let src = format!("{prelude}\n{body}");
                assert!(!src.contains("window_coverage"));
                let (_, frag) = body.split_once("@fragment").unwrap();
                assert!(!frag.contains("globals."));
            }
        }
        let (vert, frag) = WINDOW_CORNER_MASK_WGSL.split_once("@fragment").unwrap();
        assert!(vert.contains("globals.window_clip"));
        assert!(!frag.contains("globals."));
        assert_eq!(std::mem::size_of::<GlobalsUniform>(), 64);
    }
}
