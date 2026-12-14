use crate::{
    clip::container::BinReader,
    error::PsdImportError,
    limits::{check_cancelled, try_alloc_zeroed},
};
use psd_format::{
    ChannelData, Compression, PsdError, Version,
    compression::{packbits, zip_decompress},
    layer::{CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
};
use std::sync::atomic::AtomicBool;

pub const TILE_SIDE: usize = 256;
const TILE_PIXELS: usize = TILE_SIDE * TILE_SIDE;
const TILE_BIT_ROW: usize = TILE_SIDE / 8;
const TILE_BIT_PLANE: usize = TILE_PIXELS / 8;

pub struct ClipAdmission {
    pub budget: u64,
    pub retained: u64,
    pub cumulative_decoded: u64,
}

impl ClipAdmission {
    pub fn new(budget: u64) -> Self {
        Self { budget, retained: 0, cumulative_decoded: 0 }
    }

    pub fn remaining(&self) -> u64 {
        self.budget.saturating_sub(self.retained)
    }

    pub fn check_working(&self, transient: u64) -> Result<(), PsdImportError> {
        let total = self.retained.saturating_add(transient);
        if total > self.budget {
            return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: total, budget_bytes: self.budget });
        }
        Ok(())
    }

    pub fn charge_retained(&mut self, bytes: u64) -> Result<(), PsdImportError> {
        let next = self.retained.saturating_add(bytes);
        if next > self.budget {
            return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: next, budget_bytes: self.budget });
        }
        self.retained = next;
        Ok(())
    }

    pub fn release_retained(&mut self, bytes: u64) {
        self.retained = self.retained.saturating_sub(bytes);
    }

    pub fn charge_decoded(&mut self, bytes: u64) -> Result<(), PsdImportError> {
        let next = self.cumulative_decoded.saturating_add(bytes);
        let total = self.retained.saturating_add(next);
        if total > self.budget {
            return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: total, budget_bytes: self.budget });
        }
        self.cumulative_decoded = next;
        Ok(())
    }
}

