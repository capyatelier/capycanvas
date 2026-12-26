use crate::{
    color::PsdColorPlan,
    error::PsdImportError,
    import::{SkippedResourceExtras, import_built_psd_file},
    limits::{PsdImportLimits, check_cancelled, effective_memory_budget, preflight_header},
    report::{PsdImportOutcome, ReportKind},
};
use psd_format::{
    ColorMode, Compression, Header, ImageData, ImageResource, PsdError, ReadAt, ResolutionInfo,
    Source, Version,
    resources::ids as res_ids,
    tiff::{ImageSourceData, resources_from_bytes},
};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::atomic::AtomicBool,
};

const READ_CHUNK: usize = 64 * 1024;

pub fn sniff_tiff(prefix: &[u8]) -> bool {
    matches!(
        prefix.get(..4),
        Some(b"II\x2a\x00" | b"MM\x00\x2a" | b"II\x2b\x00" | b"MM\x00\x2b")
    )
}

pub fn is_layered_tiff(input: &mut (impl Read + Seek), cancelled: &AtomicBool) -> bool {
    layer_color::photo::scan_layered_tiff(input, cancelled)
        .is_ok_and(|tags| tags.as_ref().is_some_and(|t| layered_header_params(t).is_some()))
}

fn layered_header_params(
    tags: &layer_color::photo::TiffLayeredTags,
) -> Option<(ColorMode, u16, u16)> {
    if tags.orientation != 1 {
        return None;
    }
    let (color_mode, cc) = match tags.photometric {
        1 => (ColorMode::Grayscale, 1u16),
        2 => (ColorMode::Rgb, 3u16),
        5 => (ColorMode::Cmyk, 4u16),
        _ => return None,
    };
    let depth = match (tags.bits_per_sample, tags.sample_format) {
        (8, 1) => 8u16,
        (16, 1) => 16u16,
        (32, 3) => 32u16,
        _ => return None,
    };
    let extra = tags.samples_per_pixel.checked_sub(cc)?;
    if tags.extra_samples.len() > usize::from(extra) {
        return None;
    }
    Some((color_mode, cc, depth))
}

struct ReadAtCursor<'a> {
    source: &'a dyn ReadAt,
    pos: u64,
}

impl Read for ReadAtCursor<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.source.len().saturating_sub(self.pos).min(buf.len() as u64) as usize;
        self.source
            .read_at(self.pos, &mut buf[..n])
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ReadAtCursor<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::Current(d) => i128::from(self.pos) + i128::from(d),
            SeekFrom::End(d) => i128::from(self.source.len()) + i128::from(d),
        };
        if next < 0 || next > i128::from(self.source.len()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek out of range",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

struct BytesReadAt<'a>(&'a [u8]);

impl ReadAt for BytesReadAt<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), PsdError> {
        let start = usize::try_from(offset).map_err(|_| PsdError::UnexpectedEof {
            offset: usize::MAX,
            needed: buf.len(),
        })?;
        let end = start.checked_add(buf.len()).ok_or(PsdError::UnexpectedEof {
            offset: start,
            needed: buf.len(),
        })?;
        let slice = self.0.get(start..end).ok_or(PsdError::UnexpectedEof {
            offset: start,
            needed: buf.len(),
        })?;
        buf.copy_from_slice(slice);
        Ok(())
    }
}

fn read_span_cancellable(
    source: &dyn ReadAt,
    offset: u64,
    len: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, PsdImportError> {
    check_cancelled(cancelled)?;
    let size = usize::try_from(len).map_err(|_| PsdImportError::NotPsd)?;
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| PsdImportError::NotPsd)?;
    out.resize(size, 0);
    let mut done = 0usize;
    while done < size {
        check_cancelled(cancelled)?;
        let take = (size - done).min(READ_CHUNK);
        source
            .read_at(offset + done as u64, &mut out[done..done + take])
            .map_err(|err| match err {
                PsdError::UnexpectedEof { .. } => PsdImportError::NotPsd,
                other => PsdImportError::Parse(other),
            })?;
        done += take;
    }
    Ok(out)
}

fn resolution_resource(res: layer_core::ImageResolution) -> Option<ImageResource> {
    let scale = match res.unit {
        layer_core::ResolutionUnit::Inch => 1.0,
        layer_core::ResolutionUnit::Centimetre => 2.54,
        layer_core::ResolutionUnit::Metre => 0.0254,
    };
    let to_fixed = |[num, den]: [u32; 2]| -> Option<u32> {
        if num == 0 || den == 0 {
            return None;
        }
        let dpi = (f64::from(num) / f64::from(den)) * scale;
        let fixed = (dpi * 65536.0).round();
        if !fixed.is_finite() || fixed <= 0.0 || fixed > f64::from(u32::MAX) {
            return None;
        }
        Some(fixed as u32)
    };
    let unit = match res.unit {
        layer_core::ResolutionUnit::Inch => 1u16,
        layer_core::ResolutionUnit::Centimetre | layer_core::ResolutionUnit::Metre => 2u16,
    };
    let info = ResolutionInfo {
        h_res_fixed: to_fixed(res.density[0])?,
        h_res_unit: unit,
        width_unit: unit,
        v_res_fixed: to_fixed(res.density[1])?,
        v_res_unit: unit,
        height_unit: unit,
    };
    Some(ImageResource::new(res_ids::RESOLUTION_INFO, info.to_bytes()))
}

