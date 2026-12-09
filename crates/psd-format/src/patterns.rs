//! Photoshop pattern blocks (`Patt`/`Pat2`/`Pat3` and ABR `patt`).

use crate::compression::{Compression, MAX_DECODED_BYTES, PlaneLayout, decode_planes, encode_planes};
use crate::error::{PsdError, Result};
use crate::header::Version;

const MAX_EDGE: u32 = 30_000;
const MAX_PADDED_PATTERN_BYTES: u64 = 512 << 20;
const MAX_RLE_EXPANSION: u64 = 64;

/// Shared decoded byte budget for parsing patterns.
#[derive(Debug, Clone)]
pub struct PatternBudget {
    decoded_left: u64,
    padded_left: u64,
}

impl Default for PatternBudget {
    fn default() -> Self {
        Self { decoded_left: MAX_DECODED_BYTES, padded_left: MAX_PADDED_PATTERN_BYTES }
    }
}

impl PatternBudget {
    /// Returns a budget capped at `decoded` bytes.
    pub fn with_decoded_limit(decoded: u64) -> Self {
        let d = Self::default();
        Self { decoded_left: d.decoded_left.min(decoded), padded_left: d.padded_left.min(decoded) }
    }

    /// Lowers remaining limits to at most `decoded` bytes.
    pub fn cap_decoded_to(&mut self, decoded: u64) {
        self.decoded_left = self.decoded_left.min(decoded);
        self.padded_left = self.padded_left.min(decoded);
    }

    /// Remaining decoded byte allowance.
    pub fn decoded_left(&self) -> u64 {
        self.decoded_left
    }
}

/// Decoded Photoshop pattern tile.
#[derive(Debug, Clone, PartialEq)]
pub struct PsdPattern {
    /// PSD color mode discriminant.
    pub mode: u32,
    /// Tile width in pixels.
    pub width: u32,
    /// Tile height in pixels.
    pub height: u32,
    /// Pattern display name.
    pub name: String,
    /// Pattern identifier.
    pub id: String,
    /// Optional 256-entry RGB palette for indexed mode.
    pub palette: Option<Vec<u8>>,
    /// Bits per sample (1, 8, 16, or 32).
    pub depth: u16,
    /// Planar big-endian color channels.
    pub channels: Vec<Vec<u8>>,
    /// Optional planar transparency channel.
    pub alpha: Option<Vec<u8>>,
}

/// Number of color channels for a PSD mode discriminant.
pub fn mode_channels(mode: u32) -> usize {
    match mode {
        3 | 9 => 3,
        4 => 4,
        _ => 1,
    }
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

struct PatternChannel<'a> {
    data: &'a [u8],
    compression: Compression,
    source: PlaneLayout,
    destination: PlaneLayout,
    x: usize,
    y: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.p.checked_add(n).ok_or(PsdError::LimitExceeded("pattern length overflow"))?;
        if end > self.b.len() {
            return Err(PsdError::UnexpectedEof { offset: self.p, needed: end - self.b.len() });
        }
        let s = &self.b[self.p..end];
        self.p = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16> { let s = self.take(2)?; Ok(u16::from_be_bytes([s[0], s[1]])) }
    fn u32(&mut self) -> Result<u32> { let s = self.take(4)?; Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }
    fn i32(&mut self) -> Result<i32> { Ok(self.u32()? as i32) }
    fn rect(&mut self) -> Result<[i32; 4]> { Ok([self.i32()?, self.i32()?, self.i32()?, self.i32()?]) }
}

fn read_header(r: &mut Rd<'_>) -> Result<(u32, String, String, Option<Vec<u8>>)> {
    let version = r.u32()?;
    if version != 1 { return Err(PsdError::invalid(format!("pattern version {version}"))); }
    let mode = r.u32()?;
    let (_h, _w) = (r.u16()?, r.u16()?);
    let n = r.u32()? as usize;
    if n > 65_536 { return Err(PsdError::LimitExceeded("pattern name length")); }
    let units: Vec<u16> = r.take(n * 2)?.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    let name = String::from_utf16_lossy(&units).trim_end_matches('\0').to_string();
    let idl = r.u8()? as usize;
    let id = String::from_utf8_lossy(r.take(idl)?).to_string();
    let palette = if mode == 2 {
        let p = r.take(768)?.to_vec();
        if r.b.get(r.p..r.p + 4).is_some_and(|v| v != [0, 0, 0, 3]) {
            r.take(4)?;
        }
        Some(p)
    } else { None };
    Ok((mode, name, id, palette))
}

