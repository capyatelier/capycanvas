//! Portable display-referred HDR semantics. Displays never redefine RGB 1.
use super::f16;

mod local;
mod sdr;
pub use local::{LOCAL_GUIDE_EDGE, LocalToneBuilder, LocalToneGuide};
pub use sdr::{
    BT2020_LUMA, SdrMapper, SdrRendition, compress_sdr_gamut, sdr_luminance_weights,
    to_bt2020, unified_sdr_gamut,
};

pub const REFERENCE_WHITE_NITS: f32 = 203.;
pub const MAX_LINEAR: f32 = 65504.;
pub fn bt2020_to_srgb() -> super::rgb::Matrix3 {
    super::rgb::linear_rgb_transform(
        [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]],
        [0.3127, 0.3290],
        super::RgbSpace::Srgb,
    )
}
pub fn srgb_to_bt2020() -> super::rgb::Matrix3 {
    super::rgb::inverse(bt2020_to_srgb())
}

/// Validate straight RGB before half quantization. Zero-alpha hidden RGB may be
/// retained in source files; edited pixels use canonical transparent black.
pub fn encode_pixel(pixel: [f32; 4]) -> Result<[u16; 4], &'static str> {
    validate_pixel(super::SampleDepth::F16, pixel)?;
    Ok(pixel.map(|v| f16::from_f32(v).to_bits()))
}

/// Validate without quantizing. Signed RGB, subnormals and hidden RGB are valid;
/// alpha is finite linear coverage in [0, 1]. Storage never silently clamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HdrPixelError { ExpectedFloat, FiniteCoverage, StorageRange }
impl HdrPixelError {
    pub fn diagnostic(self) -> &'static str {
        match self {
            Self::ExpectedFloat => "Expected floating-point storage",
            Self::FiniteCoverage => "HDR requires finite RGB and coverage between zero and one",
            Self::StorageRange => "HDR RGB exceeds the selected storage range",
        }
    }
}
pub fn validate_pixel(depth: super::SampleDepth, pixel: [f32; 4]) -> Result<(), &'static str> {
    validate_pixel_typed(depth, pixel).map_err(HdrPixelError::diagnostic)
}
pub fn validate_pixel_typed(depth: super::SampleDepth, pixel: [f32; 4]) -> Result<(), HdrPixelError> {
    if !depth.is_float() { return Err(HdrPixelError::ExpectedFloat); }
    if pixel.iter().any(|v| !v.is_finite()) || !(0. ..=1.).contains(&pixel[3]) {
        return Err(HdrPixelError::FiniteCoverage);
    }
    if pixel[..3].iter().any(|v| v.abs() > depth.max_linear()) {
        return Err(HdrPixelError::StorageRange);
    }
    Ok(())
}

/// Decode one little-endian RGB/RGBA pixel at its declared precision.
pub fn decode_samples(depth: super::SampleDepth, bytes: &[u8]) -> Result<[f32; 4], &'static str> {
    let step = depth.bytes();
    if !depth.is_float() || ![2 * step, 3 * step, 4 * step].contains(&bytes.len()) {
        return Err("Incomplete floating-point RGB/RGBA pixel");
    }
    let mut pixel = [0., 0., 0., 1.];
    for (channel, sample) in bytes.chunks_exact(step).enumerate() {
        pixel[channel] = if depth == super::SampleDepth::F32 {
            f32::from_le_bytes(sample.try_into().unwrap())
        } else { f16::from_bits(u16::from_le_bytes(sample.try_into().unwrap())).to_f32() };
    }
    if bytes.len() == 2 * step { pixel = [pixel[0], pixel[0], pixel[0], pixel[1]]; }
    validate_pixel(depth, pixel)?;
    Ok(pixel)
}

pub fn decode_pixel(bits: [u16; 4]) -> Result<[f32; 4], &'static str> {
    let pixel = bits.map(|v| f16::from_bits(v).to_f32());
    encode_pixel(pixel)?;
    Ok(pixel)
}

/// HDR display shoulder, matching `hdr_view.wgsl`. Signed RGB is scaled together
/// and coverage is unchanged. This is a viewing derivative, never editing data.
pub fn map_display_premultiplied(p: [f32; 4], headroom: f32) -> [f32; 4] {
    if p[3] <= 0. { return p; }
    let rgb = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
    let peak = rgb.into_iter().map(f32::abs).fold(0., f32::max);
    if peak == 0. { return [0., 0., 0., p[3]]; }
    let knee = headroom * 0.75;
    let mapped = if peak <= knee { peak }
        else { headroom - (headroom - knee).powi(2) / (peak + headroom - 2. * knee) };
    let rgb = rgb.map(|v| v / peak * mapped * p[3]);
    [rgb[0], rgb[1], rgb[2], p[3]]
}

pub fn preview_linear_channels(
    rgb: [f32; 3],
    document: super::RgbSpace,
    display: super::RgbSpace,
    headroom: f32,
) -> [f32; 3] {
    let rgb = if headroom > 0. {
        let m = map_display_premultiplied([rgb[0], rgb[1], rgb[2], 1.], headroom);
        [m[0], m[1], m[2]]
    } else {
        rgb
    };
    let out = if document == display {
        rgb
    } else {
        super::rgb::apply(document.linear_transform(display), rgb.map(f64::from))
            .map(|v| v as f32)
    };
    let limit = if headroom > 0. { headroom } else { 1. };
    out.map(|v| v.clamp(0., limit))
}

pub fn preview_linear_srgb_channels(rgb: [f32; 3], document: super::RgbSpace, headroom: f32) -> [f32; 3] {
    preview_linear_channels(rgb, document, super::RgbSpace::Srgb, headroom)
}

