use layer_core::color::{RgbColor, RgbSpace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SdrSurface {
    pub format: wgpu::TextureFormat,
    pub color_space: wgpu::SurfaceColorSpace,
    pub described: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewColor {
    #[default]
    Srgb,
    DisplayP3,
    Mapped { p3: bool, document: RgbSpace, recipe: [u32; 8] },
}
impl ViewColor {
    pub fn with_rendition(self, document: layer_core::color::DocumentColor, rendition: layer_core::color::hdr::SdrRendition) -> Self {
        if !document.depth.is_float() { return self.base(); }
        Self::Mapped { p3: self.base() == Self::DisplayP3, document: document.space,
            recipe: rendition.parameters().map(f32::to_bits) }
    }
    fn base(self) -> Self {
        match self { Self::Mapped { p3, .. } => if p3 { Self::DisplayP3 } else { Self::Srgb }, other => other }
    }
    pub fn space(self) -> RgbSpace {
        match self.base() {
            Self::Mapped { .. } => unreachable!(),
            Self::Srgb => RgbSpace::Srgb,
            Self::DisplayP3 => RgbSpace::DisplayP3,
        }
    }
    pub fn surface(self) -> layer_render_wgpu::SdrSurfaceColor {
        match self.base() {
            Self::Mapped { .. } => unreachable!(),
            Self::Srgb => layer_render_wgpu::SdrSurfaceColor::Srgb,
            Self::DisplayP3 => layer_render_wgpu::SdrSurfaceColor::DisplayP3,
        }
    }
    pub fn sdr_surface(caps: &wgpu::SurfaceCapabilities, compositor_describes_wide_color: bool) -> Option<SdrSurface> {
        let offered = |space| [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ]
        .into_iter()
        .find(|&format| caps.color_spaces(format).contains(space));
        if let Some(format) = offered(wgpu::SurfaceColorSpaces::PASS_THROUGH) {
            return Some(SdrSurface { format, color_space: wgpu::SurfaceColorSpace::PassThrough, described: true });
        }
        let driver_ignores_color_management = caps.format_capabilities.iter()
            .all(|listed| wgpu::SurfaceColorSpaces::SRGB.contains(listed.color_spaces));
        offered(wgpu::SurfaceColorSpaces::SRGB).map(|format| SdrSurface {
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            described: driver_ignores_color_management && compositor_describes_wide_color,
        })
    }
    pub fn front_buffer_format(caps: &wgpu::SurfaceCapabilities, format: wgpu::TextureFormat, color_space: wgpu::SurfaceColorSpace) -> wgpu::TextureFormat {
        let space = match color_space {
            wgpu::SurfaceColorSpace::PassThrough => wgpu::SurfaceColorSpaces::PASS_THROUGH,
            _ => wgpu::SurfaceColorSpaces::SRGB,
        };
        let encoded = format.add_srgb_suffix();
        if caps.color_spaces(encoded).contains(space) { encoded } else { format }
    }
    pub fn description(self) -> &'static str {
        match self.base() {
            Self::Mapped { .. } => unreachable!(),
            Self::Srgb => {
                "sRGB fallback. Colors outside sRGB are clipped for viewing; document values remain intact."
            }
            Self::DisplayP3 => {
                "Managed Display P3. The compositor maps canvas and artwork controls to each monitor. Document values remain intact."
            }
        }
    }
    pub fn checker_colors(self, color: RgbColor) -> [[f32; 4]; 2] {
        let linear = if let Self::Mapped { document, recipe, .. } = self {
            let rendition = layer_core::color::hdr::SdrRendition::from_parameters(recipe.map(f32::from_bits)).expect("validated rendition");
            let p = color.linear_in(document).expect("validated artwork color");
            let rgb = rendition.mapper(document, self.space()).map_rgb([p[0], p[1], p[2]]);
            [rgb[0], rgb[1], rgb[2], p[3]]
        } else { color.linear_in(self.space()).expect("validated artwork color") };
        checker_linear().map(|checker| {
            let mut rgba = [1.; 4];
            for c in 0..3 {
                rgba[c] = (self.space().encode(f64::from(
                    linear[c] * linear[3] + checker * (1. - linear[3]),
                )) as f32).clamp(0., 1.);
            }
            rgba
        })
    }
}

pub fn checker_linear() -> [f32; 2] {
    layer_ui::TRANSPARENCY_CHECKER.map(|gray| gray.linear()[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdr_surfaces_describe_color_only_where_the_driver_leaves_the_description_to_the_app() {
        use wgpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as Format};
        let caps = |color_spaces: Spaces, formats: &[Format]| wgpu::SurfaceCapabilities {
            format_capabilities: formats.iter().map(|&format| wgpu::SurfaceFormatCapabilities { format, color_spaces }).collect(),
            ..Default::default()
        };
        let surface = |format, color_space, described| Some(SdrSurface { format, color_space, described });
        let offered = [Format::Bgra8UnormSrgb, Format::Rgba8UnormSrgb, Format::Rgba16Float, Format::Rgb10a2Unorm, Format::Bgra8Unorm, Format::Rgba8Unorm];
        let mesa = caps(Spaces::SRGB | Spaces::DISPLAY_P3 | Spaces::BT2100_PQ | Spaces::PASS_THROUGH, &offered);
        let nvidia_580 = caps(Spaces::SRGB, &offered);
        let named_only = caps(Spaces::SRGB | Spaces::DISPLAY_P3 | Spaces::BT2100_PQ, &offered);
        for wide in [false, true] {
            assert_eq!(ViewColor::sdr_surface(&mesa, wide), surface(Format::Rgba8Unorm, Space::PassThrough, true));
            assert_eq!(ViewColor::sdr_surface(&named_only, wide), surface(Format::Rgba8Unorm, Space::Srgb, false));
            assert_eq!(ViewColor::sdr_surface(&caps(Spaces::all(), &[]), wide), None);
            assert_eq!(ViewColor::sdr_surface(&caps(Spaces::PASS_THROUGH, &[Format::Rgb10a2Unorm]), wide), None);
        }
        assert_eq!(ViewColor::sdr_surface(&nvidia_580, true), surface(Format::Rgba8Unorm, Space::Srgb, true));
        assert_eq!(ViewColor::sdr_surface(&nvidia_580, false), surface(Format::Rgba8Unorm, Space::Srgb, false));
        let mut mixed = caps(Spaces::SRGB, &[Format::Rgba8Unorm]);
        mixed.format_capabilities.push(wgpu::SurfaceFormatCapabilities { format: Format::Bgra8UnormSrgb, color_spaces: Spaces::PASS_THROUGH });
        assert_eq!(ViewColor::sdr_surface(&mixed, true), surface(Format::Bgra8UnormSrgb, Space::PassThrough, true));
        mixed.format_capabilities[1].color_spaces = Spaces::EXTENDED_SRGB_LINEAR;
        assert_eq!(ViewColor::sdr_surface(&mixed, true), surface(Format::Rgba8Unorm, Space::Srgb, false));
    }

    #[test]
    fn a_front_buffer_takes_the_srgb_encoded_variant_of_its_format_where_the_surface_offers_it() {
        use wgpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as Format};
        let caps = |formats: &[(Format, Spaces)]| wgpu::SurfaceCapabilities {
            format_capabilities: formats.iter().map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities { format, color_spaces }).collect(),
            ..Default::default()
        };
        let android = caps(&[(Format::Rgba8UnormSrgb, Spaces::SRGB | Spaces::PASS_THROUGH), (Format::Rgba8Unorm, Spaces::SRGB | Spaces::PASS_THROUGH)]);
        assert_eq!(ViewColor::front_buffer_format(&android, Format::Rgba8Unorm, Space::PassThrough), Format::Rgba8UnormSrgb);
        let unencoded_only = caps(&[(Format::Rgba8UnormSrgb, Spaces::SRGB), (Format::Rgba8Unorm, Spaces::PASS_THROUGH)]);
        assert_eq!(ViewColor::front_buffer_format(&unencoded_only, Format::Rgba8Unorm, Space::PassThrough), Format::Rgba8Unorm);
        assert_eq!(ViewColor::front_buffer_format(&android, Format::Rgba16Float, Space::Srgb), Format::Rgba16Float);
    }
}