fn read_pattern(r: &mut Rd<'_>, budget: &mut PatternBudget) -> Result<PsdPattern> {
    let (mode, name, id, palette) = read_header(r)?;
    let vver = r.u32()?;
    if vver != 3 { return Err(PsdError::invalid(format!("virtual memory array list version {vver}"))); }
    let vlen = r.u32()? as usize;
    let body = r.take(vlen)?;
    let mut v = Rd { b: body, p: 0 };
    let [top, left, bottom, right] = v.rect()?;
    let w = right.checked_sub(left).ok_or(PsdError::LimitExceeded("pattern width overflow"))?;
    let h = bottom.checked_sub(top).ok_or(PsdError::LimitExceeded("pattern height overflow"))?;
    if w <= 0 || h <= 0 || w as u32 > MAX_EDGE || h as u32 > MAX_EDGE {
        return Err(PsdError::LimitExceeded("pattern size"));
    }
    let (w, h) = (w as u32, h as u32);
    let count = v.u32()?;
    if count > 64 { return Err(PsdError::LimitExceeded("pattern channel count")); }
    let mut channels = Vec::new();
    let mut first_depth: Option<u16> = None;
    for _ in 0..count + 2 {
        if v.p >= body.len() { break; }
        if v.u32()? == 0 { continue; }
        let alen = v.u32()? as usize;
        if alen == 0 { continue; }
        if alen < 23 { return Err(PsdError::invalid("short virtual memory array")); }
        let d32 = v.u32()?;
        let [ct, cl, cb, cr] = v.rect()?;
        let d16 = v.u16()?;
        let comp = v.u8()?;
        let data = v.take(alen - 23)?;
        let d = if matches!(d16, 1 | 8 | 16 | 32) { d16 } else { d32 as u16 };
        if !matches!(d, 1 | 8 | 16 | 32) { return Err(PsdError::invalid(format!("pattern depth {d}"))); }
        if *first_depth.get_or_insert(d) != d { return Err(PsdError::invalid("pattern channels have different depths")); }
        if ct < top || cl < left || cb > bottom || cr > right || cb < ct || cr < cl {
            return Err(PsdError::invalid("pattern channel rectangle falls outside pattern rectangle"));
        }
        let cw = usize::try_from(cr.checked_sub(cl).ok_or(PsdError::LimitExceeded("pattern channel width overflow"))?)
            .map_err(|_| PsdError::invalid("negative pattern channel width"))?;
        let ch = usize::try_from(cb.checked_sub(ct).ok_or(PsdError::LimitExceeded("pattern channel height overflow"))?)
            .map_err(|_| PsdError::invalid("negative pattern channel height"))?;
        let source = PlaneLayout { planes: 1, width: cw, height: ch, depth: d, version: Version::Psd };
        let destination = PlaneLayout { planes: 1, width: w as usize, height: h as usize, depth: d, version: Version::Psd };
        let channel_bytes = source.total_bytes()?;
        let plane_bytes = destination.total_bytes()?;
        budget.decoded_left = budget.decoded_left.checked_sub(plane_bytes).ok_or(PsdError::LimitExceeded("pattern data exceeds MAX_DECODED_BYTES"))?;
        if cw != w as usize || ch != h as usize {
            budget.padded_left = budget.padded_left.checked_sub(plane_bytes).ok_or(PsdError::LimitExceeded("padded pattern channels exceed MAX_PADDED_PATTERN_BYTES"))?;
        }
        let _ = destination.decoded_len()?;
        let compression = match comp { 0 => Compression::Raw, 1 => Compression::Rle, c => Compression::Unknown(u16::from(c)) };
        let max_exp = match compression { Compression::Raw => Some(1), Compression::Rle => Some(MAX_RLE_EXPANSION), _ => None };
        if let Some(max_exp) = max_exp {
            let limit = u64::try_from(data.len()).map_err(|_| PsdError::LimitExceeded("pattern channel input"))?
                .checked_mul(max_exp).ok_or(PsdError::LimitExceeded("pattern channel input size overflow"))?;
            if channel_bytes > limit { return Err(PsdError::LimitExceeded("pattern channel exceeds expansion limit")); }
        }
        let x = usize::try_from(cl.checked_sub(left).ok_or(PsdError::LimitExceeded("pattern channel x offset overflow"))?)
            .map_err(|_| PsdError::invalid("negative pattern channel x offset"))?;
        let y = usize::try_from(ct.checked_sub(top).ok_or(PsdError::LimitExceeded("pattern channel y offset overflow"))?)
            .map_err(|_| PsdError::invalid("negative pattern channel y offset"))?;
        channels.push(PatternChannel { data, compression, source, destination, x, y });
    }
    let nc = mode_channels(mode);
    if channels.len() < nc { return Err(PsdError::invalid("pattern has fewer channels than its color mode")); }
    let mut planes = Vec::with_capacity(channels.len());
    for ch in channels {
        let plane = decode_planes(ch.compression, ch.data, &ch.source)?;
        planes.push(place_channel_plane(plane, &ch.source, ch.x, ch.y, &ch.destination)?);
    }
    let alpha = (planes.len() > nc).then(|| planes.remove(nc));
    planes.truncate(nc);
    Ok(PsdPattern { mode, width: w, height: h, name, id, palette, depth: first_depth.unwrap_or(8), channels: planes, alpha })
}

