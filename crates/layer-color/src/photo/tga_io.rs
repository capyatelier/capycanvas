use super::raster_io::{self, CancelReader, Input, allocate_cancellable};
use super::*;
use std::io::SeekFrom;
use std::sync::atomic::AtomicBool;

const TGA_FOOTER_SIGNATURE: &[u8; 18] = b"TRUEVISION-XFILE.\0";

#[derive(Clone, Copy)]
enum TgaKind {
    ColorMapped,
    TrueColor,
    Grayscale,
}

#[derive(Clone, Copy)]
struct TgaHeader {
    id_len: usize,
    color_map_type: u8,
    kind: TgaKind,
    rle: bool,
    color_map_origin: u16,
    color_map_len: usize,
    color_map_entry_bits: u8,
    extent: [u32; 2],
    pixel_depth: u8,
    alpha_bits: u8,
    top_down: bool,
    right_to_left: bool,
}

impl TgaHeader {
    fn color_map_entry_bytes(self) -> usize {
        usize::from(self.color_map_entry_bits).div_ceil(8)
    }

    fn color_map_bytes(self) -> usize {
        if self.color_map_type == 1 {
            self.color_map_len * self.color_map_entry_bytes()
        } else {
            0
        }
    }

    fn pixel_bytes_in(self) -> usize {
        usize::from(self.pixel_depth).div_ceil(8)
    }

    fn data_start(self) -> u64 {
        18 + self.id_len as u64 + self.color_map_bytes() as u64
    }
}

fn valid_alpha_bits(bits: u8, alpha_bits: u8) -> bool {
    match bits {
        32 => matches!(alpha_bits, 0 | 8),
        16 => matches!(alpha_bits, 0 | 1),
        15 | 24 => alpha_bits == 0,
        _ => false,
    }
}

fn parse_header(h: &[u8]) -> Option<TgaHeader> {
    if h.len() < 18 {
        return None;
    }
    let id_len = usize::from(h[0]);
    let color_map_type = h[1];
    if color_map_type > 1 {
        return None;
    }
    let (kind, rle) = match h[2] {
        1 => (TgaKind::ColorMapped, false),
        2 => (TgaKind::TrueColor, false),
        3 => (TgaKind::Grayscale, false),
        9 => (TgaKind::ColorMapped, true),
        10 => (TgaKind::TrueColor, true),
        11 => (TgaKind::Grayscale, true),
        _ => return None,
    };
    let color_map_origin = u16::from_le_bytes([h[3], h[4]]);
    let color_map_len = usize::from(u16::from_le_bytes([h[5], h[6]]));
    let color_map_entry_bits = h[7];
    if color_map_type == 0 {
        if color_map_origin != 0 || color_map_len != 0 || color_map_entry_bits != 0 {
            return None;
        }
        if matches!(kind, TgaKind::ColorMapped) {
            return None;
        }
    } else if color_map_len == 0 || !matches!(color_map_entry_bits, 15 | 16 | 24 | 32) {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([h[12], h[13]]));
    let height = u32::from(u16::from_le_bytes([h[14], h[15]]));
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_depth = h[16];
    let descriptor = h[17];
    if descriptor & 0xC0 != 0 {
        return None;
    }
    let alpha_bits = descriptor & 0x0F;
    let valid_pixel = match kind {
        TgaKind::ColorMapped => {
            matches!(pixel_depth, 8 | 16) && valid_alpha_bits(color_map_entry_bits, alpha_bits)
        }
        TgaKind::TrueColor => valid_alpha_bits(pixel_depth, alpha_bits),
        TgaKind::Grayscale => match pixel_depth {
            8 => alpha_bits == 0,
            16 => matches!(alpha_bits, 0 | 8),
            _ => false,
        },
    };
    if !valid_pixel {
        return None;
    }
    Some(TgaHeader {
        id_len,
        color_map_type,
        kind,
        rle,
        color_map_origin,
        color_map_len,
        color_map_entry_bits,
        extent: [width, height],
        pixel_depth,
        alpha_bits,
        top_down: descriptor & 0x20 != 0,
        right_to_left: descriptor & 0x10 != 0,
    })
}

