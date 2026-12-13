//! Display/output coordinates, independent of document depth and editing values.
use layer_core::color::RgbSpace;

pub(crate) fn checker_shader() -> String {
    let [light, dark] = layer_color::TRANSPARENCY_CHECKER_SRGB.map(|v| RgbSpace::Srgb.decode(f64::from(v) / 255.));
    format!("fn transparency_checker(point:vec2<f32>,cell:f32)->f32{{let square=vec2<i32>(floor(point/cell));return select({dark:.12},{light:.12},(square.x+square.y)%2==0);}}\n")
}

/// Surface encodings, independent of document storage. Extended linear sRGB
/// carries wide-gamut SDR; scRGB, PQ and extended sRGB also support HDR.
/// Surface selection never changes the document's reference white.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SdrSurfaceColor {
    #[default]
    Srgb,
    DisplayP3,
    ExtendedLinearSrgb,
    /// WebGPU extended-range canvas: signed sRGB transfer, SDR-relative white.
    ExtendedSrgb,
    /// Wayland Windows-scRGB: linear sRGB with RGB 1 = 80 cd/m².
    WindowsScrgb,
    /// Full-range BT.2020 PQ; RGB 1 in the artwork remains 203 cd/m².
    Bt2100Pq,
}
impl SdrSurfaceColor {
    pub fn clear_color(self, format: wgpu::TextureFormat, linear_srgb: [f32;4]) -> Result<wgpu::Color, crate::GpuRasterError> {
        use layer_core::color::{RgbSpace,hdr};
        let encode=self.shader_encoding(format)?;
        let matrix=if self==Self::Bt2100Pq{hdr::srgb_to_bt2020()}else{RgbSpace::Srgb.linear_transform(self.primaries())};
        let rgb=matrix.map(|row|row.into_iter().zip(linear_srgb).map(|(weight,value)|weight*f64::from(value)).sum::<f64>());
        let [r,g,b]=rgb.map(|value|match self {
            Self::Bt2100Pq=>hdr::pq_encode(value.clamp(0.,10000./f64::from(hdr::REFERENCE_WHITE_NITS))*f64::from(hdr::REFERENCE_WHITE_NITS)),
            Self::WindowsScrgb=>value*2.5375,
            _ if encode=>RgbSpace::Srgb.encode(value),
            _=>value,
        });
        let a=f64::from(linear_srgb[3]);Ok(wgpu::Color{r:r*a,g:g*a,b:b*a,a})
    }
    pub fn surface_color_space(self) -> wgpu::SurfaceColorSpace {
        match self {
            Self::Srgb => wgpu::SurfaceColorSpace::Srgb,
            Self::DisplayP3 => wgpu::SurfaceColorSpace::DisplayP3,
            Self::ExtendedSrgb => wgpu::SurfaceColorSpace::ExtendedSrgb,
            Self::ExtendedLinearSrgb | Self::WindowsScrgb => wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
            Self::Bt2100Pq => wgpu::SurfaceColorSpace::Bt2100Pq,
        }
    }
    pub fn primaries(self) -> RgbSpace {
        if self == Self::DisplayP3 {
            RgbSpace::DisplayP3
        } else {
            RgbSpace::Srgb
        }
    }
    pub(crate) fn shader_encoding(
        self,
        format: wgpu::TextureFormat,
    ) -> Result<bool, crate::GpuRasterError> {
        if matches!(self, Self::ExtendedLinearSrgb | Self::ExtendedSrgb | Self::WindowsScrgb | Self::Bt2100Pq) {
            if !matches!(
                format,
                wgpu::TextureFormat::Rgba16Float | wgpu::TextureFormat::Rgba32Float
            ) {
                return Err(crate::GpuRasterError::Color(
                    "Extended viewing requires a floating-point surface".into(),
                ));
            }
            Ok(self == Self::ExtendedSrgb)
        } else {
            Ok(!format.is_srgb())
        }
    }
}

pub(crate) fn transform(name: &str, source: RgbSpace, destination: RgbSpace) -> String {
    if source == destination {
        return format!("fn {name}(rgb:vec3<f32>)->vec3<f32>{{return rgb;}}\n");
    }
    let matrix = source.linear_transform(destination);
    matrix_shader(name, matrix)
}

pub(crate) fn matrix_shader(name: &str, matrix: layer_core::color::rgb::Matrix3) -> String {
    let row = |i: usize| {
        format!(
            "vec3<f32>({:.12},{:.12},{:.12})",
            matrix[i][0], matrix[i][1], matrix[i][2]
        )
    };
    format!(
        "fn {name}(rgb:vec3<f32>)->vec3<f32>{{return vec3<f32>(dot({},rgb),dot({},rgb),dot({},rgb));}}\n",
        row(0),
        row(1),
        row(2)
    )
}

pub(crate) fn shader(source: RgbSpace, destination: RgbSpace) -> String {
    let mut result = transform("view_working_rgb", source, destination);
    result.push_str(&transform("view_ui_rgb", RgbSpace::Srgb, destination));
    result.push_str(&transform("view_ui_srgb", destination, RgbSpace::Srgb));
    result.push_str("fn view_straight(c:vec4<f32>)->vec3<f32>{if c.a>0. {return view_working_rgb(c.rgb/c.a);}return vec3<f32>(0.);}\n");
    result
}

/// Tone mapping uses fixed Rec.2020 primaries; destination gamut compression
/// (or legacy clipping) follows conversion. Return working RGB for composition.
pub(crate) fn hdr_shader(source: RgbSpace, destination: RgbSpace) -> String {
    let luma = |space| {
        let w = layer_core::color::hdr::sdr_luminance_weights(space);
        format!("vec3<f32>({:.12},{:.12},{:.12})", w[0], w[1], w[2])
    };
    format!("{}\n{}\n{}\nconst HDR_WORKING_LUMA:vec3<f32>={};\nconst HDR_OUTPUT_LUMA:vec3<f32>={};\n{}",
        matrix_shader("hdr_to_rec2020", layer_core::color::hdr::to_bt2020(source)),
        transform("hdr_to_output",source,destination),
        transform("hdr_from_output",destination,source),
        luma(source), luma(destination),
        concat!(include_str!("pq.wgsl"), "\n", include_str!("hdr_mapping.wgsl")))
}