fn place_channel_plane(mut plane: Vec<u8>, source: &PlaneLayout, x: usize, y: usize, destination: &PlaneLayout) -> Result<Vec<u8>> {
    if source.planes != 1 || destination.planes != 1 || source.depth != destination.depth {
        return Err(PsdError::invalid("incompatible pattern channel layouts"));
    }
    let x_end = x.checked_add(source.width).ok_or(PsdError::LimitExceeded("pattern channel x offset overflow"))?;
    let y_end = y.checked_add(source.height).ok_or(PsdError::LimitExceeded("pattern channel y offset overflow"))?;
    if x_end > destination.width || y_end > destination.height {
        return Err(PsdError::invalid("pattern channel rectangle falls outside pattern rectangle"));
    }
    if plane.len() != source.decoded_len()? {
        return Err(PsdError::invalid("pattern channel payload does not match its rectangle"));
    }
    let destination_len = destination.decoded_len()?;
    if x == 0 && y == 0 && source.width == destination.width && source.height == destination.height {
        if source.depth == 1 && !source.width.is_multiple_of(8) {
            let mask = u8::MAX << (8 - source.width % 8);
            for row in plane.chunks_exact_mut(source.row_bytes()) {
                if let Some(last) = row.last_mut() { *last &= mask; }
            }
        }
        return Ok(plane);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(destination_len).map_err(|_| PsdError::OutOfMemory("not enough memory for padded pattern channel"))?;
    out.resize(destination_len, 0);
    if source.depth == 1 {
        let (sr, dr) = (source.row_bytes(), destination.row_bytes());
        for row in 0..source.height {
            for col in 0..source.width {
                let sp = row * sr + col / 8;
                let dc = x + col;
                let dp = (y + row) * dr + dc / 8;
                let sb = plane.get(sp).ok_or(PsdError::invalid("pattern channel bounds"))?;
                let dst = out.get_mut(dp).ok_or(PsdError::invalid("pattern output bounds"))?;
                *dst |= ((*sb >> (7 - col % 8)) & 1) << (7 - dc % 8);
            }
        }
    } else {
        let bps = usize::from(source.depth / 8);
        let (sr, dr, rb, xb) = (source.row_bytes(), destination.row_bytes(), source.width * bps, x * bps);
        for row in 0..source.height {
            let ss = row * sr;
            let ds = (y + row) * dr + xb;
            let src_row = plane.get(ss..ss + rb).ok_or(PsdError::invalid("pattern channel bounds"))?;
            let dst_row = out.get_mut(ds..ds + rb).ok_or(PsdError::invalid("pattern output bounds"))?;
            dst_row.copy_from_slice(src_row);
        }
    }
    Ok(out)
}

fn write_pattern(p: &PsdPattern, out: &mut Vec<u8>) -> Result<()> {
    if p.width == 0 || p.height == 0 || p.width > MAX_EDGE || p.height > MAX_EDGE || p.width > i16::MAX as u32 || p.height > i16::MAX as u32 {
        return Err(PsdError::LimitExceeded("pattern size"));
    }
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&p.mode.to_be_bytes());
    out.extend_from_slice(&(p.height as u16).to_be_bytes());
    out.extend_from_slice(&(p.width as u16).to_be_bytes());
    let units: Vec<u16> = p.name.encode_utf16().chain(std::iter::once(0)).collect();
    if units.len() > 65_536 { return Err(PsdError::LimitExceeded("pattern name length")); }
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units { out.extend_from_slice(&u.to_be_bytes()); }
    let id = p.id.as_bytes();
    let idl = id.len().min(255);
    out.push(idl as u8);
    out.extend_from_slice(&id[..idl]);
    if p.mode == 2 {
        let mut pal = p.palette.clone().unwrap_or_default();
        pal.resize(768, 0);
        out.extend_from_slice(&pal);
    }
    let rect = [0i32, 0, p.height as i32, p.width as i32];
    let mut body = Vec::new();
    for v in rect { body.extend_from_slice(&v.to_be_bytes()); }
    const SLOTS: u32 = 24;
    body.extend_from_slice(&SLOTS.to_be_bytes());
    let layout = PlaneLayout { planes: 1, width: p.width as usize, height: p.height as usize, depth: p.depth, version: Version::Psd };
    let write_array = |plane: &[u8], body: &mut Vec<u8>| -> Result<()> {
        let (comp, data) = if p.depth == 8 { (1u8, encode_planes(Compression::Rle, plane, &layout)?) } else { (0u8, encode_planes(Compression::Raw, plane, &layout)?) };
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&((23 + data.len()) as u32).to_be_bytes());
        body.extend_from_slice(&u32::from(p.depth).to_be_bytes());
        for v in rect { body.extend_from_slice(&v.to_be_bytes()); }
        body.extend_from_slice(&p.depth.to_be_bytes());
        body.push(comp);
        body.extend_from_slice(&data);
        Ok(())
    };
    let nc = p.channels.len().min(SLOTS as usize);
    for c in &p.channels[..nc] { write_array(c, &mut body)?; }
    for _ in nc..SLOTS as usize { body.extend_from_slice(&0u32.to_be_bytes()); }
    body.extend_from_slice(&0u32.to_be_bytes());
    match &p.alpha {
        Some(a) => write_array(a, &mut body)?,
        None => body.extend_from_slice(&0u32.to_be_bytes()),
    }
    out.extend_from_slice(&3u32.to_be_bytes());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

