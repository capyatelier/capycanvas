//! Bounded native sample decoding into document-native linear Float32. Compiled
//! transforms belong to a worker and are reused for every tile of that source.
use super::*;
use layer_core::{color::source::*, raster::TILE_SIZE};

pub struct WorkingDecoder {
    source: SourceInterpretation,
    kind: DecoderKind,
    black: f32,
}
enum DecoderKind {
    Linear { matrix: [[f32; 3]; 3], identity: bool },
    Builtin {
        transfer: Vec<f32>,
        matrix: [[f32; 3]; 3],
        identity_primaries: bool,
    },
    IntegerMatrix { transfer: Vec<[f32; 3]>, matrix: [[f64; 3]; 3] },
    Rgb(FloatTransform<4>),
    Gray(FloatTransform<1>),
    Cmyk(FloatTransform<4>),
}

impl WorkingDecoder {
    /// With black point compensation, the source profile's black decodes to 0
    /// and its white stays 1, as in Photoshop's relative colorimetric default.
    pub fn new(
        source: &SourceInterpretation,
        destination: RgbSpace,
        options: ConversionOptions,
    ) -> Result<Self, String> {
        let compensate = options.black_point_compensation;
        let options = ConversionOptions { black_point_compensation: false, ..options };
        let kind = if source.depth.is_float() {
            let ColorProfile::Builtin(space) = source.profile else { return Err("HDR source needs explicit linear RGB primaries".into()); };
            if !matches!(source.channels, SourceChannels::Rgb | SourceChannels::Rgba) { return Err("HDR supports RGB and RGBA samples".into()); }
            let matrix = if options.intent == RenderingIntent::AbsoluteColorimetric {
                space.absolute_linear_transform(destination)
            } else {
                space.linear_transform(destination)
            };
            DecoderKind::Linear { matrix: matrix.map(|r| r.map(|v| v as f32)), identity: space == destination }
        } else if let ColorProfile::Builtin(space) = source.profile {
            if source.channels == SourceChannels::Cmyk {
                return Err("CMYK source samples require an embedded CMYK profile".into());
            }
            // This table indexes every possible integer code; it is exact at
            // each source sample rather than an interpolated tone-curve LUT.
            // Relative/perceptual/saturation are equivalent for these matrix
            // spaces. Absolute intent must retain the different source white.
            if options.intent == RenderingIntent::AbsoluteColorimetric
                && space.white() != destination.white()
            {
                Self::icc_kind(source, destination, options)?
            } else {
                DecoderKind::Builtin {
                    transfer: (0..=source.depth.maximum())
                        .map(|code| {
                            space.decode(f64::from(code) / f64::from(source.depth.maximum())) as f32
                        })
                        .collect(),
                    matrix: space
                        .linear_transform(destination)
                        .map(|row| row.map(|v| v as f32)),
                    identity_primaries: space == destination,
                }
            }
        } else {
            Self::icc_kind(source, destination, options)?
        };
        let mut decoder = Self { source: source.clone(), kind, black: 0. };
        if compensate {
            decoder.black = decoder.source_black(destination, options.intent)?;
        }
        Ok(decoder)
    }

    /// The source black's luminance relative to white, from the darkest
    /// colorant or, for CMYK, the ICC black point detection proofs use. As in
    /// LittleCMS, a profile with no table or matrix-shaper for the intent, or
    /// whose black lies above L* 50, converts without compensation.
    fn source_black(&self, destination: RgbSpace, intent: RenderingIntent) -> Result<f32, String> {
        let profile = open(&self.source.profile)?;
        if !black_point_detectable(&profile, intent) {
            return Ok(0.);
        }
        let y = if self.source.channels == SourceChannels::Cmyk {
            proof::black_luminance(&profile, intent).unwrap_or(0.)
        } else {
            let mut darkest = [[0.; 4]];
            self.decode_pixels(&vec![0; self.source.pixel_bytes()], &mut darkest)?;
            let [r, g, b, _] = darkest[0].map(f64::from);
            layer_core::color::rgb::apply(destination.to_xyz(), [r, g, b])[1]
        };
        let limit = layer_core::color::lab::lab_to_xyz([50., 0., 0.])[1];
        Ok(if (0. ..=limit).contains(&y) { y as f32 } else { 0. })
    }