pub struct OffscreenAttr {
    pub width: u32,
    pub height: u32,
    pub grid_w: u32,
    pub grid_h: u32,
    pub default_fill: u8,
    pub first_channels: u32,
    pub second_channels: u32,
    pub bit_packed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Packing {
    Mask,
    Color,
    Gray,
    Ink,
    MaskBits,
    Monochrome,
}

pub fn packing(attr: &OffscreenAttr, is_mask: bool, shows_black_only: bool) -> Option<Packing> {
    match (attr.bit_packed, is_mask, attr.first_channels, attr.second_channels) {
        (false, true, 1, 0) | (false, true, 0, 1) => Some(Packing::Mask),
        (false, false, 1, 4) => Some(Packing::Color),
        (false, false, 1, 1) => Some(Packing::Gray),
        (false, false, 1, 0) if shows_black_only => Some(Packing::Ink),
        (true, true, 1, 0) => Some(Packing::MaskBits),
        (true, false, 1, 1) => Some(Packing::Monochrome),
        _ => None,
    }
}

fn bit_plane_row(plane: &[u8], y: usize) -> &[u8] {
    &plane[y * TILE_BIT_ROW..(y + 1) * TILE_BIT_ROW]
}

fn expand_bits(row: &[u8], dst: &mut [u8]) {
    for (x, out) in dst.iter_mut().enumerate() {
        *out = if row[x / 8] & (0x80 >> (x % 8)) != 0 { 255 } else { 0 };
    }
}

#[derive(Clone, Copy)]
pub struct LayerColor {
    pub main: [u8; 3],
    pub sub: [u8; 3],
}

fn apply_layer_color(color: LayerColor, [red, green, blue]: [&mut [u8]; 3]) {
    for ((r, g), b) in red.iter_mut().zip(green.iter_mut()).zip(blue.iter_mut()) {
        let lum = (u32::from(*r) * 77 + u32::from(*g) * 150 + u32::from(*b) * 29 + 128) >> 8;
        let tint = |c: usize| ((u32::from(color.main[c]) * (255 - lum) + u32::from(color.sub[c]) * lum + 127) / 255) as u8;
        (*r, *g, *b) = (tint(0), tint(1), tint(2));
    }
}

fn tile_bytes(packing: Packing) -> usize {
    match packing {
        Packing::Mask | Packing::Ink => TILE_PIXELS,
        Packing::Gray => 2 * TILE_PIXELS,
        Packing::Color => 5 * TILE_PIXELS,
        Packing::MaskBits => TILE_BIT_PLANE,
        Packing::Monochrome => 2 * TILE_BIT_PLANE,
    }
}

fn write_tile(packing: Packing, tile: &[u8], planes: &mut [Vec<u8>], stride: usize, at: usize, rows: usize, cols: usize) {
    for y in 0..rows {
        let (src_row, dst_row) = (y * TILE_SIDE, at + y * stride);
        match packing {
            Packing::MaskBits | Packing::Monochrome => expand_bits(bit_plane_row(tile, y), &mut planes[0][dst_row..dst_row + cols]),
            _ => planes[0][dst_row..dst_row + cols].copy_from_slice(&tile[src_row..src_row + cols]),
        }
        match packing {
            Packing::Mask | Packing::Ink | Packing::MaskBits => {}
            Packing::Monochrome => {
                let (gray, rest) = planes[1..].split_at_mut(1);
                expand_bits(bit_plane_row(&tile[TILE_BIT_PLANE..], y), &mut gray[0][dst_row..dst_row + cols]);
                for plane in rest { plane[dst_row..dst_row + cols].copy_from_slice(&gray[0][dst_row..dst_row + cols]); }
            }
            Packing::Gray => {
                let gray = &tile[TILE_PIXELS + src_row..TILE_PIXELS + src_row + cols];
                for plane in &mut planes[1..] { plane[dst_row..dst_row + cols].copy_from_slice(gray); }
            }
            Packing::Color => {
                let bgrx = &tile[TILE_PIXELS..];
                for x in 0..cols {
                    let (s, d) = ((src_row + x) * 4, dst_row + x);
                    planes[3][d] = bgrx[s];
                    planes[2][d] = bgrx[s + 1];
                    planes[1][d] = bgrx[s + 2];
                }
            }
        }
    }
}

pub fn decode_clip_tiles(
    attr: &OffscreenAttr,
    blocks: &[Option<&[u8]>],
    packing: Packing,
    cancelled: &AtomicBool,
    mut visit: impl FnMut(usize, usize, usize, usize, &[Vec<u8>]),
) -> Result<(), PsdImportError> {
    let invalid = || PsdImportError::Parse(PsdError::Invalid("Clip Studio tiles do not cover the image".into()));
    let (w, h, grid_w, grid_h) = (attr.width as usize, attr.height as usize, attr.grid_w as usize, attr.grid_h as usize);
    if w == 0 || h == 0 || grid_w < w.div_ceil(TILE_SIDE) || grid_h < h.div_ceil(TILE_SIDE) || grid_w.checked_mul(grid_h) != Some(blocks.len()) {
        return Err(invalid());
    }
    let count = if matches!(packing, Packing::Mask | Packing::MaskBits) { 1 } else { 4 };
    let mut planes = vec![vec![0u8; TILE_PIXELS]; count];
    for (at, compressed) in blocks.iter().enumerate().filter_map(|(at, block)| Some((at, (*block)?))) {
        check_cancelled(cancelled)?;
        let (x, y) = (at % grid_w * TILE_SIDE, at / grid_w * TILE_SIDE);
        if x >= w || y >= h { return Err(invalid()); }
        let tile = zip_decompress(compressed, tile_bytes(packing)).map_err(PsdImportError::Parse)?;
        if tile.len() < tile_bytes(packing) { return Err(invalid()); }
        let (cols, rows) = ((w - x).min(TILE_SIDE), (h - y).min(TILE_SIDE));
        write_tile(packing, &tile, &mut planes, TILE_SIDE, 0, rows, cols);
        visit(x, y, cols, rows, &planes);
    }
    Ok(())
}

pub(crate) struct RleRows {
    count_width: usize,
    encoded: Vec<Vec<u8>>,
    next_row: usize,
}

impl RleRows {
    pub(crate) fn new(channels: usize, height: usize, version: Version, transient_work: u64, admission: &mut ClipAdmission) -> Result<Self, PsdImportError> {
        let count_width = if version.is_psb() { 4usize } else { 2usize };
        let count_table_bytes = height.checked_mul(count_width).ok_or(PsdImportError::Parse(PsdError::LimitExceeded("RLE count table overflow")))?;
        let count_tables_total = (count_table_bytes as u64).saturating_mul(channels as u64);
        admission.check_working(transient_work.saturating_add(count_tables_total))?;
        admission.charge_retained(count_tables_total)?;
        let mut encoded = Vec::with_capacity(channels);
        for _ in 0..channels { encoded.push(try_alloc_zeroed::<u8>(count_table_bytes, admission.budget)?); }
        Ok(Self { count_width, encoded, next_row: 0 })
    }

