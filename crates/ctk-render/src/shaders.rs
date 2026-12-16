use std::sync::{Arc, OnceLock};

use ctk_scene::CustomNodeId;

use crate::custom::PrewarmQueue;
use crate::pipeline_host::{CompiledPipeline, PipelineHost, PipelineSlot};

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
    QuadSdfReplace,
    QuadHollow,
    QuadHollowReplace,
    QuadSolid,
    QuadSolidOpaque,
    ShadowSdf,
    ShadowBlit,
    Glass,
    GlassHollow,
    GlassInterior,
    GlassArc,
    Fill,
    Stroke,
    Concave,
    ConcaveReplace,
    Polyline,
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
    pub(crate) paper_x: [f32; 4],
    pub(crate) paper_y: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct UiBlurPassUniform {
    pub(crate) inv_target: [f32; 2],
    pub(crate) half_texel: [f32; 2],
    pub(crate) max_uv: [f32; 2],
    pub(crate) offset: f32,
    pub(crate) _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct UiCombineUniform {
    pub(crate) reproj_linear: [f32; 4],
    pub(crate) reproj_offset: [f32; 4],
    pub(crate) canvas_uv_scale: [f32; 2],
    pub(crate) has_canvas: u32,
    pub(crate) flags: u32,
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
    pub(crate) cutout_rect: [f32; 4],
    pub(crate) cutout_radii: [f32; 4],
    pub(crate) extra: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FillInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) border_color: [f32; 4],
    pub(crate) fill_params: [f32; 4],
    pub(crate) params: [f32; 4],
    pub(crate) stop_offsets_0: [f32; 4],
    pub(crate) stop_offsets_1: [f32; 4],
    pub(crate) stop_colors: [[f32; 4]; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StrokeInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ConcaveInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) fill: [f32; 4],
    pub(crate) border_color: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
    pub(crate) params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CapsuleInstance {
    pub(crate) endpoints: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) color_a: [f32; 4],
    pub(crate) color_b: [f32; 4],
    pub(crate) clip_rect: [f32; 4],
    pub(crate) clip_radii: [f32; 4],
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
    pub(crate) contrast: [f32; 4],
    pub(crate) contrast_options: [f32; 4],
    pub(crate) probe: [f32; 4],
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
    pub(crate) rotation: [f32; 4],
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

const BT2020_TO_SRGB: [[f64; 3]; 3] = [
    [1.6604910021084355, -0.5876411387885495, -0.0728498633198849],
    [-0.1245504745215907, 1.1328998971259603, -0.0083494226043695],
    [-0.0181507633549053, -0.1005788980080074, 1.1187296613629128],
];

const PQ_DECODE_WGSL: &str = r#"
fn pq_to_linear_2020(encoded: vec3<f32>) -> vec3<f32> {
    let e = pow(max(encoded, vec3<f32>(0.0)), vec3<f32>(32.0 / 2523.0));
    let l = max(e - 3424.0 / 4096.0, vec3<f32>(0.0)) / max(2413.0 / 128.0 - 2392.0 / 128.0 * e, vec3<f32>(0.000001));
    return pow(l, vec3<f32>(16384.0 / 2610.0)) / 0.0203;
}
"#;

fn logical_texel(quarter_turns: u32) -> String {
    let texel = match quarter_turns % 4 {
        1 => "vec2<i32>(p.y, size.y - 1 - p.x)",
        2 => "vec2<i32>(size.x - 1 - p.x, size.y - 1 - p.y)",
        3 => "vec2<i32>(size.x - 1 - p.y, p.x)",
        _ => "p",
    };
    format!("fn logical_texel(p: vec2<i32>) -> vec2<i32> {{ let size = vec2<i32>(textureDimensions(working)); return {texel}; }}")
}

pub(crate) fn resolve_shader(target: wgpu::TextureFormat, working: wgpu::TextureFormat, output: crate::ChromeOutput, pq: bool, quarter_turns: u32) -> String {
    let lookup = logical_texel(quarter_turns);
    if pq {
        format!("{}\n{lookup}", resolve_pq_shader(target, output))
    } else {
        format!("{}\n{lookup}", copy_shader(target, working))
    }
}

fn copy_shader(target: wgpu::TextureFormat, working: wgpu::TextureFormat) -> String {
    let convert = match (working.is_srgb(), target.is_srgb()) {
        (false, true) => "sdr_decode(rgb)",
        (true, false) => "sdr_encode(rgb)",
        _ => return format!("{FULLSCREEN_TRIANGLE_WGSL}\n{COPY_FRAGMENT_WGSL}"),
    };
    format!("{TRANSFER_WGSL}\nfn convert_ui_rgb(rgb: vec3<f32>) -> vec3<f32> {{ return {convert}; }}\n{FULLSCREEN_TRIANGLE_WGSL}\n{CONVERTING_COPY_FRAGMENT_WGSL}")
}

const FULLSCREEN_TRIANGLE_WGSL: &str = r#"
@group(0) @binding(0) var working: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corners = array(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(corners[i], 0., 1.);
}
"#;

const COPY_FRAGMENT_WGSL: &str = r#"
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(working, logical_texel(vec2<i32>(p.xy)), 0);
}
"#;

const CONVERTING_COPY_FRAGMENT_WGSL: &str = r#"
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(working, logical_texel(vec2<i32>(p.xy)), 0);
    if texel.a <= 0.0 { return vec4<f32>(0.0); }
    return vec4<f32>(convert_ui_rgb(texel.rgb / texel.a) * texel.a, texel.a);
}
"#;

fn resolve_pq_shader(format: wgpu::TextureFormat, output: crate::ChromeOutput) -> String {
    use crate::{OutputPrimaries as P, OutputTransfer as T};
    let primaries = match output.primaries {
        P::Srgb => format_matrix("output_rgb", BT2020_TO_SRGB),
        P::DisplayP3 => {
            let matrix = SRGB_TO_DISPLAY_P3.map(|r| std::array::from_fn(|i|
                r[0] * BT2020_TO_SRGB[0][i] + r[1] * BT2020_TO_SRGB[1][i] + r[2] * BT2020_TO_SRGB[2][i]));
            format_matrix("output_rgb", matrix)
        }
        P::Bt2020 => "fn output_rgb(v: vec3<f32>) -> vec3<f32> { return v; }".into(),
    };
    let transfer = match output.transfer {
        T::Srgb => "sdr_encode(v)",
        T::Gamma22 => "pow(v, vec3<f32>(1.0 / 2.2))",
        T::Gamma28 => "pow(v, vec3<f32>(1.0 / 2.8))",
    };
    format!("{TRANSFER_WGSL}\n{PQ_DECODE_WGSL}\n{primaries}\nfn output_encode(v: vec3<f32>) -> vec3<f32> {{ return {transfer}; }}\nconst SRGB_ATTACHMENT: bool = {};\n{RESOLVE_WGSL}", format.is_srgb())
}

const RESOLVE_WGSL: &str = r#"
@group(0) @binding(0) var working: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corners = array(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(corners[i], 0., 1.);
}
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let sample = textureLoad(working, logical_texel(vec2<i32>(p.xy)), 0);
    if sample.a <= 0.0 { return vec4<f32>(0.0); }
    let linear = output_rgb(pq_to_linear_2020(sample.rgb / sample.a));
    let premul = output_encode(clamp(linear, vec3<f32>(0.), vec3<f32>(1.))) * sample.a;
    return vec4(select(premul, sdr_decode(premul), SRGB_ATTACHMENT), sample.a);
}
"#;

pub(crate) fn overlay_shader(format: wgpu::TextureFormat, color_space: SurfaceColorSpace, quarter_turns: u32) -> String {
    format!("{}\n{}\n{OVERLAY_WGSL}", encode_prelude(format, color_space), logical_texel(quarter_turns))
}

const OVERLAY_WGSL: &str = r#"
@group(0) @binding(0) var working: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corners = array(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(corners[i], 0., 1.);
}
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = logical_texel(vec2<i32>(p.xy));
    let size = vec2<i32>(textureDimensions(working));
    if any(texel < vec2<i32>(0)) || any(texel >= size) { return vec4<f32>(0.0); }
    let sample = textureLoad(working, texel, 0);
    if sample.a <= 0.0 { return vec4<f32>(0.0); }
    return vec4<f32>(encode_ui_rgb(sample.rgb / sample.a) * sample.a, sample.a);
}
"#;

fn encode_prelude(format: wgpu::TextureFormat, color_space: SurfaceColorSpace) -> String {
    let output_8bit = matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Rgba8UnormSrgb
            | wgpu::TextureFormat::Bgra8UnormSrgb
    );
    let output_srgb = format.is_srgb();
    let dither = format!("const OUTPUT_8BIT: bool = {output_8bit};\nconst OUTPUT_SRGB: bool = {output_srgb};\n{GLASS_DITHER_WGSL}");
    let output_linear = format.is_srgb()
        || matches!(color_space, SurfaceColorSpace::ExtendedLinearSrgb | SurfaceColorSpace::WindowsScrgb);
    let output_pq = color_space == SurfaceColorSpace::Bt2100Pq;
    let output_p3 = color_space == SurfaceColorSpace::DisplayP3;
    if !output_linear && !output_pq && !output_p3 {
        return format!("{TRANSFER_WGSL}\n{SDR_PASSTHROUGH_WGSL}\n{dither}");
    }
    let white_scale = if color_space == SurfaceColorSpace::WindowsScrgb { 2.5375_f32 } else { 1.0_f32 };
    format!(
        "{TRANSFER_WGSL}\n\
const OUTPUT_LINEAR: bool = {output_linear};\n\
const OUTPUT_PQ: bool = {output_pq};\n\
const OUTPUT_P3: bool = {output_p3};\n\
const OUTPUT_WHITE_SCALE: f32 = {white_scale:.6};\n\
{}{}{COLOR_TRANSFORM_WGSL}\n{dither}",
        format_matrix("srgb_to_p3", SRGB_TO_DISPLAY_P3),
        format_matrix("srgb_to_bt2020", SRGB_TO_BT2020),
    )
}

const GLASS_DITHER_WGSL: &str = r#"
fn ign_dither(p: vec2<f32>) -> f32 {
    let s = fract(52.9829189 * fract(dot(floor(p), vec2<f32>(0.06711056, 0.00583715)))) * 2.0 - 1.0;
    return sign(s) * (1.0 - sqrt(max(1.0 - abs(s), 0.0)));
}

