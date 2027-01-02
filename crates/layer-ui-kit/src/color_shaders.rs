use std::sync::{Arc, LazyLock};

use layer_core::color::{RgbSpace, oklab};
use ctk_render::{
    CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmQueue, UiRenderer,
};
use ctk_scene::{
    ClipId, CustomDraw, CustomNodeId, CustomParamData, CustomParams, DrawCmd, EffectId,
    ParamReader, ParamWriter, Radii, Rect, ShapeKind, TransformId, f32_key,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ColorControlParams(pub [f32; 12]);

impl CustomParamData for ColorControlParams {
    fn encode_params(&self, dst: &mut [u8]) -> usize {
        let mut w = ParamWriter::new(dst);
        for v in self.0 {
            w.write_f32(v);
        }
        w.finish()
    }

    fn decode_params(src: &[u8]) -> Option<Self> {
        let mut r = ParamReader::new(src);
        let mut out = [0.0f32; 12];
        for slot in &mut out {
            *slot = r.read_f32()?;
        }
        Some(Self(out))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GradientBarParams {
    radii: [f32; 4],
    interp_id: u32,
    checker_cell: f32,
    count: u32,
    headroom: f32,
}

impl CustomParamData for GradientBarParams {
    fn encode_params(&self, dst: &mut [u8]) -> usize {
        let mut w = ParamWriter::new(dst);
        for v in self.radii {
            w.write_f32(v);
        }
        w.write_u32(self.interp_id);
        w.write_f32(self.checker_cell);
        w.write_u32(self.count);
        w.write_f32(self.headroom);
        w.finish()
    }

    fn decode_params(src: &[u8]) -> Option<Self> {
        let mut r = ParamReader::new(src);
        let radii = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        Some(Self {
            radii,
            interp_id: r.read_u32()?,
            checker_cell: r.read_f32()?,
            count: r.read_u32()?,
            headroom: r.read_f32()?,
        })
    }
}

static COLOR_CONTROL_NODE: LazyLock<CustomNodeId> = LazyLock::new(CustomNodeId::allocate);
static GRADIENT_BAR_NODE: LazyLock<CustomNodeId> = LazyLock::new(CustomNodeId::allocate);

pub fn color_control_node_id() -> CustomNodeId { *COLOR_CONTROL_NODE }
pub fn gradient_bar_node_id() -> CustomNodeId { *GRADIENT_BAR_NODE }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorControlKind {
    #[default]
    Wheel,
    EvRamp,
    SvSquare,
    HdrArc,
    HdrSwatch,
}

impl ColorControlKind {
    pub const fn id(self) -> u32 {
        match self {
            Self::Wheel => 0,
            Self::EvRamp => 1,
            Self::SvSquare => 3,
            Self::HdrArc => 4,
            Self::HdrSwatch => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GradientInterpolation {
    #[default]
    Oklab,
    LinearRgb,
    Classic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GradientBarStop {
    pub position: f32,
    pub linear_rgba: [f32; 4],
}

fn fnv1a_step(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn hash_params(kind_id: u32, params: &[f32; 12]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    h = fnv1a_step(h, &kind_id.to_le_bytes());
    for &p in params {
        h = fnv1a_step(h, &f32_key(p).to_le_bytes());
    }
    h
}

pub fn color_control_cmd(
    rect: Rect,
    kind: ColorControlKind,
    params: [f32; 12],
    transform: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) -> DrawCmd {
    if kind == ColorControlKind::HdrSwatch && params[3] >= 0.999 && params[6] == 0.0 {
        let shape = if params[5] > 0.5 {
            ShapeKind::Circle
        } else {
            ShapeKind::Squircle
        };
        let fill = [
            RgbSpace::Srgb.encode(f64::from(params[0].clamp(0.0, 1.0))) as f32,
            RgbSpace::Srgb.encode(f64::from(params[1].clamp(0.0, 1.0))) as f32,
            RgbSpace::Srgb.encode(f64::from(params[2].clamp(0.0, 1.0))) as f32,
            1.0,
        ];
        return DrawCmd::QuadSdf {
            rect,
            radii: Radii::uniform(params[4]),
            shape,
            fill,
            border_color: [0.0; 4],
            border_width: 0.0,
            transform,
            clip,
            effect,
        };
    }

    let kind_id = kind.id();
    let cache_key = match kind {
        ColorControlKind::Wheel
        | ColorControlKind::HdrArc
        | ColorControlKind::SvSquare
        | ColorControlKind::EvRamp => Some(hash_params(kind_id, &params)),
        ColorControlKind::HdrSwatch => None,
    };
    DrawCmd::Custom(CustomDraw {
        node: color_control_node_id(),
        rect,
        cache_key,
        cache_group: kind_id,
        params: CustomParams::encode(&ColorControlParams(params)),
        extra: None,
        transform,
        clip,
        effect,
    })
}

pub struct GradientBarDraw<'a> {
    pub rect: Rect,
    pub radii: Radii,
    pub stops: &'a [GradientBarStop],
    pub interpolation: GradientInterpolation,
    pub checker_cell: f32,
    pub headroom: f32,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

pub fn gradient_bar_cmd(spec: GradientBarDraw<'_>) -> DrawCmd {
    let GradientBarDraw {
        rect,
        radii,
        stops,
        interpolation,
        checker_cell,
        headroom,
        transform,
        clip,
        effect,
    } = spec;
    let count = stops.len().min(32);
    let interp_id = match interpolation {
        GradientInterpolation::Oklab => 0u32,
        GradientInterpolation::LinearRgb => 1u32,
        GradientInterpolation::Classic => 2u32,
    };
    let mut raw = Vec::with_capacity(count * 20);
    for stop in stops.iter().take(count) {
        for c in stop.linear_rgba {
            raw.extend_from_slice(&c.to_le_bytes());
        }
        raw.extend_from_slice(&stop.position.clamp(0.0, 1.0).to_le_bytes());
    }
    let key_params = [
        radii.0[0],
        radii.0[1],
        radii.0[2],
        radii.0[3],
        interp_id as f32,
        checker_cell,
        count as f32,
        headroom,
        0.0,
        0.0,
        0.0,
        0.0,
    ];
    let cache_key = if rect.width * rect.height >= 1024.0 && count > 0 {
        let mut h = hash_params(2, &key_params);
        h = fnv1a_step(h, &raw);
        Some(h)
    } else {
        None
    };
    let params = GradientBarParams {
        radii: radii.0,
        interp_id,
        checker_cell,
        count: count as u32,
        headroom,
    };
    DrawCmd::Custom(CustomDraw {
        node: gradient_bar_node_id(),
        rect,
        cache_key,
        cache_group: 0,
        params: CustomParams::encode(&params),
        extra: Some(Arc::from(raw)),
        transform,
        clip,
        effect,
    })
}

pub fn is_color_control_cmd(cmd: &DrawCmd, kind: ColorControlKind) -> bool {
    matches!(
        cmd,
        DrawCmd::Custom(draw) if draw.node == color_control_node_id() && draw.cache_group == kind.id()
    )
}

pub fn register_capy_render_nodes(renderer: &mut UiRenderer) {
    renderer.register_custom_node(color_control_node_id(), Box::new(ColorControlNode::default()));
    renderer.register_custom_node(gradient_bar_node_id(), Box::new(GradientBarNode::default()));
    renderer.register_icons(crate::icons::capy_icons());
}

fn push_f32s(buf: &mut Vec<u8>, values: &[f32]) {
    for &v in values {
        buf.extend_from_slice(&v.to_le_bytes());
    }
}

const COLOR_CONTROL_COMMON_WGSL: &str = r#"
fn oklab_to_linear_srgb(lab: vec3<f32>) -> vec3<f32> {
    let l = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let ll = l * l * l;
    let mm = m * m * m;
    let ss = s * s * s;
    return vec3<f32>(
        4.0767416621 * ll - 3.3077115913 * mm + 0.2309699292 * ss,
        -1.2684380046 * ll + 2.6097574011 * mm - 0.3413193965 * ss,
        -0.0041960863 * ll - 0.7034186147 * mm + 1.7076147010 * ss,
    );
}

fn map_hdr_shoulder(rgb: vec3<f32>, headroom: f32) -> vec3<f32> {
    let peak = max(max(abs(rgb.r), abs(rgb.g)), abs(rgb.b));
    if peak <= 0.0 {
        return vec3<f32>(0.0);
    }
    let knee = headroom * 0.75;
    let mapped = select(
        headroom - (headroom - knee) * (headroom - knee) / (peak + headroom - 2.0 * knee),
        peak,
        peak <= knee,
    );
    return rgb * (mapped / peak);
}

fn map_picker_linear(rgb: vec3<f32>, headroom: f32) -> vec3<f32> {
    if headroom < 0.0 {
        return max(rgb, vec3<f32>(0.0));
    }
    if headroom == 0.0 {
        return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return max(map_hdr_shoulder(rgb, headroom), vec3<f32>(0.0));
}

fn checker_value(pt: vec2<f32>, cell: f32) -> f32 {
    let c = max(cell, 1.0);
    let ix = i32(floor(pt.x / c));
    let iy = i32(floor(pt.y / c));
    return select(0.58, 0.42, ((ix + iy) & 1) == 1);
}
"#;

const COLOR_CONTROL_WGSL: &str = r#"
struct ColorControlInstance {
    bounds: vec4<f32>,
    params0: vec4<f32>,
    params1: vec4<f32>,
    params2: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_shape: vec4<f32>,
    flags: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<ColorControlInstance>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p_and_t: vec4<f32>,
    @location(1) @interpolate(flat) ctrl_info: vec2<u32>,
    @location(2) @interpolate(flat) params0: vec4<f32>,
    @location(3) @interpolate(flat) params1: vec4<f32>,
    @location(4) @interpolate(flat) params2: vec4<f32>,
    @location(5) clip_p: vec2<f32>,
    @location(6) @interpolate(flat) clip_packed: vec3<u32>,
    @location(7) @interpolate(flat) extra: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = (inst.bounds.xy - vec2<f32>(1.0)) + c * (inst.bounds.zw + vec2<f32>(2.0));
    let half = inst.bounds.zw * 0.5;
    let local_p = pixel - (inst.bounds.xy + half);
    let t = (pixel - inst.bounds.xy) / max(inst.bounds.zw, vec2<f32>(1.0));
    let kind = u32(round(inst.flags.x)) & 7u;
    let has_clip = inst.clip_rect.z >= 0.0;
    let clip_shape = u32(round(clamp(inst.clip_shape.x, 0.0, 2.0))) & 3u;
    let opacity_q = u32(round(clamp(inst.flags.y, 0.0, 1.0) * 255.0)) & 0xffu;
    let flags = kind | select(0u, 8u, has_clip) | (clip_shape << 4u) | (opacity_q << 8u);
    return VertexOut(
        pixel_to_ndc(pixel),
        vec4<f32>(local_p, t),
        vec2<u32>(pack_half_u16(half), flags),
        inst.params0,
        inst.params1,
        inst.params2,
        shape_local(pixel, inst.clip_rect),
        pack_shape(inst.clip_rect, inst.clip_radii),
        inst.flags.zw,
    );
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> vec3<f32> {
    let k = vec3<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0);
    let p = abs(fract(vec3<f32>(h) + k) * 6.0 - 3.0);
    return v * mix(vec3<f32>(1.0), clamp(p - 1.0, vec3<f32>(0.0), vec3<f32>(1.0)), s);
}

fn hue_deg_to_rgb(deg: f32) -> vec3<f32> {
    return hsv_to_rgb(fract(deg / 360.0), 1.0, 1.0);
}

fn okhsv_toe_inv(x: f32) -> f32 {
    return (x * x + 0.206 * x) / ((1.206 / 1.03) * (x + 0.03));
}

fn okhsv_linear_rgb(s: f32, v: f32, ab_st: vec4<f32>) -> vec3<f32> {
    if v <= 0.0 {
        return vec3<f32>(0.0);
    }
    if s <= 0.0 || ab_st.z <= 0.0001 {
        let y = okhsv_toe_inv(v);
        return vec3<f32>(y * y * y);
    }
    let k = 1.0 - 0.5 / ab_st.z;
    let divisor = 0.5 + ab_st.w - ab_st.w * k * s;
    let lv = 1.0 - s * 0.5 / max(divisor, 0.0001);
    let cv = s * ab_st.w * 0.5 / max(divisor, 0.0001);
    let chroma = cv / max(lv, 0.0001);
    let rgb = oklab_to_linear_srgb(vec3<f32>(1.0, ab_st.x * chroma, ab_st.y * chroma));
    let maximum = max(max(rgb.r, rgb.g), max(rgb.b, 0.0001));
    let t_lv = okhsv_toe_inv(lv);
    let t_vlv = okhsv_toe_inv(v * lv);
    let ratio = t_vlv / max(t_lv, 0.0001);
    let factor = (ratio * ratio * ratio) / maximum;
    return max(rgb, vec3<f32>(0.0)) * factor;
}

fn okhsv_hue_preview_linear(hue_deg: f32) -> vec3<f32> {
    let rad = fract(hue_deg / 360.0) * 6.28318530718;
    let a = cos(rad);
    let b = sin(rad);
    let denom = 7.44778970
        + 4.15901240 * b
        + a * (-2.19557347
            + 1.75198401 * b
            + a * (-2.13704948 - 10.02301043 * b
                + a * (-4.24894561 + 5.38770819 * b + 4.69891013 * a)));
    let slope = 0.95 * (0.11516993 + 1.0 / denom);
    let rgb = oklab_to_linear_srgb(vec3<f32>(1.0, slope * a, slope * b));
    let maximum = max(max(rgb.r, rgb.g), max(rgb.b, 0.0001));
    return max(rgb, vec3<f32>(0.0)) / maximum;
}

fn sd_triangle(p: vec2<f32>, p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>) -> f32 {
    let e0 = p1 - p0;
    let e1 = p2 - p1;
    let e2 = p0 - p2;
    let v0 = p - p0;
    let v1 = p - p1;
    let v2 = p - p2;
    let pq0 = v0 - e0 * clamp(dot(v0, e0) / max(dot(e0, e0), 0.000001), 0.0, 1.0);
    let pq1 = v1 - e1 * clamp(dot(v1, e1) / max(dot(e1, e1), 0.000001), 0.0, 1.0);
    let pq2 = v2 - e2 * clamp(dot(v2, e2) / max(dot(e2, e2), 0.000001), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d0 = vec2<f32>(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x));
    let d1 = vec2<f32>(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x));
    let d2 = vec2<f32>(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x));
    let d = min(min(d0, d1), d2);
    return -sqrt(d.x) * sign(d.y);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let half = unpack_half_u16(in.ctrl_info.x);
    let flags = in.ctrl_info.y;
    let clip = clip_cov(in.clip_p, in.clip_packed, (flags & 8u) != 0u, (flags >> 4u) & 3u);
    let kind = flags & 7u;
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);

    if kind == 0u {
        let rel = in.local_p_and_t.xy;
        let size = min(half.x, half.y) * 2.0;
        let outer = size * 0.49;
        let inner = size * 0.38;
        let shape = u32(round(in.params0.y));
        let dist = length(rel);
        let ring_cov = clamp(0.5 - max(dist - outer, inner - dist), 0.0, 1.0);

        var out_col = vec4<f32>(0.0);
        if ring_cov > 0.0 {
            let hue_start = select(-150.0, -174.0, shape == 0u);
            let deg = fract((atan2(rel.y, rel.x) * 57.2957795131 - hue_start) / 360.0) * 360.0;
            let ring_lin = select(
                sdr_decode(hue_deg_to_rgb(deg)),
                okhsv_hue_preview_linear(deg),
                shape == 0u,
            );
            out_col = linear_srgb_to_output(ring_lin, ring_cov);
        }

        var field_cov = 0.0;
        var base_lin = vec3<f32>(0.0);
        if shape == 0u {
            let disc_r = size * 0.38 * 0.86;
            field_cov = clamp(0.5 - (dist - disc_r), 0.0, 1.0);
            if field_cov > 0.0 {
                var nx = rel.x / max(disc_r, 1.0);
                var ny = rel.y / max(disc_r, 1.0);
                let r2 = nx * nx + ny * ny;
                if r2 > 0.999999 {
                    let inv_r = inverseSqrt(r2);
                    nx *= inv_r;
                    ny *= inv_r;
                }
                let t_xy = nx * nx - ny * ny;
                let k = 2.8284271247;
                let a_ell = (sqrt(max(2.0 + t_xy + k * nx, 0.0)) - sqrt(max(2.0 + t_xy - k * nx, 0.0))) * 0.5;
                let b_ell = (sqrt(max(2.0 - t_xy + k * ny, 0.0)) - sqrt(max(2.0 - t_xy - k * ny, 0.0))) * 0.5;
                let s = clamp((a_ell + 1.0) * 0.5, 0.0, 1.0);
                let v = clamp((1.0 - b_ell) * 0.5, 0.0, 1.0);
                base_lin = okhsv_linear_rgb(s, v, in.params1);
            }
        } else if shape == 1u {
            let r_tri = size * 0.38 * 0.94;
            let half_sq = r_tri * 0.7071067812;
            let sq_r = min(size * 0.02, 6.0 * max(in.params2.z, 1.0));
            field_cov = clamp(0.5 - local_shape_sdf(rel, vec2<f32>(half_sq), vec4<f32>(sq_r), SHAPE_CIRCLE), 0.0, 1.0);
            if field_cov > 0.0 {
                let s = clamp((rel.x + half_sq) / max(2.0 * half_sq, 1.0), 0.0, 1.0);
                let v = clamp(1.0 - (rel.y + half_sq) / max(2.0 * half_sq, 1.0), 0.0, 1.0);
                base_lin = sdr_decode(hsv_to_rgb(fract(in.params0.x / 360.0), s, v));
            }
        } else {
            let r_tri = size * 0.38 * 0.94;
            let v0 = vec2<f32>(-0.5 * r_tri, -0.8660254038 * r_tri);
            let v1 = vec2<f32>(-0.5 * r_tri, 0.8660254038 * r_tri);
            let v2 = vec2<f32>(r_tri, 0.0);
            field_cov = clamp(0.5 - sd_triangle(rel, v0, v1, v2), 0.0, 1.0);
            if field_cov > 0.0 {
                let area = (v1.x - v0.x) * (v2.y - v0.y) - (v1.y - v0.y) * (v2.x - v0.x);
                let w0_raw = ((v1.x - rel.x) * (v2.y - rel.y) - (v1.y - rel.y) * (v2.x - rel.x)) / area;
                let w1_raw = ((v2.x - rel.x) * (v0.y - rel.y) - (v2.y - rel.y) * (v0.x - rel.x)) / area;
                let w2_raw = 1.0 - w0_raw - w1_raw;
                let cw = max(vec3<f32>(w0_raw, w1_raw, w2_raw), vec3<f32>(0.0));
                let w = cw / max(cw.x + cw.y + cw.z, 0.000001);
                let hue_rgb = hue_deg_to_rgb(in.params0.x);
                let enc = clamp(vec3<f32>(w.x) + vec3<f32>(w.z) * hue_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
                base_lin = sdr_decode(enc);
            }
        }

        if field_cov > 0.0 {
            let mapped = map_picker_linear(base_lin * in.params0.z, in.params0.w);
            let field_out = linear_srgb_to_output(mapped, field_cov);
            out_col = field_out + out_col * (1.0 - field_out.a);
        }
        return out_col * (clip * opacity);
    }

    if kind == 4u {
        let pt = in.local_p_and_t.xy + half;
        let center = in.params2.xy;
        let rad = in.params1.y;
        let half_w = in.params1.z * 0.5;
        let end_a = in.params1.w;
        let span = max(3.14159265359 - end_a * 2.0, 0.0001);
        let rel = pt - center;
        let ang = atan2(max(rel.y, 0.0), rel.x);
        let frac = clamp((3.14159265359 - end_a - ang) / span, 0.0, 1.0);
        let clamped_a = 3.14159265359 - end_a - frac * span;
        let closest = center + vec2<f32>(rad * cos(clamped_a), rad * sin(clamped_a));
        let dist = length(pt - closest);
        let cov = clamp(half_w - dist + 0.5, 0.0, 1.0);
        if cov <= 0.0 {
            return vec4<f32>(0.0);
        }
        let ev = mix(in.params0.w, in.params1.x, frac);
        let lin = in.params0.rgb * exp2(ev);
        let mapped = map_picker_linear(lin, in.params2.z);
        return linear_srgb_to_output(mapped, cov * clip * opacity);
    }

    if kind == 5u {
        let radius = in.params1.x;
        let is_circle = in.params1.y > 0.5;
        let sd = local_shape_sdf(in.local_p_and_t.xy, half, vec4<f32>(radius), select(SHAPE_SQUIRCLE, SHAPE_CIRCLE, is_circle));
        let cov = clamp(0.5 - sd, 0.0, 1.0);
        if cov <= 0.0 {
            return vec4<f32>(0.0);
        }
        let pt = in.local_p_and_t.xy + half;
        let chk = checker_value(pt, in.params1.w);
        let mapped = map_picker_linear(in.params0.rgb, in.params1.z);
        let a = clamp(in.params0.a, 0.0, 1.0);
        let body_lin = mapped * a + vec3<f32>(chk) * (1.0 - a);
        return linear_srgb_to_output(body_lin, cov * clip * opacity);
    }

    let t = clamp(in.local_p_and_t.z, 0.0, 1.0);

    if kind == 1u {
        let r = select(min(half.x, half.y), in.params1.z, in.params1.z > 0.0);
        let pill_cov = clamp(0.5 - local_shape_sdf(in.local_p_and_t.xy, half, vec4<f32>(r), SHAPE_SQUIRCLE), 0.0, 1.0);
        let ev = mix(in.params0.w, in.params1.x, t);
        let lin = in.params0.rgb * exp2(ev);
        let mapped = map_picker_linear(lin, in.params1.y);
        return linear_srgb_to_output(mapped, pill_cov * clip * opacity);
    }

    let r = select(min(half.x, half.y), in.params0.w, in.params0.w > 0.0);
    let pill_cov = clamp(0.5 - local_shape_sdf(in.local_p_and_t.xy, half, vec4<f32>(r), SHAPE_SQUIRCLE), 0.0, 1.0);
    let ty = clamp(in.local_p_and_t.w, 0.0, 1.0);
    let sv_lin = sdr_decode(hsv_to_rgb(fract(in.params0.x / 360.0), t, 1.0 - ty)) * max(in.params0.y, 0.0);
    let mapped = map_picker_linear(sv_lin, in.params0.z);
    return linear_srgb_to_output(mapped, pill_cov * clip * opacity);
}
"#;

const GRADIENT_BAR_WGSL: &str = r#"
struct GradientBarInstance {
    bounds: vec4<f32>,
    params0: vec4<f32>,
    params1: vec4<f32>,
    radii: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_shape: vec4<f32>,
};

struct GradientStopGpu {
    rgba_linear: vec4<f32>,
    coord_and_pos: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> instances: array<GradientBarInstance>;
@group(2) @binding(0) var<storage, read> gradient_stops: array<GradientStopGpu>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_p_and_t: vec4<f32>,
    @location(1) @interpolate(flat) ctrl_info: vec2<u32>,
    @location(2) @interpolate(flat) params0: vec4<f32>,
    @location(3) @interpolate(flat) params1: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) clip_p: vec2<f32>,
    @location(6) @interpolate(flat) clip_packed: vec3<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = (inst.bounds.xy - vec2<f32>(1.0)) + c * (inst.bounds.zw + vec2<f32>(2.0));
    let half = inst.bounds.zw * 0.5;
    let local_p = pixel - (inst.bounds.xy + half);
    let t = (pixel - inst.bounds.xy) / max(inst.bounds.zw, vec2<f32>(1.0));
    let has_clip = inst.clip_rect.z >= 0.0;
    let clip_shape = u32(round(clamp(inst.clip_shape.x, 0.0, 2.0))) & 3u;
    let opacity_q = u32(round(clamp(inst.params1.w, 0.0, 1.0) * 255.0)) & 0xffu;
    let flags = select(0u, 1u, has_clip) | (clip_shape << 1u) | (opacity_q << 8u);
    return VertexOut(
        pixel_to_ndc(pixel),
        vec4<f32>(local_p, t),
        vec2<u32>(pack_half_u16(half), flags),
        inst.params0,
        inst.params1,
        inst.radii,
        shape_local(pixel, inst.clip_rect),
        pack_shape(inst.clip_rect, inst.clip_radii),
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let half = unpack_half_u16(in.ctrl_info.x);
    let flags = in.ctrl_info.y;
    let clip = clip_cov(in.clip_p, in.clip_packed, (flags & 1u) != 0u, (flags >> 1u) & 3u);
    let opacity = f32((flags >> 8u) & 0xffu) * (1.0 / 255.0);
    let pill_cov = clamp(0.5 - local_shape_sdf(in.local_p_and_t.xy, half, in.radii, SHAPE_SQUIRCLE), 0.0, 1.0);
    if pill_cov <= 0.0 {
        return vec4<f32>(0.0);
    }
    let t = clamp(in.local_p_and_t.z, 0.0, 1.0);
    let stop_offset = u32(round(in.params0.x));
    let stop_count = min(u32(round(in.params0.y)), 32u);
    let interp = u32(round(in.params0.z));
    var sample_lin = vec3<f32>(0.0);
    var sample_a = 1.0;
    if stop_count >= 2u {
        var idx = 0u;
        for (var i = 0u; i + 1u < stop_count; i = i + 1u) {
            if gradient_stops[stop_offset + i + 1u].coord_and_pos.w >= t {
                idx = i;
                break;
            }
            idx = i;
        }
        let sa = gradient_stops[stop_offset + idx];
        let sb = gradient_stops[stop_offset + min(idx + 1u, stop_count - 1u)];
        let pa = sa.coord_and_pos.w;
        let pb = sb.coord_and_pos.w;
        if t <= pa || pb <= pa + 0.000001 {
            sample_lin = sa.rgba_linear.rgb;
            sample_a = sa.rgba_linear.a;
        } else if t >= pb {
            sample_lin = sb.rgba_linear.rgb;
            sample_a = sb.rgba_linear.a;
        } else {
            let u = clamp((t - pa) / (pb - pa), 0.0, 1.0);
            let aa = clamp(sa.rgba_linear.a, 0.0, 1.0);
            let ab = clamp(sb.rgba_linear.a, 0.0, 1.0);
            sample_a = mix(aa, ab, u);
            if sample_a <= 0.00001 {
                sample_lin = vec3<f32>(0.0);
            } else {
                let mixed = (sa.coord_and_pos.xyz * aa * (1.0 - u) + sb.coord_and_pos.xyz * ab * u) / sample_a;
                if interp == 0u {
                    sample_lin = oklab_to_linear_srgb(mixed);
                } else if interp == 2u {
                    sample_lin = sdr_decode(mixed);
                } else {
                    sample_lin = mixed;
                }
            }
        }
    }
    let mapped = map_picker_linear(sample_lin, in.params1.x);
    let pt = in.local_p_and_t.xy + half;
    let chk = checker_value(pt, in.params0.w);
    let a = clamp(sample_a, 0.0, 1.0);
    let comp = mapped * a + vec3<f32>(chk) * (1.0 - a);
    return linear_srgb_to_output(comp, pill_cov * clip * opacity);
}
"#;

struct SlotUpload<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    layout: &'a wgpu::BindGroupLayout,
    label: &'static str,
    initial_cap: u64,
    fallback_zero: bool,
}

fn upload_f32_slot<const N: usize>(
    slot: &mut Option<CustomStorageBuffer>,
    scratch: &mut Vec<u8>,
    items: &[[f32; N]],
    upload: SlotUpload<'_>,
    allocs: &mut u64,
) {
    scratch.clear();
    if items.is_empty() {
        if !upload.fallback_zero {
            return;
        }
        push_f32s(scratch, &[0.0; N]);
    } else {
        for item in items {
            push_f32s(scratch, item);
        }
    }
    let buf = slot.get_or_insert_with(|| {
        *allocs = allocs.saturating_add(1);
        CustomStorageBuffer::new(upload.device, upload.layout, upload.label, upload.initial_cap)
    });
    buf.upload_bytes(upload.device, upload.queue, upload.layout, scratch, allocs);
}

fn buf_capacity(buf: &Option<CustomStorageBuffer>) -> u64 {
    buf.as_ref().map_or(0, CustomStorageBuffer::capacity)
}

#[derive(Default)]
struct NodeBatch<const N: usize> {
    bake_buf: Option<CustomStorageBuffer>,
    direct_buf: Option<CustomStorageBuffer>,
    bake: Vec<[f32; N]>,
    direct: Vec<[f32; N]>,
    sorted_direct: Vec<[f32; N]>,
}

impl<const N: usize> NodeBatch<N> {
    fn clear(&mut self) {
        self.bake.clear();
        self.direct.clear();
        self.sorted_direct.clear();
    }

    fn push_bake(&mut self, inst: [f32; N]) -> u32 {
        let idx = self.bake.len() as u32;
        self.bake.push(inst);
        idx
    }

    fn push_direct(&mut self, inst: [f32; N]) -> u32 {
        let idx = self.direct.len() as u32;
        self.direct.push(inst);
        idx
    }

    fn compact_direct(&mut self, slices: &[(u32, u32)]) -> (u32, u32) {
        let start = self.sorted_direct.len() as u32;
        for &(s, c) in slices {
            let a = s as usize;
            self.sorted_direct.extend_from_slice(&self.direct[a..a + c as usize]);
        }
        (start, self.sorted_direct.len() as u32 - start)
    }

    fn gpu_bytes(&self) -> u64 {
        buf_capacity(&self.bake_buf) + buf_capacity(&self.direct_buf)
    }
}

#[derive(Default)]
pub struct ColorControlNode {
    pipelines: CustomPipelineSlot,
    batch: NodeBatch<32>,
    upload_scratch: Vec<u8>,
}

impl ColorControlNode {
    fn wgsl_body() -> String {
        format!("{COLOR_CONTROL_COMMON_WGSL}\n{COLOR_CONTROL_WGSL}")
    }

    fn build_instance(spec: &CustomDrawSpec<'_>) -> [f32; 32] {
        let mut p = spec.params::<ColorControlParams>().unwrap_or_default().0;
        let kind_id = spec.cmd.cache_group;
        match kind_id {
            0 => p[10] = spec.scale,
            1 => p[6] *= spec.scale,
            3 => p[3] *= spec.scale,
            4 => {
                p[5] *= spec.scale;
                p[6] *= spec.scale;
                p[8] *= spec.scale;
                p[9] *= spec.scale;
            }
            5 => {
                p[4] *= spec.scale;
                p[7] *= spec.scale;
            }
            _ => {}
        }
        let b = spec.px_bounds.to_array();
        let (cr, rd) = (spec.clip_rect, spec.clip_radii);
        [
            b[0], b[1], b[2], b[3],
            p[0], p[1], p[2], p[3],
            p[4], p[5], p[6], p[7],
            p[8], p[9], p[10], p[11],
            cr[0], cr[1], cr[2], cr[3],
            rd[0], rd[1], rd[2], rd[3],
            ctk_render::shape_param(spec.clip_shape), 0.0, 0.0, 0.0,
            kind_id as f32, spec.opacity, 0.0, 0.0,
        ]
    }
}

impl CustomRenderNode for ColorControlNode {
    fn prewarm(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        queue: &mut PrewarmQueue,
    ) {
        self.pipelines.prewarm(
            device, info, queue, "capy color_control", &[info.storage_layout],
            Self::wgsl_body, "vs_main", "fs_main",
        );
    }

    fn pipelines_ready(&self) -> bool { self.pipelines.is_ready() }
    fn begin_frame(&mut self) { self.batch.clear(); }

    fn prepare_bake(
        &mut self, device: &wgpu::Device, info: &CustomRenderInfo<'_>, spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_bake(
            device, info, "capy color_control", &[info.storage_layout],
            Self::wgsl_body, "vs_main", "fs_main",
        );
        self.batch.push_bake(Self::build_instance(spec))
    }

    fn upload_bakes(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>, allocs: &mut u64,
    ) {
        upload_f32_slot(
            &mut self.batch.bake_buf,
            &mut self.upload_scratch,
            &self.batch.bake,
            SlotUpload {
                device, queue, layout: info.storage_layout,
                label: "capy color bake", initial_cap: 2048, fallback_zero: false,
            },
            allocs,
        );
    }

    fn draw_bake<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bake_index: u32) {
        let (Some(pipe), Some(buf)) = (self.pipelines.bake(), self.batch.bake_buf.as_ref()) else {
            return;
        };
        pass.set_pipeline(pipe);
        pass.set_bind_group(1, buf.bind_group(), &[]);
        pass.draw(0..6, bake_index..bake_index + 1);
    }

    fn prepare_direct(
        &mut self, device: &wgpu::Device, info: &CustomRenderInfo<'_>, spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_direct(
            device, info, "capy color_control", &[info.storage_layout],
            Self::wgsl_body, "vs_main", "fs_main",
        );
        self.batch.push_direct(Self::build_instance(spec))
    }

    fn compact_direct(&mut self, slices: &[(u32, u32)]) -> (u32, u32) {
        self.batch.compact_direct(slices)
    }

    fn upload_direct(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>, allocs: &mut u64,
    ) {
        upload_f32_slot(
            &mut self.batch.direct_buf,
            &mut self.upload_scratch,
            &self.batch.sorted_direct,
            SlotUpload {
                device, queue, layout: info.storage_layout,
                label: "capy color direct", initial_cap: 4096, fallback_zero: false,
            },
            allocs,
        );
    }

    fn draw_direct<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32) {
        let (Some(pipe), Some(buf)) = (self.pipelines.direct(), self.batch.direct_buf.as_ref())
        else { return; };
        pass.set_pipeline(pipe);
        pass.set_bind_group(1, buf.bind_group(), &[]);
        pass.draw(0..6, start..start + count);
    }

    fn estimated_gpu_bytes(&self) -> u64 { self.batch.gpu_bytes() }
}

#[derive(Default)]
pub struct GradientBarNode {
    pipelines: CustomPipelineSlot,
    batch: NodeBatch<28>,
    bake_stops_buf: Option<CustomStorageBuffer>,
    direct_stops_buf: Option<CustomStorageBuffer>,
    bake_stops: Vec<[f32; 8]>,
    direct_stops: Vec<[f32; 8]>,
    upload_scratch: Vec<u8>,
}

impl GradientBarNode {
    fn wgsl_body() -> String {
        format!("{COLOR_CONTROL_COMMON_WGSL}\n{GRADIENT_BAR_WGSL}")
    }

    fn decode_and_push_stops(
        extra: Option<&[u8]>,
        interp_id: u32,
        out_stops: &mut Vec<[f32; 8]>,
    ) -> (u32, u32) {
        let offset = out_stops.len() as u32;
        let Some(bytes) = extra else { return (offset, 0); };
        let mut count = 0u32;
        for chunk in bytes.as_chunks::<20>().0.iter().take(32) {
            let f = |i| f32::from_le_bytes([chunk[i], chunk[i + 1], chunk[i + 2], chunk[i + 3]]);
            let (r, g, b, a, pos) = (f(0), f(4), f(8), f(12), f(16));
            let coord = match interp_id {
                0 => {
                    let lab = oklab::to_lab([f64::from(r), f64::from(g), f64::from(b)]);
                    [lab[0] as f32, lab[1] as f32, lab[2] as f32]
                }
                2 => [
                    RgbSpace::Srgb.encode(f64::from(r)) as f32,
                    RgbSpace::Srgb.encode(f64::from(g)) as f32,
                    RgbSpace::Srgb.encode(f64::from(b)) as f32,
                ],
                _ => [r, g, b],
            };
            out_stops.push([r, g, b, a, coord[0], coord[1], coord[2], pos.clamp(0.0, 1.0)]);
            count += 1;
        }
        (offset, count)
    }

    fn build_instance(spec: &CustomDrawSpec<'_>, out_stops: &mut Vec<[f32; 8]>) -> [f32; 28] {
        let p = spec.params::<GradientBarParams>().unwrap_or_default();
        let (stop_offset, stop_count) =
            Self::decode_and_push_stops(spec.cmd.extra.as_deref(), p.interp_id, out_stops);
        let radii = Radii(p.radii.map(|v| v * spec.scale))
            .clamped(spec.px_bounds.width, spec.px_bounds.height)
            .0;
        let b = spec.px_bounds.to_array();
        let (cr, rd) = (spec.clip_rect, spec.clip_radii);
        [
            b[0], b[1], b[2], b[3],
            stop_offset as f32, stop_count as f32, p.interp_id as f32, p.checker_cell * spec.scale,
            p.headroom, 0.0, 0.0, spec.opacity,
            radii[0], radii[1], radii[2], radii[3],
            cr[0], cr[1], cr[2], cr[3],
            rd[0], rd[1], rd[2], rd[3],
            ctk_render::shape_param(spec.clip_shape), 0.0, 0.0, 0.0,
        ]
    }
}

impl CustomRenderNode for GradientBarNode {
    fn prewarm(
        &mut self, device: &wgpu::Device, info: &CustomRenderInfo<'_>, queue: &mut PrewarmQueue,
    ) {
        self.pipelines.prewarm(
            device, info, queue, "capy gradient_bar",
            &[info.storage_layout, info.frag_storage_layout], Self::wgsl_body, "vs_main", "fs_main",
        );
    }

    fn pipelines_ready(&self) -> bool { self.pipelines.is_ready() }

    fn begin_frame(&mut self) {
        self.batch.clear();
        self.bake_stops.clear();
        self.direct_stops.clear();
    }

    fn prepare_bake(
        &mut self, device: &wgpu::Device, info: &CustomRenderInfo<'_>, spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_bake(
            device, info, "capy gradient_bar", &[info.storage_layout, info.frag_storage_layout],
            Self::wgsl_body, "vs_main", "fs_main",
        );
        let inst = Self::build_instance(spec, &mut self.bake_stops);
        self.batch.push_bake(inst)
    }

    fn upload_bakes(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>, allocs: &mut u64,
    ) {
        if self.batch.bake.is_empty() {
            return;
        }
        upload_f32_slot(
            &mut self.batch.bake_buf,
            &mut self.upload_scratch,
            &self.batch.bake,
            SlotUpload {
                device, queue, layout: info.storage_layout,
                label: "capy grad bake", initial_cap: 2048, fallback_zero: false,
            },
            allocs,
        );
        upload_f32_slot(
            &mut self.bake_stops_buf,
            &mut self.upload_scratch,
            &self.bake_stops,
            SlotUpload {
                device, queue, layout: info.frag_storage_layout,
                label: "capy grad bake stops", initial_cap: 2048, fallback_zero: true,
            },
            allocs,
        );
    }

    fn draw_bake<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bake_index: u32) {
        let (Some(pipe), Some(buf), Some(sbuf)) = (
            self.pipelines.bake(),
            self.batch.bake_buf.as_ref(),
            self.bake_stops_buf.as_ref(),
        ) else { return; };
        pass.set_pipeline(pipe);
        pass.set_bind_group(1, buf.bind_group(), &[]);
        pass.set_bind_group(2, sbuf.bind_group(), &[]);
        pass.draw(0..6, bake_index..bake_index + 1);
    }

    fn prepare_direct(
        &mut self, device: &wgpu::Device, info: &CustomRenderInfo<'_>, spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_direct(
            device, info, "capy gradient_bar", &[info.storage_layout, info.frag_storage_layout],
            Self::wgsl_body, "vs_main", "fs_main",
        );
        let inst = Self::build_instance(spec, &mut self.direct_stops);
        self.batch.push_direct(inst)
    }

    fn compact_direct(&mut self, slices: &[(u32, u32)]) -> (u32, u32) {
        self.batch.compact_direct(slices)
    }

    fn upload_direct(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>, allocs: &mut u64,
    ) {
        if self.batch.sorted_direct.is_empty() {
            return;
        }
        upload_f32_slot(
            &mut self.batch.direct_buf,
            &mut self.upload_scratch,
            &self.batch.sorted_direct,
            SlotUpload {
                device, queue, layout: info.storage_layout,
                label: "capy grad direct", initial_cap: 2048, fallback_zero: false,
            },
            allocs,
        );
        upload_f32_slot(
            &mut self.direct_stops_buf,
            &mut self.upload_scratch,
            &self.direct_stops,
            SlotUpload {
                device, queue, layout: info.frag_storage_layout,
                label: "capy grad direct stops", initial_cap: 4096, fallback_zero: true,
            },
            allocs,
        );
    }

    fn draw_direct<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32) {
        let (Some(pipe), Some(buf), Some(sbuf)) = (
            self.pipelines.direct(),
            self.batch.direct_buf.as_ref(),
            self.direct_stops_buf.as_ref(),
        ) else { return; };
        pass.set_pipeline(pipe);
        pass.set_bind_group(1, buf.bind_group(), &[]);
        pass.set_bind_group(2, sbuf.bind_group(), &[]);
        pass.draw(0..6, start..start + count);
    }

    fn estimated_gpu_bytes(&self) -> u64 {
        self.batch.gpu_bytes()
            + buf_capacity(&self.bake_stops_buf)
            + buf_capacity(&self.direct_stops_buf)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn custom_color_and_gradient_shaders_validate_in_naga() {
        let color = ColorControlNode::wgsl_body();
        let gradient = GradientBarNode::wgsl_body();
        ctk_render::validate_ui_shaders(&[
            ("capy color_control", &color),
            ("capy gradient_bar", &gradient),
        ]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod gpu_tests {
    use super::*;
    use ctk_render::{CompositorDriver, SurfaceColorSpace, UiRenderer};
    use ctk_scene::{
        DisplayList, EffectTree, HitTestRegions, SceneTransaction, ScrollTree, Size, TransformTree,
    };

    fn headless_device() -> (wgpu::Device, wgpu::Queue) {
        static SHARED: std::sync::OnceLock<(wgpu::Device, wgpu::Queue)> =
            std::sync::OnceLock::new();
        SHARED
            .get_or_init(|| {
                let instance =
                    wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
                let adapter =
                    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        ..Default::default()
                    }))
                    .expect("hardware GPU adapter required");
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("layer-ui-app color shader test device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: adapter.limits(),
                    memory_hints: Default::default(),
                    trace: Default::default(),
                    experimental_features: Default::default(),
                }))
                .expect("device creation failed")
            })
            .clone()
    }

    fn create_target_with_format(
        device: &wgpu::Device,
        extent: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capy color test target"),
            size: wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    }

    fn readback_bytes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        extent: [u32; 2],
        bpp: u32,
    ) -> Vec<u8> {
        let row_bytes = extent[0] * bpp;
        let bytes_per_row = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capy color test readback"),
            size: u64::from(bytes_per_row) * u64::from(extent[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(extent[1]),
                },
            },
            wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
        rx.recv().unwrap().unwrap();

        let mapped = slice.get_mapped_range().unwrap();
        let mut out = vec![0u8; (row_bytes * extent[1]) as usize];
        for y in 0..extent[1] as usize {
            let src = y * bytes_per_row as usize;
            let dst = y * row_bytes as usize;
            out[dst..dst + row_bytes as usize]
                .copy_from_slice(&mapped[src..src + row_bytes as usize]);
        }
        drop(mapped);
        buffer.unmap();
        out
    }

    fn readback_rgba16f(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        extent: [u32; 2],
    ) -> Vec<[f32; 4]> {
        let raw = readback_bytes(device, queue, texture, extent, 8);
        raw.as_chunks::<8>().0.iter()
            .map(|c| {
                [
                    layer_core::color::f16::from_bits(u16::from_le_bytes([c[0], c[1]])).to_f32(),
                    layer_core::color::f16::from_bits(u16::from_le_bytes([c[2], c[3]])).to_f32(),
                    layer_core::color::f16::from_bits(u16::from_le_bytes([c[4], c[5]])).to_f32(),
                    layer_core::color::f16::from_bits(u16::from_le_bytes([c[6], c[7]])).to_f32(),
                ]
            })
            .collect()
    }

    fn readback_rgb10a2(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        extent: [u32; 2],
    ) -> Vec<[f32; 4]> {
        let raw = readback_bytes(device, queue, texture, extent, 4);
        raw.as_chunks::<4>().0.iter()
            .map(|c| {
                let word = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                [
                    (word & 0x3ff) as f32 / 1023.0,
                    ((word >> 10) & 0x3ff) as f32 / 1023.0,
                    ((word >> 20) & 0x3ff) as f32 / 1023.0,
                    ((word >> 30) & 0x3) as f32 / 3.0,
                ]
            })
            .collect()
    }

    pub(crate) fn render_draw_commands(extent: [u32; 2], commands: Vec<DrawCmd>) -> Vec<u8> {
        let mut tx = SceneTransaction::empty(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        Arc::make_mut(&mut tx.display_list).commands = commands;
        render_scene(extent, &tx, None)
    }

    pub(crate) fn render_scene(extent: [u32; 2], tx: &SceneTransaction, output: Option<ctk_render::ChromeOutput>) -> Vec<u8> {
        let (device, queue) = headless_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let (tex, view) = create_target_with_format(&device, extent, format);
        let mut renderer = UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None);
        renderer.register_icons(crate::icons::capy_icons());
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        if let Some(output) = output {
            driver.composition.set_color_policy(ctk_render::ChromeWorkingSpace::Rec2100Pq, output);
        }
        driver.render(&device, &queue, &view, extent, 0, Some(tx));
        readback_bytes(&device, &queue, &tex, extent, 4)
    }

    #[test]
    fn hdr_color_wheel_all_shapes_and_ev_preserve_extended_linear_and_pq() {
        let (device, queue) = headless_device();
        let extent = [256u32, 288u32];
        let ok = layer_color::okhsv_hue_parameters(RgbSpace::Srgb, 30.0);

        let mut sdr_renders: Vec<Vec<u8>> = Vec::new();
        let mut sdr_renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        register_capy_render_nodes(&mut sdr_renderer);
        let mut sdr_driver = CompositorDriver::new(&device, &queue, sdr_renderer);
        let (sdr_tex, sdr_view) =
            create_target_with_format(&device, extent, wgpu::TextureFormat::Rgba8Unorm);
        for shape_id in [0.0_f32, 1.0_f32, 2.0_f32] {
            let mut list = DisplayList::new(Size::new(256.0, 288.0), 1.0);
            list.push(color_control_cmd(
                Rect::new(16.0, 16.0, 224.0, 224.0),
                ColorControlKind::Wheel,
                [
                    30.0, shape_id, 1.0, 0.0, ok[0], ok[1], ok[2], ok[3], 0.0, 2.3, 1.0, 0.0,
                ],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            ));
            let tx = SceneTransaction {
                display_list: Arc::new(list),
                transforms: TransformTree::new(),
                clips: Default::default(),
                effects: EffectTree::new(),
                scrolls: ScrollTree::new(),
                hit_regions: HitTestRegions::default(),
                dirty_rects: Vec::new(),
                full_redraw: true,
            };
            sdr_driver.render(&device, &queue, &sdr_view, extent, 0, Some(&tx));
            let px = readback_bytes(&device, &queue, &sdr_tex, extent, 4);
            let center_idx = (128 * 256 + 128) * 4;
            assert_eq!(px[center_idx + 3], 255);
            sdr_renders.push(px);
        }
        assert_ne!(sdr_renders[0], sdr_renders[1]);
        assert_ne!(sdr_renders[1], sdr_renders[2]);
        assert_ne!(sdr_renders[0], sdr_renders[2]);

        let mut hdr_renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba16Float,
            SurfaceColorSpace::ExtendedLinearSrgb,
            None,
        );
        register_capy_render_nodes(&mut hdr_renderer);
        let mut hdr_driver = CompositorDriver::new(&device, &queue, hdr_renderer);
        let (hdr_tex, hdr_view) =
            create_target_with_format(&device, extent, wgpu::TextureFormat::Rgba16Float);
        let arc = layer_color::HdrIntensityArc::new(224.0).unwrap();
        let mut hdr_list = DisplayList::new(Size::new(256.0, 288.0), 1.0);
        hdr_list.push(color_control_cmd(
            Rect::new(16.0, 16.0, 224.0, 224.0),
            ColorControlKind::Wheel,
            [
                30.0, 0.0, 4.0, 4.0, ok[0], ok[1], ok[2], ok[3], 0.0, 2.3, 1.0, 0.0,
            ],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        ));
        hdr_list.push(color_control_cmd(
            Rect::new(16.0, 16.0, 224.0, 256.0),
            ColorControlKind::HdrArc,
            [
                0.5,
                0.5,
                0.5,
                -2.0,
                6.0,
                arc.radius,
                arc.width,
                arc.end_angle(),
                arc.center[0],
                arc.center[1],
                4.0,
                2.3,
            ],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        ));
        let hdr_tx = SceneTransaction {
            display_list: Arc::new(hdr_list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        hdr_driver.render(&device, &queue, &hdr_view, extent, 0, Some(&hdr_tx));
        let f16_px = readback_rgba16f(&device, &queue, &hdr_tex, extent);
        let mut wheel_peak = 0.0_f32;
        for y in 64..192usize {
            for x in 64..192usize {
                let p = f16_px[y * 256 + x];
                wheel_peak = wheel_peak.max(p[0].max(p[1]).max(p[2]));
            }
        }
        assert!(
            wheel_peak > 2.5,
            "Rgba16Float HDR wheel peak should exceed 2.5 linear, got {wheel_peak}"
        );
        let arc_hi = arc.point(0.95);
        let arc_lo = arc.point(0.05);
        let hi_px =
            f16_px[(16 + arc_hi[1].round() as usize) * 256 + (16 + arc_hi[0].round() as usize)];
        let lo_px =
            f16_px[(16 + arc_lo[1].round() as usize) * 256 + (16 + arc_lo[0].round() as usize)];
        assert!(hi_px[0] > 2.5 && hi_px[3] > 0.9, "HDR arc high end {hi_px:?}");
        sdr_driver.composition.set_color_policy(ctk_render::ChromeWorkingSpace::ExtendedSrgb, Default::default());
        sdr_driver.render(&device, &queue, &hdr_view, extent, 0, Some(&hdr_tx));
        let interface_px = readback_rgba16f(&device, &queue, &hdr_tex, extent);
        for (x, y) in (104..152).step_by(8).flat_map(|x| (104..152).step_by(8).map(move |y| (x, y))) {
            for (light, code) in f16_px[y * 256 + x].into_iter().zip(interface_px[y * 256 + x]).take(3) {
                let decoded = RgbSpace::Srgb.decode(f64::from(code)) as f32;
                assert!((light - decoded).abs() < 0.02 + light * 0.01, "the wheel at {x},{y} shows {decoded} for {light}");
            }
        }
        assert!(lo_px[0] < 0.5 && lo_px[3] > 0.9, "HDR arc low end {lo_px:?}");

        let mut sw_list = DisplayList::new(Size::new(256.0, 288.0), 1.0);
        sw_list.push(color_control_cmd(
            Rect::new(32.0, 32.0, 64.0, 64.0),
            ColorControlKind::HdrSwatch,
            [8.0, 8.0, 8.0, 0.5, 32.0, 1.0, 4.0, 8.0, 0.0, 2.3, 0.0, 0.0],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        ));
        let sw_tx = SceneTransaction {
            display_list: Arc::new(sw_list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        hdr_driver.render(&device, &queue, &hdr_view, extent, 0, Some(&sw_tx));
        let sw_px = readback_rgba16f(&device, &queue, &hdr_tex, extent);
        let sample_a = sw_px[60 * 256 + 60][0];
        let expected_shoulder = 4.0 - 1.0 / 6.0;
        let exp0 = expected_shoulder * 0.5 + 0.58 * 0.5;
        let exp1 = expected_shoulder * 0.5 + 0.42 * 0.5;
        assert!(
            (sample_a - exp0).abs() < 0.03 || (sample_a - exp1).abs() < 0.03,
            "HDR alpha swatch sample {sample_a} did not match shoulder-over-checker ({exp0} / {exp1})"
        );

        let mut pq_renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgb10a2Unorm,
            SurfaceColorSpace::Bt2100Pq,
            None,
        );
        register_capy_render_nodes(&mut pq_renderer);
        let mut pq_driver = CompositorDriver::new(&device, &queue, pq_renderer);
        let (pq_tex, pq_view) =
            create_target_with_format(&device, [256, 64], wgpu::TextureFormat::Rgb10a2Unorm);
        let mut pq_list = DisplayList::new(Size::new(256.0, 64.0), 1.0);
        pq_list.push(color_control_cmd(
            Rect::new(8.0, 16.0, 240.0, 32.0),
            ColorControlKind::EvRamp,
            [1.0, 1.0, 1.0, -2.0, 4.0, 8.0, 8.0, 0.0, 0.0, 2.3, 0.0, 0.0],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        ));
        let pq_tx = SceneTransaction {
            display_list: Arc::new(pq_list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        pq_driver.render(&device, &queue, &pq_view, [256, 64], 0, Some(&pq_tx));
        let pq_px = readback_rgb10a2(&device, &queue, &pq_tex, [256, 64]);
        let pq_left = pq_px[32 * 256 + 24][0];
        let pq_right = pq_px[32 * 256 + 232][0];
        assert!(pq_left.is_finite() && pq_right.is_finite());
        assert!(
            pq_right > 0.65 && pq_right > pq_left + 0.15,
            "BT.2100 PQ EV ramp did not exceed SDR white: left={pq_left} right={pq_right}"
        );
    }

    #[test]
    fn gradient_bar_32_stops_renders_accurately_with_zero_steady_allocs() {
        let (device, queue) = headless_device();
        let extent = [320u32, 80u32];
        let (tex, view) =
            create_target_with_format(&device, extent, wgpu::TextureFormat::Rgba8Unorm);
        let mut renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        register_capy_render_nodes(&mut renderer);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);

        let stops: Vec<GradientBarStop> = (0..32)
            .map(|i| {
                let t = i as f32 / 31.0;
                GradientBarStop {
                    position: t,
                    linear_rgba: [
                        1.0 - t,
                        (t * 2.0).min(1.0) * (1.0 - t),
                        t,
                        if i > 24 { 0.0 } else { 1.0 },
                    ],
                }
            })
            .collect();
        let mut list = DisplayList::new(Size::new(320.0, 80.0), 1.0);
        list.push(gradient_bar_cmd(GradientBarDraw {
            rect: Rect::new(16.0, 16.0, 288.0, 32.0),
            radii: Radii::uniform(6.0),
            stops: &stops,
            interpolation: GradientInterpolation::Oklab,
            checker_cell: layer_color::TRANSPARENCY_CHECKER_CELL,
            headroom: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        }));
        let tx = SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        let p0 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let p1 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        assert_eq!(
            p1.alloc_count, 0,
            "steady-state gradient redraw allocated GPU buffers (p0={})",
            p0.alloc_count
        );

        let px = readback_bytes(&device, &queue, &tex, extent, 4);
        let grad_left = &px[(32 * 320 + 18) * 4..][..4];
        let grad_mid = &px[(32 * 320 + 160) * 4..][..4];
        let grad_right = &px[(32 * 320 + 292) * 4..][..4];
        assert!(grad_left[0] > 240 && grad_left[2] < 30, "left stop {grad_left:?}");
        assert!(
            grad_mid[2] > 60 && grad_mid[0] != grad_left[0],
            "mid stop {grad_mid:?}"
        );
        assert!(
            grad_right[3] == 255
                && grad_right[0] > 140
                && grad_right[1] > 140
                && grad_right[2] > 140,
            "checkerboard alpha {grad_right:?}"
        );
    }

    #[test]
    fn color_control_cache_reuses_layer_and_updates_on_param_change() {
        let (device, queue) = headless_device();
        let extent = [256u32, 256u32];
        let (tex, view) =
            create_target_with_format(&device, extent, wgpu::TextureFormat::Rgba8Unorm);
        let mut renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        register_capy_render_nodes(&mut renderer);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);

        let make_wheel = |hue: f32| {
            let ok = layer_color::okhsv_hue_parameters(RgbSpace::Srgb, hue);
            let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
            list.push(color_control_cmd(
                Rect::new(16.0, 16.0, 224.0, 224.0),
                ColorControlKind::Wheel,
                [
                    hue, 0.0, 1.0, 0.0, ok[0], ok[1], ok[2], ok[3], 0.0, 2.3, 1.0, 0.0,
                ],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            ));
            SceneTransaction {
                display_list: Arc::new(list),
                transforms: TransformTree::new(),
                clips: Default::default(),
                effects: EffectTree::new(),
                scrolls: ScrollTree::new(),
                hit_regions: HitTestRegions::default(),
                dirty_rects: Vec::new(),
                full_redraw: true,
            }
        };

        let tx0 = make_wheel(0.0);
        let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx0));
        let px0 = readback_bytes(&device, &queue, &tex, extent, 4);
        let p_hit = driver.render(&device, &queue, &view, extent, 0, Some(&tx0));
        assert_eq!(p_hit.alloc_count, 0);
        let px_hit = readback_bytes(&device, &queue, &tex, extent, 4);
        assert_eq!(px0, px_hit);

        let tx1 = make_wheel(180.0);
        let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx1));
        let px1 = readback_bytes(&device, &queue, &tex, extent, 4);
        assert_ne!(px0, px1);

        let bytes_after_two = driver.renderer.estimated_gpu_bytes();
        for step in 2..14u32 {
            let tx = make_wheel((step as f32) * 25.0);
            let prof = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
            assert_eq!(
                prof.alloc_count, 0,
                "continuous hue drag step {step} allocated GPU memory"
            );
        }
        assert!(driver.renderer.estimated_gpu_bytes() <= bytes_after_two);
    }

    #[test]
    fn off_thread_prewarm_compiles_capy_and_shadow_pipelines() {
        let (device, queue) = headless_device();
        for (format, space) in [
            (wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb),
            (
                wgpu::TextureFormat::Rgb10a2Unorm,
                SurfaceColorSpace::Bt2100Pq,
            ),
        ] {
            let mut renderer = UiRenderer::new(&device, &queue, format, space, None);
            register_capy_render_nodes(&mut renderer);
            assert!(!renderer.pipelines_ready());
            renderer.prewarm_pipelines(&device).run();
            assert!(
                renderer.pipelines_ready(),
                "prewarm did not ready all pipelines for ({format:?}, {space:?})"
            );
        }
    }

    #[test]
    fn bt2100_pq_cached_color_wheel_preserves_smooth_alpha_edges() {
        assert_eq!(
            ctk_render::custom_cache_format(wgpu::TextureFormat::Rgb10a2Unorm),
            wgpu::TextureFormat::Rgba16Float
        );

        let (device, queue) = headless_device();
        let extent = [256u32, 288u32];
        let (tex, view) =
            create_target_with_format(&device, extent, wgpu::TextureFormat::Rgb10a2Unorm);
        let mut renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgb10a2Unorm,
            SurfaceColorSpace::Bt2100Pq,
            None,
        );
        register_capy_render_nodes(&mut renderer);
        renderer.prewarm_pipelines(&device).run();
        let mut driver = CompositorDriver::new(&device, &queue, renderer);

        let ok = layer_color::okhsv_hue_parameters(RgbSpace::Srgb, 30.0);
        let arc = layer_color::HdrIntensityArc::new(224.0).unwrap();
        let make_scene = |cached: bool| {
            let mut list = DisplayList::new(Size::new(256.0, 288.0), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, 256.0, 288.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [0.25, 0.25, 0.25, 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            let mut wheel = color_control_cmd(
                Rect::new(16.0, 16.0, 224.0, 224.0),
                ColorControlKind::Wheel,
                [
                    30.0, 0.0, 4.0, 4.0, ok[0], ok[1], ok[2], ok[3], 0.0, 2.3, 1.0, 0.0,
                ],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            );
            let mut hdr_arc = color_control_cmd(
                Rect::new(16.0, 16.0, 224.0, 256.0),
                ColorControlKind::HdrArc,
                [
                    0.5,
                    0.5,
                    0.5,
                    -2.0,
                    6.0,
                    arc.radius,
                    arc.width,
                    arc.end_angle(),
                    arc.center[0],
                    arc.center[1],
                    4.0,
                    2.3,
                ],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            );
            if !cached {
                if let DrawCmd::Custom(ref mut draw) = wheel {
                    draw.cache_key = None;
                }
                if let DrawCmd::Custom(ref mut draw) = hdr_arc {
                    draw.cache_key = None;
                }
            }
            list.push(wheel);
            list.push(hdr_arc);
            SceneTransaction {
                display_list: Arc::new(list),
                transforms: TransformTree::new(),
                clips: Default::default(),
                effects: EffectTree::new(),
                scrolls: ScrollTree::new(),
                hit_regions: HitTestRegions::default(),
                dirty_rects: Vec::new(),
                full_redraw: true,
            }
        };

        let cached_tx = make_scene(true);
        driver.render(&device, &queue, &view, extent, 0, Some(&cached_tx));
        assert_eq!(driver.renderer.custom_cache_len(), 2);
        let cached_px = readback_rgb10a2(&device, &queue, &tex, extent);

        let direct_tx = make_scene(false);
        driver.render(&device, &queue, &view, extent, 0, Some(&direct_tx));
        let direct_px = readback_rgb10a2(&device, &queue, &tex, extent);

        let bg = direct_px[4 * 256 + 4];
        let mut max_rgb_diff = 0.0_f32;
        let mut edge_levels = std::collections::BTreeSet::new();
        for y in 0..extent[1] as usize {
            for x in 0..extent[0] as usize {
                let idx = y * extent[0] as usize + x;
                let c = cached_px[idx];
                let d = direct_px[idx];
                for ch in 0..3 {
                    max_rgb_diff = max_rgb_diff.max((c[ch] - d[ch]).abs());
                }
                let dx = (x as f32 + 0.5) - 128.0;
                let dy = (y as f32 + 0.5) - 128.0;
                let dist = (dx * dx + dy * dy).sqrt();
                if (dist - 109.76).abs() <= 1.25 {
                    let delta = (c[0] - bg[0])
                        .abs()
                        .max((c[1] - bg[1]).abs())
                        .max((c[2] - bg[2]).abs());
                    if delta > 0.01 {
                        edge_levels.insert((c[0] * 1023.0).round() as u32);
                    }
                }
            }
        }
        assert!(
            max_rgb_diff <= 0.015,
            "cached PQ wheel/arc diverged from direct draw: max_rgb_diff={max_rgb_diff}"
        );
        assert!(
            edge_levels.len() >= 12,
            "cached PQ wheel outer edge showed stepped alpha: only {} distinct red levels",
            edge_levels.len()
        );
    }

    #[test]
    fn unity_shoulder_matches_chip_marker_wheel_and_arc_ignores_recipe_exposure() {
        let (device, queue) = headless_device();
        let extent = [256u32, 256u32];
        let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
        register_capy_render_nodes(&mut renderer);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let (tex, view) = create_target_with_format(&device, extent, wgpu::TextureFormat::Rgba8Unorm);

        let base = layer_core::color::RgbColor::new(RgbSpace::Srgb, [1.0, 84.0 / 255.0, 63.0 / 255.0, 1.0]).unwrap();
        let bl = base.linear_in(RgbSpace::Srgb).unwrap();
        let red_plus_2 = layer_core::color::RgbColor::from_linear(RgbSpace::Srgb, [bl[0] * 4.0, bl[1] * 4.0, bl[2] * 4.0, 1.0]).unwrap();
        let display = crate::components::charts::ColorDisplay::new(RgbSpace::Srgb, true, 1.0);
        let chip_lin = display.preview_linear(red_plus_2);

        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(color_control_cmd(
            Rect::new(16.0, 16.0, 48.0, 48.0),
            ColorControlKind::HdrSwatch,
            [chip_lin[0], chip_lin[1], chip_lin[2], 1.0, 0.0, 0.0, 0.0, 8.0, 0.0, 0.0, 0.0, 0.0],
            TransformId::ROOT, None, EffectId::ROOT,
        ));
        list.push(color_control_cmd(
            Rect::new(80.0, 16.0, 48.0, 48.0),
            ColorControlKind::HdrSwatch,
            [bl[0] * 4.0, bl[1] * 4.0, bl[2] * 4.0, 1.0, 0.0, 0.0, 1.0, 8.0, 0.0, 0.0, 0.0, 0.0],
            TransformId::ROOT, None, EffectId::ROOT,
        ));
        for (idx, w) in [1.0f32, 2.0, 4.0, 8.0].into_iter().enumerate() {
            list.push(color_control_cmd(
                Rect::new(16.0 + idx as f32 * 40.0, 96.0, 32.0, 32.0),
                ColorControlKind::HdrSwatch,
                [w, w, w, 1.0, 0.0, 0.0, 1.0, 8.0, 0.0, 0.0, 0.0, 0.0],
                TransformId::ROOT, None, EffectId::ROOT,
            ));
        }
        list.push(color_control_cmd(
            Rect::new(16.0, 160.0, 32.0, 32.0),
            ColorControlKind::HdrSwatch,
            [0.75, 0.25, 0.0, 1.0, 0.0, 0.0, 1.0, 8.0, 0.0, 0.0, 0.0, 0.0],
            TransformId::ROOT, None, EffectId::ROOT,
        ));
        let tx = SceneTransaction {
            display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
            effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(), full_redraw: true,
        };
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let px = readback_bytes(&device, &queue, &tex, extent, 4);
        let at = |x: usize, y: usize| -> [u8; 3] { let i = (y * 256 + x) * 4; [px[i], px[i + 1], px[i + 2]] };
        let chip_px = at(40, 40);
        let shader_px = at(104, 40);
        for c in 0..3 {
            assert!(chip_px[c].abs_diff([253, 83, 62][c]) <= 1, "chip={chip_px:?}");
            assert!(shader_px[c].abs_diff([253, 83, 62][c]) <= 1, "shader={shader_px:?}");
            assert!(chip_px[c].abs_diff(shader_px[c]) <= 1, "chip={chip_px:?} shader={shader_px:?}");
        }
        for (idx, expected) in [240u8, 250, 253, 254].into_iter().enumerate() {
            let got = at(32 + idx * 40, 112);
            assert!(got.into_iter().all(|v| v.abs_diff(expected) <= 1), "white[{idx}] got {got:?} want {expected}");
        }
        let knee_px = at(32, 176);
        let want_075 = (RgbSpace::Srgb.encode(0.75) * 255.0).round() as u8;
        assert!(knee_px[0].abs_diff(want_075) <= 1, "0.75 unchanged: {knee_px:?}");

        let mut colors = layer_ui::ColorState::default();
        colors.set_document_depth(layer_core::color::SampleDepth::F16).unwrap();
        colors.set_color(red_plus_2).unwrap();
        let stage = crate::components::panel_layout::ColorPanelStage::fit(Rect::new(0.0, 0.0, 224.0, 280.0), true, &crate::CAPY_METRICS).unwrap();
        let theme = crate::theme::CapyTheme::dark_default();
        let (_, stage_cmds) = crate::components::capture([256.0, 280.0], |ctx| {
            stage.paint_picker(ctx, &theme, &colors, 1.0, colors.hdr_intensity(), Some([-2.0, 6.0]), crate::components::charts::ColorWheelHold { key: 0, hold: None });
        });
        let wheel = stage.part(stage.layout.wheel);
        let geometry = layer_ui::ColorWheelGeometry::new(wheel.width).unwrap();
        let (spot, radius) = (colors.wheel_marker(&geometry), geometry.marker_radius());
        let marker = Rect::new(wheel.x + spot[0] - radius, wheel.y + spot[1] - radius, radius * 2.0, radius * 2.0);
        let fill = stage_cmds.iter().find_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, fill, .. } if *rect == marker => Some(*fill),
            _ => None,
        }).expect("field marker");
        let marker_u8 = [fill[0], fill[1], fill[2]].map(|v| (v * 255.0).round() as u8);
        for c in 0..3 {
            assert!(marker_u8[c].abs_diff([253, 83, 62][c]) <= 1, "field marker={marker_u8:?}");
            assert!(marker_u8[c].abs_diff(chip_px[c]) <= 1, "field marker={marker_u8:?} chip={chip_px:?}");
        }
        let arc_cmd = stage_cmds.iter().find(|cmd| is_color_control_cmd(cmd, ColorControlKind::HdrArc)).expect("arc cmd");
        let DrawCmd::Custom(arc_draw) = arc_cmd else { unreachable!() };
        let arc_p = arc_draw.params.decode::<ColorControlParams>().unwrap().0;
        assert_eq!([arc_p[3], arc_p[4]], [-2.0, 6.0], "panel arc range never shifts by recipe exposure");

        let arc = layer_color::HdrIntensityArc::new(224.0).unwrap();
        let render_arc = |driver: &mut CompositorDriver, extra_w: f32| -> Vec<u8> {
            let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
            list.push(color_control_cmd(
                Rect::new(16.0, 16.0, 224.0, 224.0),
                ColorControlKind::HdrArc,
                [bl[0], bl[1], bl[2], -2.0, 6.0, arc.radius, arc.width, arc.end_angle(), arc.center[0], arc.center[1], 1.0, extra_w],
                TransformId::ROOT, None, EffectId::ROOT,
            ));
            let tx = SceneTransaction {
                display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
                effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(),
                dirty_rects: Vec::new(), full_redraw: true,
            };
            driver.render(&device, &queue, &view, extent, 0, Some(&tx));
            readback_bytes(&device, &queue, &tex, extent, 4)
        };
        assert_eq!(render_arc(&mut driver, 4.0), render_arc(&mut driver, 2.3));
    }
}
