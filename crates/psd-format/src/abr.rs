//! Photoshop brush files (`.abr`): legacy v1/v2 and sectioned v6–10 layouts.

use crate::compression::{Compression, PlaneLayout, decode_planes, encode_planes};
use crate::descriptor::{Descriptor, UnicodeString, Value, VersionedDescriptor};
use crate::error::{PsdError, Result};
use crate::header::Version;
use crate::patterns::{PatternBudget, PsdPattern, parse_pattern_block_with, write_pattern_block};

/// Largest sampled tip edge accepted.
pub const MAX_EDGE: u32 = 8192;
/// Maximum number of brushes read from one `.abr` file.
pub const MAX_BRUSHES: usize = 20_000;
/// Maximum decoded sample bytes across one `.abr` file.
pub const MAX_TOTAL_BYTES: usize = if cfg!(target_pointer_width = "64") { 1 << 30 } else { 512 << 20 };
/// Deepest folder nesting read or written in `phry`.
pub const MAX_FOLDER_DEPTH: usize = 32;
/// Maximum number of formatted non-fatal warnings retained per file.
pub const MAX_WARNINGS: usize = 16;
const MAX_FOLDER_NAME: usize = 255;
const MAX_FOLDER_BYTES: usize = 16 << 20;

/// Sampled grayscale tip image where maximum value equals full paint.
#[derive(Debug, Clone, PartialEq)]
pub struct AbrSample {
    /// Sample identifier referenced by `sampledData` in v6+ presets.
    pub id: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per sample (8 or 16).
    pub depth: u16,
    /// Row-major decoded bytes (16-bit samples are big-endian).
    pub data: Vec<u8>,
}

impl AbrSample {
    /// Converts sample data into `0.0..=1.0` paint coverage values.
    pub fn to_unit(&self) -> Vec<f32> {
        if self.depth == 16 {
            self.data.as_chunks::<2>().0.iter().map(|c| f32::from(u16::from_be_bytes(*c)) / 65535.0).collect()
        } else {
            self.data.iter().map(|&v| f32::from(v) / 255.0).collect()
        }
    }
}

/// Legacy v1/v2 tip definition.
#[derive(Debug, Clone, PartialEq)]
pub enum LegacyTip {
    /// Analytic round/elliptical tip.
    Computed {
        /// Diameter in pixels.
        diameter: u16,
        /// Hardness percentage (`0..=100`).
        hardness: u16,
        /// Angle in degrees.
        angle: i16,
        /// Roundness percentage (`0..=100`).
        roundness: u16,
    },
    /// Sampled bitmap tip.
    Sampled(AbrSample),
}

/// Legacy v1/v2 brush entry.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyBrush {
    /// Brush name (v2 sampled tips).
    pub name: String,
    /// Spacing percentage (`0` indicates spacing off).
    pub spacing: u16,
    /// Anti-aliasing flag.
    pub anti_alias: bool,
    /// Tip geometry or bitmap.
    pub tip: LegacyTip,
}

/// Parsed `.abr` brush file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AbrFile {
    /// File version (`1`, `2`, `6..=10`).
    pub version: u16,
    /// Subversion (`1` or `2` for v6+; `0` for v1/v2).
    pub subversion: u16,
    /// Legacy v1/v2 brushes in file order.
    pub legacy: Vec<LegacyBrush>,
    /// Sampled tips from v6+ `samp` sections.
    pub samples: Vec<AbrSample>,
    /// Embedded patterns from v6+ `patt` sections.
    pub patterns: Vec<PsdPattern>,
    /// Brush preset descriptors from v6+ `desc` sections.
    pub presets: Vec<Descriptor>,
    /// Folder path per preset from v6+ `phry` sections.
    pub folders: Vec<Vec<String>>,
    /// Non-fatal parse warnings (capped at [`MAX_WARNINGS`]).
    pub warnings: Vec<String>,
    /// Additional non-fatal warnings omitted after [`MAX_WARNINGS`].
    pub suppressed_warnings: usize,
}