fn dither_8bit_rgb(rgb: vec3<f32>, p: vec2<f32>) -> vec3<f32> {
    if !OUTPUT_8BIT { return rgb; }
    let noise = ign_dither(p) / 255.0;
    var encoded = rgb;
    if OUTPUT_SRGB { encoded = sdr_encode(max(rgb, vec3<f32>(0.0))); }
    let interior = vec3<bool>(
        (encoded.r > 0.0 && encoded.r < 1.0),
        (encoded.g > 0.0 && encoded.g < 1.0),
        (encoded.b > 0.0 && encoded.b < 1.0),
    );
    let dithered = clamp(encoded + noise, vec3<f32>(0.0), vec3<f32>(1.0));
    if OUTPUT_SRGB { return select(rgb, sdr_decode(dithered), interior); }
    return select(rgb, dithered, interior);
}
"#;

const DISPLAY_P3_TO_SRGB: [[f64; 3]; 3] = [
    [1.2249401763, -0.2249401763, 0.0],
    [-0.0420569547, 1.0420569547, 0.0],
    [-0.0196375546, -0.0786360456, 1.0982736001],
];

const GLASS_CONTRAST_WGSL: &str = include_str!("../../../assets/shaders/glass-contrast.wgsl");

fn backdrop_color_prelude(format: wgpu::TextureFormat, color_space: SurfaceColorSpace) -> String {
    format!("{}\n{}\n{}\n{PQ_DECODE_WGSL}\n{GLASS_CONTRAST_WGSL}\n{BACKDROP_COLOR_WGSL}",
        encode_prelude(format, color_space),
        format_matrix("p3_to_srgb", DISPLAY_P3_TO_SRGB),
        format_matrix("bt2020_to_srgb", BT2020_TO_SRGB))
}

#[cfg(test)]
fn color_prelude(format: wgpu::TextureFormat, color_space: SurfaceColorSpace) -> String {
    format!("{BASE_COLOR_WGSL}\n{}", backdrop_color_prelude(format, color_space))
}

const BACKDROP_COLOR_WGSL: &str = r#"
fn backdrop_to_linear_srgb(sample: vec4<f32>, flags: u32) -> vec3<f32> {
    let rgb = sample.rgb / max(sample.a, 0.0001);
    switch flags >> 28u {
        case 0u, 6u: { return sdr_decode(rgb); }
        case 2u: { return p3_to_srgb(sdr_decode(rgb)); }
        case 3u: { return p3_to_srgb(rgb); }
        case 4u: { return rgb / 2.5375; }
        case 5u: { return bt2020_to_srgb(pq_to_linear_2020(rgb)); }
        default: { return rgb; }
    }
}

fn backdrop_to_output(sample: vec4<f32>, flags: u32) -> vec3<f32> {
    let source = flags >> 28u;
    if source == 0u || source == 6u { return encode_ui_rgb(sample.rgb / max(sample.a, 0.0001)); }
    return linear_srgb_to_output(backdrop_to_linear_srgb(sample, flags), 1.0).rgb;
}

fn contrast_glass_output(sample: vec4<f32>, flags: u32, rule: vec4<f32>, options: vec4<f32>, step_weight: f32, p: vec2<f32>) -> vec4<f32> {
    let body = glass_contrast_body(backdrop_to_linear_srgb(sample, flags), rule, options.x, options.w, options.y, step_weight, glass_contrast_limit(rule, options.z));
    return vec4<f32>(dither_8bit_rgb(linear_srgb_to_output(body, 1.0).rgb, p), 1.0);
}

fn composite_glass_backdrop(tint_out: vec4<f32>, blurred: vec4<f32>, flags: u32, p: vec2<f32>) -> vec4<f32> {
    let source = flags >> 28u;
    if source == 7u {
        let inv_a = 1.0 - tint_out.a;
        let out_a = clamp(tint_out.a + blurred.a * inv_a, 0.0, 1.0);
        var out_rgb = tint_out.rgb + blurred.rgb * inv_a;
        if out_a >= 0.999 {
            out_rgb = dither_8bit_rgb(out_rgb, p);
        }
        return vec4<f32>(out_rgb, out_a);
    }
    return vec4<f32>(dither_8bit_rgb(tint_out.rgb + backdrop_to_output(blurred, flags) * (1.0 - tint_out.a), p), 1.0);
}
"#;

fn shared_prelude(color: &str) -> String { format!("{color}\n{COMMON_WGSL}") }

const TRANSFER_WGSL: &str = r#"
fn sdr_decode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.04045 { return v / 12.92; }
    return sign(v) * pow((m + 0.055) / 1.055, 2.4);
}

fn sdr_encode_c(v: f32) -> f32 {
    let m = abs(v);
    if m <= 0.0031308 { return v * 12.92; }
    let p = pow(m, 1.0 / 2.4);
    return sign(v) * (p + 0.055 * (p - 1.0));
}

fn sdr_decode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_decode_c(rgb.r), sdr_decode_c(rgb.g), sdr_decode_c(rgb.b));
}

fn sdr_encode(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sdr_encode_c(rgb.r), sdr_encode_c(rgb.g), sdr_encode_c(rgb.b));
}

"#;

const BASE_COLOR_WGSL: &str = r#"
struct Globals {
    viewport_and_blur: vec4<f32>,
    reproj_linear: vec4<f32>,
    reproj_offset: vec4<f32>,
    window_clip: vec4<f32>,
    paper_x: vec4<f32>,
    paper_y: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

fn pixel_to_ndc(pixel: vec2<f32>) -> vec4<f32> {
    let uv = pixel * globals.viewport_and_blur.xy;
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn quad_corner(vertex: u32) -> vec2<f32> {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    return corners[vertex];
}

fn atlas_pixel(bounds: vec4<f32>, corner: vec2<f32>, basis: vec2<f32>) -> vec2<f32> {
    let offset = (corner - 0.5) * bounds.zw;
    return bounds.xy + corner * bounds.zw + vec2<f32>(
        basis.x * offset.x - basis.y * offset.y,
        basis.y * offset.x + basis.x * offset.y,
    );
}

fn unpack_vec4_f16(p: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(unpack2x16float(p.x), unpack2x16float(p.y));
}
"#;

const SDR_PASSTHROUGH_WGSL: &str = r#"
fn encode_ui_rgb(srgb: vec3<f32>) -> vec3<f32> { return srgb; }

fn ui_to_output(rgba: vec4<f32>) -> vec4<f32> {
    let a = clamp(rgba.a, 0.0, 1.0);
    return vec4<f32>(rgba.rgb * a, a);
}

fn linear_srgb_to_output(linear_rgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    return vec4<f32>(sdr_encode(clamp(linear_rgb, vec3<f32>(0.0), vec3<f32>(1.0))) * a, a);
}

fn ui_premul_to_output(premul: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(premul.rgb, clamp(premul.a, 0.0, 1.0));
}
"#;

const COLOR_TRANSFORM_WGSL: &str = r#"
fn pq_encode(linear_2020: vec3<f32>) -> vec3<f32> {
    let p = pow(clamp(linear_2020 * 0.0203, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2610.0 / 16384.0));
    return pow((vec3<f32>(3424.0 / 4096.0) + (2413.0 / 128.0) * p) / (vec3<f32>(1.0) + (2392.0 / 128.0) * p), vec3<f32>(2523.0 / 32.0));
}

fn encode_ui_rgb(srgb: vec3<f32>) -> vec3<f32> {
    if !OUTPUT_LINEAR && !OUTPUT_PQ && !OUTPUT_P3 { return srgb; }
    var lin = sdr_decode(srgb);
    if OUTPUT_P3 { lin = srgb_to_p3(lin); }
    if OUTPUT_PQ { return pq_encode(srgb_to_bt2020(lin)); }
    if OUTPUT_LINEAR { return lin * OUTPUT_WHITE_SCALE; }
    return sdr_encode(lin);
}

fn ui_to_output(rgba: vec4<f32>) -> vec4<f32> {
    let a = clamp(rgba.a, 0.0, 1.0);
    return vec4<f32>(encode_ui_rgb(rgba.rgb) * a, a);
}

fn linear_srgb_to_output(linear_rgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    if OUTPUT_PQ { return vec4<f32>(pq_encode(srgb_to_bt2020(linear_rgb)) * a, a); }
    var lin = linear_rgb;
    if OUTPUT_P3 { lin = srgb_to_p3(lin); }
    if OUTPUT_LINEAR { return vec4<f32>(lin * OUTPUT_WHITE_SCALE * a, a); }
    return vec4<f32>(sdr_encode(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0))) * a, a);
}

