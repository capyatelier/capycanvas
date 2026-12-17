use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

use super::{check_cancel, exif};

pub const CAMERA_RAW_UNSUPPORTED: &str = "capy:photo:camera-raw";
pub const TIFF_STRUCTURE_UNVERIFIED: &str = "capy:photo:tiff-unverified";

const MAX_DEPTH: usize = 4;
const MAX_DIRECTORIES: usize = 64;
const MAX_ENTRIES_PER_DIRECTORY: usize = 1024;
const MAX_SUBIFDS_PER_DIRECTORY: usize = 32;
const MAX_EDGES: usize = 128;
const MAX_TABLE_READS: usize = 64;
const MAX_WALK_BYTES: usize = 1 << 20;
const WINDOW_BYTES: usize = 8192;

const TAG_NEW_SUBFILE_TYPE: u16 = 0x00FE;
const TAG_SUBFILE_TYPE: u16 = 0x00FF;
const TAG_IMAGE_WIDTH: u16 = 0x0100;
const TAG_IMAGE_LENGTH: u16 = 0x0101;
const TAG_BITS_PER_SAMPLE: u16 = 0x0102;
const TAG_PHOTOMETRIC_INTERPRETATION: u16 = 0x0106;
const TAG_SAMPLES_PER_PIXEL: u16 = 0x0115;
const TAG_SUB_IFDS: u16 = 0x014A;
const TAG_EXTRA_SAMPLES: u16 = 0x0152;
const TAG_SAMPLE_FORMAT: u16 = 0x0153;
const TAG_CFA_REPEAT_PATTERN_DIM: u16 = 0x828D;
const TAG_CFA_PATTERN: u16 = 0x828E;
const TAG_IMAGE_RESOURCES: u16 = 34377;
const TAG_ICC_PROFILE: u16 = 34675;
const TAG_IMAGE_SOURCE_DATA: u16 = 37724;
const TAG_CR2_RAW_IMAGE: u16 = 0xC5D8;
const TAG_CR2_RAW_SLICES: u16 = 0xC5E0;
const TAG_DNG_VERSION: u16 = 0xC612;
const TAG_CR2_SLICE: u16 = 0xC640;

const TYPE_IFD: u16 = 13;
const TYPE_LONG8: u16 = 16;
const TYPE_IFD8: u16 = 18;