fn warn(out: &mut AbrFile, msg: impl FnOnce() -> String) {
    if out.warnings.len() < MAX_WARNINGS {
        out.warnings.push(msg());
    } else {
        out.suppressed_warnings = out.suppressed_warnings.saturating_add(1);
    }
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self { Self { b, p: 0 } }
    fn left(&self) -> usize { self.b.len().saturating_sub(self.p) }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.p.checked_add(n).ok_or(PsdError::LimitExceeded("abr length overflow"))?;
        let s = self.b.get(self.p..end).ok_or(PsdError::UnexpectedEof { offset: self.p, needed: end.saturating_sub(self.b.len()) })?;
        self.p = end;
        Ok(s)
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        let s = self.take(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.arr::<1>()?[0]) }
    fn u16(&mut self) -> Result<u16> { Ok(u16::from_be_bytes(self.arr()?)) }
    fn u32(&mut self) -> Result<u32> { Ok(u32::from_be_bytes(self.arr()?)) }
    fn i32(&mut self) -> Result<i32> { Ok(i32::from_be_bytes(self.arr()?)) }
    fn skip(&mut self, n: usize) -> Result<()> { self.take(n).map(|_| ()) }
}

struct Budget(usize);

impl Budget {
    fn spend(&mut self, n: usize) -> Result<()> {
        self.0 = self.0.checked_sub(n).ok_or(PsdError::LimitExceeded("abr samples exceed memory budget"))?;
        Ok(())
    }
}

fn read_sample_body(r: &mut Rd<'_>, id: String, budget: &mut Budget) -> Result<AbrSample> {
    let (top, left, bottom, right) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?);
    let w = i64::from(right) - i64::from(left);
    let h = i64::from(bottom) - i64::from(top);
    if w <= 0 || h <= 0 { return Err(PsdError::invalid(format!("brush sample bounds {w}x{h}"))); }
    if w > i64::from(MAX_EDGE) || h > i64::from(MAX_EDGE) {
        return Err(PsdError::LimitExceeded("brush sample larger than MAX_EDGE"));
    }
    let (w, h) = (w as u32, h as u32);
    let depth = r.u16()?;
    if depth != 8 && depth != 16 { return Err(PsdError::invalid(format!("brush sample depth {depth}"))); }
    let compression = match r.u8()? {
        0 => Compression::Raw,
        1 => Compression::Rle,
        c => return Err(PsdError::Unsupported(format!("brush sample compression {c}"))),
    };
    let layout = PlaneLayout { planes: 1, width: w as usize, height: h as usize, depth, version: Version::Psd };
    budget.spend(layout.decoded_len()?)?;
    let rest = r.take(r.left())?;
    let data = decode_planes(compression, rest, &layout)?;
    Ok(AbrSample { id, width: w, height: h, depth, data })
}

fn read_sample_vma(body: &[u8], id: String, budget: &mut Budget) -> Result<AbrSample> {
    let mut r = Rd::new(body);
    r.skip(4)?;
    let vver = r.u32()?;
    if vver != 3 { return Err(PsdError::invalid(format!("sample vma version {vver}"))); }
    let _vlen = r.u32()?;
    r.skip(16)?;
    let count = r.u32()?.min(64);
    for _ in 0..count.saturating_add(2) {
        if r.left() < 4 { break; }
        if r.u32()? == 0 { continue; }
        let alen = r.u32()? as usize;
        if alen < 23 { return Err(PsdError::invalid("short sample vma channel")); }
        let ch = r.take(alen)?;
        let mut cr = Rd::new(ch);
        let _d32 = cr.u32()?;
        return read_sample_body(&mut cr, id, budget);
    }
    Err(PsdError::invalid("sample vma holds no written channel"))
}

