use crate::{
    clip::tiles::{ClipAdmission, RleRows},
    error::PsdImportError,
    limits::{check_cancelled, try_alloc_zeroed},
    procreate::lzo,
};
use psd_format::{
    ChannelData, Compression, Rect, Version,
    layer::{CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
};
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileCodec {
    Lzo,
    Lz4,
}

#[derive(Clone, Copy, Debug)]
pub struct TileEntry {
    pub col: u32,
    pub row: u32,
    pub member: usize,
    pub codec: TileCodec,
}

pub fn decode_tile(packed: &[u8], codec: TileCodec, len: usize) -> Option<Vec<u8>> {
    match codec {
        TileCodec::Lzo => lzo::decode(packed, len),
        TileCodec::Lz4 => decode_apple_lz4(packed, len),
    }
}

fn le32(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?)).ok()
}

pub fn decode_apple_lz4(data: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    let mut at = 0usize;
    loop {
        match data.get(at..at.checked_add(4)?)? {
            b"bv4$" => break,
            b"bv4-" => {
                let raw = le32(data, at + 4)?;
                let start = at + 8;
                let end = start.checked_add(raw)?;
                if out.len().checked_add(raw)? > len {
                    return None;
                }
                out.extend_from_slice(data.get(start..end)?);
                at = end;
            }
            b"bv41" => {
                let raw = le32(data, at + 4)?;
                let packed = le32(data, at + 8)?;
                let start = at + 12;
                let end = start.checked_add(packed)?;
                let src = data.get(start..end)?;
                let from = out.len();
                let to = from.checked_add(raw).filter(|&to| to <= len)?;
                out.resize(to, 0);
                let (dict, dst) = out.split_at_mut(from);
                if lz4_flex::block::decompress_into_with_dict(src, dst, dict).ok()? != raw {
                    return None;
                }
                at = end;
            }
            _ => return None,
        }
    }
    (out.len() == len).then_some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Orientation {
    pub turns: u32,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Orientation {
    pub fn from_archive(orientation: i64, flip_x: bool, flip_y: bool) -> Self {
        let turns = match orientation {
            2 => 2,
            3 => 3,
            4 => 1,
            _ => 0,
        };
        Self { turns, flip_x, flip_y }
    }

    pub fn shown_size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    fn shown(self, (w, h): (i64, i64), kx: i64, ky: i64) -> (i64, i64) {
        let (kx, ky) = (if self.flip_x { w - 1 - kx } else { kx }, if self.flip_y { h - 1 - ky } else { ky });
        match self.turns % 4 {
            1 => (h - 1 - ky, kx),
            2 => (w - 1 - kx, h - 1 - ky),
            3 => (ky, w - 1 - kx),
            _ => (kx, ky),
        }
    }
}

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub tile: u32,
    pub orientation: Orientation,
}

impl Canvas {
    fn tile_extent(&self, col: u32, row: u32) -> (u32, u32) {
        (self.tile.min(self.width - col * self.tile), self.tile.min(self.height - row * self.tile))
    }

    pub fn holds(&self, col: u32, row: u32) -> bool {
        u64::from(col) * u64::from(self.tile) < u64::from(self.width) && u64::from(row) * u64::from(self.tile) < u64::from(self.height)
    }

    fn shown_tile(&self, col: u32, row: u32) -> TilePlacement {
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        let (t, c0, r0) = (i64::from(self.tile), i64::from(col), i64::from(row));
        let kept = |c: i64, r: i64| (c0 * t + c, h - 1 - (r0 * t + r));
        let at = |c: i64, r: i64| { let (kx, ky) = kept(c, r); self.orientation.shown((w, h), kx, ky) };
        let origin = at(0, 0);
        let along_col = at(1, 0);
        let along_row = at(0, 1);
        let (tw, th) = self.tile_extent(col, row);
        let far = at(i64::from(tw) - 1, i64::from(th) - 1);
        TilePlacement {
            origin,
            step_c: (along_col.0 - origin.0, along_col.1 - origin.1),
            step_r: (along_row.0 - origin.0, along_row.1 - origin.1),
            min: (origin.0.min(far.0), origin.1.min(far.1)),
            max: (origin.0.max(far.0), origin.1.max(far.1)),
            extent: (tw as usize, th as usize),
        }
    }
}

struct TilePlacement {
    origin: (i64, i64),
    step_c: (i64, i64),
    step_r: (i64, i64),
    min: (i64, i64),
    max: (i64, i64),
    extent: (usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Plane {
    Color,
    Mask,
}

pub struct DecodedLayer {
    pub rect: Rect,
    pub channels: Vec<ChannelData>,
    pub damaged_tiles: u32,
    pub intact_tiles: u32,
}

pub fn empty_channels(plane: Plane) -> Vec<ChannelData> {
    channel_ids(plane).iter().map(|&id| ChannelData::new(id, Some(Compression::Raw), Vec::new())).collect()
}

fn channel_ids(plane: Plane) -> &'static [i16] {
    match plane {
        Plane::Color => &[CHANNEL_TRANSPARENCY, 0, 1, 2],
        Plane::Mask => &[CHANNEL_USER_MASK],
    }
}

pub type TileReader<'a> = dyn FnMut(&TileEntry, &mut ClipAdmission) -> Result<Option<Vec<u8>>, PsdImportError> + 'a;

pub fn decode_layer(
    canvas: &Canvas,
    tiles: &[TileEntry],
    plane: Plane,
    read: &mut TileReader<'_>,
    admission: &mut ClipAdmission,
    cancelled: &AtomicBool,
) -> Result<DecodedLayer, PsdImportError> {
    check_cancelled(cancelled)?;
    let mut bands: BTreeMap<i64, (i64, Vec<(TileEntry, TilePlacement)>)> = BTreeMap::new();
    let (mut min, mut max) = ((i64::MAX, i64::MAX), (i64::MIN, i64::MIN));
    for tile in tiles.iter().filter(|t| canvas.holds(t.col, t.row)) {
        let placed = canvas.shown_tile(tile.col, tile.row);
        min = (min.0.min(placed.min.0), min.1.min(placed.min.1));
        max = (max.0.max(placed.max.0), max.1.max(placed.max.1));
        let band = bands.entry(placed.min.1).or_insert_with(|| (placed.max.1, Vec::new()));
        band.0 = band.0.max(placed.max.1);
        band.1.push((*tile, placed));
    }
    if bands.is_empty() {
        return Ok(DecodedLayer { rect: Rect::default(), channels: empty_channels(plane), damaged_tiles: 0, intact_tiles: 0 });
    }
    let ids = channel_ids(plane);
    let bpp = match plane { Plane::Color => 4, Plane::Mask => 1 };
    let blank = match plane { Plane::Color => 0, Plane::Mask => 255 };
    let (width, height) = ((max.0 - min.0 + 1) as usize, (max.1 - min.1 + 1) as usize);
    let decoded = (width as u64).saturating_mul(height as u64).saturating_mul(ids.len() as u64);
    admission.charge_decoded(decoded)?;
    let tile = canvas.tile as usize;
    let band_rows = tile.min(height);
    let band_plane = width.checked_mul(band_rows)
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget })?;
    let tile_bytes = (tile * tile * bpp) as u64;
    let transient_work = (band_plane as u64).saturating_mul(ids.len() as u64).saturating_add(tile_bytes.saturating_mul(2));
    let mut rows = RleRows::new(ids.len(), height, Version::Psb, transient_work, admission)?;
    let mut planes = Vec::with_capacity(ids.len());
    for _ in ids { planes.push(try_alloc_zeroed::<u8>(band_plane, admission.budget)?); }
    let (mut damaged_tiles, mut intact_tiles) = (0u32, 0u32);
    let mut pending = bands.into_iter().peekable();
    let mut y0 = min.1;
    while y0 <= max.1 {
        check_cancelled(cancelled)?;
        let next_start = pending.peek().map(|(start, _)| *start);
        let (band_end, band_tiles) = match pending.next_if(|(start, _)| *start == y0) {
            Some((_, (end, tiles))) => (end + 1, tiles),
            None => (next_start.unwrap_or(max.1 + 1).min(y0 + band_rows as i64), Vec::new()),
        };
        let band_h = (band_end - y0) as usize;
        if band_h == 0 || band_h > band_rows {
            return Err(PsdImportError::Parse(psd_format::PsdError::Invalid("Procreate tiles overlap".into())));
        }
        for p in &mut planes { p[..band_h * width].fill(blank); }
        for (entry, placed) in &band_tiles {
            check_cancelled(cancelled)?;
            match read(entry, admission)? {
                Some(pixels) if pixels.len() == placed.extent.0 * placed.extent.1 * bpp => {
                    write_tile(&pixels, placed, bpp, (min.0, y0), width, &mut planes);
                    intact_tiles = intact_tiles.saturating_add(1);
                }
                _ => damaged_tiles = damaged_tiles.saturating_add(1),
            }
        }
        rows.push_band(&planes, width, band_h, transient_work, admission)?;
        y0 = band_end;
    }
    let rect = Rect { top: min.1 as i32, left: min.0 as i32, bottom: (max.1 + 1) as i32, right: (max.0 + 1) as i32 };
    Ok(DecodedLayer { rect, channels: rows.into_channels(ids), damaged_tiles, intact_tiles })
}