const PHOTOMETRIC_TRANSPARENCY_MASK: u32 = 4;
const PHOTOMETRIC_CFA: u32 = 32803;
const PHOTOMETRIC_LINEAR_RAW: u32 = 34892;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TiffLayeredTags {
    pub width: u32,
    pub height: u32,
    pub bits_per_sample: u16,
    pub samples_per_pixel: u16,
    pub photometric: u16,
    pub sample_format: u16,
    pub orientation: u16,
    pub extra_samples: Vec<u16>,
    pub resolution: Option<layer_core::ImageResolution>,
    pub image_source_data: (u64, u64),
    pub image_resources: Option<(u64, u64)>,
    pub icc_profile: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TiffPage {
    pub offset: u64,
    pub first_ifd: u64,
    pub little: bool,
    pub big: bool,
    pub photometric: Option<u16>,
    pub photometric_patch: Option<(u64, u8)>,
    pub samples_per_pixel: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TiffScan {
    Plain(TiffPage),
    CameraRaw,
    MultiPage,
    Inconclusive,
}

enum ReadStatus {
    Ready(Vec<u8>),
    Exceeded,
    OutOfRange,
}

pub fn has_camera_raw_signature(prefix: &[u8]) -> bool {
    prefix.starts_with(b"II\x55\x00")
        || prefix.starts_with(b"IIRO")
        || prefix.starts_with(b"IIRS")
        || prefix.starts_with(b"MMOR")
        || prefix.starts_with(b"\x00MRM")
        || prefix.starts_with(b"FOVb")
        || (prefix.len() >= 12 && &prefix[4..12] == b"ftypcrx ")
        || (prefix.len() >= 14 && prefix.starts_with(b"II\x1a\x00") && &prefix[6..14] == b"HEAPCCDR")
        || (prefix.len() >= 16 && prefix.starts_with(b"FUJIFILMCCD-RAW "))
}

pub(super) fn scan_tiff(
    input: &mut (impl Read + Seek),
    origin: u64,
    cancelled: &AtomicBool,
) -> Result<TiffScan, String> {
    let end = input.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let length = end.saturating_sub(origin);
    let (scan, _) = scan_raw_tiff(input, origin, length, false, cancelled)?;
    if matches!(scan, TiffScan::Plain(_)) {
        input.seek(SeekFrom::Start(origin)).map_err(|e| e.to_string())?;
    }
    Ok(scan)
}

pub fn scan_layered_tiff(
    input: &mut (impl Read + Seek),
    cancelled: &AtomicBool,
) -> Result<Option<TiffLayeredTags>, String> {
    check_cancel(cancelled)?;
    let origin = input.stream_position().map_err(|e| e.to_string())?;
    let end = input.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let length = end.saturating_sub(origin);
    let result = scan_raw_tiff(input, origin, length, true, cancelled);
    let _ = input.seek(SeekFrom::Start(origin));
    let (scan, tags) = result?;
    Ok(if matches!(scan, TiffScan::Plain(_)) { tags } else { None })
}

struct TiffScanner<'a, R> {
    input: &'a mut R,
    origin: u64,
    length: u64,
    pos: u64,
    window_offset: u64,
    window: Vec<u8>,
    little: bool,
    big: bool,
    budget: usize,
    table_reads: usize,
    cancelled: &'a AtomicBool,
}

impl<R: Read + Seek> TiffScanner<'_, R> {
    fn seek_to(&mut self, offset: u64, pos: u64) -> Result<(), String> {
        if offset != self.pos {
            self.input.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
            self.pos = offset;
        }
        Ok(())
    }

    fn read_bytes(&mut self, offset: u64, len: usize) -> Result<ReadStatus, String> {
        check_cancel(self.cancelled)?;
        if exif::checked_span(offset, len, self.length).is_none() {
            return Ok(ReadStatus::OutOfRange);
        }
        let Some(start_pos) = self.origin.checked_add(offset) else {
            return Ok(ReadStatus::OutOfRange);
        };
        if len == 0 {
            return Ok(ReadStatus::Ready(Vec::new()));
        }
        let mut out = vec![0u8; len];
        let mut filled = 0usize;
        let win_end = self.window_offset.saturating_add(self.window.len() as u64);
        if offset >= self.window_offset && offset < win_end {
            let rel = (offset - self.window_offset) as usize;
            let take = (self.window.len() - rel).min(len);
            out[..take].copy_from_slice(&self.window[rel..rel + take]);
            filled = take;
        }
        if filled == len {
            return Ok(ReadStatus::Ready(out));
        }
        let miss_offset = offset + filled as u64;
        let miss_len = len - filled;
        let miss_pos = start_pos + filled as u64;
        if miss_len < WINDOW_BYTES {
            let want = (self.length - miss_offset).min(WINDOW_BYTES as u64) as usize;
            let fill = want.min(self.budget);
            if fill < miss_len {
                return Ok(ReadStatus::Exceeded);
            }
            self.budget -= fill;
            self.seek_to(miss_offset, miss_pos)?;
            self.window.resize(fill, 0);
            read_exact_cancellable(self.input, &mut self.pos, self.cancelled, &mut self.window)?;
            self.window_offset = miss_offset;
            out[filled..].copy_from_slice(&self.window[..miss_len]);
            return Ok(ReadStatus::Ready(out));
        }
        if miss_len > self.budget {
            return Ok(ReadStatus::Exceeded);
        }
        self.budget -= miss_len;
        self.seek_to(miss_offset, miss_pos)?;
        read_exact_cancellable(self.input, &mut self.pos, self.cancelled, &mut out[filled..])?;
        let tail = miss_len.min(WINDOW_BYTES);
        self.window.clear();
        self.window.extend_from_slice(&out[len - tail..]);
        self.window_offset = offset + (len - tail) as u64;
        Ok(ReadStatus::Ready(out))
    }

    fn read_subifds(&mut self, ty: u16, count: u64, raw_val: &[u8]) -> Result<Option<Vec<u64>>, String> {
        let width: usize = match ty {
            exif::LONG | TYPE_IFD => 4,
            TYPE_LONG8 | TYPE_IFD8 if self.big => 8,
            _ => return Ok(None),
        };
        let Ok(n) = usize::try_from(count) else {
            return Ok(None);
        };
        if n > MAX_SUBIFDS_PER_DIRECTORY {
            return Ok(None);
        }
        let inline_limit = if self.big { 8usize } else { 4usize };
        let Some(total_bytes) = n.checked_mul(width) else {
            return Ok(None);
        };
        let owned;
        let bytes: &[u8] = if total_bytes <= inline_limit {
            &raw_val[..total_bytes]
        } else {
            if self.table_reads >= MAX_TABLE_READS {
                return Ok(None);
            }
            self.table_reads += 1;
            let table_offset = if self.big {
                exif::read_u64(self.little, &raw_val[..8])
            } else {
                u64::from(exif::read_u32(self.little, &raw_val[..4]))
            };
            let ReadStatus::Ready(buf) = self.read_bytes(table_offset, total_bytes)? else {
                return Ok(None);
            };
            owned = buf;
            &owned
        };
        let mut out = Vec::with_capacity(n);
        if width == 4 {
            for chunk in bytes.as_chunks::<4>().0 {
                let offset = u64::from(exif::read_u32(self.little, chunk));
                if offset != 0 {
                    out.push(offset);
                }
            }
        } else {
            for chunk in bytes.as_chunks::<8>().0 {
                let offset = exif::read_u64(self.little, chunk);
                if offset != 0 {
                    out.push(offset);
                }
            }
        }
        Ok(Some(out))
    }

    fn read_u16_array(&mut self, ty: u16, count: u64, raw_val: &[u8]) -> Result<Option<Vec<u16>>, String> {
        if ty != exif::SHORT || count == 0 || count > 64 {
            return Ok(None);
        }
        let n = count as usize;
        let total = n * 2;
        let inline_limit = if self.big { 8usize } else { 4usize };
        let owned;
        let bytes = if total <= inline_limit {
            &raw_val[..total]
        } else {
            if self.table_reads >= MAX_TABLE_READS {
                return Ok(None);
            }
            self.table_reads += 1;
            let off = if self.big {
                exif::read_u64(self.little, &raw_val[..8])
            } else {
                u64::from(exif::read_u32(self.little, &raw_val[..4]))
            };
            let ReadStatus::Ready(buf) = self.read_bytes(off, total)? else {
                return Ok(None);
            };
            owned = buf;
            &owned
        };
        Ok(Some(bytes.as_chunks::<2>().0.iter().map(|c| exif::read_u16(self.little, c)).collect()))
    }

    fn read_rational(&mut self, ty: u16, count: u64, raw_val: &[u8]) -> Result<Option<[u32; 2]>, String> {
        if ty != exif::RATIONAL || count != 1 {
            return Ok(None);
        }
        let owned;
        let bytes = if self.big {
            &raw_val[..8]
        } else {
            if self.table_reads >= MAX_TABLE_READS {
                return Ok(None);
            }
            self.table_reads += 1;
            let off = u64::from(exif::read_u32(self.little, &raw_val[..4]));
            let ReadStatus::Ready(buf) = self.read_bytes(off, 8)? else {
                return Ok(None);
            };
            owned = buf;
            &owned
        };
        let num = exif::read_u32(self.little, &bytes[..4]);
        let den = exif::read_u32(self.little, &bytes[4..8]);
        Ok((num > 0 && den > 0).then_some([num, den]))
    }

    fn blob_span(&self, ty: u16, count: u64, raw_val: &[u8], val_offset: u64) -> Option<(u64, u64)> {
        if !matches!(ty, exif::BYTE | exif::UNDEFINED) || count == 0 {
            return None;
        }
        let inline_limit = if self.big { 8u64 } else { 4u64 };
        let off = if count <= inline_limit {
            val_offset
        } else if self.big {
            exif::read_u64(self.little, &raw_val[..8])
        } else {
            u64::from(exif::read_u32(self.little, &raw_val[..4]))
        };
        if off.checked_add(count).is_some_and(|end| end <= self.length) {
            Some((self.origin.checked_add(off)?, count))
        } else {
            None
        }
    }

    fn parse_layered_tags(&mut self, entries_offset: u64, table: &[u8]) -> Result<Option<TiffLayeredTags>, String> {
        let entry_size = if self.big { 20usize } else { 12usize };
        let val_rel = if self.big { 12u64 } else { 8u64 };
        let (mut width, mut height, mut photometric) = (None, None, None);
        let (mut samples_per_pixel, mut orientation) = (1u16, 1u16);
        let (mut bits, mut sample_format, mut extra_samples) = (None, None, Vec::new());
        let (mut x_res, mut y_res, mut res_unit) = (None, None, 2u32);
        let (mut image_source_data, mut image_resources, mut icc_profile) = (None, None, None);
        for (idx, entry) in table.chunks_exact(entry_size).enumerate() {
            let tag = exif::read_u16(self.little, &entry[..2]);
            let ty = exif::read_u16(self.little, &entry[2..4]);
            let (count, raw_val) = if self.big {
                (exif::read_u64(self.little, &entry[4..12]), &entry[12..20])
            } else {
                (u64::from(exif::read_u32(self.little, &entry[4..8])), &entry[8..12])
            };
            let val_offset = entries_offset + (idx * entry_size) as u64 + val_rel;
            match tag {
                TAG_IMAGE_WIDTH => width = read_u32_tag(self.little, ty, count, raw_val),
                TAG_IMAGE_LENGTH => height = read_u32_tag(self.little, ty, count, raw_val),
                TAG_BITS_PER_SAMPLE => bits = self.read_u16_array(ty, count, raw_val)?,
                TAG_PHOTOMETRIC_INTERPRETATION => {
                    photometric = read_u32_tag(self.little, ty, count, raw_val).and_then(|v| u16::try_from(v).ok());
                }
                exif::ORIENTATION => {
                    if let Some(v) = read_u32_tag(self.little, ty, count, raw_val).and_then(|v| u16::try_from(v).ok()) {
                        orientation = v;
                    }
                }
                TAG_SAMPLES_PER_PIXEL => {
                    if let Some(v) = read_u32_tag(self.little, ty, count, raw_val).and_then(|v| u16::try_from(v).ok()) {
                        samples_per_pixel = v;
                    }
                }
                exif::X_RESOLUTION => x_res = self.read_rational(ty, count, raw_val)?,
                exif::Y_RESOLUTION => y_res = self.read_rational(ty, count, raw_val)?,
                exif::RESOLUTION_UNIT => {
                    if let Some(v) = read_u32_tag(self.little, ty, count, raw_val) {
                        res_unit = v;
                    }
                }
                TAG_EXTRA_SAMPLES => {
                    if let Some(vals) = self.read_u16_array(ty, count, raw_val)? {
                        extra_samples = vals;
                    }
                }
                TAG_SAMPLE_FORMAT => sample_format = self.read_u16_array(ty, count, raw_val)?,
                TAG_IMAGE_RESOURCES => image_resources = self.blob_span(ty, count, raw_val, val_offset),
                TAG_ICC_PROFILE => icc_profile = self.blob_span(ty, count, raw_val, val_offset),
                TAG_IMAGE_SOURCE_DATA => {
                    image_source_data = self.blob_span(ty, count, raw_val, val_offset).filter(|(_, len)| *len >= 36);
                }
                _ => {}
            }
        }
        let (Some(width), Some(height), Some(photometric), Some(image_source_data)) =
            (width, height, photometric, image_source_data)
        else {
            return Ok(None);
        };
        let Some(bits) = bits else { return Ok(None); };
        let Some(&bps) = bits.first() else { return Ok(None); };
        if !bits.iter().all(|&b| b == bps) {
            return Ok(None);
        }
        let sf = match sample_format {
            Some(vals) => {
                let Some(&first) = vals.first() else { return Ok(None); };
                if !vals.iter().all(|&v| v == first) { return Ok(None); }
                first
            }
            None => 1,
        };
        let resolution = match (x_res, y_res, res_unit) {
            (Some(x), Some(y), 2) => Some(layer_core::ImageResolution { unit: layer_core::ResolutionUnit::Inch, density: [x, y] }),
            (Some(x), Some(y), 3) => Some(layer_core::ImageResolution { unit: layer_core::ResolutionUnit::Centimetre, density: [x, y] }),
            _ => None,
        };
        Ok(Some(TiffLayeredTags {
            width,
            height,
            bits_per_sample: bps,
            samples_per_pixel,
            photometric,
            sample_format: sf,
            orientation,
            extra_samples,
            resolution,
            image_source_data,
            image_resources,
            icc_profile,
        }))
    }
}