fn read_ucs2(r: &mut Rd<'_>) -> Result<String> {
    let n = r.u32()? as usize;
    if n > 4096 { return Err(PsdError::LimitExceeded("abr name length")); }
    let units: Vec<u16> = r.take(n * 2)?.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

fn parse_v12(r: &mut Rd<'_>, version: u16, out: &mut AbrFile, budget: &mut Budget) -> Result<()> {
    let count = r.u16()?;
    let limit = usize::from(count).min(MAX_BRUSHES);
    if usize::from(count) > MAX_BRUSHES {
        warn(out, || format!("too many legacy brushes ({count}); only the first {MAX_BRUSHES} were read"));
    }
    for i in 0..limit {
        if r.left() == 0 {
            warn(out, || format!("file ends after {i} of {count} brushes"));
            break;
        }
        let ty = r.u16()?;
        let len = r.u32()? as usize;
        let body = match r.take(len) {
            Ok(b) => b,
            Err(_) => {
                warn(out, || format!("brush {}: truncated", i + 1));
                break;
            }
        };
        let mut b = Rd::new(body);
        let parsed = (|| -> Result<Option<LegacyBrush>> {
            match ty {
                1 => {
                    let _misc = b.u32()?;
                    let spacing = b.u16()?;
                    let diameter = b.u16()?;
                    let roundness = b.u16()?;
                    let angle = b.u16()? as i16;
                    let hardness = b.u16()?;
                    Ok(Some(LegacyBrush { name: String::new(), spacing, anti_alias: true, tip: LegacyTip::Computed { diameter, hardness, angle, roundness } }))
                }
                2 => {
                    let _misc = b.u32()?;
                    let spacing = b.u16()?;
                    let name = if version == 2 { read_ucs2(&mut b)? } else { String::new() };
                    let anti_alias = b.u8()? != 0;
                    b.skip(8)?;
                    let s = read_sample_body(&mut b, String::new(), budget)?;
                    Ok(Some(LegacyBrush { name, spacing, anti_alias, tip: LegacyTip::Sampled(s) }))
                }
                other => {
                    warn(out, || format!("brush {}: unknown brush type {other} skipped", i + 1));
                    Ok(None)
                }
            }
        })();
        match parsed {
            Ok(Some(lb)) => out.legacy.push(lb),
            Ok(None) => {}
            Err(PsdError::LimitExceeded(m)) if m.contains("memory budget") => return Err(PsdError::LimitExceeded(m)),
            Err(e) => warn(out, || format!("brush {}: {e}; skipped", i + 1)),
        }
    }
    Ok(())
}

fn read_samp(data: &[u8], subversion: u16, out: &mut AbrFile, budget: &mut Budget) -> Result<()> {
    let mut r = Rd::new(data);
    while r.left() >= 4 {
        if out.samples.len() >= MAX_BRUSHES {
            warn(out, || "too many sampled tips; the rest were skipped".into());
            break;
        }
        let len = r.u32()? as usize;
        if len == 0 { break; }
        let padded = len.checked_add(3).ok_or(PsdError::LimitExceeded("abr sample length"))? & !3;
        let body = match r.take(padded.min(r.left())) {
            Ok(b) if b.len() >= len => &b[..len],
            _ => {
                let n = out.samples.len() + 1;
                warn(out, || format!("sampled tip {n}: truncated"));
                break;
            }
        };
        let mut b = Rd::new(body);
        let parsed = (|| -> Result<AbrSample> {
            let n = b.u8()? as usize;
            let id = String::from_utf8_lossy(b.take(n)?).to_string();
            let after_id = &body[b.p..];
            let skip = if subversion == 1 { 10 } else { 264 };
            if subversion == 2 {
                let mut fixed = Rd::new(after_id);
                if fixed.skip(skip).is_ok() {
                    let saved = budget.0;
                    match read_sample_body(&mut fixed, id.clone(), budget) {
                        Ok(sample) => return Ok(sample),
                        Err(e @ PsdError::LimitExceeded(_)) => return Err(e),
                        Err(_) => budget.0 = saved,
                    }
                }
                read_sample_vma(after_id, id, budget)
            } else {
                b.skip(skip)?;
                read_sample_body(&mut b, id, budget)
            }
        })();
        match parsed {
            Ok(s) => out.samples.push(s),
            Err(PsdError::LimitExceeded(m)) if m.contains("memory budget") => return Err(PsdError::LimitExceeded(m)),
            Err(e) => {
                let n = out.samples.len() + 1;
                warn(out, || format!("sampled tip {n}: {e}; skipped"));
            }
        }
    }
    Ok(())
}

fn parse_abr_descriptor(data: &[u8]) -> Result<VersionedDescriptor> {
    match VersionedDescriptor::parse_prefix(data) {
        Ok((vd, _)) => Ok(vd),
        Err(first) => {
            if data.len() >= 8 && data[..4] == 16u32.to_be_bytes() {
                let mut alt = Vec::with_capacity(data.len() - 4);
                alt.extend_from_slice(&data[..4]);
                alt.extend_from_slice(&data[8..]);
                if let Ok((vd, _)) = VersionedDescriptor::parse_prefix(&alt) {
                    return Ok(vd);
                }
            }
            Err(first)
        }
    }
}

fn read_desc(data: &[u8], out: &mut AbrFile) {
    match parse_abr_descriptor(data) {
        Ok(vd) => match vd.descriptor.items.into_iter().find(|(k, _)| k.is("Brsh")).map(|(_, v)| v) {
            Some(Value::List(items)) => {
                let mut skipped = false;
                for v in items {
                    if let Value::Descriptor(d) = v {
                        if out.presets.len() >= MAX_BRUSHES {
                            skipped = true;
                            break;
                        }
                        out.presets.push(d);
                    }
                }
                if skipped { warn(out, || "too many brush presets; the rest were skipped".into()); }
            }
            _ => warn(out, || "brush settings (desc) hold no brush list".into()),
        },
        Err(e) => warn(out, || format!("brush settings (desc) unreadable: {e}")),
    }
}

fn read_phry(data: &[u8], presets: usize, file: &mut AbrFile) -> Option<Vec<Vec<String>>> {
    let vd = match parse_abr_descriptor(data) {
        Ok(vd) => vd,
        Err(e) => {
            warn(file, || format!("brush folders (phry) unreadable: {e}; brushes imported without folders"));
            return None;
        }
    };
    let Some(Value::List(items)) = vd.descriptor.get("hierarchy") else {
        warn(file, || "brush folders (phry) hold no hierarchy; brushes imported without folders".into());
        return None;
    };
    let mut stack: Vec<String> = Vec::new();
    let mut overflow = 0usize;
    let mut out = Vec::with_capacity(presets.min(MAX_BRUSHES));
    let (mut listed, mut bytes) = (0usize, 0usize);
    let (mut unbalanced, mut too_deep, mut too_big) = (false, false, false);
    for v in items {
        let Value::Descriptor(d) = v else { continue };
        if d.class_id.is("Grup") {
            if stack.len() >= MAX_FOLDER_DEPTH {
                overflow = overflow.saturating_add(1);
                too_deep = true;
                continue;
            }
            let name = match d.get("Nm  ") {
                Some(Value::Text(t)) => t.to_string_lossy(),
                _ => String::new(),
            };
            let name: String = name.trim().chars().take(MAX_FOLDER_NAME).collect();
            stack.push(if name.is_empty() { "Group".to_string() } else { name });
        } else if d.class_id.is("groupEnd") {
            if overflow > 0 { overflow -= 1; } else if stack.pop().is_none() { unbalanced = true; }
        } else if d.class_id.is("preset") {
            listed = listed.saturating_add(1);
            if out.len() >= presets { continue; }
            let size = stack.iter().map(|n| n.len().saturating_add(size_of::<String>())).fold(0usize, usize::saturating_add);
            match bytes.checked_add(size).filter(|&b| b <= MAX_FOLDER_BYTES) {
                Some(b) if !too_big => { bytes = b; out.push(stack.clone()); }
                _ => { too_big = true; out.push(Vec::new()); }
            }
        }
    }
    if unbalanced { warn(file, || "brush folders (phry): extra folder end ignored".into()); }
    if too_deep { warn(file, || format!("brush folders nested deeper than {MAX_FOLDER_DEPTH} levels were merged")); }
    if too_big { warn(file, || "brush folders (phry) too large; remaining brushes imported at top level".into()); }
    if listed != presets && listed > 0 {
        warn(file, || format!("brush folders list {listed} brushes for {presets} presets"));
        out.resize(presets, Vec::new());
    }
    Some(out)
}

fn parse_v6_within(r: &mut Rd<'_>, out: &mut AbrFile, budget: &mut Budget) -> Result<()> {
    out.subversion = r.u16()?;
    if !matches!(out.subversion, 1 | 2) {
        return Err(PsdError::Unsupported(format!("brush file subversion {}", out.subversion)));
    }
    let mut hierarchy = None;
    let mut patterns = PatternBudget::with_decoded_limit(u64::try_from(budget.0).unwrap_or(u64::MAX));
    while r.left() >= 12 {
        let sig = r.arr::<4>()?;
        if &sig != b"8BIM" {
            let at = r.p - 4;
            warn(out, || format!("unexpected data at offset {at} ignored"));
            break;
        }
        let key = r.arr::<4>()?;
        let len = r.u32()? as usize;
        let data = match r.take(len) {
            Ok(d) => d,
            Err(_) => {
                warn(out, || format!("section {} truncated", String::from_utf8_lossy(&key)));
                r.take(r.left())?
            }
        };
        let pad = (4 - len % 4) % 4;
        if pad > 0 && r.b.get(r.p..r.p + 4) != Some(b"8BIM") && r.b.get(r.p + pad..r.p + pad + 4) == Some(b"8BIM") {
            r.p += pad;
        }
        match &key {
            b"samp" => read_samp(data, out.subversion, out, budget)?,
            b"patt" => {
                let limit = u64::try_from(budget.0).unwrap_or(u64::MAX);
                patterns.cap_decoded_to(limit);
                let left = patterns.decoded_left();
                let res = parse_pattern_block_with(data, &mut patterns);
                let spent = usize::try_from(left.saturating_sub(patterns.decoded_left())).unwrap_or(usize::MAX);
                budget.spend(spent)?;
                match res {
                    Ok(p) => out.patterns.extend(p),
                    Err(e) => warn(out, || format!("embedded patterns unreadable: {e}")),
                }
            }
            b"desc" => read_desc(data, out),
            b"phry" => hierarchy = Some(data),
            b"lPdc" => {}
            k => warn(out, || format!("section {} ignored", String::from_utf8_lossy(k))),
        }
    }
    if let Some(data) = hierarchy
        && let Some(folders) = read_phry(data, out.presets.len(), out)
        && folders.iter().any(|f| !f.is_empty())
    {
        out.folders = folders;
    }
    Ok(())
}

/// Parses an `.abr` brush file with the default memory cap.
pub fn parse(data: &[u8]) -> Result<AbrFile> {
    parse_within(data, MAX_TOTAL_BYTES)
}

/// Parses an `.abr` brush file while capping decoded sample and pattern bytes to `max_bytes`.
pub fn parse_within(data: &[u8], max_bytes: usize) -> Result<AbrFile> {
    let mut r = Rd::new(data);
    let version = r.u16()?;
    let mut out = AbrFile { version, ..Default::default() };
    let mut budget = Budget(max_bytes.min(MAX_TOTAL_BYTES));
    match version {
        1 | 2 => parse_v12(&mut r, version, &mut out, &mut budget)?,
        6..=10 => parse_v6_within(&mut r, &mut out, &mut budget)?,
        v => return Err(PsdError::Unsupported(format!("brush file version {v}"))),
    }
    if out.legacy.is_empty() && out.samples.is_empty() && out.presets.is_empty() {
        let why = out.warnings.first().map(|w| format!(" ({w})")).unwrap_or_default();
        return Err(PsdError::invalid(format!("the brush file holds no readable brushes{why}")));
    }
    Ok(out)
}

fn put_u16(o: &mut Vec<u8>, v: u16) { o.extend_from_slice(&v.to_be_bytes()); }
fn put_u32(o: &mut Vec<u8>, v: u32) { o.extend_from_slice(&v.to_be_bytes()); }

fn write_sample_body(o: &mut Vec<u8>, s: &AbrSample, rle: bool) -> Result<()> {
    if s.width == 0 || s.height == 0 || s.width > MAX_EDGE || s.height > MAX_EDGE || !matches!(s.depth, 8 | 16) {
        return Err(PsdError::LimitExceeded("brush sample size or depth"));
    }
    for v in [0, 0, s.height as i32, s.width as i32] { o.extend_from_slice(&v.to_be_bytes()); }
    put_u16(o, s.depth);
    o.push(u8::from(rle));
    let layout = PlaneLayout { planes: 1, width: s.width as usize, height: s.height as usize, depth: s.depth, version: Version::Psd };
    o.extend_from_slice(&encode_planes(if rle { Compression::Rle } else { Compression::Raw }, &s.data, &layout)?);
    Ok(())
}

/// Writes a legacy v1 or v2 `.abr` file.
pub fn write_v12(version: u16, brushes: &[LegacyBrush], rle: bool) -> Result<Vec<u8>> {
    if !matches!(version, 1 | 2) || brushes.len() > usize::from(u16::MAX) {
        return Err(PsdError::Unsupported(format!("writing brush file version {version}")));
    }
    let mut o = Vec::new();
    put_u16(&mut o, version);
    put_u16(&mut o, brushes.len() as u16);
    for b in brushes {
        let mut body = Vec::new();
        put_u32(&mut body, 0);
        put_u16(&mut body, b.spacing);
        let ty = match &b.tip {
            LegacyTip::Computed { diameter, hardness, angle, roundness } => {
                for v in [*diameter, *roundness, *angle as u16, *hardness] { put_u16(&mut body, v); }
                1
            }
            LegacyTip::Sampled(s) => {
                if version == 2 {
                    let units: Vec<u16> = b.name.encode_utf16().chain(std::iter::once(0)).collect();
                    put_u32(&mut body, units.len() as u32);
                    for u in units { put_u16(&mut body, u); }
                }
                body.push(u8::from(b.anti_alias));
                for v in [0u16, 0, s.height.min(0xffff) as u16, s.width.min(0xffff) as u16] { put_u16(&mut body, v); }
                write_sample_body(&mut body, s, rle)?;
                2
            }
        };
        put_u16(&mut o, ty);
        put_u32(&mut o, body.len() as u32);
        o.extend_from_slice(&body);
    }
    Ok(o)
}

fn section(o: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    o.extend_from_slice(b"8BIM");
    o.extend_from_slice(key);
    let pad = (4 - data.len() % 4) % 4;
    put_u32(o, (data.len() + pad) as u32);
    o.extend_from_slice(data);
    o.extend(std::iter::repeat_n(0u8, pad));
}

fn folder_uuid(path: &[&str], seq: usize) -> String {
    let hash = |seed: u64| {
        let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
        for b in path.iter().flat_map(|s| s.bytes().chain(std::iter::once(0))).chain(seq.to_le_bytes()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    let (a, b) = (hash(1), hash(2));
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

fn hierarchy_descriptor(folders: &[Vec<String>]) -> Descriptor {
    let text = |s: &str| Value::Text(UnicodeString::new_nul(s));
    let mut items = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    let mut seq = 0usize;
    for path in folders {
        let path: Vec<&str> = path.iter().take(MAX_FOLDER_DEPTH).map(String::as_str).collect();
        let common = open.iter().zip(&path).take_while(|(a, b)| a == b).count();
        while open.len() > common {
            open.pop();
            items.push(Value::Descriptor(Descriptor::new("groupEnd")));
        }
        for name in path.iter().skip(common) {
            open.push(name);
            seq += 1;
            items.push(Value::Descriptor(Descriptor::new("Grup").with("Nm  ", text(name)).with("zuid", text(&folder_uuid(&open, seq)))));
        }
        items.push(Value::Descriptor(Descriptor::new("preset")));
    }
    for _ in open { items.push(Value::Descriptor(Descriptor::new("groupEnd"))); }
    Descriptor::new("null").with("hierarchy", Value::List(items))
}

/// Writes a v6 `.abr` file without folders.
pub fn write_v6(subversion: u16, samples: &[AbrSample], patterns: &[PsdPattern], presets: &[Descriptor], rle: bool) -> Result<Vec<u8>> {
    write_v6_folders(subversion, samples, patterns, presets, &[], rle)
}

/// Writes a v6 `.abr` file including optional `phry` folder paths per preset.
pub fn write_v6_folders(
    subversion: u16, samples: &[AbrSample], patterns: &[PsdPattern], presets: &[Descriptor], folders: &[Vec<String>], rle: bool,
) -> Result<Vec<u8>> {
    if !folders.is_empty() && folders.len() != presets.len() {
        return Err(PsdError::invalid(format!("{} folder paths for {} brush presets", folders.len(), presets.len())));
    }
    if !matches!(subversion, 1 | 2) {
        return Err(PsdError::Unsupported(format!("brush file subversion {subversion}")));
    }
    let mut o = Vec::new();
    put_u16(&mut o, 6);
    put_u16(&mut o, subversion);
    let mut samp = Vec::new();
    for s in samples {
        let mut e = Vec::new();
        let id = s.id.as_bytes();
        let n = id.len().min(255);
        e.push(n as u8);
        e.extend_from_slice(&id[..n]);
        e.extend(std::iter::repeat_n(0u8, if subversion == 1 { 10 } else { 264 }));
        write_sample_body(&mut e, s, rle)?;
        put_u32(&mut samp, e.len() as u32);
        let pad = (4 - e.len() % 4) % 4;
        samp.extend_from_slice(&e);
        samp.extend(std::iter::repeat_n(0u8, pad));
    }
    section(&mut o, b"samp", &samp);
    if !patterns.is_empty() { section(&mut o, b"patt", &write_pattern_block(patterns)?); }
    let list = Value::List(presets.iter().cloned().map(Value::Descriptor).collect());
    section(&mut o, b"desc", &VersionedDescriptor::new(Descriptor::new("null").with("Brsh", list)).to_bytes());
    if folders.iter().any(|f| !f.is_empty()) {
        section(&mut o, b"phry", &VersionedDescriptor::new(hierarchy_descriptor(folders)).to_bytes());
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_v1_v2_v6_subversions_depths_compressions_patterns_and_folders() {
        let s8 = AbrSample { id: "tip-8".into(), width: 4, height: 3, depth: 8, data: (0..12).map(|i| i * 20).collect() };
        let s16_vals: Vec<u8> = (0..6u16).flat_map(|i| (i * 10_000).to_be_bytes()).collect();
        let s16 = AbrSample { id: "tip-16".into(), width: 3, height: 2, depth: 16, data: s16_vals };

        for version in [1u16, 2] {
            for rle in [false, true] {
                let legacy = vec![
                    LegacyBrush { name: String::new(), spacing: 25, anti_alias: true, tip: LegacyTip::Computed { diameter: 40, hardness: 80, angle: -30, roundness: 60 } },
                    LegacyBrush { name: if version == 2 { "Leaf".into() } else { String::new() }, spacing: 15, anti_alias: false, tip: LegacyTip::Sampled(AbrSample { id: String::new(), ..s8.clone() }) },
                    LegacyBrush { name: if version == 2 { "Deep".into() } else { String::new() }, spacing: 10, anti_alias: true, tip: LegacyTip::Sampled(AbrSample { id: String::new(), ..s16.clone() }) },
                ];
                let bytes = write_v12(version, &legacy, rle).unwrap();
                let parsed = parse(&bytes).unwrap();
                assert_eq!(parsed.version, version);
                assert_eq!(parsed.legacy, legacy);
            }
        }

        let pat = PsdPattern {
            mode: 1, width: 4, height: 4, name: "Grain".into(), id: "pat-1".into(),
            palette: None, depth: 8, channels: vec![vec![128; 16]], alpha: None,
        };
        let preset_a = Descriptor::new("brushPreset").with("Nm  ", Value::Text(UnicodeString::new_nul("Ink")));
        let preset_b = Descriptor::new("brushPreset").with("Nm  ", Value::Text(UnicodeString::new_nul("Wash")));
        let folders = vec![vec!["Inks".into()], vec!["Inks".into(), "Wet".into()]];
        for subver in [1u16, 2] {
            for rle in [false, true] {
                let bytes = write_v6_folders(subver, &[s8.clone(), s16.clone()], std::slice::from_ref(&pat), &[preset_a.clone(), preset_b.clone()], &folders, rle).unwrap();
                let parsed = parse(&bytes).unwrap();
                assert_eq!((parsed.version, parsed.subversion), (6, subver));
                assert_eq!(parsed.samples, vec![s8.clone(), s16.clone()]);
                assert_eq!(parsed.patterns, vec![pat.clone()]);
                assert_eq!(parsed.presets.len(), 2);
                assert_eq!(parsed.folders, folders);
            }
        }

        let mut v10 = write_v6(2, std::slice::from_ref(&s8), &[], &[preset_a], true).unwrap();
        v10[0..2].copy_from_slice(&10u16.to_be_bytes());
        assert_eq!(parse(&v10).unwrap().version, 10);

        let mut bad_ver = v10.clone();
        bad_ver[0..2].copy_from_slice(&99u16.to_be_bytes());
        assert!(matches!(parse(&bad_ver), Err(PsdError::Unsupported(_))));

        assert!(matches!(parse_within(&v10, 4), Err(PsdError::LimitExceeded(_))));
    }

    #[test]
    fn caps_warnings_and_total_brushes_across_legacy_and_multiple_desc_sections() {
        let mut legacy_warn = Vec::new();
        put_u16(&mut legacy_warn, 1);
        put_u16(&mut legacy_warn, 41);
        let comp = write_v12(1, &[LegacyBrush {
            name: String::new(), spacing: 25, anti_alias: true,
            tip: LegacyTip::Computed { diameter: 12, hardness: 80, angle: 0, roundness: 100 },
        }], false).unwrap();
        legacy_warn.extend_from_slice(&comp[4..]);
        for _ in 0..40 {
            put_u16(&mut legacy_warn, 99);
            put_u32(&mut legacy_warn, 0);
        }
        let parsed = parse(&legacy_warn).unwrap();
        assert_eq!(parsed.legacy.len(), 1);
        assert_eq!(parsed.warnings.len(), MAX_WARNINGS);
        assert_eq!(parsed.suppressed_warnings, 40 - MAX_WARNINGS);

        let mut legacy_many = Vec::new();
        put_u16(&mut legacy_many, 1);
        put_u16(&mut legacy_many, (MAX_BRUSHES + 5) as u16);
        for _ in 0..(MAX_BRUSHES + 5) {
            legacy_many.extend_from_slice(&comp[4..]);
        }
        let parsed_many = parse(&legacy_many).unwrap();
        assert_eq!(parsed_many.legacy.len(), MAX_BRUSHES);
        assert_eq!(parsed_many.warnings.len(), 1);

        let preset = Descriptor::new("brushPreset").with("Nm  ", Value::Text(UnicodeString::new_nul("P")));
        let half = MAX_BRUSHES / 2 + 10;
        let desc_bytes = VersionedDescriptor::new(Descriptor::new("null").with(
            "Brsh",
            Value::List(vec![Value::Descriptor(preset); half]),
        )).to_bytes();
        let mut multi_desc = Vec::new();
        put_u16(&mut multi_desc, 6);
        put_u16(&mut multi_desc, 2);
        section(&mut multi_desc, b"desc", &desc_bytes);
        section(&mut multi_desc, b"desc", &desc_bytes);
        for _ in 0..40 {
            section(&mut multi_desc, b"xxxx", &[]);
        }
        let parsed_v6 = parse(&multi_desc).unwrap();
        assert_eq!(parsed_v6.presets.len(), MAX_BRUSHES);
        assert_eq!(parsed_v6.warnings.len(), MAX_WARNINGS);
        assert!(parsed_v6.suppressed_warnings >= 25);
    }
}