fn write_tile(pixels: &[u8], placed: &TilePlacement, bpp: usize, origin: (i64, i64), width: usize, planes: &mut [Vec<u8>]) {
    place_tile(pixels, placed, bpp, origin, width, |at, px| {
        if bpp == 1 {
            planes[0][at] = px[0];
        } else {
            let a = px[3];
            planes[0][at] = a;
            if a != 0 {
                for (plane, &c) in planes[1..].iter_mut().zip(&px[..3]) {
                    plane[at] = ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                }
            }
        }
    });
}

fn place_tile(pixels: &[u8], placed: &TilePlacement, bpp: usize, (left, top): (i64, i64), width: usize, mut put: impl FnMut(usize, &[u8])) {
    let (tw, th) = placed.extent;
    for r in 0..th {
        let (mut x, mut y) = (placed.origin.0 + placed.step_r.0 * r as i64 - left, placed.origin.1 + placed.step_r.1 * r as i64 - top);
        for px in pixels[r * tw * bpp..(r + 1) * tw * bpp].chunks_exact(bpp) {
            put(y as usize * width + x as usize, px);
            x += placed.step_c.0;
            y += placed.step_c.1;
        }
    }
}

pub fn decode_composite(
    canvas: &Canvas,
    tiles: &[TileEntry],
    read: &mut TileReader<'_>,
    admission: &mut ClipAdmission,
    cancelled: &AtomicBool,
) -> Result<Option<(Vec<u8>, bool)>, PsdImportError> {
    check_cancelled(cancelled)?;
    let (width, height) = canvas.orientation.shown_size((canvas.width, canvas.height));
    let too_large = || PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget };
    let pixels = (width as usize).checked_mul(height as usize).ok_or_else(too_large)?;
    let total = pixels.checked_mul(4).ok_or_else(too_large)?;
    let tile_bytes = u64::from(canvas.tile).pow(2) * 4;
    admission.check_working((total as u64).saturating_add(tile_bytes.saturating_mul(2)))?;
    admission.charge_decoded(total as u64)?;
    let mut planes = try_alloc_zeroed::<u8>(total, admission.budget)?;
    let (color, alpha) = planes.split_at_mut(3 * pixels);
    color.fill(255);
    for entry in tiles.iter().filter(|t| canvas.holds(t.col, t.row)) {
        check_cancelled(cancelled)?;
        let placed = canvas.shown_tile(entry.col, entry.row);
        let Some(tile) = read(entry, admission)?.filter(|p| p.len() == placed.extent.0 * placed.extent.1 * 4) else { return Ok(None) };
        place_tile(&tile, &placed, 4, (0, 0), width as usize, |at, px| {
            let clear = 255 - px[3];
            for (c, &p) in px[..3].iter().enumerate() {
                color[c * pixels + at] = p.saturating_add(clear);
            }
            alpha[at] = px[3];
        });
    }
    let has_alpha = alpha.iter().any(|&a| a < 255);
    if !has_alpha {
        planes.truncate(3 * pixels);
    }
    Ok(Some((planes, has_alpha)))
}