fn ui_premul_to_output(premul: vec4<f32>) -> vec4<f32> {
    let a = clamp(premul.a, 0.0, 1.0);
    if a <= 0.00001 { return vec4<f32>(0.0); }
    if !OUTPUT_LINEAR && !OUTPUT_PQ && !OUTPUT_P3 { return vec4<f32>(premul.rgb, a); }
    return vec4<f32>(encode_ui_rgb(premul.rgb / a) * a, a);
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

fn pnl_radii_signed(bounds: vec4<f32>, radii: vec4<f32>) -> vec4<f32> {
    let ar = abs(radii);
    let size = vec4<f32>(bounds.z, bounds.z, bounds.w, bounds.w);
    let sums = vec4<f32>(ar.x + ar.y, ar.z + ar.w, ar.x + ar.w, ar.y + ar.z);
    let factors = size / max(sums, vec4<f32>(0.0001));
    let scale = min(1.0, min(min(factors.x, factors.y), min(factors.z, factors.w)));
    return radii * scale;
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
    return select(pnl_norm(v), length(v), is_circle);
}

fn local_shape_sdf(q: vec2<f32>, half: vec2<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let r = select(select(radii.x, radii.y, q.x > 0.0), select(radii.w, radii.z, q.x > 0.0), q.y > 0.0);
    let d = abs(q) - half + vec2<f32>(r);
    if r > 0.0 && d.x > 0.0 && d.y > 0.0 { return shape_norm(d, is_circle) - r; }
    return max(d.x, d.y) - r;
}

fn pack_shape(rect: vec4<f32>, radii: vec4<f32>) -> vec3<u32> {
    let r = pnl_radii(rect, radii);
    return vec3<u32>(pack_half_u16(max(rect.zw, vec2<f32>(0.0)) * 0.5), pack2x16float(r.xy), pack2x16float(r.zw));
}

fn shape_local(pixel: vec2<f32>, rect: vec4<f32>) -> vec2<f32> {
    return pixel - (rect.xy + max(rect.zw, vec2<f32>(0.0)) * 0.5);
}

fn packed_shape_sdf(p: vec2<f32>, packed: vec3<u32>, is_circle: bool) -> f32 {
    return local_shape_sdf(p, unpack_half_u16(packed.x), unpack_vec4_f16(packed.yz), is_circle);
}

fn concave_corner_arc(d_arc: f32, r: f32, corner_p: vec2<f32>, is_circle: bool) -> f32 {
    let dist = r - shape_norm(max(corner_p, vec2<f32>(0.0)), is_circle);
    return select(d_arc, max(d_arc, dist), r > 0.0);
}

fn signed_shape_sdf(q: vec2<f32>, half: vec2<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let d_convex = local_shape_sdf(q, half, max(radii, vec4<f32>(0.0)), is_circle);
    let size = half * 2.0;
    let p = q + half;
    var d_arc = concave_corner_arc(-1e9, -radii.x, p, is_circle);
    d_arc = concave_corner_arc(d_arc, -radii.y, vec2<f32>(size.x - p.x, p.y), is_circle);
    d_arc = concave_corner_arc(d_arc, -radii.z, size - p, is_circle);
    d_arc = concave_corner_arc(d_arc, -radii.w, vec2<f32>(p.x, size.y - p.y), is_circle);
    return max(d_convex, d_arc);
}

fn packed_signed_shape_sdf(p: vec2<f32>, packed: vec3<u32>, is_circle: bool) -> f32 {
    return signed_shape_sdf(p, unpack_half_u16(packed.x), unpack_vec4_f16(packed.yz), is_circle);
}

fn ring_arc_sdf(local_p: vec2<f32>, shape_a: vec4<f32>, shape_b: vec4<f32>) -> f32 {
    let r_mid = shape_a.x;
    let half_w = shape_a.y;
    var d = abs(length(local_p) - r_mid) - half_w;
    if shape_a.z <= 0.5 {
        let sc = shape_b.zw;
        let q = vec2<f32>(
            local_p.x * shape_b.x + local_p.y * shape_b.y,
            abs(-local_p.x * shape_b.y + local_p.y * shape_b.x),
        );
        let cross_val = sc.x * q.y - sc.y * q.x;
        if shape_a.w > 0.5 {
            let cap_d = length(q - sc * r_mid) - half_w;
            d = select(cap_d, abs(length(q) - r_mid) - half_w, cross_val < 0.0);
        } else if cross_val <= 0.0 {
            d = max(abs(length(q) - r_mid) - half_w, cross_val);
        } else {
            let radial = clamp(dot(q, sc), max(r_mid - half_w, 0.0), r_mid + half_w);
            d = length(q - sc * radial);
        }
    }
    return d;
}

fn clip_cov(clip_p: vec2<f32>, packed: vec3<u32>, enabled: bool) -> f32 {
    if !enabled { return 1.0; }
    return clamp(0.5 - packed_shape_sdf(clip_p, packed, false), 0.0, 1.0);
}

fn aa_cov(d: f32, half_w: f32) -> f32 {
    return select(clamp(1.0 - (d + half_w), 0.0, 1.0) * (2.0 * half_w), clamp(0.5 - d, 0.0, 1.0), half_w >= 0.5);
}

fn hollow_rect(strip: u32, ex_min: vec2<f32>, ex_max: vec2<f32>, in_min: vec2<f32>, in_max: vec2<f32>) -> vec4<f32> {
    if strip == 0u { return vec4<f32>(ex_min, ex_max.x, in_min.y); }
    if strip == 1u { return vec4<f32>(ex_min.x, in_max.y, ex_max); }
    if strip == 2u { return vec4<f32>(ex_min.x, in_min.y, in_min.x, in_max.y); }
    return vec4<f32>(in_max.x, in_min.y, ex_max.x, in_max.y);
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
    contrast: vec4<f32>,
    contrast_options: vec4<f32>,
    probe: vec4<f32>,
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
    let flags = select(0u, 1u, sample_backdrop) | (opacity_q << 8u) | (u32(globals.reproj_offset.w) << 28u);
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
        let blurred = textureSampleLevel(backdrop_tex, backdrop_sampler, clamp(in.backdrop_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        body = composite_glass_backdrop(tint_out, blurred, flags, in.position.xy);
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
    @location(5) @interpolate(flat) tail: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let strip = vertex / 6u;
    let c = quad_corner(vertex % 6u);
    let hollow = inst.params.z > 0.5;
    var s_min = inst.bounds.xy - vec2<f32>(1.0);
    var s_max = inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0);
    let tail = select(vec4<f32>(0.0), inst.draw_rect, inst.params.w > 0.5);
    if tail.z > 0.0 {
        switch u32(tail.w) {
            case 1u: { s_min.y -= tail.z; }
            case 2u: { s_max.x += tail.z; }
            case 3u: { s_max.y += tail.z; }
            default: { s_min.x -= tail.z; }
        }
    }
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
    let has_clip = inst.clip_rect.z >= 0.0;
    let padding_box = inst.params.w > 1.5;
    let has_border = inst.params.x > 0.0 && (padding_box || inst.border_color.a > 0.0);
    var fill = inst.fill;
    var border = inst.border_color;
    if padding_box && has_border && tail.z > 0.0 {
        fill = vec4<f32>(fill.rgb * fill.a, fill.a);
        border = vec4<f32>(border.rgb * border.a, border.a);
    } else {
        fill = ui_to_output(fill);
        border = ui_to_output(border);
    }
    let is_circle = inst.params.y > 0.5;
    let flags = (select(0u, 1u, is_circle))
        | (select(0u, 2u, has_clip))
        | (select(0u, 4u, has_border))
        | (select(0u, 8u, padding_box))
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
            pack2x16float(fill.rg),
            pack2x16float(fill.ba),
            pack2x16float(border.rg),
            pack2x16float(border.ba),
        ),
        clip_p,
        vec3<u32>(
            pack_half_u16(clip_half_xy),
            pack2x16float(clip_r.xy),
            pack2x16float(clip_r.zw),
        ),
        tail,
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.shape_packed.w;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    var d = local_shape_sdf(in.local_p, half, radii, (flags & 1u) != 0u);
    var pointer_coverage = 0.0;
    if in.tail.z > 0.0 {
        let vertical = in.tail.w == 1.0 || in.tail.w == 3.0;
        let across = abs(select(in.local_p.y, in.local_p.x, vertical) - in.tail.x);
        let toward = select(in.local_p.x, in.local_p.y, vertical)
            * select(1.0, -1.0, in.tail.w == 1.0 || in.tail.w == 4.0);
        let outward = toward - select(half.x, half.y, vertical);
        if toward >= 0.0 && across <= in.tail.y {
            let slope = dot(vec2<f32>(across - in.tail.y, outward), normalize(in.tail.zy));
            pointer_coverage = clamp(0.5 - slope, 0.0, 1.0);
            d = min(d, slope);
        }
    }
    let outer = clamp(0.5 - d, 0.0, 1.0);
    var clip_alpha = 1.0;
    if (flags & 2u) != 0u {
        let clip_half = unpack_half_u16(in.clip_packed.x);
        let clip_radii = unpack_vec4_f16(in.clip_packed.yz);
        clip_alpha = clamp(0.5 - local_shape_sdf(in.clip_p, clip_half, clip_radii, false), 0.0, 1.0);
    }
    let fill = unpack_vec4_f16(in.colors_packed.xy);
    var out_color = fill;
    if (flags & 4u) != 0u {
        let border_w = f32((flags >> 16u) & 0xfffu) * 0.0625;
        let inner = clamp(0.5 - (d + border_w), 0.0, 1.0);
        let border = unpack_vec4_f16(in.colors_packed.zw);
        if (flags & 8u) != 0u {
            let rim = outer - inner;
            if in.tail.z > 0.0 {
                let backed = max(pointer_coverage - inner, 0.0);
                let material = fill * (inner + backed * (1.0 - border.a)) + border * backed;
                var color = ui_premul_to_output(material);
                if rim > backed { color += ui_premul_to_output(border) * (rim - backed); }
                return color * clip_alpha;
            }
            return (fill * inner + border * rim) * clip_alpha;
        }
        let border_c = border * (1.0 - inner);
        out_color = border_c + fill * (1.0 - border_c.a);
    }
    return out_color * (outer * clip_alpha);
}
"#;

const SHADOW_SDF_WGSL: &str = r#"
struct ShadowInstance {
    bounds: vec4<f32>, radii: vec4<f32>, color: vec4<f32>, clip_rect: vec4<f32>, clip_radii: vec4<f32>,
    params: vec4<f32>, hole_rect: vec4<f32>, outer_rect: vec4<f32>, cutout_rect: vec4<f32>, cutout_radii: vec4<f32>, extra: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<ShadowInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_and_shadow_p: vec4<f32>,
    @location(1) @interpolate(flat) shape_packed: vec4<u32>,
    @location(2) @interpolate(flat) color_and_flags: vec4<u32>,
    @location(3) clip_and_cutout_p: vec4<f32>,
    @location(4) @interpolate(flat) clip_packed: vec3<u32>,
    @location(5) @interpolate(flat) cutout_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let strip = vertex / 6u;
    let c = quad_corner(vertex % 6u);
    let blur = max(inst.params.z, 0.0);
    let min_p = inst.outer_rect.xy;
    let max_p = inst.outer_rect.zw;
    let in_min = clamp(inst.hole_rect.xy, min_p, max_p);
    let in_max = clamp(inst.hole_rect.zw, min_p, max_p);
    var rect = vec4<f32>(min_p, min_p);
    if in_max.x > in_min.x && in_max.y > in_min.y {
        rect = hollow_rect(strip, min_p, max_p, in_min, in_max);
    } else if strip == 0u {
        rect = vec4<f32>(min_p, max_p);
    }
    let pixel = mix(rect.xy, rect.zw, c);
    let local_p = shape_local(pixel, inst.bounds);
    let inv_scale = select(1.41421356 / max(blur, 0.0001), -1.0, blur <= 0.001);
    let flags = select(0u, 1u, inst.params.w > 0.5)
        | select(0u, 2u, inst.clip_rect.z >= 0.0)
        | select(0u, 4u, inst.cutout_rect.z >= 0.0)
        | select(0u, 8u, inst.extra.y > 0.5);
    let col = vec4<f32>(encode_ui_rgb(inst.color.rgb), clamp(inst.color.a, 0.0, 1.0));
    let shape_p = pack_shape(inst.bounds, inst.radii);
    return VertexOut(
        pixel_to_ndc(pixel),
        vec4<f32>(local_p, local_p - inst.params.xy),
        vec4<u32>(shape_p, bitcast<u32>(inv_scale)),
        vec4<u32>(pack2x16float(col.rg), pack2x16float(col.ba), flags, bitcast<u32>(inst.extra.x)),
        vec4<f32>(shape_local(pixel, inst.clip_rect), shape_local(pixel, inst.cutout_rect)),
        pack_shape(inst.clip_rect, inst.clip_radii),
        pack_shape(inst.cutout_rect, inst.cutout_radii),
    );
}

fn shadow_panel_mask(in: VertexOut, half: vec2<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let out_panel = abs(in.local_and_shadow_p.xy) - half;
    if max(out_panel.x, out_panel.y) < 0.5 {
        return 1.0 - clamp(0.5 - local_shape_sdf(in.local_and_shadow_p.xy, half, radii, is_circle), 0.0, 1.0);
    }
    return 1.0;
}

fn shadow_falloff(in: VertexOut, half: vec2<f32>, radii: vec4<f32>, is_circle: bool) -> f32 {
    let d = local_shape_sdf(in.local_and_shadow_p.zw, half, radii, is_circle) - bitcast<f32>(in.color_and_flags.w);
    let inv_scale = bitcast<f32>(in.shape_packed.w);
    if inv_scale < 0.0 { return select(0.0, 1.0, d <= 0.5); }
    let x = abs(d) * inv_scale;
    let t = 1.0 / (1.0 + 0.47047 * x);
    let tail = 0.5 * ((0.7478556 * t - 0.0958798) * t + 0.3480242) * t * exp(-x * x);
    return select(tail, 1.0 - tail, d < 0.0);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.color_and_flags.z;
    let is_circle = (flags & 1u) != 0u;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    var mask = shadow_panel_mask(in, half, radii, is_circle) * clip_cov(in.clip_and_cutout_p.xy, in.clip_packed, (flags & 2u) != 0u);
    if (flags & 4u) != 0u {
        let cutout_d = packed_shape_sdf(in.clip_and_cutout_p.zw, in.cutout_packed, (flags & 8u) != 0u);
        mask *= 1.0 - clamp(0.5 - cutout_d, 0.0, 1.0);
    }
    if mask <= 0.0 { discard; }
    let color_out = unpack_vec4_f16(in.color_and_flags.xy);
    let alpha = clamp(color_out.a * shadow_falloff(in, half, radii, is_circle) * mask, 0.0, 1.0);
    return vec4<f32>(color_out.rgb * alpha, alpha);
}

@fragment
fn fs_mask(in: VertexOut) -> @location(0) vec4<f32> {
    let is_circle = (in.color_and_flags.z & 1u) != 0u;
    let half = unpack_half_u16(in.shape_packed.x);
    let radii = unpack_vec4_f16(in.shape_packed.yz);
    let mask = shadow_panel_mask(in, half, radii, is_circle);
    if mask <= 0.0 { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    return vec4<f32>(clamp(shadow_falloff(in, half, radii, is_circle) * mask, 0.0, 1.0), 0.0, 0.0, 1.0);
}
"#;

const GLASS_WGSL: &str = r#"
struct GlassInstance {
    bounds: vec4<f32>, radii: vec4<f32>, tint: vec4<f32>, border_color: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>, params: vec4<f32>,
    contrast: vec4<f32>, contrast_options: vec4<f32>, probe: vec4<f32>,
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
    @location(6) @interpolate(flat) contrast: vec4<f32>,
    @location(7) @interpolate(flat) contrast_options: vec4<f32>,
    @location(8) paper: vec4<f32>,
};

const CONTRAST_TAP_STRIDE: f32 = 8.0;

fn backdrop_pixel(pixel: vec2<f32>) -> vec2<f32> {
    let tf = globals.reproj_linear;
    return vec2<f32>(tf.x * pixel.x + tf.z * pixel.y, tf.y * pixel.x + tf.w * pixel.y) + globals.reproj_offset.xy;
}

fn backdrop_uv(pixel: vec2<f32>) -> vec2<f32> {
    return backdrop_pixel(pixel) * globals.viewport_and_blur.zw;
}

fn contrast_direction(inst: GlassInstance, flags: u32) -> f32 {
    let fixed = glass_contrast_fixed_direction(inst.contrast, inst.contrast_options.y);
    if fixed != 0.0 || inst.contrast.w == 0.0 {
        return fixed;
    }
    let size = max(inst.probe.zw, vec2<f32>(1.0));
    let half = size * 0.5;
    let counts = clamp(ceil(size / CONTRAST_TAP_STRIDE), vec2<f32>(1.0), vec2<f32>(16.0, 8.0));
    let limit = glass_contrast_limit(inst.contrast, inst.contrast_options.w);
    let radii = pnl_radii(inst.probe, inst.radii);
    let is_circle = inst.params.w > 0.5;
    var spread = glass_contrast_spread();
    for (var row = 0.0; row < counts.y; row += 1.0) {
        for (var column = 0.0; column < counts.x; column += 1.0) {
            let q = (vec2<f32>(column, row) + 0.5) / counts * size - half;
            if local_shape_sdf(q, half, radii, is_circle) > -0.5 {
                continue;
            }
            let uv = clamp(backdrop_uv(inst.probe.xy + half + q), vec2<f32>(0.0), vec2<f32>(1.0));
            let sample = textureSampleLevel(backdrop_tex, backdrop_sampler, uv, 0.0);
            let lightness = dot(glass_contrast_roots(backdrop_to_linear_srgb(sample, flags)), GLASS_CONTRAST_L);
            let resting = glass_contrast_resting(lightness, inst.contrast);
            let settled = glass_contrast_settled(resting, inst.contrast, limit);
            if settled != 0.0 {
                return settled;
            }
            spread = glass_contrast_include(spread, resting);
        }
    }
    return glass_contrast_direction(spread, inst.contrast, limit);
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex % 6u);
    var rect = vec4<f32>(inst.bounds.xy - vec2<f32>(1.0), inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0));
    if inst.clip_rect.z < -1.5 {
        rect = hollow_rect(vertex / 6u, floor(rect.xy), ceil(rect.zw), inst.clip_radii.xy, inst.clip_radii.zw);
    }
    let pixel = mix(rect.xy, rect.zw, c);
    let uv = backdrop_uv(pixel);
    let tint_out = ui_to_output(inst.tint);
    let border_out = ui_to_output(inst.border_color);
    let r_signed = pnl_radii_signed(inst.bounds, inst.radii);
    let has_concave = min(min(r_signed.x, r_signed.y), min(r_signed.z, r_signed.w)) < 0.0;
    let opacity_q = u32(round(clamp(inst.params.z, 0.0, 1.0) * 255.0)) & 0xffu;
    let border_q = u32(round(clamp(inst.params.x, 0.0, 255.0) * 16.0)) & 0xfffu;
    let source = u32(globals.reproj_offset.w);
    let sampled = inst.params.y > 0.5 && globals.reproj_offset.z > 0.5;
    let contrast = sampled && inst.contrast_options.y > 0.5 && source != 7u;
    var surround_edge = false;
    var paper = vec4<f32>(0.0);
    var direction = 0.0;
    let base_flags = select(0u, 1u, sampled)
        | select(0u, 2u, inst.clip_rect.z >= 0.0)
        | select(0u, 4u, inst.params.x > 0.0 && border_out.a > 0.0)
        | select(0u, 8u, inst.params.w > 0.5)
        | select(0u, 16u, has_concave)
        | select(0u, 32u, contrast)
        | (opacity_q << 8u) | (border_q << 16u) | (source << 28u);
    if contrast {
        direction = contrast_direction(inst, base_flags);
        if inst.contrast_options.y > 2.5 {
            let half = vec2<f32>(globals.paper_x.w, globals.paper_y.w);
            let t00 = glass_contrast_paper_t(backdrop_pixel(rect.xy), globals.paper_x, globals.paper_y);
            let t10 = glass_contrast_paper_t(backdrop_pixel(vec2<f32>(rect.z, rect.y)), globals.paper_x, globals.paper_y);
            let t01 = glass_contrast_paper_t(backdrop_pixel(vec2<f32>(rect.x, rect.w)), globals.paper_x, globals.paper_y);
            let t11 = glass_contrast_paper_t(backdrop_pixel(rect.zw), globals.paper_x, globals.paper_y);
            let state = glass_contrast_paper_quad_state(t00, t10, t01, t11, half);
            if state == 2 {
                direction = 0.0;
            } else if state == 1 {
                surround_edge = true;
                paper = vec4<f32>(glass_contrast_paper_t(backdrop_pixel(pixel), globals.paper_x, globals.paper_y), half);
            }
        }
    }
    let flags = base_flags | select(0u, 64u, surround_edge);
    let shape_p = vec3<u32>(
        pack_half_u16(max(inst.bounds.zw, vec2<f32>(0.0)) * 0.5),
        pack2x16float(r_signed.xy),
        pack2x16float(r_signed.zw),
    );
    return VertexOut(
        pixel_to_ndc(pixel),
        shape_local(pixel, inst.bounds),
        vec4<u32>(shape_p, flags),
        vec4<u32>(
            pack2x16float(tint_out.rg),
            pack2x16float(tint_out.ba),
            pack2x16float(border_out.rg),
            pack2x16float(border_out.ba),
        ),
        uv,
        shape_local(pixel, inst.clip_rect),
        pack_shape(inst.clip_rect, inst.clip_radii),
        inst.contrast,
        vec4<f32>(inst.contrast_options.x, direction, inst.contrast_options.w, inst.contrast_options.z),
        paper,
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.shape_packed.w;
    let is_circle = (flags & 8u) != 0u;
    var d = 0.0;
    if (flags & 16u) != 0u {
        d = packed_signed_shape_sdf(in.local_p, in.shape_packed.xyz, is_circle);
    } else {
        d = packed_shape_sdf(in.local_p, in.shape_packed.xyz, is_circle);
    }
    let outer = clamp(0.5 - d, 0.0, 1.0) * clip_cov(in.clip_p, in.clip_packed, (flags & 2u) != 0u);
    let tint_out = unpack_vec4_f16(in.colors_packed.xy);
    var body = tint_out;
    if (flags & 1u) != 0u {
        let blurred = textureSampleLevel(backdrop_tex, backdrop_sampler, clamp(in.backdrop_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        if (flags & 32u) != 0u {
            var step_weight = 1.0;
            if (flags & 64u) != 0u {
                step_weight = glass_contrast_surround_weight_t(in.paper.xy, in.paper.zw);
            }
            body = contrast_glass_output(blurred, flags, in.contrast, in.contrast_options, step_weight, in.position.xy) * tint_out.a;
        } else {
            body = composite_glass_backdrop(tint_out, blurred, flags, in.position.xy);
        }
    }
    if (flags & 4u) != 0u {
        let border_w = f32((flags >> 16u) & 0xfffu) * 0.0625;
        let border_c = unpack_vec4_f16(in.colors_packed.zw) * (1.0 - clamp(0.5 - (d + border_w), 0.0, 1.0));
        body = border_c + body * (1.0 - border_c.a);
    }
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);
    return body * (outer * opacity);
}
"#;

const GLYPH_WGSL: &str = r#"
struct GlyphInstance {
    bounds: vec4<f32>, uv: vec4<f32>, color: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>, params: vec4<f32>,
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
    let pixel = atlas_pixel(inst.bounds, c, inst.params.yz);
    let flags = select(0u, 1u, inst.params.x > 0.5) | select(0u, 2u, inst.clip_rect.z >= 0.0);
    let col = vec4<f32>(encode_ui_rgb(inst.color.rgb), clamp(inst.color.a, 0.0, 1.0));
    return VertexOut(
        pixel_to_ndc(pixel),
        mix(inst.uv.xy, inst.uv.zw, c),
        vec3<u32>(pack2x16float(col.rg), pack2x16float(col.ba), flags),
        shape_local(pixel, inst.clip_rect),
        pack_shape(inst.clip_rect, inst.clip_radii),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.color_and_flags.z;
    let clip = clip_cov(in.clip_p, in.clip_packed, (flags & 2u) != 0u);
    let color_out = unpack_vec4_f16(in.color_and_flags.xy);
    if (flags & 1u) != 0u {
        return ui_premul_to_output(textureSampleLevel(color_atlas, atlas_sampler, in.uv, 0.0)) * (color_out.a * clip);
    }
    let cov = textureSampleLevel(alpha_atlas, atlas_sampler, in.uv, 0.0).r * color_out.a * clip;
    return vec4<f32>(color_out.rgb * cov, cov);
}
"#;

const IMAGE_WGSL: &str = r#"
struct ImageInstance {
    rotation: vec4<f32>,
    bounds: vec4<f32>, uv: vec4<f32>, tint: vec4<f32>,
    radii: vec4<f32>, clip_rect: vec4<f32>, clip_radii: vec4<f32>,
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
    let raw_output = inst.radii.x < -0.5;
    let radii = select(pnl_radii(inst.bounds, inst.radii), vec4<f32>(0.0), raw_output);
    let has_radii = !raw_output && max(max(radii.x, radii.y), max(radii.z, radii.w)) > 0.0;
    let grow = select(0.0, 1.0, has_radii && any(inst.rotation.xy != vec2<f32>(0.0)));
    let quad = inst.bounds + vec4<f32>(-grow, -grow, 2.0 * grow, 2.0 * grow);
    let pixel = atlas_pixel(quad, c, inst.rotation.xy);
    let upright = quad.xy + c * quad.zw;
    let flags = select(0u, 1u, has_radii) | select(0u, 2u, inst.clip_rect.z >= 0.0) | select(0u, 4u, raw_output);
    let tint = vec4<f32>(inst.tint.rgb * inst.tint.a, inst.tint.a);
    return VertexOut(
        pixel_to_ndc(pixel),
        mix(inst.uv.xy, inst.uv.zw, (c * quad.zw - grow) / max(inst.bounds.zw, vec2<f32>(1e-4))),
        vec3<u32>(pack2x16float(tint.rg), pack2x16float(tint.ba), flags),
        shape_local(upright, inst.bounds),
        vec3<u32>(pack_half_u16(inst.bounds.zw * 0.5), pack2x16float(radii.xy), pack2x16float(radii.zw)),
        shape_local(pixel, inst.clip_rect),
        pack_shape(inst.clip_rect, inst.clip_radii),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.tint_and_flags.z;
    let cov = clip_cov(in.clip_p, in.clip_packed, (flags & 2u) != 0u)
        * clip_cov(in.local_p, in.shape_packed, (flags & 1u) != 0u);
    let tint = unpack_vec4_f16(in.tint_and_flags.xy);
    let sample = textureSampleLevel(image_tex, image_sampler, in.uv, 0.0);
    if (flags & 4u) != 0u { return sample * (tint.a * cov); }
    return ui_premul_to_output(vec4<f32>(sample.rgb * tint.rgb, sample.a * tint.a)) * cov;
}
"#;

const WINDOW_CORNER_MASK_WGSL: &str = r#"
struct Globals {
    viewport_and_blur: vec4<f32>, reproj_linear: vec4<f32>, reproj_offset: vec4<f32>, window_clip: vec4<f32>,
    paper_x: vec4<f32>, paper_y: vec4<f32>,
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
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vertex % 6u];
    let w = globals.window_clip.x;
    let h = globals.window_clip.y;
    let r = min(globals.window_clip.z, 0.5 * min(w, h));
    let span = min(vec2<f32>(ceil(r) + 1.0), vec2<f32>(w, h) * 0.5);
    let is_right = (corner & 1u) != 0u;
    let is_bottom = (corner & 2u) != 0u;
    let pixel = vec2<f32>(
        mix(select(0.0, w - span.x, is_right), select(span.x, ceil(w), is_right), c.x),
        mix(select(0.0, h - span.y, is_bottom), select(span.y, ceil(h), is_bottom), c.y),
    );
    let q = vec2<f32>(select(r - pixel.x, pixel.x - (w - r), is_right), select(r - pixel.y, pixel.y - (h - r), is_bottom));
    let uv = pixel * globals.viewport_and_blur.xy;
    return CornerOut(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), q, r);
}

@fragment
fn fs_window_corner(in: CornerOut) -> @location(0) vec4<f32> {
    let d = length(max(in.q, vec2<f32>(0.0))) + min(max(in.q.x, in.q.y), 0.0) - in.radius;
    return vec4<f32>(0.0, 0.0, 0.0, clamp(0.5 - d, 0.0, 1.0));
}
"#;

const FILL_WGSL: &str = r#"
struct FillInstance {
    bounds: vec4<f32>, radii: vec4<f32>, clip_rect: vec4<f32>, clip_radii: vec4<f32>,
    border_color: vec4<f32>, fill_params: vec4<f32>, params: vec4<f32>,
    stop_offsets_0: vec4<f32>, stop_offsets_1: vec4<f32>, stop_colors: array<vec4<f32>, 8>,
};

@group(1) @binding(0) var<storage, read> instances: array<FillInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) pixel: vec2<f32>,
    @location(2) clip_p: vec2<f32>,
    @location(3) @interpolate(flat) inst_idx: u32,
    @location(4) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let pixel = mix(inst.bounds.xy - vec2<f32>(1.0), inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0), quad_corner(vertex));
    return VertexOut(
        pixel_to_ndc(pixel),
        shape_local(pixel, inst.bounds),
        pixel,
        shape_local(pixel, inst.clip_rect),
        instance,
        vec4<u32>(pack_shape(inst.clip_rect, inst.clip_radii), select(0u, 1u, inst.clip_rect.z >= 0.0)),
    );
}