pub(crate) fn import_layered_tiff_bytes(
    bytes: &[u8],
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    import_layered_tiff_read_at(&BytesReadAt(bytes), source_name, limits, cancelled)
}

pub(crate) fn import_layered_tiff_source(
    source: Source,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    import_layered_tiff_read_at(source.get(), source_name, limits, cancelled)
}

fn import_layered_tiff_read_at(
    source: &dyn ReadAt,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    let source_len = source.len();
    if source_len < 8 || source_len > limits.max_file_bytes {
        return Err(PsdImportError::NotPsd);
    }
    let mut cursor = ReadAtCursor { source, pos: 0 };
    let tags = match layer_color::photo::scan_layered_tiff(&mut cursor, cancelled) {
        Ok(Some(tags)) => tags,
        Ok(None) => return Err(PsdImportError::NotPsd),
        Err(_) => {
            check_cancelled(cancelled)?;
            return Err(PsdImportError::NotPsd);
        }
    };
    let Some((color_mode, cc, depth)) = layered_header_params(&tags) else {
        return Err(PsdImportError::NotPsd);
    };

    let provisional = Header::new(Version::Psd, tags.width, tags.height, cc, depth, color_mode);
    match preflight_header(&provisional, limits) {
        Ok(()) => {}
        Err(PsdImportError::MemoryLimitExceeded { .. }) => return Err(PsdImportError::NotPsd),
        Err(other) => return Err(other),
    }

    let budget = effective_memory_budget(limits);
    let (isd_off, isd_len) = tags.image_source_data;
    let mut isd_head = [0u8; 40];
    let head_len = isd_len.min(40) as usize;
    if source.read_at(isd_off, &mut isd_head[..head_len]).is_err()
        || (&isd_head[..36] != psd_format::tiff::SIGNATURE
            && &isd_head[..36] != psd_format::tiff::SIGNATURE_PSB)
    {
        return Err(PsdImportError::NotPsd);
    }
    let res_span = tags.image_resources.filter(|&(_, l)| l <= budget / 4);
    let icc_span = tags
        .icc_profile
        .filter(|&(_, l)| l <= layer_color::MAX_ICC_BYTES as u64);
    let isd_little = head_len >= 40 && matches!(&isd_head[36..40], b"MIB8" | b"46B8");
    let isd_mult = if isd_little { 4u64 } else { 3u64 };
    let res_mult = if isd_little { 3u64 } else { 2u64 };
    let needed = isd_len
        .saturating_mul(isd_mult)
        .saturating_add(res_span.map_or(0, |(_, l)| l.saturating_mul(res_mult)))
        .saturating_add(icc_span.map_or(0, |(_, l)| l));
    if needed > budget {
        return Err(PsdImportError::NotPsd);
    }

    let isd_bytes = read_span_cancellable(source, isd_off, isd_len, cancelled)?;
    check_cancelled(cancelled)?;
    let Ok((mut isd, _warnings)) = ImageSourceData::from_bytes(&isd_bytes) else {
        return Err(PsdImportError::NotPsd);
    };
    drop(isd_bytes);
    isd.drop_photoshop_padding();
    if isd.layer_info.as_ref().is_none_or(|info| info.layers.is_empty()) {
        return Err(PsdImportError::NotPsd);
    }

    let mut resources = if let Some((res_off, res_len)) = res_span {
        let res_bytes = read_span_cancellable(source, res_off, res_len, cancelled)?;
        resources_from_bytes(&res_bytes).map(|(r, _)| r).unwrap_or_default()
    } else {
        Vec::new()
    };
    if !resources.iter().any(|r| r.id == res_ids::ICC_PROFILE && !r.data.is_empty())
        && let Some((icc_off, icc_len)) = icc_span
    {
        let icc_bytes = read_span_cancellable(source, icc_off, icc_len, cancelled)?;
        if !icc_bytes.is_empty() {
            resources.retain(|r| r.id != res_ids::ICC_PROFILE);
            resources.push(ImageResource::new(res_ids::ICC_PROFILE, icc_bytes));
        }
    }
    if !resources.iter().any(|r| r.id == res_ids::RESOLUTION_INFO)
        && let Some(res) = tags.resolution
        && let Some(resource) = resolution_resource(res)
    {
        resources.push(resource);
    }

    let header = Header::new(isd.version, tags.width, tags.height, cc, depth, color_mode);
    let icc = resources
        .iter()
        .find(|r| r.id == res_ids::ICC_PROFILE && !r.data.is_empty())
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&header, icc)?;
    if color_plan.flattened_mode_label.is_some() {
        return Err(PsdImportError::NotPsd);
    }

    let file = isd.into_psd(
        header,
        resources,
        ImageData {
            compression: Compression::Raw,
            data: Vec::new(),
            stored: None,
        },
    );
    if file.unreadable_layer_block().is_some() {
        return Err(PsdImportError::NotPsd);
    }
    let has_composite_alpha = tags.samples_per_pixel > cc
        && matches!(tags.extra_samples.first().copied(), Some(1 | 2));
    let (spot_channels, non_spot) = crate::pixels::classify_extra_channels(
        &file,
        usize::from(cc),
        usize::from(tags.samples_per_pixel),
        has_composite_alpha,
    );
    let skipped_extras = SkippedResourceExtras {
        spot_channels,
        skipped_channels: non_spot.into_iter().map(|(_, name)| name).collect(),
        ..SkippedResourceExtras::default()
    };
    match import_built_psd_file(
        &file,
        source_name,
        limits,
        false,
        None,
        &[],
        &skipped_extras,
        cancelled,
    ) {
        Ok(mut outcome) => {
            if outcome
                .report
                .items
                .iter()
                .any(|item| item.kind == ReportKind::DamagedLayerSkipped)
            {
                return Err(PsdImportError::NotPsd);
            }
            outcome.report.has_saved_composite = true;
            let report_handle = outcome.document.artwork.import_reports.iter().next().map(|(h, _, _)| h);
            if let Some(handle) = report_handle
                && let Some(record) = outcome.document.artwork.import_reports.get_mut(handle)
            {
                record.has_saved_composite = true;
            }
            Ok(outcome)
        }
        Err(
            PsdImportError::Parse(PsdError::Invalid(_) | PsdError::UnexpectedEof { .. })
            | PsdImportError::NoMergedImage
            | PsdImportError::MemoryLimitExceeded { .. },
        ) => Err(PsdImportError::NotPsd),
        Err(other) => Err(other),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use psd_format::{
        BlendMode, ColorMode, LayerSpec, PixelData, PsdBuilder, PsdFile,
        tiff::{ByteOrder, ImageSourceData, resources_to_bytes},
    };

    pub struct SyntheticTiff {
        pub little: bool,
        pub width: u32,
        pub height: u32,
        pub bits_per_sample: u16,
        pub samples_per_pixel: u16,
        pub photometric: u16,
        pub sample_format: u16,
        pub orientation: u16,
        pub extra_samples: Vec<u16>,
        pub resolution: Option<([u32; 2], [u32; 2], u16)>,
        pub isd: Option<Vec<u8>>,
        pub resources: Option<Vec<u8>>,
        pub icc: Option<Vec<u8>>,
        pub dng: bool,
        pub second_page: bool,
        pub strip: Vec<u8>,
    }

    impl SyntheticTiff {
        pub fn rgb8(width: u32, height: u32, rgba: [u8; 4], little: bool) -> Self {
            let strip = rgba.repeat((width * height) as usize);
            Self {
                little,
                width,
                height,
                bits_per_sample: 8,
                samples_per_pixel: 4,
                photometric: 2,
                sample_format: 1,
                orientation: 1,
                extra_samples: vec![2],
                resolution: None,
                isd: None,
                resources: None,
                icc: None,
                dng: false,
                second_page: false,
                strip,
            }
        }

        pub fn encode(&self) -> Vec<u8> {
            let le = self.little;
            let put_u16 = |buf: &mut Vec<u8>, v: u16| {
                buf.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
            };
            let put_u32 = |buf: &mut Vec<u8>, v: u32| {
                buf.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
            };
            let mut out = Vec::new();
            out.extend_from_slice(if le { b"II\x2a\x00" } else { b"MM\x00\x2a" });
            put_u32(&mut out, 8);

            let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
            let push_u16s = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, vals: &[u16]| {
                let mut raw = Vec::with_capacity(vals.len() * 2);
                for &v in vals {
                    put_u16(&mut raw, v);
                }
                entries.push((tag, 3, vals.len() as u32, raw));
            };
            let push_u32 = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, v: u32| {
                let mut raw = Vec::with_capacity(4);
                put_u32(&mut raw, v);
                entries.push((tag, 4, 1, raw));
            };
            let push_rat = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, [n, d]: [u32; 2]| {
                let mut raw = Vec::with_capacity(8);
                put_u32(&mut raw, n);
                put_u32(&mut raw, d);
                entries.push((tag, 5, 1, raw));
            };

            push_u32(&mut entries, 256, self.width);
            push_u32(&mut entries, 257, self.height);
            push_u16s(&mut entries, 258, &vec![self.bits_per_sample; usize::from(self.samples_per_pixel)]);
            push_u16s(&mut entries, 259, &[1]);
            push_u16s(&mut entries, 262, &[self.photometric]);
            entries.push((273, 4, 1, Vec::new()));
            push_u16s(&mut entries, 274, &[self.orientation]);
            push_u16s(&mut entries, 277, &[self.samples_per_pixel]);
            push_u32(&mut entries, 278, self.height);
            push_u32(&mut entries, 279, self.strip.len() as u32);
            if let Some((xr, yr, unit)) = self.resolution {
                push_rat(&mut entries, 282, xr);
                push_rat(&mut entries, 283, yr);
                push_u16s(&mut entries, 296, &[unit]);
            }
            if !self.extra_samples.is_empty() {
                push_u16s(&mut entries, 338, &self.extra_samples);
            }
            if self.sample_format != 1 {
                push_u16s(&mut entries, 339, &vec![self.sample_format; usize::from(self.samples_per_pixel)]);
            }
            if let Some(res) = &self.resources {
                entries.push((34377, 1, res.len() as u32, res.clone()));
            }
            if let Some(icc) = &self.icc {
                entries.push((34675, 7, icc.len() as u32, icc.clone()));
            }
            if let Some(isd) = &self.isd {
                entries.push((37724, 7, isd.len() as u32, isd.clone()));
            }
            if self.dng {
                entries.push((50706, 1, 4, vec![1, 4, 0, 0]));
            }
            entries.sort_by_key(|e| e.0);

            let ifd0_size = 2 + entries.len() * 12 + 4;
            let mut data_off = 8 + ifd0_size;
            if !data_off.is_multiple_of(2) {
                data_off += 1;
            }
            let strip_off = data_off as u32;
            let mut tail = self.strip.clone();
            if !tail.len().is_multiple_of(2) {
                tail.push(0);
            }
            for e in &mut entries {
                if e.0 == 273 {
                    put_u32(&mut e.3, strip_off);
                }
            }
            let mut next_ifd_off = 0u32;
            let mut extra_payload = Vec::new();
            let payload_base = data_off + tail.len();
            put_u16(&mut out, entries.len() as u16);
            for (tag, ty, count, raw) in &entries {
                put_u16(&mut out, *tag);
                put_u16(&mut out, *ty);
                put_u32(&mut out, *count);
                if raw.len() <= 4 {
                    out.extend_from_slice(raw);
                    out.resize(out.len() + (4 - raw.len()), 0);
                } else {
                    if !extra_payload.len().is_multiple_of(2) {
                        extra_payload.push(0);
                    }
                    let off = (payload_base + extra_payload.len()) as u32;
                    put_u32(&mut out, off);
                    extra_payload.extend_from_slice(raw);
                }
            }
            let next_pos = out.len();
            put_u32(&mut out, 0);
            while out.len() < data_off {
                out.push(0);
            }
            out.extend_from_slice(&tail);
            out.extend_from_slice(&extra_payload);
            if self.second_page {
                if !out.len().is_multiple_of(2) {
                    out.push(0);
                }
                next_ifd_off = out.len() as u32;
                put_u16(&mut out, 3);
                put_u16(&mut out, 256);
                put_u16(&mut out, 4);
                put_u32(&mut out, 1);
                put_u32(&mut out, self.width);
                put_u16(&mut out, 257);
                put_u16(&mut out, 4);
                put_u32(&mut out, 1);
                put_u32(&mut out, self.height);
                put_u16(&mut out, 262);
                put_u16(&mut out, 3);
                put_u32(&mut out, 1);
                put_u16(&mut out, 2);
                put_u16(&mut out, 0);
                put_u32(&mut out, 0);
            }
            let next_bytes = if le { next_ifd_off.to_le_bytes() } else { next_ifd_off.to_be_bytes() };
            out[next_pos..next_pos + 4].copy_from_slice(&next_bytes);
            out
        }
    }

    pub fn two_layer_psd_bytes() -> Vec<u8> {
        let mut builder = PsdBuilder::new(8, 6);
        let bg = LayerSpec::new("Background", 0, 0, 8, 6, PixelData::Rgba8([10, 20, 200, 255].repeat(48)));
        let mut top = LayerSpec::new("Top", 0, 0, 8, 6, PixelData::Rgba8([220, 40, 30, 255].repeat(48)));
        top.visible = false;
        top.opacity = 128;
        top.blend_mode = BlendMode::Dissolve;
        builder.push_layer(bg);
        builder.push_layer(top);
        builder.to_bytes().unwrap()
    }

    pub fn tiff_from_psd(
        psd_bytes: &[u8],
        little: bool,
        tiff_res: Option<([u32; 2], [u32; 2], u16)>,
        icc: Option<Vec<u8>>,
    ) -> Vec<u8> {
        let mut psd = PsdFile::from_bytes(psd_bytes).unwrap();
        let w = psd.header.width;
        let h = psd.header.height;
        let order = if little { ByteOrder::Little } else { ByteOrder::Big };
        let res_bytes = if psd.resources.is_empty() {
            None
        } else {
            Some(resources_to_bytes(&psd.resources).unwrap())
        };
        let isd = ImageSourceData::for_tiff(&mut psd, true);
        let (isd_bytes, _) = isd.to_bytes(order).unwrap();
        let mut tiff = SyntheticTiff::rgb8(w, h, [0, 255, 0, 255], little);
        tiff.bits_per_sample = psd.header.depth;
        tiff.photometric = match psd.header.color_mode {
            ColorMode::Grayscale => 1,
            ColorMode::Cmyk => 5,
            _ => 2,
        };
        let cc = psd.header.color_mode.color_channels().unwrap();
        tiff.samples_per_pixel = cc + 1;
        tiff.extra_samples = vec![2];
        if psd.header.color_mode != ColorMode::Rgb || psd.header.depth != 8 {
            tiff.strip = vec![
                0u8;
                (w as usize) * (h as usize) * usize::from(tiff.samples_per_pixel) * usize::from(tiff.bits_per_sample / 8)
            ];
        }
        tiff.resolution = tiff_res;
        tiff.isd = Some(isd_bytes);
        tiff.resources = res_bytes;
        tiff.icc = icc;
        tiff.encode()
    }

    pub fn test_layered_tiff_sample() -> Vec<u8> {
        tiff_from_psd(&two_layer_psd_bytes(), true, Some(([300, 1], [300, 1], 2)), None)
    }

    pub fn test_corrupt_layered_tiff_sample() -> Vec<u8> {
        let mut tiff = SyntheticTiff::rgb8(8, 6, [0, 255, 0, 255], true);
        tiff.isd = Some(b"not valid photoshop image source data payload!!".to_vec());
        tiff.encode()
    }

    pub fn test_plain_tiff_sample() -> Vec<u8> {
        SyntheticTiff::rgb8(8, 6, [0, 255, 0, 255], true).encode()
    }

    pub fn test_dng_with_isd_sample() -> Vec<u8> {
        let mut psd = PsdFile::from_bytes(&two_layer_psd_bytes()).unwrap();
        let (isd, _) = ImageSourceData::for_tiff(&mut psd, true).to_bytes(ByteOrder::Little).unwrap();
        let mut tiff = SyntheticTiff::rgb8(8, 6, [0, 255, 0, 255], true);
        tiff.isd = Some(isd);
        tiff.dng = true;
        tiff.encode()
    }

    pub fn test_damaged_channel_layered_tiff_sample(damage_all: bool) -> Vec<u8> {
        let mut psd = PsdFile::from_bytes(&two_layer_psd_bytes()).unwrap();
        let h = psd.header.height as usize;
        let layers = &mut psd.layer_info.as_mut().unwrap().layers;
        let targets: Vec<usize> = if damage_all {
            (0..layers.len()).collect()
        } else {
            vec![layers.len() - 1]
        };
        for idx in targets {
            let red = layers[idx].channels.iter_mut().find(|c| c.id == 0).unwrap();
            red.data[h * 2] = 0x7f;
        }
        let damaged_psd = psd.to_bytes().unwrap();
        tiff_from_psd(&damaged_psd, true, None, None)
    }

    pub fn test_multipage_probe_tiff(pages: usize) -> Vec<u8> {
        const STRIDE: usize = 16 * 1024;
        let mut out = vec![0u8; STRIDE * (pages + 1)];
        out[..4].copy_from_slice(b"II\x2a\x00");
        out[4..8].copy_from_slice(&(STRIDE as u32).to_le_bytes());
        for i in 0..pages {
            let at = STRIDE * (i + 1);
            let next = if i + 1 < pages { (STRIDE * (i + 2)) as u32 } else { 0 };
            let mut ifd = Vec::with_capacity(2 + 3 * 12 + 4);
            ifd.extend_from_slice(&3u16.to_le_bytes());
            for (tag, ty, count, val) in [
                (256u16, 4u16, 1u32, 256u32),
                (257, 4, 1, 256),
                (262, 3, 1, 1),
            ] {
                ifd.extend_from_slice(&tag.to_le_bytes());
                ifd.extend_from_slice(&ty.to_le_bytes());
                ifd.extend_from_slice(&count.to_le_bytes());
                ifd.extend_from_slice(&val.to_le_bytes());
            }
            ifd.extend_from_slice(&next.to_le_bytes());
            out[at..at + ifd.len()].copy_from_slice(&ifd);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{SyntheticTiff, tiff_from_psd, two_layer_psd_bytes};
    use super::*;
    use crate::{import_psd_bytes, import_psd_reader};
    use psd_format::{LayerSpec, PixelData, PsdBuilder, PsdFile, tiff::ByteOrder};
    use std::io::Cursor;

    #[test]
    fn layered_tiff_little_and_big_endian_round_trip() {
        let psd_bytes = two_layer_psd_bytes();
        for little in [true, false] {
            let bytes = tiff_from_psd(&psd_bytes, little, Some(([300, 1], [300, 1], 2)), None);
            assert!(sniff_tiff(&bytes));
            let cancel = AtomicBool::new(false);
            let mut cur = Cursor::new(bytes.as_slice());
            assert!(is_layered_tiff(&mut cur, &cancel), "little={little}");
            assert_eq!(cur.position(), 0);

            let outcome = import_psd_bytes(&bytes, "Scene.tiff", &PsdImportLimits::default(), &cancel)
                .unwrap_or_else(|e| panic!("little={little}: {e:?}"));
            assert!(outcome.saved_composite.is_none());
            assert!(outcome.report.has_saved_composite);
            assert_eq!(outcome.document.composition().size, [8, 6]);
            assert_eq!(
                outcome.document.composition().resolution.map(|r| r.pixels_per_inch()[0].round() as u32),
                Some(300)
            );
            let scene = outcome.document.scene();
            let order = scene.order();
            assert_eq!(order.len(), 2);
            let name_of = |h| outcome.document.artwork.occurrences.get(h).unwrap().name.as_ref();
            assert_eq!(name_of(order[0]), "Top");
            assert!(!scene.visible(order[0]));
            assert_eq!(name_of(order[1]), "Background");
            assert!(scene.visible(order[1]));
            let report = outcome.document.import_report().expect("import report present");
            assert!(!report.is_clean(), "Dissolve blend triggers report note");
            assert!(report.has_saved_composite);

            let via_reader = import_psd_reader(
                Cursor::new(bytes.as_slice()),
                "Scene.tiff",
                &PsdImportLimits::default(),
                &cancel,
            )
            .unwrap();
            assert_eq!(via_reader.document.scene().order().len(), 2);
        }
    }

    #[test]
    fn layered_tiff_layers_open_without_memory_for_a_merged_image_they_never_decode() {
        let mut builder = PsdBuilder::new(1024, 1024);
        for (i, color) in [[255, 0, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
            builder.push_layer(LayerSpec::new(format!("Layer {i}"), 0, 0, 256, 256, PixelData::Rgba8(color.repeat(256 * 256))));
        }
        let tiff = tiff_from_psd(&builder.to_bytes().unwrap(), true, None, None);
        let limits = PsdImportLimits {
            project: layer_core::ProjectLimits { raster_bytes: 4 << 20, ..layer_core::ProjectLimits::for_import() },
            ..PsdImportLimits::default()
        };
        let outcome = import_psd_bytes(&tiff, "layers.tif", &limits, &AtomicBool::new(false)).unwrap();
        assert_eq!(outcome.document.scene().order().len(), 2);
    }

    #[test]
    fn layered_tiff_16bit_grayscale_and_cmyk_icc() {
        let cancel = AtomicBool::new(false);
        let p3_icc = layer_color::profile_bytes(&layer_core::color::ColorProfile::Builtin(
            layer_core::color::RgbSpace::DisplayP3,
        ))
        .unwrap();
        let mut b16 = PsdBuilder::new(4, 4).depth(16);
        b16.push_layer(LayerSpec::new("Hi", 0, 0, 4, 4, PixelData::Rgba16([65535u16, 0, 32768, 65535].repeat(16))));
        let tiff16 = tiff_from_psd(&b16.to_bytes().unwrap(), true, None, Some(p3_icc));
        let out16 = import_psd_bytes(&tiff16, "16b.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert_eq!(out16.document.scene().order().len(), 1);
        assert_eq!(
            out16.document.artwork.occurrences.get(out16.document.scene().order()[0]).unwrap().name.as_ref(),
            "Hi"
        );
        assert_eq!(out16.document.composition().color.space, layer_core::color::RgbSpace::DisplayP3);

        let mut gray = PsdBuilder::new(4, 4).color_mode(ColorMode::Grayscale);
        gray.push_layer(LayerSpec::new("Ink", 0, 0, 4, 4, PixelData::GrayA8([120, 255].repeat(16))));
        let tiff_gray = tiff_from_psd(&gray.to_bytes().unwrap(), false, None, None);
        let out_gray = import_psd_bytes(&tiff_gray, "gray.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert_eq!(out_gray.document.scene().order().len(), 1);

        let mut cmyk = PsdBuilder::new(4, 4).color_mode(ColorMode::Cmyk);
        cmyk.push_layer(LayerSpec::new("Print", 0, 0, 4, 4, PixelData::Cmyka8([0, 255, 255, 0, 255].repeat(16))));
        let cmyk_psd = cmyk.to_bytes().unwrap();
        let tiff_cmyk_untagged = tiff_from_psd(&cmyk_psd, true, None, None);
        let out_cmyk_untagged = import_psd_bytes(&tiff_cmyk_untagged, "cmyk.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert_eq!(out_cmyk_untagged.document.scene().order().len(), 1);
        assert_eq!(out_cmyk_untagged.document.composition().color.space, layer_core::color::RgbSpace::ProPhoto);
        assert!(out_cmyk_untagged.report.items.iter().any(|i| {
            i.kind == crate::report::ReportKind::AssumedColorConverted {
                from: layer_color::DEFAULT_CMYK_PROFILE_NAME.into(),
                to: layer_core::color::RgbSpace::ProPhoto.name().into(),
            }
        }));

        let tiff_cmyk_empty_icc = tiff_from_psd(&cmyk_psd, true, None, Some(Vec::new()));
        let out_cmyk_empty = import_psd_bytes(&tiff_cmyk_empty_icc, "cmyk-empty.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(out_cmyk_empty.report.items.iter().any(|i| matches!(i.kind, crate::report::ReportKind::AssumedColorConverted { .. })));

        let tiff_cmyk_corrupt_icc = tiff_from_psd(&cmyk_psd, true, None, Some(b"bad icc".to_vec()));
        assert!(matches!(
            import_psd_bytes(&tiff_cmyk_corrupt_icc, "cmyk-bad.tif", &PsdImportLimits::default(), &cancel),
            Err(PsdImportError::UnsupportedColorProfile(_))
        ));

        let tiff_cmyk_tagged = tiff_from_psd(&cmyk_psd, true, None, Some(crate::tests::synthetic_cmyk_icc()));
        let out_cmyk = import_psd_bytes(&tiff_cmyk_tagged, "cmyk-icc.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert_eq!(out_cmyk.document.scene().order().len(), 1);
        assert!(out_cmyk.report.items.iter().any(|i| matches!(i.kind, crate::report::ReportKind::ColorConverted { .. })));
    }

    #[test]
    fn layered_tiff_fallback_and_refusal_cases() {
        let cancel = AtomicBool::new(false);
        let psd_bytes = two_layer_psd_bytes();
        let mut psd = PsdFile::from_bytes(&psd_bytes).unwrap();
        let (valid_isd, _) = ImageSourceData::for_tiff(&mut psd, true).to_bytes(ByteOrder::Little).unwrap();

        let plain = SyntheticTiff::rgb8(4, 4, [10, 20, 30, 255], true).encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&plain), &cancel));
        assert!(matches!(import_psd_bytes(&plain, "plain.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut corrupt = SyntheticTiff::rgb8(4, 4, [10, 20, 30, 255], true);
        corrupt.isd = Some(b"not valid photoshop image source data payload!!".to_vec());
        let corrupt_bytes = corrupt.encode();
        assert!(matches!(import_psd_bytes(&corrupt_bytes, "bad.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut empty_layers = SyntheticTiff::rgb8(4, 4, [10, 20, 30, 255], true);
        empty_layers.isd = Some(psd_format::tiff::SIGNATURE.to_vec());
        let empty_bytes = empty_layers.encode();
        assert!(matches!(import_psd_bytes(&empty_bytes, "empty.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut dng = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        dng.isd = Some(valid_isd.clone());
        dng.dng = true;
        let dng_bytes = dng.encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&dng_bytes), &cancel));
        assert!(matches!(import_psd_bytes(&dng_bytes, "raw.dng", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut multipage = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        multipage.isd = Some(valid_isd.clone());
        multipage.second_page = true;
        let multipage_bytes = multipage.encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&multipage_bytes), &cancel));
        assert!(matches!(import_psd_bytes(&multipage_bytes, "multi.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut lab = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        lab.photometric = 8;
        lab.isd = Some(valid_isd.clone());
        let lab_bytes = lab.encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&lab_bytes), &cancel));
        assert!(matches!(import_psd_bytes(&lab_bytes, "lab.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut bad_extra = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        bad_extra.samples_per_pixel = 3;
        bad_extra.extra_samples = vec![2];
        bad_extra.strip = vec![0; 8 * 6 * 3];
        bad_extra.isd = Some(valid_isd.clone());
        let bad_extra_bytes = bad_extra.encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&bad_extra_bytes), &cancel));
        assert!(matches!(import_psd_bytes(&bad_extra_bytes, "bad-extra.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let mut rotated = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        rotated.orientation = 6;
        rotated.isd = Some(valid_isd.clone());
        let rotated_bytes = rotated.encode();
        assert!(!is_layered_tiff(&mut Cursor::new(&rotated_bytes), &cancel));
        assert!(matches!(import_psd_bytes(&rotated_bytes, "rot.tif", &PsdImportLimits::default(), &cancel), Err(PsdImportError::NotPsd)));

        let valid_bytes = tiff_from_psd(&psd_bytes, true, None, None);
        let pre_cancelled = AtomicBool::new(true);
        assert!(matches!(
            import_psd_bytes(&valid_bytes, "cancel.tif", &PsdImportLimits::default(), &pre_cancelled),
            Err(PsdImportError::Cancelled)
        ));

        let budget = layer_core::MemoryBudget::new();
        let _drain = budget.admit_import(budget.import_headroom_bytes()).unwrap();
        let tiny = PsdImportLimits { memory_budget: Some(budget), ..PsdImportLimits::default() };
        assert!(matches!(
            import_psd_bytes(&valid_bytes, "tiny.tif", &tiny, &cancel),
            Err(PsdImportError::NotPsd)
        ));
    }

    #[test]
    fn layered_tiff_damaged_channel_falls_back_and_estimate_covers_byte_order() {
        let cancel = AtomicBool::new(false);
        for damage_all in [false, true] {
            let damaged = test_support::test_damaged_channel_layered_tiff_sample(damage_all);
            assert!(matches!(
                import_psd_bytes(&damaged, "Damaged.tiff", &PsdImportLimits::default(), &cancel),
                Err(PsdImportError::NotPsd)
            ));
        }

        let mut builder = PsdBuilder::new(256, 256).compression(Compression::Raw);
        for i in 0..4 {
            builder.push_layer(LayerSpec::new(
                format!("Layer {i}"),
                0,
                0,
                256,
                256,
                PixelData::Rgba8([0, 255, 0, 255].repeat(256 * 256)),
            ));
        }
        let raw_psd = builder.to_bytes().unwrap();
        let le_tiff = tiff_from_psd(&raw_psd, true, None, None);
        let be_tiff = tiff_from_psd(&raw_psd, false, None, None);
        let tags = layer_color::photo::scan_layered_tiff(&mut Cursor::new(&be_tiff), &cancel)
            .unwrap()
            .unwrap();
        let isd_len = tags.image_source_data.1;

        let budget_for = |headroom: u64| {
            let budget = layer_core::MemoryBudget::new();
            let drain = budget.import_headroom_bytes().saturating_sub(headroom);
            let guard = budget.admit_import(drain).unwrap();
            (PsdImportLimits { memory_budget: Some(budget), ..PsdImportLimits::default() }, guard)
        };

        let (below_3x, _g1) = budget_for(isd_len * 3 - 4096);
        assert!(matches!(
            import_psd_bytes(&be_tiff, "be.tiff", &below_3x, &cancel),
            Err(PsdImportError::NotPsd)
        ));
        assert!(matches!(
            import_psd_bytes(&le_tiff, "le.tiff", &below_3x, &cancel),
            Err(PsdImportError::NotPsd)
        ));

        let (between_3x_4x, _g2) = budget_for(isd_len * 3 + 256 * 1024);
        assert!(matches!(
            import_psd_bytes(&le_tiff, "le.tiff", &between_3x_4x, &cancel),
            Err(PsdImportError::NotPsd)
        ));
    }

    #[test]
    fn layered_tiff_extra_samples_open_and_report_skipped_channels() {
        let cancel = AtomicBool::new(false);
        let mut clean_builder = PsdBuilder::new(8, 6);
        clean_builder.push_layer(LayerSpec::new("Background", 0, 0, 8, 6, PixelData::Rgba8([10, 20, 200, 255].repeat(48))));
        clean_builder.push_layer(LayerSpec::new("Art", 0, 0, 8, 6, PixelData::Rgba8([220, 40, 30, 255].repeat(48))));
        let mut clean_psd = PsdFile::from_bytes(&clean_builder.to_bytes().unwrap()).unwrap();
        let (clean_isd, _) = ImageSourceData::for_tiff(&mut clean_psd, true).to_bytes(ByteOrder::Little).unwrap();

        let mut unicode_names = Vec::new();
        for name in ["Spot A", "Alpha 1", "Spot B"] {
            let units: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            unicode_names.extend_from_slice(&(units.len() as u32).to_be_bytes());
            for u in units {
                unicode_names.extend_from_slice(&u.to_be_bytes());
            }
        }
        let mut display_info = vec![0, 0, 0, 1];
        for kind in [2u8, 1, 2] {
            display_info.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, kind]);
        }
        let resources = psd_format::tiff::resources_to_bytes(&[
            ImageResource::new(res_ids::UNICODE_ALPHA_NAMES, unicode_names),
            ImageResource::new(1077, display_info),
        ])
        .unwrap();

        let mut six = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        six.samples_per_pixel = 6;
        six.extra_samples = vec![0, 0, 0];
        six.strip = vec![0; 8 * 6 * 6];
        six.isd = Some(clean_isd.clone());
        six.resources = Some(resources);
        let six_bytes = six.encode();
        assert!(is_layered_tiff(&mut Cursor::new(&six_bytes), &cancel));
        let out = import_psd_bytes(&six_bytes, "selections.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert_eq!(out.document.scene().order().len(), 2);
        assert!(!out.report.is_clean());
        assert!(out.report.has_saved_composite);
        assert_eq!(out.report.extras.spot_channels, 2);
        assert!(out.report.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Alpha 1"]
        )));
        let stored = out.document.import_report().expect("stored report present");
        assert!(stored.has_saved_composite);
        assert_eq!(stored.extras.spot_channels, 2);
        assert!(stored.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Alpha 1"]
        )));

        let mut alpha_plus_sel = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        alpha_plus_sel.samples_per_pixel = 5;
        alpha_plus_sel.extra_samples = vec![2, 0];
        alpha_plus_sel.strip = vec![0; 8 * 6 * 5];
        alpha_plus_sel.isd = Some(clean_isd.clone());
        let bytes = alpha_plus_sel.encode();
        assert!(is_layered_tiff(&mut Cursor::new(&bytes), &cancel));
        let out = import_psd_bytes(&bytes, "alpha-sel.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(!out.report.is_clean());
        assert!(out.report.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Alpha 1"]
        )));

        let mut missing_extra = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        missing_extra.samples_per_pixel = 4;
        missing_extra.extra_samples = Vec::new();
        missing_extra.isd = Some(clean_isd.clone());
        let bytes = missing_extra.encode();
        let out = import_psd_bytes(&bytes, "missing-extra.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(!out.report.is_clean());
        assert!(out.report.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Alpha 1"]
        )));

        let mut premul_only = SyntheticTiff::rgb8(8, 6, [0, 0, 0, 255], true);
        premul_only.samples_per_pixel = 4;
        premul_only.extra_samples = vec![1];
        premul_only.isd = Some(clean_isd);
        let bytes = premul_only.encode();
        let out = import_psd_bytes(&bytes, "premul-clean.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(out.report.is_clean(), "{:?}", out.report);
        assert!(out.document.import_report().is_none());

        let mut gray = PsdBuilder::new(4, 4).color_mode(ColorMode::Grayscale);
        gray.push_layer(LayerSpec::new("Ink", 0, 0, 4, 4, PixelData::GrayA8([120, 255].repeat(16))));
        let mut gray_psd = PsdFile::from_bytes(&gray.to_bytes().unwrap()).unwrap();
        let (gray_isd, _) = ImageSourceData::for_tiff(&mut gray_psd, true).to_bytes(ByteOrder::Little).unwrap();
        let mut gray_tiff = SyntheticTiff::rgb8(4, 4, [0, 0, 0, 255], true);
        gray_tiff.photometric = 1;
        gray_tiff.samples_per_pixel = 3;
        gray_tiff.extra_samples = vec![0, 0];
        gray_tiff.strip = vec![0; 4 * 4 * 3];
        gray_tiff.isd = Some(gray_isd);
        let out = import_psd_bytes(&gray_tiff.encode(), "gray-sel.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(out.report.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 2, channels } if channels == &["Alpha 1", "Alpha 2"]
        )));

        let mut cmyk = PsdBuilder::new(4, 4).color_mode(ColorMode::Cmyk);
        cmyk.push_layer(LayerSpec::new("Print", 0, 0, 4, 4, PixelData::Cmyka8([0, 255, 255, 0, 255].repeat(16))));
        let mut cmyk_psd = PsdFile::from_bytes(&cmyk.to_bytes().unwrap()).unwrap();
        let (cmyk_isd, _) = ImageSourceData::for_tiff(&mut cmyk_psd, true).to_bytes(ByteOrder::Little).unwrap();
        let mut cmyk_tiff = SyntheticTiff::rgb8(4, 4, [0, 0, 0, 255], true);
        cmyk_tiff.photometric = 5;
        cmyk_tiff.samples_per_pixel = 5;
        cmyk_tiff.extra_samples = vec![0];
        cmyk_tiff.strip = vec![0; 4 * 4 * 5];
        cmyk_tiff.icc = Some(crate::tests::synthetic_cmyk_icc());
        cmyk_tiff.isd = Some(cmyk_isd);
        let out = import_psd_bytes(&cmyk_tiff.encode(), "cmyk-sel.tif", &PsdImportLimits::default(), &cancel).unwrap();
        assert!(out.report.items.iter().any(|i| matches!(
            &i.kind,
            ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Alpha 1"]
        )));
    }
}