    fn icc_kind(
        source: &SourceInterpretation,
        destination: RgbSpace,
        options: ConversionOptions,
    ) -> Result<DecoderKind, String> {
        let input = open(&source.profile)?;
        let output = linear_profile(destination)?;
        // Go straight from source samples to linear destination coordinates.
        // An intermediate encoded/bounded sRGB image would lose wide-gamut RGB.
        let actual = channels(&input)?;
        if !channels_compatible(source.channels, actual, matches!(source.profile, ColorProfile::Builtin(_))) {
            return Err("Source channels disagree with the embedded ICC profile".into());
        }
        match actual {
            ProfileChannels::Rgb => {
                if let Some(matrix) = MatrixTransform::new(&input, &output, options)? {
                    let maximum = source.depth.maximum() as f32;
                    let transfer = (0..=source.depth.maximum()).map(|code| {
                        std::array::from_fn(|c| matrix.input[c].evaluate_value(code as f32 / maximum))
                    }).collect();
                    return Ok(DecoderKind::IntegerMatrix { transfer, matrix: matrix.matrix });
                }
                Ok(DecoderKind::Rgb(CompiledTransform::new(
                    &input, &output, options,
                )?))
            }
            ProfileChannels::Gray => Ok(
                DecoderKind::Gray(CompiledTransform::new(&input, &output, options)?),
            ),
            ProfileChannels::Cmyk => Ok(DecoderKind::Cmyk(
                CompiledTransform::new(&input, &output, options)?,
            )),
        }
    }