fn sample_fill_stops(idx: u32, t: f32) -> vec4<f32> {
    let count = min(u32(instances[idx].params.y + 0.5), 8u);
    if count == 0u { return vec4<f32>(0.0); }
    if count == 1u { return ui_to_output(instances[idx].stop_colors[0]); }
    let o0 = instances[idx].stop_offsets_0;
    let o1 = instances[idx].stop_offsets_1;
    var offsets = array<f32, 8>(o0.x, o0.y, o0.z, o0.w, o1.x, o1.y, o1.z, o1.w);
    if t <= offsets[0] { return ui_to_output(instances[idx].stop_colors[0]); }
    var prev_o = offsets[0];
    var prev_i: u32 = 0u;
    for (var i: u32 = 1u; i < count; i = i + 1u) {
        let next_o = offsets[i];
        if t <= next_o {
            let frac = clamp((t - prev_o) / max(next_o - prev_o, 1e-6), 0.0, 1.0);
            return mix(ui_to_output(instances[idx].stop_colors[prev_i]), ui_to_output(instances[idx].stop_colors[i]), frac);
        }
        prev_o = next_o;
        prev_i = i;
    }
    return ui_to_output(instances[idx].stop_colors[prev_i]);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let idx = in.inst_idx;
    let bounds = instances[idx].bounds;
    let fill_cfg = instances[idx].params;
    let d = local_shape_sdf(in.local_p, bounds.zw * 0.5, pnl_radii(bounds, instances[idx].radii), fill_cfg.w > 0.5);
    let outer = clamp(0.5 - d, 0.0, 1.0) * clip_cov(in.clip_p, in.clip_packed.xyz, in.clip_packed.w != 0u);
    if outer <= 0.0 { discard; }
    let kind = u32(fill_cfg.x + 0.5);
    let fp = instances[idx].fill_params;
    var fill_out = vec4<f32>(0.0);
    if kind == 0u {
        let dir = fp.zw - fp.xy;
        let denom = dot(dir, dir);
        fill_out = sample_fill_stops(idx, select(0.0, dot(in.pixel - fp.xy, dir) / denom, denom > 1e-6));
    } else if kind == 1u {
        fill_out = sample_fill_stops(idx, select(0.0, length(in.pixel - fp.xy) / fp.z, fp.z > 1e-6));
    } else {
        let cell = vec2<i32>(floor((in.pixel - bounds.xy) / max(fp.x, 1.0)));
        fill_out = ui_to_output(select(instances[idx].stop_colors[0], instances[idx].stop_colors[1], ((cell.x + cell.y) & 1) != 0));
    }
    var out_color = fill_out;
    let border_src = instances[idx].border_color;
    if fill_cfg.z > 0.0 && border_src.a > 0.0 {
        let border_c = ui_to_output(border_src) * (1.0 - clamp(0.5 - (d + fill_cfg.z), 0.0, 1.0));
        out_color = border_c + fill_out * (1.0 - border_c.a);
    }
    return out_color * outer;
}
"#;