fn read_exact_cancellable(
    input: &mut impl Read,
    pos: &mut u64,
    cancelled: &AtomicBool,
    mut dst: &mut [u8],
) -> Result<(), String> {
    while !dst.is_empty() {
        check_cancel(cancelled)?;
        match input.read(dst) {
            Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).to_string()),
            Ok(n) => {
                *pos += n as u64;
                dst = &mut dst[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn read_u32_tag(little: bool, ty: u16, count: u64, raw_val: &[u8]) -> Option<u32> {
    if count != 1 {
        return None;
    }
    match ty {
        exif::SHORT => Some(u32::from(exif::read_u16(little, &raw_val[..2]))),
        exif::LONG => Some(exif::read_u32(little, &raw_val[..4])),
        _ => None,
    }
}

fn is_canon_raw_tag(tag: u16, ty: u16, count: u64) -> bool {
    (tag == TAG_CR2_SLICE && ty == exif::SHORT && count == 3)
        || (matches!(tag, TAG_CR2_RAW_IMAGE | TAG_CR2_RAW_SLICES) && ty == exif::LONG && count == 1)
}

fn scan_raw_tiff(
    input: &mut (impl Read + Seek),
    origin: u64,
    length: u64,
    want_layered: bool,
    cancelled: &AtomicBool,
) -> Result<(TiffScan, Option<TiffLayeredTags>), String> {
    if length < 8 {
        return Ok((TiffScan::Inconclusive, None));
    }
    let mut scanner = TiffScanner {
        input,
        origin,
        length,
        pos: length,
        window_offset: 0,
        window: Vec::new(),
        little: true,
        big: false,
        budget: MAX_WALK_BYTES,
        table_reads: 0,
        cancelled,
    };
    let ReadStatus::Ready(header) = scanner.read_bytes(0, 8)? else {
        return Ok((TiffScan::Inconclusive, None));
    };
    let (little, big) = match &header[..4] {
        b"II\x2a\x00" => (true, false),
        b"MM\x00\x2a" => (false, false),
        b"II\x2b\x00" => (true, true),
        b"MM\x00\x2b" => (false, true),
        _ => return Ok((TiffScan::Inconclusive, None)),
    };
    scanner.little = little;
    scanner.big = big;

    let first_ifd = if big {
        if exif::read_u16(little, &header[4..6]) != 8 || exif::read_u16(little, &header[6..8]) != 0 {
            return Ok((TiffScan::Inconclusive, None));
        }
        let ReadStatus::Ready(first) = scanner.read_bytes(8, 8)? else {
            return Ok((TiffScan::Inconclusive, None));
        };
        exif::read_u64(little, &first)
    } else {
        u64::from(exif::read_u32(little, &header[4..8]))
    };
    if first_ifd == 0 || first_ifd >= length {
        return Ok((TiffScan::Inconclusive, None));
    }

    let mut stack = vec![(first_ifd, 0usize)];
    let mut seen = HashSet::from([first_ifd]);
    let mut visited_count = 0usize;
    let mut top_real_pages = 0usize;
    let mut first_top_real = None;
    let mut layered_tags = None;
    let mut edges_queued = 1usize;

    while let Some((offset, depth)) = stack.pop() {
        check_cancel(cancelled)?;
        let extra_page = depth == 0 && top_real_pages >= 2;
        visited_count += 1;
        if visited_count > MAX_DIRECTORIES {
            return Ok((if extra_page { TiffScan::MultiPage } else { TiffScan::Inconclusive }, None));
        }

        let (count_size, entry_size, next_size) = if big { (8u64, 20usize, 8usize) } else { (2u64, 12usize, 4usize) };
        let count_bytes = match scanner.read_bytes(offset, count_size as usize)? {
            ReadStatus::Ready(bytes) => bytes,
            ReadStatus::Exceeded if extra_page => return Ok((TiffScan::MultiPage, None)),
            ReadStatus::Exceeded | ReadStatus::OutOfRange => return Ok((TiffScan::Inconclusive, None)),
        };
        let entry_count = if big {
            let Ok(n) = usize::try_from(exif::read_u64(little, &count_bytes)) else {
                return Ok((TiffScan::Inconclusive, None));
            };
            n
        } else {
            usize::from(exif::read_u16(little, &count_bytes))
        };
        if entry_count > MAX_ENTRIES_PER_DIRECTORY {
            return Ok((TiffScan::Inconclusive, None));
        }
        let Some(entries_offset) = offset.checked_add(count_size) else {
            return Ok((TiffScan::Inconclusive, None));
        };
        let Some(body_bytes) = entry_count.checked_mul(entry_size).and_then(|n| n.checked_add(next_size)) else {
            return Ok((TiffScan::Inconclusive, None));
        };
        let body = match scanner.read_bytes(entries_offset, body_bytes)? {
            ReadStatus::Ready(bytes) => bytes,
            ReadStatus::Exceeded if extra_page => return Ok((TiffScan::MultiPage, None)),
            ReadStatus::Exceeded | ReadStatus::OutOfRange => return Ok((TiffScan::Inconclusive, None)),
        };
        let (table, next_bytes) = body.split_at(body_bytes - next_size);

        let (mut has_photometric, mut is_mask_photometric, mut has_cfa_dim, mut has_cfa_pattern) =
            (false, false, false, false);
        let (mut has_width, mut has_length, mut has_isd, mut seen_subifds, mut inconclusive) =
            (false, false, false, false, false);
        let (mut new_subfile_type, mut old_subfile_type) = (None, None);
        let (mut photometric, mut photometric_patch, mut samples_per_pixel) = (None, None, 1u16);
        let mut subifds = Vec::new();
        for (idx, entry) in table.chunks_exact(entry_size).enumerate() {
            check_cancel(cancelled)?;
            let tag = exif::read_u16(little, &entry[..2]);
            let ty = exif::read_u16(little, &entry[2..4]);
            let (count, raw_val) = if big {
                (exif::read_u64(little, &entry[4..12]), &entry[12..20])
            } else {
                (u64::from(exif::read_u32(little, &entry[4..8])), &entry[8..12])
            };
            if (tag == TAG_DNG_VERSION && ty == exif::BYTE && count == 4) || is_canon_raw_tag(tag, ty, count) {
                return Ok((TiffScan::CameraRaw, None));
            }
            if tag == TAG_NEW_SUBFILE_TYPE {
                new_subfile_type = read_u32_tag(little, ty, count, raw_val);
            }
            if tag == TAG_SUBFILE_TYPE && ty == exif::SHORT && count == 1 {
                old_subfile_type = Some(exif::read_u16(little, &raw_val[..2]));
            }
            if tag == TAG_IMAGE_WIDTH && count == 1 {
                has_width = true;
            }
            if tag == TAG_IMAGE_LENGTH && count == 1 {
                has_length = true;
            }
            if tag == TAG_SAMPLES_PER_PIXEL
                && let Some(v) = read_u32_tag(little, ty, count, raw_val).and_then(|v| u16::try_from(v).ok())
            {
                samples_per_pixel = v;
            }
            if tag == TAG_IMAGE_SOURCE_DATA && matches!(ty, exif::BYTE | exif::UNDEFINED) && count >= 36 {
                has_isd = true;
            }
            if tag == TAG_PHOTOMETRIC_INTERPRETATION {
                has_photometric = true;
                photometric = None;
                photometric_patch = None;
                if let Some(value) = read_u32_tag(little, ty, count, raw_val) {
                    if matches!(value, PHOTOMETRIC_CFA | PHOTOMETRIC_LINEAR_RAW) {
                        return Ok((TiffScan::CameraRaw, None));
                    }
                    if value == PHOTOMETRIC_TRANSPARENCY_MASK {
                        is_mask_photometric = true;
                    }
                    if let Ok(v) = u16::try_from(value) {
                        photometric = Some(v);
                        let val_rel = if big { 12u64 } else { 8u64 };
                        let width = if ty == exif::SHORT { 2u8 } else { 4u8 };
                        photometric_patch = Some((entries_offset + (idx * entry_size) as u64 + val_rel, width));
                    }
                }
            }
            if tag == TAG_CFA_REPEAT_PATTERN_DIM && ty == exif::SHORT && count == 2 {
                has_cfa_dim = true;
            }
            if tag == TAG_CFA_PATTERN && matches!(ty, exif::BYTE | exif::UNDEFINED) && count >= 1 {
                has_cfa_pattern = true;
            }
            if tag == TAG_SUB_IFDS {
                if seen_subifds {
                    inconclusive = true;
                    continue;
                }
                seen_subifds = true;
                if count == 0 {
                    continue;
                }
                if depth >= MAX_DEPTH {
                    inconclusive = true;
                    continue;
                }
                match scanner.read_subifds(ty, count, raw_val)? {
                    Some(children) => subifds = children,
                    None => inconclusive = true,
                }
            }
        }
        if !has_photometric && has_cfa_dim && has_cfa_pattern {
            return Ok((TiffScan::CameraRaw, None));
        }
        if inconclusive {
            return Ok((TiffScan::Inconclusive, None));
        }
        if depth == 0 {
            let auxiliary = new_subfile_type.is_some_and(|v| v & 0x5 != 0)
                || (new_subfile_type.is_none() && old_subfile_type == Some(2))
                || is_mask_photometric;
            if !auxiliary && has_width && has_length {
                top_real_pages += 1;
                if first_top_real.is_none() {
                    first_top_real = Some((offset, photometric, photometric_patch, samples_per_pixel));
                    if want_layered && has_isd {
                        layered_tags = scanner.parse_layered_tags(entries_offset, table)?;
                    }
                }
            }
        }

        let next_ifd = if big {
            exif::read_u64(little, next_bytes)
        } else {
            u64::from(exif::read_u32(little, next_bytes))
        };
        if next_ifd != 0 && seen.insert(next_ifd) {
            edges_queued += 1;
            if edges_queued > MAX_EDGES {
                return Ok((if depth == 0 && top_real_pages >= 2 { TiffScan::MultiPage } else { TiffScan::Inconclusive }, None));
            }
            stack.push((next_ifd, depth));
        }
        for sub in subifds.into_iter().rev() {
            if seen.insert(sub) {
                edges_queued += 1;
                if edges_queued > MAX_EDGES {
                    return Ok((TiffScan::Inconclusive, None));
                }
                stack.push((sub, depth + 1));
            }
        }
    }

    match (top_real_pages, first_top_real) {
        (1, Some((offset, photometric, photometric_patch, samples_per_pixel))) => Ok((
            TiffScan::Plain(TiffPage {
                offset,
                first_ifd,
                little,
                big,
                photometric,
                photometric_patch,
                samples_per_pixel,
            }),
            layered_tags,
        )),
        (2.., _) => Ok((TiffScan::MultiPage, None)),
        _ => Ok((TiffScan::Inconclusive, None)),
    }
}