pub(super) fn matches_header(prefix: &[u8]) -> bool {
    parse_header(prefix).is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlphaMode {
    Opaque,
    Straight,
    Premultiplied,
}

fn read_footer_meta(
    input: &mut Input<impl BufRead + Seek>,
    data_start: u64,
) -> Result<(u64, Option<u8>), String> {
    if input.length < data_start.saturating_add(26) || input.length < 44 {
        return Ok((input.length, None));
    }
    let footer_pos = input.length - 26;
    input.seek(SeekFrom::Start(footer_pos)).map_err(err)?;
    let mut footer = [0u8; 26];
    input.read_exact(&mut footer).map_err(err)?;
    if &footer[8..26] != TGA_FOOTER_SIGNATURE {
        return Ok((input.length, None));
    }
    let ext_offset = u64::from(u32::from_le_bytes(footer[0..4].try_into().unwrap()));
    let dev_offset = u64::from(u32::from_le_bytes(footer[4..8].try_into().unwrap()));
    let mut payload_end = footer_pos;
    for off in [ext_offset, dev_offset] {
        if off >= data_start && off < payload_end {
            payload_end = off;
        }
    }
    let mut attr_type = None;
    if ext_offset >= data_start && ext_offset.checked_add(495).is_some_and(|e| e <= footer_pos) {
        input.seek(SeekFrom::Start(ext_offset)).map_err(err)?;
        let mut ext_size = [0u8; 2];
        input.read_exact(&mut ext_size).map_err(err)?;
        if u16::from_le_bytes(ext_size) >= 495 {
            input.seek(SeekFrom::Start(ext_offset + 494)).map_err(err)?;
            let mut attr = [0u8; 1];
            input.read_exact(&mut attr).map_err(err)?;
            attr_type = Some(attr[0]);
        }
    }
    Ok((payload_end, attr_type))
}

fn expand5(v: u16) -> u8 {
    let c = (v & 0x1F) as u8;
    (c << 3) | (c >> 2)
}

fn unpremultiply(c: u8, a: u8) -> u8 {
    if a == 0 {
        0
    } else {
        (((u32::from(c) * 255) + u32::from(a) / 2) / u32::from(a)).min(255) as u8
    }
}

fn decode_color_sample(raw: &[u8], bits: u8, alpha_mode: AlphaMode) -> [u8; 4] {
    let mut px = match bits {
        15 | 16 => {
            let v = u16::from_le_bytes([raw[0], raw[1]]);
            let a = if bits == 16 && alpha_mode != AlphaMode::Opaque {
                if v & 0x8000 != 0 { 255 } else { 0 }
            } else {
                255
            };
            [expand5(v >> 10), expand5(v >> 5), expand5(v), a]
        }
        24 => [raw[2], raw[1], raw[0], 255],
        32 => [
            raw[2],
            raw[1],
            raw[0],
            if alpha_mode == AlphaMode::Opaque { 255 } else { raw[3] },
        ],
        _ => [0, 0, 0, 255],
    };
    if alpha_mode == AlphaMode::Premultiplied {
        px[0] = unpremultiply(px[0], px[3]);
        px[1] = unpremultiply(px[1], px[3]);
        px[2] = unpremultiply(px[2], px[3]);
    }
    px
}

fn write_pixel(
    header: TgaHeader,
    raw: &[u8],
    palette: &[[u8; 4]],
    alpha_mode: AlphaMode,
    dst: &mut [u8],
) -> Result<(), String> {
    match header.kind {
        TgaKind::ColorMapped => {
            let raw_idx = if header.pixel_depth == 8 {
                u16::from(raw[0])
            } else {
                u16::from_le_bytes([raw[0], raw[1]])
            };
            let idx = raw_idx
                .checked_sub(header.color_map_origin)
                .map(usize::from)
                .and_then(|i| palette.get(i))
                .ok_or("TGA color map index is out of range")?;
            dst.copy_from_slice(&idx[..dst.len()]);
        }
        TgaKind::TrueColor => {
            let px = decode_color_sample(raw, header.pixel_depth, alpha_mode);
            dst.copy_from_slice(&px[..dst.len()]);
        }
        TgaKind::Grayscale => {
            let g = raw[0];
            if dst.len() == 1 {
                dst[0] = g;
            } else {
                let a = raw[1];
                dst[0] = if alpha_mode == AlphaMode::Premultiplied { unpremultiply(g, a) } else { g };
                dst[1] = a;
            }
        }
    }
    Ok(())
}

pub(super) fn read(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<SourceImage, String> {
    check_cancel(cancelled)?;
    let mut input = Input::new(CancelReader { inner: input, cancelled }, limits)?;
    let mut hdr_bytes = [0u8; 18];
    input.read_exact(&mut hdr_bytes).map_err(err)?;
    let header = parse_header(&hdr_bytes).ok_or("Invalid TGA header")?;
    limits.extent(header.extent)?;
    let data_start = header.data_start();
    if data_start >= input.length {
        return Err("Incomplete TGA image".into());
    }
    let (payload_end, attr_type) = read_footer_meta(&mut input, data_start)?;
    let has_alpha_storage = match header.kind {
        TgaKind::ColorMapped => matches!(header.color_map_entry_bits, 16 | 32),
        TgaKind::TrueColor => matches!(header.pixel_depth, 16 | 32),
        TgaKind::Grayscale => header.pixel_depth == 16,
    };
    let alpha_mode = if !has_alpha_storage {
        AlphaMode::Opaque
    } else {
        match attr_type {
            Some(0..=2) => AlphaMode::Opaque,
            Some(3) => AlphaMode::Straight,
            Some(4) => AlphaMode::Premultiplied,
            _ if header.alpha_bits > 0
                || (matches!(header.kind, TgaKind::ColorMapped) && header.color_map_entry_bits == 32) =>
            {
                AlphaMode::Straight
            }
            _ => AlphaMode::Opaque,
        }
    };
    let channels = match (header.kind, alpha_mode) {
        (TgaKind::Grayscale, AlphaMode::Opaque) => SourceChannels::Gray,
        (TgaKind::Grayscale, _) => SourceChannels::GrayAlpha,
        (_, AlphaMode::Opaque) => SourceChannels::Rgb,
        (_, _) => SourceChannels::Rgba,
    };
    let out_bpp = channels.count();
    let palette_bytes = if matches!(header.kind, TgaKind::ColorMapped) {
        header.color_map_len.checked_mul(4).ok_or("Image size overflow")?
    } else {
        0
    };
    let pixel_bytes = raster_io::frame_bytes(
        header.extent,
        out_bpp,
        0,
        input.length,
        palette_bytes.saturating_add(65536),
        limits,
    )?;

    let mut palette = Vec::new();
    if matches!(header.kind, TgaKind::ColorMapped) {
        input.seek(SeekFrom::Start(18 + header.id_len as u64)).map_err(err)?;
        let entry_bytes = header.color_map_entry_bytes();
        let mut raw_pal = allocate_cancellable(header.color_map_bytes(), cancelled)?;
        input.read_exact(&mut raw_pal).map_err(|e| check_cancel(cancelled).err().unwrap_or_else(|| err(e)))?;
        palette.try_reserve_exact(header.color_map_len).map_err(|_| "Image allocation failed")?;
        for entry in raw_pal.chunks_exact(entry_bytes) {
            palette.push(decode_color_sample(entry, header.color_map_entry_bits, alpha_mode));
        }
    }

    input.seek(SeekFrom::Start(data_start)).map_err(err)?;
    let (w, h) = (header.extent[0] as usize, header.extent[1] as usize);
    let total_pixels = w.checked_mul(h).ok_or("Image dimensions overflow")?;
    let src_bpp = header.pixel_bytes_in();
    let mut pixels = allocate_cancellable(pixel_bytes, cancelled)?;
    let mut payload = (&mut input).take(payload_end.saturating_sub(data_start));
    let io_err = |e: std::io::Error| check_cancel(cancelled).err().unwrap_or_else(|| err(e));

    let mut raw_px = [0u8; 4];
    let mut decoded = [0u8; 4];
    let mut place = |index: usize, sample: &[u8]| {
        let sy = index / w;
        let sx = index % w;
        let dy = if header.top_down { sy } else { h - 1 - sy };
        let dx = if header.right_to_left { w - 1 - sx } else { sx };
        let at = (dy * w + dx) * out_bpp;
        pixels[at..at + out_bpp].copy_from_slice(sample);
    };

    if header.rle {
        let mut idx = 0usize;
        while idx < total_pixels {
            if idx & 4095 == 0 {
                check_cancel(cancelled)?;
            }
            let mut pkt = [0u8; 1];
            payload.read_exact(&mut pkt).map_err(io_err)?;
            let run = usize::from(pkt[0] & 0x7F) + 1;
            if idx.checked_add(run).is_none_or(|end| end > total_pixels) {
                return Err("TGA RLE packet exceeds image bounds".into());
            }
            if pkt[0] & 0x80 != 0 {
                payload.read_exact(&mut raw_px[..src_bpp]).map_err(io_err)?;
                write_pixel(header, &raw_px[..src_bpp], &palette, alpha_mode, &mut decoded[..out_bpp])?;
                for _ in 0..run {
                    place(idx, &decoded[..out_bpp]);
                    idx += 1;
                }
            } else {
                for _ in 0..run {
                    payload.read_exact(&mut raw_px[..src_bpp]).map_err(io_err)?;
                    write_pixel(header, &raw_px[..src_bpp], &palette, alpha_mode, &mut decoded[..out_bpp])?;
                    place(idx, &decoded[..out_bpp]);
                    idx += 1;
                }
            }
        }
    } else {
        let need = total_pixels.checked_mul(src_bpp).ok_or("Image size overflow")?;
        if (need as u64) > payload_end.saturating_sub(data_start) {
            return Err("Incomplete TGA pixel data".into());
        }
        let mut row_in = allocate_cancellable(w * src_bpp, cancelled)?;
        for sy in 0..h {
            if sy & 15 == 0 {
                check_cancel(cancelled)?;
            }
            payload.read_exact(&mut row_in).map_err(io_err)?;
            let dy = if header.top_down { sy } else { h - 1 - sy };
            for (sx, raw) in row_in.chunks_exact(src_bpp).enumerate() {
                let dx = if header.right_to_left { w - 1 - sx } else { sx };
                let at = (dy * w + dx) * out_bpp;
                write_pixel(header, raw, &palette, alpha_mode, &mut pixels[at..at + out_bpp])?;
            }
        }
    }

    check_cancel(cancelled)?;
    let interpretation = interpretation(channels, SampleDepth::U8, None)?;
    raster_io::source(
        &pixels,
        header.extent,
        interpretation,
        super::metadata::Exif { orientation: 1, resolution: None },
        limits,
    )
}