const STROKE_WGSL: &str = r#"
struct StrokeInstance {
    bounds: vec4<f32>, radii: vec4<f32>, color: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>, params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<StrokeInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) clip_p: vec2<f32>,
    @location(2) @interpolate(flat) shape_a: vec4<f32>,
    @location(3) @interpolate(flat) shape_b: vec4<f32>,
    @location(4) @interpolate(flat) color_out: vec4<f32>,
    @location(5) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let is_ring = inst.params.w > 0.5;
    var pixel = vec2<f32>(0.0);
    var local_p = vec2<f32>(0.0);
    var shape_a = vec4<f32>(0.0);
    var shape_b = vec4<f32>(0.0);
    if is_ring {
        let r_outer = inst.bounds.z + inst.bounds.w + 1.5;
        pixel = mix(inst.bounds.xy - vec2<f32>(r_outer), inst.bounds.xy + vec2<f32>(r_outer), c);
        local_p = pixel - inst.bounds.xy;
        shape_a = vec4<f32>(inst.bounds.z, inst.bounds.w, inst.params.x, inst.params.y);
        shape_b = inst.radii;
    } else {
        let expand = max(inst.params.y, 0.0) + 1.5;
        pixel = mix(inst.bounds.xy - vec2<f32>(expand), inst.bounds.xy + inst.bounds.zw + vec2<f32>(expand), c);
        local_p = shape_local(pixel, inst.bounds);
        shape_a = vec4<f32>(inst.bounds.zw * 0.5, inst.params.x, inst.params.y);
        shape_b = pnl_radii(inst.bounds, inst.radii);
    }
    let flags = select(0u, 1u, is_ring)
        | select(0u, 2u, !is_ring && inst.params.z > 0.5)
        | select(0u, 4u, inst.clip_rect.z >= 0.0);
    return VertexOut(
        pixel_to_ndc(pixel), local_p, shape_local(pixel, inst.clip_rect),
        shape_a, shape_b, ui_to_output(inst.color),
        vec4<u32>(pack_shape(inst.clip_rect, inst.clip_radii), flags),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.clip_packed.w;
    var cov = 0.0;
    if (flags & 1u) != 0u {
        cov = aa_cov(ring_arc_sdf(in.local_p, in.shape_a, in.shape_b), in.shape_a.y);
    } else {
        let d = local_shape_sdf(in.local_p, in.shape_a.xy, in.shape_b, (flags & 2u) != 0u);
        cov = max(clamp(0.5 - (d - in.shape_a.w), 0.0, 1.0) - clamp(0.5 - (d - in.shape_a.z), 0.0, 1.0), 0.0);
    }
    cov *= clip_cov(in.clip_p, in.clip_packed.xyz, (flags & 4u) != 0u);
    if cov <= 0.0 { discard; }
    return in.color_out * cov;
}
"#;