pub fn preview_linear_in(
    color: super::RgbColor,
    document: super::RgbSpace,
    display: super::RgbSpace,
    headroom: f32,
) -> Result<[f32; 4], String> {
    let p = color.linear_in(document)?;
    let rgb = preview_linear_channels([p[0], p[1], p[2]], document, display, headroom);
    Ok([rgb[0], rgb[1], rgb[2], p[3].clamp(0., 1.)])
}

pub fn preview_linear_srgb(
    color: super::RgbColor,
    document: super::RgbSpace,
    headroom: f32,
) -> Result<[f32; 4], String> {
    preview_linear_in(color, document, super::RgbSpace::Srgb, headroom)
}

pub fn preview_srgb(
    color: super::RgbColor,
    document: super::RgbSpace,
    hdr: bool,
) -> Result<[f32; 4], String> {
    let p = preview_linear_srgb(color, document, if hdr { 1. } else { 0. })?;
    Ok([
        super::RgbSpace::Srgb.encode(f64::from(p[0])) as f32,
        super::RgbSpace::Srgb.encode(f64::from(p[1])) as f32,
        super::RgbSpace::Srgb.encode(f64::from(p[2])) as f32,
        p[3],
    ])
}

/// SMPTE ST 2084 (PQ), absolute luminance in cd/m². Float64 is used only at
/// interchange boundaries, not as a separate document processing mode.
pub fn pq_decode(code: f64) -> f64 {
    let p = code.powf(32. / 2523.);
    10000. * ((p - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * p)).powf(16384. / 2610.)
}
pub fn pq_encode(nits: f64) -> f64 {
    let p = (nits / 10000.).powf(2610. / 16384.);
    ((3424. / 4096. + 2413. / 128. * p) / (1. + 2392. / 128. * p)).powf(2523. / 32.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_finite_half_code_round_trips_with_subnormals_and_signed_zero() {
        for bits in 0..=u16::MAX {
            let value = f16::from_bits(bits).to_f32();
            if value.is_finite() {
                assert_eq!(encode_pixel([value, 0., 0., 1.]).unwrap()[0], bits);
            } else {
                assert!(encode_pixel([value, 0., 0., 1.]).is_err());
            }
        }
        assert!(encode_pixel([65505., 0., 0., 1.]).is_err());
        assert!(encode_pixel([1., 0., 0., -0.1]).is_err());
    }
    #[test]
    fn pq_absolute_landmarks_and_every_16_bit_code() {
        assert!((pq_decode(0.508078421517399) - 100.).abs() < 1e-8);
        assert!((pq_decode(0.751827096247041) - 1000.).abs() < 1e-7);
        assert_eq!(pq_decode(1.), 10000.);
        for code in 0..=65535 {
            assert_eq!(
                (pq_encode(pq_decode(code as f64 / 65535.)) * 65535.).round() as u32,
                code
            );
        }
    }
    #[test]
    fn shared_hdr_preview_matches_shoulder_numbers_and_wide_gamut_order() {
        use super::super::{RgbColor, RgbSpace};
        let to_u8 = |rgba: [f32; 4]| [rgba[0], rgba[1], rgba[2]].map(|v| (v * 255.).round() as u8);
        let base = RgbColor::new(RgbSpace::Srgb, [1., 84. / 255., 63. / 255., 1.]).unwrap();
        let lin = base.linear_in(RgbSpace::Srgb).unwrap();
        let plus_two = RgbColor::from_linear(RgbSpace::Srgb, [lin[0] * 4., lin[1] * 4., lin[2] * 4., 1.]).unwrap();
        let got = to_u8(preview_srgb(plus_two, RgbSpace::Srgb, true).unwrap());
        for (a, b) in got.into_iter().zip([253u8, 83, 62]) {
            assert!(a.abs_diff(b) <= 1, "expected (253,83,62), got {got:?}");
        }
        for (w, expected) in [(1., 240u8), (2., 250), (4., 253), (8., 254)] {
            let color = RgbColor::from_linear(RgbSpace::Srgb, [w, w, w, 1.]).unwrap();
            assert_eq!(to_u8(preview_srgb(color, RgbSpace::Srgb, true).unwrap()), [expected; 3], "white {w}x");
        }
        for v in [0.0f32, 0.25, 0.5, 0.75] {
            let color = RgbColor::from_linear(RgbSpace::Srgb, [v, v * 0.5, 0., 1.]).unwrap();
            let lin_out = preview_linear_srgb(color, RgbSpace::Srgb, 1.).unwrap();
            assert!((lin_out[0] - v).abs() < 1e-6 && (lin_out[1] - v * 0.5).abs() < 1e-6);
        }
        let int_white = preview_srgb(RgbColor::WHITE, RgbSpace::Srgb, false).unwrap();
        assert_eq!(to_u8(int_white), [255, 255, 255], "integer drawings stay off the shoulder");
        let prophoto = RgbColor::from_linear(RgbSpace::ProPhoto, [0.8, 0.4, 0.0, 1.]).unwrap();
        let doc_order = preview_linear_srgb(prophoto, RgbSpace::ProPhoto, 1.).unwrap();
        let srgb_first_lin = prophoto.linear_in(RgbSpace::Srgb).unwrap();
        let wrong_order = map_display_premultiplied([srgb_first_lin[0].max(0.), srgb_first_lin[1].max(0.), srgb_first_lin[2].max(0.), 1.], 1.);
        assert!((doc_order[1] - wrong_order[1]).abs() > 0.03, "document-space shoulder order must differ from sRGB-first: doc={doc_order:?} wrong={wrong_order:?}");
    }
}