    pub(crate) fn push_band(&mut self, bands: &[Vec<u8>], width: usize, band_h: usize, transient_work: u64, admission: &mut ClipAdmission) -> Result<(), PsdImportError> {
        for (plane, encoded) in bands.iter().zip(&mut self.encoded) {
            for y in 0..band_h {
                let row = &plane[y * width..(y + 1) * width];
                let exact = packbits::encoded_len(row);
                admission.check_working(transient_work.saturating_add(exact as u64))?;
                encoded.try_reserve(exact).map_err(|_| PsdImportError::MemoryLimitExceeded {
                    estimated_bytes: admission.retained.saturating_add(exact as u64),
                    budget_bytes: admission.budget,
                })?;
                let start = encoded.len();
                packbits::encode(row, encoded);
                let encoded_len = encoded.len() - start;
                admission.charge_retained(encoded_len as u64)?;
                let off = (self.next_row + y) * self.count_width;
                let count = encoded.get_mut(off..off + self.count_width)
                    .ok_or(PsdImportError::Parse(PsdError::LimitExceeded("RLE rows exceed count table")))?;
                if self.count_width == 4 {
                    count.copy_from_slice(&(encoded_len as u32).to_be_bytes());
                } else {
                    let len16 = u16::try_from(encoded_len).map_err(|_| PsdImportError::Parse(PsdError::LimitExceeded("RLE row exceeds 65535")))?;
                    count.copy_from_slice(&len16.to_be_bytes());
                }
            }
        }
        self.next_row += band_h;
        Ok(())
    }