const CONCAVE_WGSL: &str = r#"
struct ConcaveInstance {
    bounds: vec4<f32>, radii: vec4<f32>, fill: vec4<f32>, border_color: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>, params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<ConcaveInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) clip_p: vec2<f32>,
    @location(2) @interpolate(flat) size_and_bw: vec4<f32>,
    @location(3) @interpolate(flat) radii: vec4<f32>,
    @location(4) @interpolate(flat) fill_out: vec4<f32>,
    @location(5) @interpolate(flat) border_out: vec4<f32>,
    @location(6) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let min_p = inst.bounds.xy - vec2<f32>(1.0);
    let max_p = inst.bounds.xy + inst.bounds.zw + vec2<f32>(1.0);
    let pixel = mix(min_p, max_p, quad_corner(vertex));
    let border_out = ui_to_output(inst.border_color);
    let signed_mode = inst.params.z > 0.5;
    let flags = select(0u, 1u, inst.params.y > 0.5)
        | select(0u, 2u, inst.clip_rect.z >= 0.0)
        | select(0u, 4u, inst.params.x > 0.0 && border_out.a > 0.0)
        | select(0u, 8u, signed_mode);
    let radii = select(
        pnl_radii(inst.bounds, inst.radii),
        pnl_radii_signed(inst.bounds, inst.radii),
        signed_mode,
    );
    return VertexOut(
        pixel_to_ndc(pixel),
        shape_local(pixel, inst.bounds),
        shape_local(pixel, inst.clip_rect),
        vec4<f32>(inst.bounds.zw * 0.5, inst.params.x, 0.0),
        radii,
        ui_to_output(inst.fill),
        border_out,
        vec4<u32>(pack_shape(inst.clip_rect, inst.clip_radii), flags),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.clip_packed.w;
    let is_circle = (flags & 1u) != 0u;
    let half = in.size_and_bw.xy;
    var d_outer = 0.0;
    var d_border = 0.0;
    if (flags & 8u) != 0u {
        d_outer = signed_shape_sdf(in.local_p, half, in.radii, is_circle);
        d_border = d_outer;
    } else {
        let size = half * 2.0;
        let p = in.local_p + half;
        let q_box = abs(in.local_p) - half;
        let d_box = length(max(q_box, vec2<f32>(0.0))) + min(max(q_box.x, q_box.y), 0.0);
        var d_arc = concave_corner_arc(-1e9, in.radii.x, p, is_circle);
        d_arc = concave_corner_arc(d_arc, in.radii.y, vec2<f32>(size.x - p.x, p.y), is_circle);
        d_arc = concave_corner_arc(d_arc, in.radii.z, size - p, is_circle);
        d_arc = concave_corner_arc(d_arc, in.radii.w, vec2<f32>(p.x, size.y - p.y), is_circle);
        d_outer = max(d_box, d_arc);
        d_border = d_arc;
    }
    let clip = clip_cov(in.clip_p, in.clip_packed.xyz, (flags & 2u) != 0u);
    let outer = clamp(0.5 - d_outer, 0.0, 1.0) * clip;
    if outer <= 0.0 { discard; }
    var out_color = in.fill_out;
    if (flags & 4u) != 0u {
        let border_cov = 1.0 - clamp(0.5 - (d_border + in.size_and_bw.z), 0.0, 1.0);
        let border_c = in.border_out * border_cov;
        out_color = border_c + in.fill_out * (1.0 - border_c.a);
    }
    return out_color * outer;
}
"#;

const GLASS_ARC_WGSL: &str = r#"
struct StrokeInstance {
    bounds: vec4<f32>, radii: vec4<f32>, color: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>, params: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<StrokeInstance>;
@group(2) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(2) @binding(1) var backdrop_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p: vec2<f32>,
    @location(1) clip_p: vec2<f32>,
    @location(2) backdrop_uv: vec2<f32>,
    @location(3) @interpolate(flat) shape_a: vec4<f32>,
    @location(4) @interpolate(flat) shape_b: vec4<f32>,
    @location(5) @interpolate(flat) tint_out: vec4<f32>,
    @location(6) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let r_outer = inst.bounds.z + inst.bounds.w + 1.5;
    let pixel = mix(inst.bounds.xy - vec2<f32>(r_outer), inst.bounds.xy + vec2<f32>(r_outer), c);
    let tf = globals.reproj_linear;
    let mapped = vec2<f32>(tf.x * pixel.x + tf.z * pixel.y, tf.y * pixel.x + tf.w * pixel.y);
    let uv = (mapped + globals.reproj_offset.xy) * globals.viewport_and_blur.zw;
    let opacity_q = u32(round(clamp(inst.params.z, 0.0, 1.0) * 255.0)) & 0xffu;
    let flags = select(0u, 1u, globals.reproj_offset.z > 0.5)
        | select(0u, 2u, inst.clip_rect.z >= 0.0)
        | (opacity_q << 8u) | (u32(globals.reproj_offset.w) << 28u);
    return VertexOut(
        pixel_to_ndc(pixel),
        pixel - inst.bounds.xy,
        shape_local(pixel, inst.clip_rect),
        uv,
        vec4<f32>(inst.bounds.z, inst.bounds.w, inst.params.x, inst.params.y),
        inst.radii,
        ui_to_output(inst.color),
        vec4<u32>(pack_shape(inst.clip_rect, inst.clip_radii), flags),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = in.clip_packed.w;
    let d = ring_arc_sdf(in.local_p, in.shape_a, in.shape_b);
    let clip = clip_cov(in.clip_p, in.clip_packed.xyz, (flags & 2u) != 0u);
    let cov = aa_cov(d, in.shape_a.y) * clip;
    if cov <= 0.0 { discard; }
    var body = in.tint_out;
    if (flags & 1u) != 0u {
        let uv = clamp(in.backdrop_uv, vec2<f32>(0.0), vec2<f32>(1.0));
        let blurred = textureSampleLevel(backdrop_tex, backdrop_sampler, uv, 0.0);
        body = composite_glass_backdrop(in.tint_out, blurred, flags, in.position.xy);
    }
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);
    return body * (cov * opacity);
}
"#;

const POLYLINE_WGSL: &str = r#"
struct CapsuleInstance {
    endpoints: vec4<f32>, radii: vec4<f32>, color_a: vec4<f32>, color_b: vec4<f32>,
    clip_rect: vec4<f32>, clip_radii: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<CapsuleInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) pixel: vec2<f32>,
    @location(1) clip_p: vec2<f32>,
    @location(2) @interpolate(flat) endpoints: vec4<f32>,
    @location(3) @interpolate(flat) radii: vec4<f32>,
    @location(4) @interpolate(flat) color_a_out: vec4<f32>,
    @location(5) @interpolate(flat) color_b_out: vec4<f32>,
    @location(6) @interpolate(flat) clip_packed: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let ra = max(inst.radii.x, 0.0);
    let rb = max(inst.radii.y, 0.0);
    let ba = inst.endpoints.zw - inst.endpoints.xy;
    let h = length(ba);
    let dir = select(vec2<f32>(1.0, 0.0), ba / max(h, 1e-4), h > 1e-4);
    let pad = max(ra, rb) + 1.5;
    let extent = max(inst.radii.xy, inst.radii.zw);
    let pixel = inst.endpoints.xy + dir * mix(-extent.x - 1.5, h + extent.y + 1.5, c.x) + vec2<f32>(-dir.y, dir.x) * mix(-pad, pad, c.y);
    return VertexOut(
        pixel_to_ndc(pixel), pixel, shape_local(pixel, inst.clip_rect),
        inst.endpoints, inst.radii, ui_to_output(inst.color_a), ui_to_output(inst.color_b),
        vec4<u32>(pack_shape(inst.clip_rect, inst.clip_radii), select(0u, 1u, inst.clip_rect.z >= 0.0)),
    );
}

fn cubic_cap_distance(across: f32, along: f32, radius: f32, depth: f32) -> f32 {
    if depth <= 0.0 || radius <= 0.0 { return max(across - radius, along); }
    let z = along / depth;
    let u = across / radius;
    let k = 1.0 + 0.5 * z;
    let implicit = u*u - (1.0 - z)*k*k;
    let gradient = vec2<f32>(2.0 * u / radius, 1.5 * z * k / depth);
    return max(along - depth, implicit / max(length(gradient), 0.00001));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let pa = in.endpoints.xy;
    let pb = in.endpoints.zw;
    let ra = in.radii.x;
    let rb = in.radii.y;
    let ba = pb - pa;
    let h = length(ba);
    var d = 0.0;
    var t = 0.0;
    if h <= 1e-4 {
        d = length(in.pixel - pa) - max(ra, rb);
    } else if any(in.radii.zw >= vec2<f32>(0.0)) {
        let dir = ba / h;
        let rel = in.pixel - pa;
        let along = dot(rel, dir);
        let across = abs(dot(rel, vec2<f32>(-dir.y, dir.x)));
        t = clamp(along / h, 0.0, 1.0);
        d = (across - mix(ra, rb, t)) * h / length(vec2<f32>(h, rb - ra));
        if along < 0.0 {
            d = select(length(rel) - ra, cubic_cap_distance(across, -along, ra, in.radii.z), in.radii.z >= 0.0);
        } else if along > h {
            d = select(length(in.pixel - pb) - rb, cubic_cap_distance(across, along - h, rb, in.radii.w), in.radii.w >= 0.0);
        }
    } else if ra - rb >= h {
        d = length(in.pixel - pa) - ra;
    } else if rb - ra >= h {
        d = length(in.pixel - pb) - rb;
        t = 1.0;
    } else {
        let dir = ba / h;
        let rel = in.pixel - pa;
        let q = vec2<f32>(abs(dot(rel, vec2<f32>(-dir.y, dir.x))), dot(rel, dir));
        t = clamp(q.y / h, 0.0, 1.0);
        let b = (ra - rb) / h;
        let a = sqrt(max(1.0 - b * b, 0.0));
        let k = dot(q, vec2<f32>(-b, a));
        if k < 0.0 { d = length(q) - ra; }
        else if k > a * h { d = length(q - vec2<f32>(0.0, h)) - rb; }
        else { d = dot(q, vec2<f32>(a, b)) - ra; }
    }
    let cov = aa_cov(d, mix(ra, rb, t)) * clip_cov(in.clip_p, in.clip_packed.xyz, in.clip_packed.w != 0u);
    if cov <= 0.0 { discard; }
    return mix(in.color_a_out, in.color_b_out, t) * cov;
}
"#;