    /// Straight linear RGB plus unchanged linear coverage. Hidden RGB is kept
    /// here; callers premultiply only when populating a working edit surface.
    /// Output is caller-owned. Fixed stack scratch covers 256 pixels, regardless
    /// of document size; a built-in transfer table occupies at most 256 KiB.
    pub fn decode_pixels(&self, encoded: &[u8], output: &mut [[f32; 4]]) -> Result<(), String> {
        let bpp = self.source.pixel_bytes();
        if output.len().checked_mul(bpp) != Some(encoded.len()) {
            return Err("Incomplete source samples for working conversion".into());
        }
        if let DecoderKind::Linear { matrix, identity } = &self.kind {
            for (input, output) in encoded.chunks_exact(bpp).zip(output) {
                let mut p = layer_core::color::hdr::decode_samples(self.source.depth, input).map_err(str::to_string)?;
                if !identity { let rgb = [p[0],p[1],p[2]]; for c in 0..3 { p[c] = matrix[c][0]*rgb[0]+matrix[c][1]*rgb[1]+matrix[c][2]*rgb[2]; } }
                layer_core::color::hdr::validate_pixel(layer_core::color::SampleDepth::F32, p).map_err(str::to_string)?;
                *output = p;
            }
            return Ok(());
        }
        let step = self.source.depth.bytes();
        let channels = self.source.channels;
        let maximum = self.source.depth.maximum() as f32;
        let code = |pixel: &[u8], channel: usize| -> usize {
            let at = channel * step;
            if step == 1 {
                pixel[at] as usize
            } else {
                u16::from_le_bytes([pixel[at], pixel[at + 1]]) as usize
            }
        };
        for (input, destination) in encoded.chunks(256 * bpp).zip(output.chunks_mut(256)) {
            let mut values = [[0f32; 4]; 256];
            let mut gray = [[0f32; 1]; 256];
            let mut alphas = [1f32; 256];
            for (i, pixel) in input.chunks_exact(bpp).enumerate() {
                if channels.has_alpha() {
                    alphas[i] = code(pixel, channels.count() - 1) as f32 / maximum;
                }
                let alpha = alphas[i];
                let mut codes = [code(pixel, 0); 3];
                if matches!(
                    channels,
                    SourceChannels::Rgb | SourceChannels::Rgba | SourceChannels::Cmyk
                ) {
                    codes = std::array::from_fn(|c| code(pixel, c));
                }
                match &self.kind {
                    DecoderKind::Linear { .. } => unreachable!(),
                    DecoderKind::Builtin {
                        transfer,
                        matrix,
                        identity_primaries,
                    } => {
                        let linear = codes.map(|c| transfer[c]);
                        let rgb = if *identity_primaries {
                            linear
                        } else {
                            matrix.map(|row| {
                                row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2]
                            })
                        };
                        destination[i] = [rgb[0], rgb[1], rgb[2], alpha];
                    }
                    DecoderKind::Rgb(_) => {
                        values[i] = [
                            codes[0] as f32 / maximum,
                            codes[1] as f32 / maximum,
                            codes[2] as f32 / maximum,
                            alpha,
                        ];
                    }
                    DecoderKind::IntegerMatrix { transfer, matrix } => {
                        let linear = std::array::from_fn(|c| f64::from(transfer[codes[c]][c]));
                        let rgb = layer_core::color::rgb::apply(*matrix, linear).map(|v| v as f32);
                        destination[i] = [rgb[0], rgb[1], rgb[2], alpha];
                    }
                    DecoderKind::Gray(_) => gray[i] = [codes[0] as f32 / maximum],
                    DecoderKind::Cmyk(_) => {
                        values[i] = std::array::from_fn(|c| code(pixel, c) as f32 * 100. / maximum)
                    }
                }
            }
            match &self.kind {
                DecoderKind::Linear { .. } => unreachable!(),
                DecoderKind::Builtin { .. } | DecoderKind::IntegerMatrix { .. } => (),
                DecoderKind::Rgb(transform) => {
                    transform.transform_pixels(&values[..destination.len()], destination)
                }
                DecoderKind::Gray(transform) => {
                    transform.transform_pixels(&gray[..destination.len()], destination)
                }
                DecoderKind::Cmyk(transform) => {
                    transform.transform_pixels(&values[..destination.len()], destination)
                }
            }
            // Gray/CMYK transforms do not own coverage. Reinstall exact source
            // alpha independently of CMM formatter behavior in every case.
            for (result, alpha) in destination.iter_mut().zip(alphas) {
                if self.black > 0. {
                    for value in &mut result[..3] {
                        *value = (*value - self.black) / (1. - self.black);
                    }
                }
                result[3] = alpha;
                if result.iter().any(|v| !v.is_finite()) {
                    return Err("Source profile produced non-finite working samples".into());
                }
            }
        }
        Ok(())
    }

    /// Validate/decode one source tile, cropping padded samples to transparent.
    /// Exact encoded samples come from the cache; this worker's own profile
    /// transform applies. No converted full-image copy is retained.
    pub fn decode_tile_cached(
        &self,
        source: &SourceImage,
        coordinate: [u32; 2],
        output: &mut [[f32; 4]],
        cache: &layer_core::raster::DecodedTileCache,
    ) -> Result<(), String> {
        self.decode_tile_with(source,coordinate,output,|tile| {
            #[cfg(not(target_arch="wasm32"))]
            {cache.decode_on_worker(tile)}
            #[cfg(target_arch="wasm32")]
            {cache.decode_bytes_on_worker(tile,&tile.ready_compressed()?.ok_or("ICC input bytes were not supplied to the worker")?)}
        })
    }
    pub fn decode_tile_with(&self,source:&SourceImage,coordinate:[u32;2],output:&mut [[f32;4]],
        decode:impl FnOnce(&std::sync::Arc<layer_core::raster::TileBlob>)->Result<std::sync::Arc<Vec<u8>>,String>)->Result<(),String> {
        if source.interpretation != self.source || output.len() != (TILE_SIZE * TILE_SIZE) as usize
        {
            return Err("Source interpretation changed during working conversion".into());
        }
        let tile = source.tiles.get(&coordinate).ok_or("Missing source tile")?;
        if tile.descriptor != self.source.descriptor() {
            return Err("Source tile has the wrong sample representation".into());
        }
        let pixels=decode(tile)?;
        self.decode_pixels(&pixels, output)?;
        let origin =
            coordinate.map(|v| v.checked_mul(TILE_SIZE).ok_or("Invalid source coordinate"));
        let [x, y] = [origin[0]?, origin[1]?];
        for (i, pixel) in output.iter_mut().enumerate() {
            if x + i as u32 % TILE_SIZE >= source.extent[0]
                || y + i as u32 / TILE_SIZE >= source.extent[1]
            {
                *pixel = [0.; 4];
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
