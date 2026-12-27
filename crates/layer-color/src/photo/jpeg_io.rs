use super::jpeg_codec;
use super::*;
use libjpeg_turbo_rs::PixelFormat;

pub const JPEG_MAX_DIMENSION: u32 = 65535;

pub(super) fn read<S: super::sink::PhotoSink>(
    input: impl Read + Seek,
    limits: DecodeLimits,
    sink: &S,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<(S::Output, layer_core::PhotoMetadata), String> {
    let bytes = jpeg_codec::read_bounded(input, limits.codec_bytes)?;
    let mut metadata = super::jpeg_markers::read_source(&bytes)?;
    let photo = std::mem::take(&mut metadata.photo);
    let orientation = metadata.orientation.unwrap_or(1);
    if metadata.gain_map {
        let source = super::gainmap::read_jpeg(&bytes, bytes.capacity(), limits.per_buffer(), cancelled)?;
        return Ok((sink.whole(source, metadata.resolution, orientation, |resident| retained(limits, bytes.capacity(), resident))?, photo));
    }
    let (mut decoder, budget) = jpeg_codec::decoder(&bytes, bytes.capacity(), limits)?;
    let extent = [
        u32::from(decoder.header().width),
        u32::from(decoder.header().height),
    ];
    limits.extent(extent)?;
    if decoder.header().precision != 8 {
        return Err("SDR JPEG import requires 8-bit samples".into());
    }
    let (channels, format) = jpeg_codec::channels(&decoder, metadata.adobe_transform)?;
    decoder.set_output_format(format);
    let reduction = sink.reduction(extent);
    if reduction > 1 {
        decoder.set_scale(libjpeg_turbo_rs::ScalingFactor::try_new(1, reduction).map_err(err)?);
    }
    let row_bytes = extent[0].div_ceil(reduction) as usize * channels.count();
    let budget = budget
        .checked_sub(row_bytes * layer_core::raster::TILE_SIZE as usize)
        .ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
    let interpretation = interpretation(channels, SampleDepth::U8, metadata.profile)?;
    let finish = |rows| Ok((sink.finish(rows, metadata.resolution, orientation, |resident| retained(limits, bytes.capacity(), resident))?, photo));
    if reduction == 1 && jpeg_codec::decodes_in_rows(&bytes) {
        let budget = budget
            .checked_sub(extent[0] as usize * jpeg_codec::ROW_DECODER_BYTES_PER_COLUMN)
            .ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
        let mut rows = sink.start(extent, interpretation, limits.source_bytes.min(budget))?;
        jpeg_codec::rgb_rows(&bytes, |row| {
            check_cancel(cancelled)?;
            sink.push(&mut rows, row)
        })?;
        return finish(rows);
    }
    let shrink = if decoder.header().is_progressive { 1 } else { (reduction * reduction) as usize };
    decoder.set_max_memory(budget.saturating_mul(shrink));
    let output = decoder
        .output_buffer_size()
        .map_err(|_| layer_core::DRAWING_MEMORY_EXCEEDED)?;
    let image = decoder.decode_image().map_err(err)?;
    let extent = [u32::try_from(image.width).map_err(err)?, u32::try_from(image.height).map_err(err)?];
    let mut builder = sink.start(
        extent,
        interpretation,
        limits.source_bytes.min(budget.saturating_sub(output)),
    )?;
    let mut row = vec![0; extent[0] as usize * channels.count()];
    for samples in image.data.chunks_exact(row.len()) {
        row.copy_from_slice(samples);
        if channels == SourceChannels::Cmyk {
            // JPEG's Adobe ink values are inverted; retained source samples use
            // conventional 0 = no ink, 255 = full ink on every platform.
            for v in &mut row {
                *v = 255 - *v;
            }
        }
        sink.push(&mut builder, &row)?;
    }
    drop(image);
    finish(builder)
}

fn retained(limits: DecodeLimits, encoded: usize, resident: usize) -> usize {
    limits.source_bytes.min(limits.codec_bytes.saturating_sub(encoded.saturating_add(resident)))
}

/// JPEG output quality and concrete codec working-set limit.
#[derive(Clone, Copy, Debug)]
pub struct JpegEncodeOptions {
    pub quality: u8,
    pub codec_bytes: usize,
}
impl JpegEncodeOptions {
    pub fn from_memory_budget(quality: u8, budget: PhotoMemoryBudget) -> Self {
        Self {
            quality,
            codec_bytes: budget.encode_bytes,
        }
    }
}

pub fn write_jpeg(output: impl Write, source: &SourceImage, options: JpegEncodeOptions) -> Result<(), String> {
    source.validate()?;
    let mut rows = source.rows();
    write_jpeg_rows(
        output,
        source.extent,
        &source.interpretation,
        &DeliveryMetadata::resolution(source.resolution),
        options,
        |y, row| rows.read(y, row),
    )
}

/// Encoded straight 8-bit RGB, gray or CMYK rows. The caller performs color
/// conversion and explicitly flattens transparency before this opaque format.
/// Baseline coding uses full chroma resolution. The Rust backend buffers pixels
/// within the available-memory budget. Provider errors stop requesting rows.
pub fn write_jpeg_rows(
    output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    options: JpegEncodeOptions,
    read_row: impl FnMut(u32, &mut [u8]) -> Result<(), String>,
) -> Result<(), String> {
    crate::ready(write_jpeg_rows_async(output,extent,interpretation,metadata,options,&mut ReadyRows(read_row)))
}
pub async fn write_jpeg_rows_async(
    mut output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    options: JpegEncodeOptions,
    read_row: &mut impl RowCursor,
) -> Result<(), String> {
    let row_bytes = output_row_bytes(extent, interpretation)?;
    if interpretation.depth != SampleDepth::U8 {
        return Err("JPEG output requires 8-bit samples".into());
    }
    if interpretation.channels.has_alpha() {
        return Err("JPEG output requires explicit transparency flattening".into());
    }
    if !(1..=100).contains(&options.quality) {
        return Err("JPEG quality must be between 1 and 100".into());
    }
    let format = match interpretation.channels.count() {
        1 => PixelFormat::Grayscale,
        3 => PixelFormat::Rgb,
        4 => PixelFormat::Cmyk,
        _ => return Err("Unsupported JPEG color encoding".into()),
    };
    let icc = delivery_icc(interpretation)?;
    if let Some(resolution) = metadata.resolution {
        resolution.jfif_density()?;
    }
    let exif = metadata.exif(extent)?;
    let xmp = metadata.xmp()?;
    let len = jpeg_codec::admit(
        extent,
        interpretation.channels.count(),
        icc.len() + exif.as_ref().map_or(0, Vec::len) + xmp.as_ref().map_or(0, Vec::len),
        options.codec_bytes,
    )?;
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(len)
        .map_err(|_| layer_core::DRAWING_MEMORY_EXCEEDED)?;
    pixels.resize(len, 0);
    for (y, row) in pixels.chunks_exact_mut(row_bytes).enumerate() {
        read_row.read_row(y as u32, row).await?;
        if interpretation.channels == SourceChannels::Cmyk {
            for v in row {
                *v = 255 - *v;
            }
        }
    }
    let bytes = jpeg_codec::encode(
        &pixels,
        extent,
        format,
        options.quality,
        &icc,
        jpeg_codec::Markers { exif: exif.as_deref(), xmp: xmp.as_deref() },
        metadata.resolution,
    )?;
    output.write_all(&bytes).map_err(err)
}