const UI_BACKDROP_BLUR_WGSL: &str = r#"
struct UiBlurPass {
    inv_target: vec2<f32>,
    half_texel: vec2<f32>,
    max_uv: vec2<f32>,
    offset: f32,
    _pad: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(1) @binding(0) var<uniform> pass_data: UiBlurPass;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn mirror_uv(uv: vec2<f32>, max_uv: vec2<f32>) -> vec2<f32> {
    let below = abs(uv);
    return clamp(max_uv - abs(max_uv - below), vec2<f32>(0.0), max_uv);
}

fn tap(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(src_tex, linear_sampler, mirror_uv(uv, pass_data.max_uv), 0.0);
}

@fragment
fn fs_down(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = p.xy * pass_data.inv_target;
    let h = pass_data.half_texel * pass_data.offset;
    var sum = tap(uv) * 4.0;
    sum += tap(uv - h);
    sum += tap(uv + h);
    sum += tap(uv + vec2<f32>(h.x, -h.y));
    sum += tap(uv - vec2<f32>(h.x, -h.y));
    return sum * 0.125;
}

@fragment
fn fs_up(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = p.xy * pass_data.inv_target;
    let h = pass_data.half_texel * pass_data.offset;
    var sum = tap(uv + vec2<f32>(-2.0 * h.x, 0.0));
    sum += tap(uv + vec2<f32>(-h.x, h.y)) * 2.0;
    sum += tap(uv + vec2<f32>(0.0, 2.0 * h.y));
    sum += tap(uv + vec2<f32>(h.x, h.y)) * 2.0;
    sum += tap(uv + vec2<f32>(2.0 * h.x, 0.0));
    sum += tap(uv + vec2<f32>(h.x, -h.y)) * 2.0;
    sum += tap(uv + vec2<f32>(0.0, -2.0 * h.y));
    sum += tap(uv + vec2<f32>(-h.x, -h.y)) * 2.0;
    return sum / 12.0;
}
"#;

const UI_BACKDROP_COMBINE_WGSL: &str = r#"
struct UiCombine {
    reproj_linear: vec4<f32>,
    reproj_offset: vec4<f32>,
    canvas_uv_scale: vec2<f32>,
    has_canvas: u32,
    flags: u32,
};

@group(0) @binding(0) var base_tex: texture_2d<f32>;
@group(0) @binding(1) var base_sampler: sampler;
@group(1) @binding(0) var canvas_tex: texture_2d<f32>;
@group(1) @binding(1) var canvas_sampler: sampler;
@group(2) @binding(0) var<uniform> combine: UiCombine;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_combine(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let base = textureLoad(base_tex, vec2<i32>(p.xy), 0);
    if combine.has_canvas == 0u {
        return base;
    }
    let phys = p.xy * 4.0;
    let tf = combine.reproj_linear;
    let mapped = vec2<f32>(tf.x * phys.x + tf.z * phys.y, tf.y * phys.x + tf.w * phys.y) + combine.reproj_offset.xy;
    let canvas_uv = clamp(mapped * combine.canvas_uv_scale, vec2<f32>(0.0), vec2<f32>(1.0));
    let canvas_sample = textureSampleLevel(canvas_tex, canvas_sampler, canvas_uv, 0.0);
    let canvas_rgb = backdrop_to_output(canvas_sample, combine.flags);
    return vec4<f32>(base.rgb + canvas_rgb * max(1.0 - base.a, 0.0), 1.0);
}
"#;

const REPLACE_WEIGHTED_COMPONENT: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::Constant,
    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
    operation: wgpu::BlendOperation::Add,
};
const REPLACE_WEIGHTED_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: REPLACE_WEIGHTED_COMPONENT,
    alpha: REPLACE_WEIGHTED_COMPONENT,
};

#[derive(Clone, Copy)]
pub(crate) enum LazyKind {
    ShadowSdf = 0,
    Fill = 1,
    Stroke = 2,
    Concave = 3,
    Polyline = 4,
    GlassArc = 5,
    ConcaveReplace = 6,
    QuadSdfReplace = 7,
}

impl LazyKind {
    const ALL: [Self; 8] = [
        Self::ShadowSdf,
        Self::Fill,
        Self::Stroke,
        Self::Concave,
        Self::Polyline,
        Self::GlassArc,
        Self::ConcaveReplace,
        Self::QuadSdfReplace,
    ];

    fn meta(self) -> (&'static str, &'static str, wgpu::BlendState) {
        let premul = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        match self {
            Self::ShadowSdf => ("ui shadow_sdf", SHADOW_SDF_WGSL, premul),
            Self::Fill => ("ui fill", FILL_WGSL, premul),
            Self::Stroke => ("ui stroke", STROKE_WGSL, premul),
            Self::Concave => ("ui concave", CONCAVE_WGSL, premul),
            Self::Polyline => ("ui polyline", POLYLINE_WGSL, premul),
            Self::GlassArc => ("ui glass_arc", GLASS_ARC_WGSL, premul),
            Self::ConcaveReplace => ("ui concave_replace", CONCAVE_WGSL, REPLACE_WEIGHTED_BLEND),
            Self::QuadSdfReplace => ("ui quad_sdf_replace", QUAD_SDF_WGSL, REPLACE_WEIGHTED_BLEND),
        }
    }
}

struct LazyPipelineSpec<'a> {
    layout: &'a wgpu::PipelineLayout,
    shader_prelude: &'a Arc<str>,
    label: &'static str,
    body: &'static str,
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
    cache: Option<&'a wgpu::PipelineCache>,
    host: &'a PipelineHost,
}

#[derive(Default)]
struct LazyPipeline {
    slot: Arc<PipelineSlot>,
    prewarm_queued: bool,
}

impl LazyPipeline {
    fn get(&self) -> Option<&wgpu::RenderPipeline> { self.slot.get() }

    fn ensure(&self, device: &wgpu::Device, spec: LazyPipelineSpec<'_>) -> Option<&wgpu::RenderPipeline> {
        self.slot.ensure(spec.host, || compile_lazy_pipeline(device, spec))
    }

    fn enqueue_prewarm(slot: &Arc<PipelineSlot>, device: &wgpu::Device, spec: LazyPipelineSpec<'_>, queue: &mut PrewarmQueue) {
        let (device, layout, prelude, host) = (device.clone(), spec.layout.clone(), Arc::clone(spec.shader_prelude), spec.host.clone());
        let (label, body, format, blend, cache) = (spec.label, spec.body, spec.format, spec.blend, spec.cache.cloned());
        let weak = Arc::downgrade(slot);
        queue.push(move || {
            let Some(slot) = weak.upgrade() else { return };
            let _ = slot.ensure(&host, || {
                compile_lazy_pipeline(&device, LazyPipelineSpec {
                    layout: &layout, shader_prelude: &prelude, label, body, format, blend, cache: cache.as_ref(), host: &host,
                })
            });
        });
    }
}

pub(crate) struct UiPipelines {
    pub(crate) space: SurfaceColorSpace,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) shader_prelude: Arc<str>,
    pub(crate) saved_cache: Option<wgpu::PipelineCache>,
    pub(crate) host: PipelineHost,
    layout_storage_only: wgpu::PipelineLayout,
    layout_fill: wgpu::PipelineLayout,
    layout_textured: wgpu::PipelineLayout,
    pub(crate) globals_layout: wgpu::BindGroupLayout,
    pub(crate) storage_layout: wgpu::BindGroupLayout,
    pub(crate) vertex_frag_storage_layout: wgpu::BindGroupLayout,
    pub(crate) frag_storage_layout: wgpu::BindGroupLayout,
    pub(crate) tex_sampler_layout: wgpu::BindGroupLayout,
    pub(crate) glyph_atlas_layout: wgpu::BindGroupLayout,
    pub(crate) ui_blur_uniform_layout: wgpu::BindGroupLayout,
    pub(crate) ui_combine_uniform_layout: wgpu::BindGroupLayout,
    eager: Arc<OnceLock<EagerPipelines>>,
    lazy: [LazyPipeline; 8],
}

pub(crate) struct EagerPipelines {
    pub(crate) quad_sdf: wgpu::RenderPipeline,
    pub(crate) quad_solid: wgpu::RenderPipeline,
    pub(crate) quad_solid_opaque: wgpu::RenderPipeline,
    pub(crate) scissor_clear: wgpu::RenderPipeline,
    pub(crate) window_corner_mask: wgpu::RenderPipeline,
    pub(crate) shadow_mask: wgpu::RenderPipeline,
    pub(crate) glass: wgpu::RenderPipeline,
    pub(crate) glass_interior: wgpu::RenderPipeline,
    pub(crate) glyph: wgpu::RenderPipeline,
    pub(crate) image: wgpu::RenderPipeline,
    pub(crate) ui_blur_down: wgpu::RenderPipeline,
    pub(crate) ui_blur_up: wgpu::RenderPipeline,
    pub(crate) ui_blur_combine: wgpu::RenderPipeline,
}