    pub(crate) fn into_channels(self, ids: &[i16]) -> Vec<ChannelData> {
        ids.iter().zip(self.encoded).map(|(&id, data)| ChannelData::new(id, Some(Compression::Rle), data)).collect()
    }
}

pub struct DecodedClipBitmap {
    pub offset_x: i32,
    pub offset_y: i32,
    pub width: u32,
    pub height: u32,
    pub default_color: u8,
    pub channels: Vec<ChannelData>,
}

pub fn parse_offscreen_attribute(attr: &[u8]) -> Option<OffscreenAttr> {
    let mut r = BinReader::new(attr);
    let (hdr, info, extra, _) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let words = match info { 102 => 16, 94 => 14, _ => return None };
    if hdr != 16 || !matches!(extra, 42 | 58) || r.utf16be()? != "Parameter" {
        return None;
    }
    let (width, height, grid_w, grid_h) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let mut params = [0u32; 16];
    for slot in params.iter_mut().take(words) { *slot = r.u32()?; }
    if r.utf16be()? != "InitColor" { return None; }
    let _ = r.u32()?;
    let default_flag = r.u32()?;
    Some(OffscreenAttr {
        width, height, grid_w, grid_h,
        default_fill: if default_flag != 0 { 255 } else { 0 },
        first_channels: params[1], second_channels: params[2], bit_packed: params[8] == 32,
    })
}

fn empty_channels(is_mask: bool) -> Vec<ChannelData> {
    let ids: &[i16] = if is_mask { &[CHANNEL_USER_MASK] } else { &[CHANNEL_TRANSPARENCY, 0, 1, 2] };
    ids.iter().map(|&id| ChannelData::new(id, Some(Compression::Raw), Vec::new())).collect()
}

#[allow(clippy::too_many_arguments)]
pub fn decode_clip_bitmap(
    attr: &OffscreenAttr,
    blocks: &[Option<&[u8]>],
    raw_exta_bytes: u64,
    packing: Packing,
    layer_color: Option<LayerColor>,
    version: Version,
    max_dim: u32,
    admission: &mut ClipAdmission,
    cancelled: &AtomicBool,
) -> Result<DecodedClipBitmap, PsdImportError> {
    check_cancelled(cancelled)?;
    let is_mask = matches!(packing, Packing::Mask | Packing::MaskBits);
    let (grid_w, grid_h) = (usize::try_from(attr.grid_w).unwrap_or(usize::MAX), usize::try_from(attr.grid_h).unwrap_or(usize::MAX));
    if grid_w.checked_mul(grid_h) != Some(blocks.len()) {
        return Err(PsdImportError::Parse(PsdError::Invalid("Clip Studio tile count does not match grid".into())));
    }

    let (img_w, img_h) = (attr.width as usize, attr.height as usize);
    let (mut j_start, mut j_end, mut i_start, mut i_end) = (usize::MAX, 0usize, usize::MAX, 0usize);
    for bi in 0..grid_h {
        for bj in 0..grid_w {
            if blocks[bi * grid_w + bj].is_some() {
                let x_valid = bj.checked_mul(TILE_SIDE).is_some_and(|x| x < img_w);
                let y_valid = bi.checked_mul(TILE_SIDE).is_some_and(|y| y < img_h);
                if !x_valid || !y_valid {
                    return Err(PsdImportError::Parse(PsdError::Invalid("Clip Studio tile exceeds declared image bounds".into())));
                }
                j_start = j_start.min(bj); j_end = j_end.max(bj + 1);
                i_start = i_start.min(bi); i_end = i_end.max(bi + 1);
            }
        }
    }
    if !is_mask && attr.default_fill != 0 {
        (j_start, j_end, i_start, i_end) = (0, img_w.div_ceil(TILE_SIDE), 0, img_h.div_ceil(TILE_SIDE));
    }
    if j_start >= j_end || i_start >= i_end {
        return Ok(DecodedClipBitmap { offset_x: 0, offset_y: 0, width: 0, height: 0, default_color: attr.default_fill, channels: empty_channels(is_mask) });
    }

    let offset_x = j_start.checked_mul(TILE_SIDE).ok_or(PsdImportError::Parse(PsdError::LimitExceeded("Clip Studio tile offset overflow")))?;
    let offset_y = i_start.checked_mul(TILE_SIDE).ok_or(PsdImportError::Parse(PsdError::LimitExceeded("Clip Studio tile offset overflow")))?;
    let out_w = j_end.saturating_mul(TILE_SIDE).min(img_w).saturating_sub(offset_x);
    let out_h = i_end.saturating_mul(TILE_SIDE).min(img_h).saturating_sub(offset_y);
    if out_w == 0 || out_h == 0 {
        return Err(PsdImportError::Parse(PsdError::Invalid("Clip Studio tile bounds are empty".into())));
    }
    if out_w > max_dim as usize || out_h > max_dim as usize {
        return Err(PsdImportError::UnsupportedDimension {
            width: u32::try_from(out_w).unwrap_or(u32::MAX),
            height: u32::try_from(out_h).unwrap_or(u32::MAX),
            max: max_dim,
        });
    }

    let channel_ids: &[i16] = if is_mask { &[CHANNEL_USER_MASK] } else { &[CHANNEL_TRANSPARENCY, 0, 1, 2] };
    let ch_count = channel_ids.len();
    let expected_tile = tile_bytes(packing);
    let decoded_bytes = (out_w as u64)
        .checked_mul(out_h as u64)
        .and_then(|px| px.checked_mul(ch_count as u64))
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget })?;
    admission.charge_decoded(decoded_bytes)?;

    let band_plane_bytes = out_w.checked_mul(out_h.min(TILE_SIDE))
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget })?;
    let bands_total = (band_plane_bytes as u64).saturating_mul(ch_count as u64);
    let inflate_scratch = (expected_tile as u64).saturating_add((expected_tile.min(1 << 20)) as u64);
    let transient_work = raw_exta_bytes.saturating_add(bands_total).saturating_add(inflate_scratch);
    let mut rows = RleRows::new(ch_count, out_h, version, transient_work, admission)?;

    let mut bands = Vec::with_capacity(ch_count);
    for _ in 0..ch_count { bands.push(try_alloc_zeroed::<u8>(band_plane_bytes, admission.budget)?); }

    let fill_byte = attr.default_fill;

    for bi in i_start..i_end {
        check_cancelled(cancelled)?;
        let band_y0 = (bi - i_start) * TILE_SIDE;
        let band_h = (out_h - band_y0).min(TILE_SIDE);
        let color_fill = if packing == Packing::Ink { 0 } else { fill_byte };
        bands[0][..band_h * out_w].fill(fill_byte);
        for band in &mut bands[1..] { band[..band_h * out_w].fill(color_fill); }

        for bj in j_start..j_end {
            let Some(compressed) = (bi < grid_h && bj < grid_w).then(|| blocks[bi * grid_w + bj]).flatten() else { continue };
            check_cancelled(cancelled)?;
            let tile = zip_decompress(compressed, expected_tile).map_err(PsdImportError::Parse)?;
            if tile.len() < expected_tile {
                return Err(PsdImportError::Parse(PsdError::Invalid("Clip Studio tile payload truncated".into())));
            }
            let tile_x0 = (bj - j_start) * TILE_SIDE;
            write_tile(packing, &tile, &mut bands, out_w, tile_x0, band_h, (out_w - tile_x0).min(TILE_SIDE));
        }

        if let (Some(color), [_, red, green, blue]) = (layer_color, bands.as_mut_slice()) {
            let n = band_h * out_w;
            apply_layer_color(color, [&mut red[..n], &mut green[..n], &mut blue[..n]]);
        }

        rows.push_band(&bands, out_w, band_h, transient_work, admission)?;
    }

    let channels = rows.into_channels(channel_ids);

    Ok(DecodedClipBitmap {
        offset_x: i32::try_from(offset_x).unwrap_or(i32::MAX),
        offset_y: i32::try_from(offset_y).unwrap_or(i32::MAX),
        width: out_w as u32,
        height: out_h as u32,
        default_color: attr.default_fill,
        channels,
    })
}