/// Parses a `Patt` / `Pat2` / `Pat3` or ABR `patt` pattern block using a default budget.
pub fn parse_pattern_block(data: &[u8]) -> Result<Vec<PsdPattern>> {
    parse_pattern_block_with(data, &mut PatternBudget::default())
}

/// Parses a pattern block while charging `budget`.
pub fn parse_pattern_block_with(data: &[u8], budget: &mut PatternBudget) -> Result<Vec<PsdPattern>> {
    let mut r = Rd { b: data, p: 0 };
    let mut out = Vec::new();
    while r.p + 4 <= data.len() {
        let len = r.u32()? as usize;
        if len == 0 { break; }
        let body = r.take(len)?;
        out.push(read_pattern(&mut Rd { b: body, p: 0 }, budget)?);
        let pad = (4 - len % 4) % 4;
        r.p = (r.p + pad).min(data.len());
    }
    Ok(out)
}

/// Serializes patterns as a length-prefixed, 4-byte-padded pattern block.
pub fn write_pattern_block(patterns: &[PsdPattern]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for p in patterns {
        let mut one = Vec::new();
        write_pattern(p, &mut one)?;
        out.extend_from_slice(&(one.len() as u32).to_be_bytes());
        let pad = (4 - one.len() % 4) % 4;
        out.extend_from_slice(&one);
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    Ok(out)
}