fn storage_bgl(device: &wgpu::Device, label: &str, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn pipe_layout(device: &wgpu::Device, label: &str, layouts: &[Option<&wgpu::BindGroupLayout>]) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_render_pipeline(
    host: &PipelineHost,
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    vs: &str,
    fs: &str,
    target_format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
    cache: Option<&wgpu::PipelineCache>,
) -> CompiledPipeline {
    host.compile(device, &wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: target_format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}

impl UiPipelines {
    pub(crate) fn compile(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        color_space: SurfaceColorSpace,
        cache: Option<&wgpu::PipelineCache>,
        host: PipelineHost,
    ) -> Self {
        let backdrop_color = backdrop_color_prelude(format, color_space);
        let color = format!("{BASE_COLOR_WGSL}\n{backdrop_color}");
        let prelude = shared_prelude(&color);

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<GlobalsUniform>() as u64),
                },
                count: None,
            }],
        });
        let storage_layout = storage_bgl(device, "ui instance storage layout", wgpu::ShaderStages::VERTEX);
        let vertex_frag_storage_layout = storage_bgl(device, "ui vertex fragment storage layout", wgpu::ShaderStages::VERTEX_FRAGMENT);
        let frag_storage_layout = storage_bgl(device, "ui fragment storage layout", wgpu::ShaderStages::FRAGMENT);
        let tex_sampler_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui texture sampler layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ..tex_entry(0) },
                wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ..sampler_entry(1) },
            ],
        });
        let glyph_atlas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui glyph atlas layout"),
            entries: &[tex_entry(0), tex_entry(1), sampler_entry(2)],
        });
        let ui_blur_uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui backdrop blur uniform layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<UiBlurPassUniform>() as u64),
                },
                count: None,
            }],
        });
        let ui_combine_uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui backdrop combine uniform layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<UiCombineUniform>() as u64),
                },
                count: None,
            }],
        });

        let layout_storage_only = pipe_layout(device, "ui storage pipeline layout", &[Some(&globals_layout), Some(&storage_layout)]);
        let layout_fill = pipe_layout(device, "ui fill pipeline layout", &[Some(&globals_layout), Some(&vertex_frag_storage_layout)]);
        let layout_textured = pipe_layout(device, "ui textured pipeline layout", &[Some(&globals_layout), Some(&storage_layout), Some(&tex_sampler_layout)]);
        let layout_glyph = pipe_layout(device, "ui glyph pipeline layout", &[Some(&globals_layout), Some(&storage_layout), Some(&glyph_atlas_layout)]);
        let layout_clear = pipe_layout(device, "ui scissor clear layout", &[]);
        let layout_globals_only = pipe_layout(device, "ui globals only layout", &[Some(&globals_layout)]);
        let layout_ui_blur = pipe_layout(device, "ui backdrop blur layout", &[Some(&tex_sampler_layout), Some(&ui_blur_uniform_layout)]);
        let layout_ui_combine = pipe_layout(device, "ui backdrop combine layout", &[Some(&tex_sampler_layout), Some(&tex_sampler_layout), Some(&ui_combine_uniform_layout)]);

        let shader = |label: &str, source: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let make = |label: &str, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, vs: &str, fs: &str, blend: wgpu::BlendState| {
            create_render_pipeline(&host, device, label, layout, module, vs, fs, format, blend, cache)
        };
        let premul = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;

        let compile_group_a = || {
            let quad_mod = shader("ui quad_sdf", format!("{prelude}\n{QUAD_SDF_WGSL}"));
            let quad_sdf = make("ui quad_sdf", &layout_storage_only, &quad_mod, "vs_main", "fs_main", premul);
            let solid_mod = shader("ui quad_solid", format!("{color}\n{QUAD_SOLID_WGSL}"));
            let quad_solid = make("ui quad_solid", &layout_storage_only, &solid_mod, "vs_solid", "fs_solid", premul);
            let quad_solid_opaque = make("ui quad_solid_opaque", &layout_storage_only, &solid_mod, "vs_solid", "fs_solid", wgpu::BlendState::REPLACE);
            let clear_mod = shader("ui scissor_clear", SCISSOR_CLEAR_WGSL.to_owned());
            let scissor_clear = make("ui scissor_clear", &layout_clear, &clear_mod, "vs_clear", "fs_clear", wgpu::BlendState::REPLACE);
            let corner_mod = shader("ui window_corner_mask", WINDOW_CORNER_MASK_WGSL.to_owned());
            let mul_src_alpha = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::SrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            let window_corner_mask = make("ui window_corner_mask", &layout_globals_only, &corner_mod, "vs_window_corner", "fs_window_corner", wgpu::BlendState { color: mul_src_alpha, alpha: mul_src_alpha });
            let img_mod = shader("ui image", format!("{prelude}\n{IMAGE_WGSL}"));
            let image = make("ui image", &layout_textured, &img_mod, "vs_main", "fs_main", premul);
            (quad_sdf, quad_solid, quad_solid_opaque, scissor_clear, window_corner_mask, image)
        };
        let compile_group_b = || {
            let shadow_mod = shader("ui shadow_sdf", format!("{prelude}\n{SHADOW_SDF_WGSL}"));
            let shadow_mask = create_render_pipeline(&host, device, "ui shadow_mask", &layout_storage_only, &shadow_mod, "vs_main", "fs_mask", wgpu::TextureFormat::R8Unorm, wgpu::BlendState::REPLACE, cache);
            let glass_mod = shader("ui glass", format!("{prelude}\n{GLASS_WGSL}"));
            let glass = make("ui glass", &layout_textured, &glass_mod, "vs_main", "fs_main", premul);
            let glass_int_mod = shader("ui glass_interior", format!("{color}\n{GLASS_INTERIOR_WGSL}"));
            let glass_interior = make("ui glass_interior", &layout_textured, &glass_int_mod, "vs_interior", "fs_interior", premul);
            let glyph_mod = shader("ui glyph", format!("{prelude}\n{GLYPH_WGSL}"));
            let glyph = make("ui glyph", &layout_glyph, &glyph_mod, "vs_main", "fs_main", premul);
            let blur_mod = shader("ui backdrop blur", UI_BACKDROP_BLUR_WGSL.to_owned());
            let ui_blur_down = create_render_pipeline(&host, device, "ui backdrop blur down", &layout_ui_blur, &blur_mod, "vs_fullscreen", "fs_down", wgpu::TextureFormat::Rgba16Float, wgpu::BlendState::REPLACE, cache);
            let ui_blur_up = create_render_pipeline(&host, device, "ui backdrop blur up", &layout_ui_blur, &blur_mod, "vs_fullscreen", "fs_up", wgpu::TextureFormat::Rgba16Float, wgpu::BlendState::REPLACE, cache);
            let combine_mod = shader("ui backdrop combine", format!("{backdrop_color}\n{UI_BACKDROP_COMBINE_WGSL}"));
            let ui_blur_combine = create_render_pipeline(&host, device, "ui backdrop combine", &layout_ui_combine, &combine_mod, "vs_fullscreen", "fs_combine", wgpu::TextureFormat::Rgba16Float, wgpu::BlendState::REPLACE, cache);
            (shadow_mask, glass, glass_interior, glyph, ui_blur_down, ui_blur_up, ui_blur_combine)
        };

        #[cfg(not(target_arch = "wasm32"))]
        let (group_a, group_b) = std::thread::scope(|scope| {
            let handle = scope.spawn(compile_group_b);
            (compile_group_a(), handle.join().expect("ui shader compile worker panicked"))
        });
        #[cfg(target_arch = "wasm32")]
        let (group_a, group_b) = (compile_group_a(), compile_group_b());
        let (quad_sdf, quad_solid, quad_solid_opaque, scissor_clear, window_corner_mask, image) = group_a;
        let (shadow_mask, glass, glass_interior, glyph, ui_blur_down, ui_blur_up, ui_blur_combine) = group_b;
        let eager = Arc::new(OnceLock::new());
        let published = Arc::clone(&eager);
        host.publish(async move {
            Ok(EagerPipelines {
                quad_sdf: quad_sdf.finish().await?,
                quad_solid: quad_solid.finish().await?,
                quad_solid_opaque: quad_solid_opaque.finish().await?,
                scissor_clear: scissor_clear.finish().await?,
                window_corner_mask: window_corner_mask.finish().await?,
                shadow_mask: shadow_mask.finish().await?,
                glass: glass.finish().await?,
                glass_interior: glass_interior.finish().await?,
                glyph: glyph.finish().await?,
                image: image.finish().await?,
                ui_blur_down: ui_blur_down.finish().await?,
                ui_blur_up: ui_blur_up.finish().await?,
                ui_blur_combine: ui_blur_combine.finish().await?,
            })
        }, move |pipelines| {
            let _ = published.set(pipelines);
        });

        Self {
            space: color_space,
            format,
            shader_prelude: Arc::from(prelude),
            saved_cache: cache.cloned(),
            host,
            layout_storage_only,
            layout_fill,
            layout_textured,
            globals_layout,
            storage_layout,
            vertex_frag_storage_layout,
            frag_storage_layout,
            tex_sampler_layout,
            glyph_atlas_layout,
            ui_blur_uniform_layout,
            ui_combine_uniform_layout,
            eager,
            lazy: std::array::from_fn(|_| LazyPipeline::default()),
        }
    }

    fn lazy_spec(&self, kind: LazyKind) -> LazyPipelineSpec<'_> {
        let (label, body, blend) = kind.meta();
        let layout = match kind {
            LazyKind::Fill => &self.layout_fill,
            LazyKind::GlassArc => &self.layout_textured,
            _ => &self.layout_storage_only,
        };
        LazyPipelineSpec {
            layout,
            shader_prelude: &self.shader_prelude,
            label,
            body,
            format: self.format,
            blend,
            cache: self.saved_cache.as_ref(),
            host: &self.host,
        }
    }

    pub(crate) fn enqueue_lazy_prewarms(&mut self, device: &wgpu::Device, queue: &mut PrewarmQueue) {
        for kind in LazyKind::ALL {
            let idx = kind as usize;
            if self.lazy[idx].prewarm_queued || self.lazy[idx].get().is_some() { continue; }
            LazyPipeline::enqueue_prewarm(&self.lazy[idx].slot, device, self.lazy_spec(kind), queue);
            self.lazy[idx].prewarm_queued = true;
        }
    }

    pub(crate) fn lazy_ready(&self) -> bool {
        self.lazy.iter().all(|p| p.get().is_some())
    }

    pub(crate) fn ensure_lazy(&self, device: &wgpu::Device, kind: LazyKind) -> Option<&wgpu::RenderPipeline> {
        self.lazy[kind as usize].ensure(device, self.lazy_spec(kind))
    }

    pub(crate) fn eager(&self) -> Option<&EagerPipelines> {
        self.eager.get()
    }

    pub(crate) fn lazy(&self, kind: LazyKind) -> Option<&wgpu::RenderPipeline> {
        self.lazy[kind as usize].get()
    }
}

fn compile_lazy_pipeline(device: &wgpu::Device, spec: LazyPipelineSpec<'_>) -> CompiledPipeline {
    let source = format!("{}\n{}", spec.shader_prelude, spec.body);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(spec.label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    create_render_pipeline(
        spec.host,
        device,
        spec.label,
        spec.layout,
        &module,
        "vs_main",
        "fs_main",
        spec.format,
        spec.blend,
        spec.cache,
    )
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
                FILL_WGSL,
                STROKE_WGSL,
                CONCAVE_WGSL,
                POLYLINE_WGSL,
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
        assert_eq!(std::mem::size_of::<GlobalsUniform>(), 96);
    }
}
