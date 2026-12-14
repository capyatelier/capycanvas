use super::sqlite::{self, Table, Value};
use super::{
    BrushJobBudget, FALLING_CURVE, LINEAR_CURVE, ReadBrushArchive, check_cancelled, ensure_folder_set, finalize_pack, input_curves,
    largest_brush_size, manifest_refusal, normalize_angle_radians, normalize_capy_curve, push_note, stamp_brush_base,
    paper_extent, store_texture_asset, store_tip_asset, texture_scale_factor,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::authored::PortableId;
use layer_core::package::archive::crc32;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::{
    BrushAccumulation, BrushBlendMode, BrushTaper, BrushTipOrder, DefaultBrushPreset, GrainBlendMode, GrainPlacement,
    MAX_BRUSH_SCATTER_DIAMETERS, MAX_BRUSH_STAMP_COUNT, MAX_BRUSH_TIP_IMAGES, TaperMode,
};
use layer_psd::clip::container::parse_exta_blocks;
use layer_psd::clip::strokes::curve_at;
use layer_psd::clip::tiles::{OffscreenAttr, Packing, TILE_SIDE, decode_clip_tiles, packing, parse_offscreen_attribute};
use layer_ui::brush_library::SET_NAME_LIMIT;
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, PackBrush,
    PortableBrushRef,
};
use layer_ui::{PenInput, SavedBrushTexture, SavedBrushTip};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

const MOST_BRUSHES: usize = 256;
const MOST_PNGS: usize = 32;
const MOST_TAR_FILES: usize = 64;
const MOST_CURVE_POINTS: u32 = 64;
const MAX_FOLDER_DEPTH: usize = 32;
const MAX_KEY_LEN: usize = 512;
const DEFAULT_CSP_PPI: f64 = 350.0;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const C2F_MAGIC: [u8; 8] = [0x89, b'C', b'2', b'F', 0x0D, 0x0A, 0x1A, 0x0A];
const MATERIAL_SCRATCH: u64 = 1 << 20;

const TURNS_WITH_TILT: i64 = 0x20;
const TURNS_WITH_STROKE: i64 = 0x40;
const TURNS_AT_RANDOM: i64 = 0x80;

const BY_PRESSURE: u32 = 0x10;
const BY_TILT: u32 = 0x20;
const BY_SPEED: u32 = 0x40;
const BY_CHANCE: u32 = 0x80;

const TAPERS_OPACITY: u32 = 112;
const TAPERS_SIZE: u32 = 1001;
const TAPERS_FLOW: u32 = 1021;

struct EffectorCurve {
    least: f32,
    points: Vec<(f32, f32)>,
}

struct Effector {
    pressure: Option<EffectorCurve>,
    tilt: Option<EffectorCurve>,
    speed: Option<f32>,
    random: Option<f32>,
}

fn find_bytes(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn parse_effector(blob: &[u8]) -> Option<Effector> {
    let word = |at: usize| blob.get(at..at.checked_add(4)?).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let head = word(0)? as usize;
    if !(40..=48).contains(&head) || !head.is_multiple_of(4) || head > blob.len() { return None; }
    let on = word(8)?;
    let least = |k: usize| word(12 + 4 * k).map_or(0.0, |v| (v as i32).clamp(0, 100) as f32 / 100.0);
    let (p_bytes, t_bytes) = (word(32)? as usize, word(36)? as usize);
    let p_curve = (p_bytes > 0).then(|| curve_points(blob, head, p_bytes)).flatten().and_then(|raw| bent_curve(&raw).or_else(|| tidy_curve(raw)));
    let t_curve = head.checked_add(p_bytes)
        .filter(|_| t_bytes > 0 && (p_bytes == 0 || p_curve.is_some()))
        .and_then(|at| tidy_curve(curve_points(blob, at, t_bytes)?));
    let straight = || vec![(0.0, 0.0), (1.0, 1.0)];
    let source = |bit: u32, k: usize, pts: Option<Vec<(f32, f32)>>| {
        (on & bit != 0).then(|| EffectorCurve { least: least(k), points: pts.unwrap_or_else(straight) })
    };
    Some(Effector {
        pressure: source(BY_PRESSURE, 0, p_curve),
        tilt: source(BY_TILT, 1, t_curve),
        speed: (on & BY_SPEED != 0).then(|| least(2)),
        random: (on & BY_CHANCE != 0).then(|| least(3)),
    })
}

fn random_minimum(blob: &[u8]) -> Option<(u32, i32)> {
    let word = |at: usize| blob.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    parse_effector(blob)?;
    Some((word(8)?, word(24)? as i32))
}

fn curve_points(blob: &[u8], at: usize, bytes: usize) -> Option<Vec<(f64, f64)>> {
    let word = |p: usize| blob.get(p..p.checked_add(4)?).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let (kind, count, stride) = (word(at)?, word(at.checked_add(4)?)?, word(at.checked_add(8)?)?);
    if kind != 12 || stride != 16 || !(2..=MOST_CURVE_POINTS).contains(&count) || bytes != 12 + 16 * count as usize {
        return None;
    }
    let dbl = |p: usize| blob.get(p..p.checked_add(8)?).and_then(|b| b.try_into().ok()).map(f64::from_be_bytes);
    let mut pts = Vec::with_capacity(count as usize);
    for k in 0..count as usize {
        let p = at.checked_add(12 + 16 * k)?;
        let (x, y) = (dbl(p)?, dbl(p.checked_add(8)?)?);
        if !x.is_finite() || !y.is_finite() { return None; }
        pts.push((x, y));
    }
    Some(pts)
}

fn bent_curve(raw: &[(f64, f64)]) -> Option<Vec<(f32, f32)>> {
    let &[(0.0, 0.0), (a, b), (1.0, 1.0)] = raw else { return None };
    (a > 0.0 && a < 1.0 && (0.0..=1.0).contains(&b)).then(|| {
        let points = [[0.0, 0.0], [a, b], [1.0, 1.0]];
        (0..16).map(|i| f64::from(i) / 15.0).map(|x| (x as f32, curve_at(&points, x) as f32)).collect()
    })
}

fn tidy_curve(raw: Vec<(f64, f64)>) -> Option<Vec<(f32, f32)>> {
    let mut pts: Vec<(f32, f32)> = raw.into_iter().map(|(x, y)| (x.clamp(0.0, 1.0) as f32, y.clamp(0.0, 1.0) as f32)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|later, earlier| later.0 == earlier.0);
    (pts.len() >= 2).then_some(pts)
}

fn parse_taper_targets(blob: &[u8]) -> Option<(f32, f32)> {
    let word = |at: usize| blob.get(at..at.checked_add(4)?).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let (head, count, stride) = (word(0)?, word(4)?, word(8)?);
    if stride != 12 { return None; }
    let entries: Vec<(u32, f32)> = (0..count.min(64) as usize).map_while(|k| {
        let at = (head as usize).checked_add(12 * k)?;
        Some((word(at)?, word(at.checked_add(4)?)?, word(at.checked_add(8)?)?))
    }).filter(|&(_, on, _)| on != 0).map(|(id, _, amt)| (id, amt.min(100) as f32 / 100.0)).collect();
    if entries.is_empty() { return None; }
    let amount = |ids: &[u32]| entries.iter().filter(|(id, _)| ids.contains(id)).map(|e| e.1).fold(0.0f32, f32::max);
    Some((amount(&[TAPERS_SIZE]), amount(&[TAPERS_OPACITY, TAPERS_FLOW])))
}

fn ends_select_nothing(blob: &[u8]) -> bool {
    let word = |at: usize| blob.get(at..at.checked_add(4)?).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let (Some(head), Some(count @ 1..=64), Some(12)) = (word(0), word(4), word(8)) else { return false };
    let records: Option<Vec<(u32, u32)>> = (0..count as usize).map(|k| {
        let at = (head as usize).checked_add(12 * k)?;
        word(at.checked_add(8)?)?;
        Some((word(at)?, word(at + 4)?))
    }).collect();
    records.is_some_and(|records| records.iter().any(|&(id, _)| id == TAPERS_SIZE) && records.iter().all(|&(_, on)| on == 0))
}

pub(super) fn pattern_keys(blob: &[u8]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    let i32_be = |at: usize| blob.get(at..at + 4).and_then(|b| b.try_into().ok()).map(i32::from_be_bytes);
    if blob.len() >= 8 && i32_be(0) == Some(8) {
        let count = i32_be(4).unwrap_or(0).clamp(0, MAX_BRUSH_TIP_IMAGES as i32) as usize;
        let mut pos = 8usize;
        for _ in 0..count {
            let Some(rec_len) = i32_be(pos).filter(|&l| l > 8).map(|l| l as usize) else { break };
            let Some(rec) = blob.get(pos + 4..pos + rec_len) else { break };
            let path_len = rec.get(0..4).and_then(|b| b.try_into().ok()).map(i32::from_be_bytes).unwrap_or(0).max(0) as usize;
            if path_len <= MAX_KEY_LEN * 2 && let Some(raw) = rec.get(4..4 + path_len) {
                let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                let s = String::from_utf16_lossy(&units).trim_end_matches('\0').to_string();
                if s.contains(":data:") {
                    keys.push(s);
                    if keys.len() >= MAX_BRUSH_TIP_IMAGES { return keys; }
                }
            }
            pos = pos.saturating_add(rec_len);
        }
        if !keys.is_empty() { return keys; }
    }
    let mut current = String::new();
    let mut overflowed = false;
    let mut flush = |cur: &mut String, ov: &mut bool| -> bool {
        if !*ov && cur.len() >= 8 && cur.contains(":data:") && seen.insert(cur.clone()) {
            keys.push(cur.clone());
        }
        cur.clear();
        *ov = false;
        keys.len() >= MAX_BRUSH_TIP_IMAGES
    };
    for pair in blob.as_chunks::<2>().0 {
        match char::from_u32(u32::from(u16::from_le_bytes(*pair))).filter(|c| c.is_ascii_graphic()) {
            Some(c) => {
                if !overflowed {
                    if current.len() < MAX_KEY_LEN { current.push(c); }
                    else { current.clear(); overflowed = true; }
                }
            }
            None => if flush(&mut current, &mut overflowed) { return keys; },
        }
    }
    let _ = flush(&mut current, &mut overflowed);
    keys
}

fn tar_files(bytes: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    if bytes.get(257..262)? != b"ustar" { return None; }
    let (mut out, mut at) = (Vec::new(), 0usize);
    while out.len() < MOST_TAR_FILES {
        let Some(header) = at.checked_add(512).and_then(|end| bytes.get(at..end)) else { break };
        let name = header.get(..100).unwrap_or_default().split(|&b| b == 0).next().unwrap_or_default();
        let size = header.get(124..136).unwrap_or_default().iter()
            .skip_while(|&&b| b == b' ')
            .take_while(|b| (b'0'..=b'7').contains(*b))
            .try_fold(0usize, |n, &d| n.checked_mul(8)?.checked_add(usize::from(d - b'0')));
        let (Some(size), false) = (size, name.is_empty()) else { break };
        let start = at + 512;
        let Some(file) = start.checked_add(size).and_then(|end| bytes.get(start..end)) else { break };
        out.push((name, file));
        let Some(next) = size.div_ceil(512).checked_mul(512).and_then(|s| start.checked_add(s)) else { break };
        at = next;
    }
    Some(out)
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let start = find_bytes(bytes, 0, &PNG_MAGIC)?;
    let num = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    Some((num(start + 16)?, num(start + 20)?)).filter(|&(w, h)| w > 0 && h > 0)
}

fn scan_pngs(bytes: &[u8]) -> Vec<(u64, &[u8])> {
    let (mut out, mut from) = (Vec::new(), 0);
    while out.len() < MOST_PNGS {
        let Some(start) = find_bytes(bytes, from, &PNG_MAGIC) else { break };
        let Some(end) = find_bytes(bytes, start + 8, b"IEND").map(|e| e + 8) else { break };
        let num = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
        if let (Some(w), Some(h), Some(png)) = (num(start + 16), num(start + 20), bytes.get(start..end)) {
            out.push((u64::from(w) * u64::from(h), png));
        }
        from = end;
    }
    out
}

type InkImage = (u32, u32, Vec<u8>);
type MaterialInk = (u32, u32, Vec<u8>, Option<(u32, u32)>, bool);
type TipCacheEntry = (String, u32, u32, bool);
type TexCacheEntry = (String, f32, bool);

fn material_ink(table: &Table, key: &str, headroom: u64, cancelled: &AtomicBool) -> Option<MaterialInk> {
    let column = |name: &str| table.columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    let exact: Vec<&[u8]> = column("OriginalPath").zip(column("FileData")).map_or_else(Vec::new, |(path, data)| {
        table.rows.iter().filter(|r| r.get(path).and_then(Value::as_text) == Some(key)).filter_map(|r| r.get(data).and_then(Value::as_blob)).collect()
    });
    let blobs: Vec<&[u8]> = if exact.is_empty() {
        table.rows.iter()
            .filter(|r| r.iter().any(|v| v.as_text().is_some_and(|t| t.contains(key))))
            .flat_map(|r| r.iter().filter_map(Value::as_blob))
            .collect()
    } else { exact };
    if blobs.is_empty() { return None; }
    let (mut thumb, mut layer_size) = (None, None);
    for files in blobs.iter().filter_map(|b| tar_files(b)) {
        for (name, file) in files {
            if name.ends_with(b".layer") {
                let (extent, decoded) = layer_ink(file, headroom, cancelled);
                if let Some((w, h, pixels)) = decoded { return Some((w, h, pixels, Some((w, h)), false)); }
                layer_size = layer_size.or(extent).or_else(|| png_size(file));
            } else if thumb.is_none() && name.ends_with(b".png") && file.starts_with(&PNG_MAGIC) {
                thumb = Some(file.to_vec());
            }
        }
    }
    let (png, is_thumb) = match thumb {
        Some(png) => {
            let is_thumb = layer_size.is_some() || png_size(&png).is_some_and(|(w, h)| w.max(h) <= 300);
            (png, is_thumb)
        }
        None => {
            let mut found: Vec<(u64, &[u8])> = blobs.into_iter().flat_map(scan_pngs).take(MOST_PNGS).collect();
            found.sort_by_key(|(area, _)| std::cmp::Reverse(*area));
            (found.first()?.1.to_vec(), false)
        }
    };
    let (w, h, pixels) = decode_csp_ink(&png, cancelled)?;
    Some((w, h, pixels, layer_size, is_thumb))
}

fn decode_csp_ink(png: &[u8], cancelled: &AtomicBool) -> Option<InkImage> {
    let limits = DecodeLimits { source_bytes: 32 << 20, codec_bytes: 64 << 20, dimension: 4096 };
    let source = read_photo_detailed_with_cancel(Cursor::new(png), limits, cancelled).ok()?.source;
    let [w, h] = source.extent;
    if w == 0 || h == 0 || source.interpretation.channels == SourceChannels::Cmyk { return None; }
    let channels = source.interpretation.channels.count();
    let depth = source.interpretation.depth;
    let mut rows = source.rows();
    let mut buf = vec![0u8; source.row_bytes()];
    let mut ink = Ink::filled((w as usize).saturating_mul(h as usize), 255, 0);
    for y in 0..h {
        rows.read(y, &mut buf).ok()?;
        let at_u8 = |idx: usize| -> u32 {
            match depth {
                SampleDepth::U8 => u32::from(buf[idx]),
                SampleDepth::U16 => u32::from(u16::from_le_bytes([buf[2 * idx], buf[2 * idx + 1]]) >> 8),
                _ => 0,
            }
        };
        for x in 0..w as usize {
            let base = x * channels;
            let (grey, alpha) = match channels {
                1 => (at_u8(base), 255),
                2 => (at_u8(base), at_u8(base + 1)),
                3 => (luma(at_u8(base), at_u8(base + 1), at_u8(base + 2)), 255),
                _ => (luma(at_u8(base), at_u8(base + 1), at_u8(base + 2)), at_u8(base + 3)),
            };
            ink.set(y as usize * w as usize + x, grey, alpha);
        }
    }
    ink.finish(w, h)
}

fn luma(red: u32, green: u32, blue: u32) -> u32 { (red * 299 + green * 587 + blue * 114) / 1000 }

struct Ink {
    dark: Vec<u8>,
    cover: Vec<u8>,
}

impl Ink {
    fn filled(len: usize, grey: u8, alpha: u8) -> Self {
        Self { dark: vec![((255 - u32::from(grey)) * u32::from(alpha) / 255) as u8; len], cover: vec![alpha; len] }
    }

    fn set(&mut self, at: usize, grey: u32, alpha: u32) {
        let (grey, alpha) = (grey.min(255), alpha.min(255));
        self.dark[at] = ((255 - grey) * alpha / 255) as u8;
        self.cover[at] = alpha as u8;
    }

    fn finish(self, w: u32, h: u32) -> Option<InkImage> {
        let sum = |v: &[u8]| v.iter().map(|&x| u64::from(x)).sum::<u64>();
        let pixels = if sum(&self.dark) * 50 < sum(&self.cover) { self.cover } else { self.dark };
        pixels.iter().any(|&v| v > 0).then_some((w, h, pixels))
    }
}

fn c2f_database(layer: &[u8]) -> Option<Vec<u8>> {
    let mut rest = layer.strip_prefix(C2F_MAGIC.as_slice())?;
    let mut out = Vec::new();
    while let Some((len, tail)) = rest.split_first_chunk::<4>() {
        let len = usize::try_from(u32::from_le_bytes(*len)).ok()?.checked_add(4)?;
        let (body, tail) = (tail.get(..len)?, tail.get(len..)?);
        let (crc, tail) = tail.split_first_chunk::<4>()?;
        if crc32(body) != u32::from_le_bytes(*crc) { return None; }
        rest = tail;
        let (kind, data) = body.split_at(4);
        if kind == b"dATA" {
            match data.split_first_chunk::<2>()? {
                ([0, 0], plain) => out.extend_from_slice(plain),
                (_, sealed) => out.resize(out.len() + sealed.len().checked_sub(8)?, 0),
            }
        }
    }
    Some(out)
}

fn offscreen<'a>(row: &'a [Value], cancelled: &AtomicBool) -> Option<(OffscreenAttr, Vec<Option<&'a [u8]>>)> {
    let attr = row.iter().filter_map(Value::as_blob).find_map(parse_offscreen_attribute).filter(|a| a.width > 0 && a.height > 0)?;
    let blocks = row.iter().filter_map(Value::as_blob)
        .find_map(|blob| parse_exta_blocks(blob, cancelled).ok().flatten().filter(|blocks| !blocks.is_empty()))?;
    Some((attr, blocks))
}

fn layer_ink(layer: &[u8], headroom: u64, cancelled: &AtomicBool) -> (Option<(u32, u32)>, Option<InkImage>) {
    let working = (layer.len() as u64).saturating_mul(3).saturating_add(MATERIAL_SCRATCH);
    let Some(bytes) = (working <= headroom).then(|| c2f_database(layer)).flatten() else { return (None, None) };
    let Some(db) = sqlite::open_without_header(&bytes) else { return (None, None) };
    let mut best: Option<((usize, u64), Vec<Value>)> = None;
    db.scan_leaf_rows(cancelled, |row| {
        let Some(rank) = offscreen(&row, cancelled).map(|(attr, blocks)| (blocks.iter().flatten().count(), u64::from(attr.width) * u64::from(attr.height))) else { return };
        if best.as_ref().is_none_or(|(most, _)| rank > *most) { best = Some((rank, row)); }
    });
    let Some((attr, blocks)) = best.as_ref().and_then(|(_, row)| offscreen(row, cancelled)) else { return (None, None) };
    let pixels = u64::from(attr.width) * u64::from(attr.height);
    let fits = usize::try_from(pixels).is_ok()
        && pixels.checked_mul(3).and_then(|n| working.checked_add(n)).is_some_and(|n| n <= headroom);
    let Some(packing) = packing(&attr, false, true).filter(|_| fits) else { return (Some((attr.width, attr.height)), None) };
    let mut ink = Ink::filled(pixels as usize, if packing == Packing::Ink { 0 } else { attr.default_fill }, attr.default_fill);
    let stride = attr.width as usize;
    let decoded = decode_clip_tiles(&attr, &blocks, packing, cancelled, |x, y, cols, rows, planes| {
        let [alpha, red, green, blue] = planes else { return };
        for (row, col) in (0..rows).flat_map(|row| (0..cols).map(move |col| (row, col))) {
            let at = row * TILE_SIDE + col;
            ink.set((y + row) * stride + x + col, luma(red[at].into(), green[at].into(), blue[at].into()), alpha[at].into());
        }
    });
    (Some((attr.width, attr.height)), decoded.ok().and_then(|()| ink.finish(attr.width, attr.height)))
}

fn csp_grain_mode(n: i64) -> GrainBlendMode {
    match n {
        2 => GrainBlendMode::Subtract,
        3 => GrainBlendMode::Compare,
        4 => GrainBlendMode::Outline,
        5 => GrainBlendMode::Overlay,
        6 => GrainBlendMode::Burn,
        7 => GrainBlendMode::Dodge,
        8 => GrainBlendMode::Height,
        9 => GrainBlendMode::HardMix,
        _ => GrainBlendMode::Multiply,
    }
}

struct ColIndex(HashMap<String, usize>);

impl ColIndex {
    fn new(t: &Table) -> Self {
        Self(t.columns.iter().enumerate().map(|(i, c)| (c.to_ascii_lowercase(), i)).collect())
    }
    fn get<'a>(&self, row: &'a [Value], lower_name: &str) -> Option<&'a Value> {
        row.get(*self.0.get(lower_name)?)
    }
}

pub(super) fn lookup_cached<'a, T, E>(
    cache: &'a mut HashMap<String, Option<T>>,
    key: &str,
    load: impl FnOnce() -> Result<Option<T>, E>,
) -> Result<Option<&'a T>, E> {
    if !cache.contains_key(key) {
        let value = load()?;
        cache.insert(key.to_owned(), value);
    }
    Ok(cache.get(key).and_then(Option::as_ref))
}

pub(super) fn collect_ordered_nodes(db: &sqlite::Database<'_>, nodes: &Table) -> Vec<(usize, Vec<String>)> {
    let root_uuid = db.table("Manager")
        .and_then(|m| {
            let col = m.col("RootUuid")?;
            m.rows.first()?.get(col)?.as_blob().map(<[u8]>::to_vec)
        });
    let col_uuid = nodes.col("NodeUuid");
    let col_next = nodes.col("NodeNextUuid");
    let col_child = nodes.col("NodeFirstChildUuid");
    let col_vid = nodes.col("NodeVariantID");
    let col_name = nodes.col("NodeName");
    let mut by_uuid: HashMap<&[u8], usize> = HashMap::new();
    if let Some(cu) = col_uuid {
        for (idx, row) in nodes.rows.iter().enumerate() {
            if let Some(u) = row.get(cu).and_then(Value::as_blob).filter(|u| u.len() > 1) {
                by_uuid.insert(u, idx);
            }
        }
    }
    let mut ordered = Vec::with_capacity(nodes.rows.len());
    let mut seen = HashSet::new();
    if let Some(root) = root_uuid.as_deref().and_then(|u| by_uuid.get(u)).copied() {
        let mut stack: Vec<(usize, Vec<String>, bool)> = vec![(root, Vec::new(), true)];
        while let Some((idx, folder_path, is_root)) = stack.pop() {
            if !seen.insert(idx) { continue; }
            let row = &nodes.rows[idx];
            if let Some(next_idx) = col_next.and_then(|c| row.get(c)).and_then(Value::as_blob).filter(|u| u.len() > 1).and_then(|u| by_uuid.get(u)).copied() {
                stack.push((next_idx, folder_path.clone(), is_root));
            }
            let first_child = col_child.and_then(|c| row.get(c)).and_then(Value::as_blob).filter(|u| u.len() > 1).and_then(|u| by_uuid.get(u)).copied();
            let vid = col_vid.and_then(|c| row.get(c)).and_then(Value::as_int).unwrap_or(0);
            let name = col_name.and_then(|c| row.get(c)).and_then(Value::as_text).map(str::trim).unwrap_or("");
            if let Some(child_idx) = first_child {
                let mut child_path = folder_path.clone();
                if !is_root && vid == 0 && !name.is_empty() && child_path.len() < MAX_FOLDER_DEPTH {
                    let short: String = name.chars().take(SET_NAME_LIMIT).collect();
                    if !short.is_empty() { child_path.push(short); }
                }
                stack.push((child_idx, child_path, false));
            }
            ordered.push((idx, folder_path));
        }
    }
    for idx in 0..nodes.rows.len() {
        if seen.insert(idx) { ordered.push((idx, Vec::new())); }
    }
    ordered
}

type Responses = Vec<(u8, PenInput, &'static str, Vec<[f32; 2]>)>;

fn apply_effector(
    settings: &mut BTreeMap<String, f32>,
    responses: &mut Responses,
    base: &str,
    eff: &Effector,
    priority: u8,
) {
    for (input, source) in [(PenInput::Pressure, &eff.pressure), (PenInput::Tilt, &eff.tilt)] {
        let Some(source) = source else { continue };
        let key = format!("{base}@{}", input.key());
        let amount = (1.0 - source.least).clamp(0.0, 1.0);
        settings.insert(key.clone(), amount);
        if amount > 0.0 && let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) {
            responses.push((priority, input, key, normalize_capy_curve(&source.points).unwrap_or_else(|| LINEAR_CURVE.to_vec())));
        }
    }
    if let Some(s) = eff.speed {
        let key = format!("{base}@speed");
        let amount = (1.0 - s).clamp(0.0, 1.0);
        settings.insert(key.clone(), amount);
        if amount > 0.0 && let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) {
            responses.push((priority, PenInput::Speed, key, FALLING_CURVE.to_vec()));
        }
    }
    if let Some(r) = eff.random {
        let amt = (1.0 - r).clamp(0.0, 1.0);
        if base == "size" { settings.insert("size_jitter".into(), amt); }
        else { settings.insert(format!("{base}@random"), amt); }
    }
}

pub fn read_sut(
    bytes: &[u8],
    _source_name: &str,
    document_ppi: Option<f64>,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
) -> Result<ReadBrushArchive, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    budget.charge_bytes(bytes.len() as u64)?;
    let db = sqlite::open(bytes).ok_or(BrushImportRefusal::Unreadable)?;
    let nodes = db.table("Node").ok_or(BrushImportRefusal::DamagedFile)?;
    let variants = db.table("Variant");
    let materials = db.table("MaterialFile");
    let ppi = document_ppi.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(DEFAULT_CSP_PPI);
    let px_per_mm = ppi / 25.4;

    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut assets = BTreeMap::new();
    let mut notes = Vec::new();
    let mut sets_by_path = HashMap::new();
    let mut tip_cache: HashMap<String, Option<TipCacheEntry>> = HashMap::new();
    let mut tex_cache: HashMap<String, Option<TexCacheEntry>> = HashMap::new();
    let (mut skipped_non_brush, mut missing_materials, mut truncated) = (0usize, 0usize, false);
    let (mut used_default_mm_ppi, mut any_thumb_tip, mut any_downsampled) = (false, false, false);

    let col_node_name = nodes.col("NodeName");
    let col_node_vid = nodes.col("NodeVariantID");
    let var_cols = variants.as_ref().map(ColIndex::new);
    let variants_by_id: HashMap<i64, usize> = variants.as_ref().map(|vt| {
        let mut map = HashMap::new();
        if let Some(col_id) = vt.col("VariantID") {
            for (i, r) in vt.rows.iter().enumerate() {
                if let Some(id) = r.get(col_id).and_then(Value::as_int) {
                    map.entry(id).or_insert(i);
                }
            }
        }
        map
    }).unwrap_or_default();

    let ordered = collect_ordered_nodes(&db, &nodes);
    for (row_idx, folder_path) in ordered {
        check_cancelled(cancelled)?;
        let row = &nodes.rows[row_idx];
        let Some(name) = col_node_name.and_then(|c| row.get(c)).and_then(Value::as_text).map(str::trim).filter(|n| !n.is_empty()) else { continue };
        let vid = col_node_vid.and_then(|c| row.get(c)).and_then(Value::as_int).unwrap_or(0);
        if vid == 0 { continue; }
        let (Some(vt), Some(vc), Some(&vr_idx)) = (variants.as_ref(), var_cols.as_ref(), variants_by_id.get(&vid)) else { continue };
        let vr = &vt.rows[vr_idx];
        let num = |k: &str| vc.get(vr, k).and_then(Value::as_real).filter(|v| v.is_finite());
        let blob = |k: &str| vc.get(vr, k).and_then(Value::as_blob);
        if num("brushsize").is_none() {
            skipped_non_brush += 1;
            continue;
        }
        if manifest.brushes.len() >= MOST_BRUSHES {
            truncated = true;
            break;
        }
        let mut settings = stamp_brush_base();
        let mut responses = Responses::new();
        let mut length = |k: &str, unit_k: &str| -> Option<f32> {
            let unit = num(unit_k).unwrap_or(0.0);
            let val = num(k)?;
            let px = if unit == 0.0 {
                val
            } else if unit == 2.0 {
                if document_ppi.is_none() { used_default_mm_ppi = true; }
                val * px_per_mm
            } else { return None };
            (px > 0.0).then_some(px as f32)
        };
        let in_pixels = num("brushusespray").is_none_or(|v| v == 0.0) && num("brushsizeunit").unwrap_or(0.0) == 0.0;
        let brush_size = length("brushsize", "brushsizeunit").unwrap_or(24.0).clamp(0.5, if in_pixels { largest_brush_size() } else { 2048.0 });
        settings.insert("size".into(), brush_size);
        if let Some(op) = num("opacity").filter(|v| (0.0..=100.0).contains(v)) {
            settings.insert("opacity".into(), (op / 100.0) as f32);
        }
        if let Some(fl) = num("brushflow").filter(|v| (0.0..=100.0).contains(v)) {
            settings.insert("flow".into(), (fl / 100.0) as f32);
        }
        if num("compositemode") == Some(2.0) && num("brushusewatercolor") == Some(0.0) && num("brushusewatercolor2").is_none_or(|v| v == 0.0) {
            settings.insert("blend_mode".into(), BrushBlendMode::Multiply as u8 as f32);
        }
        if num("brushsubcolor") == Some(0.0) && num("brushstrokesubcolor") == Some(0.0) {
            let turn = |k: &str| num(k).filter(|v| *v > 0.0 && *v <= 180.0).map(|v| (v / 360.0) as f32);
            if num("brushchangestrokecolor") == Some(1.0) && let Some(hue) = turn("brushstrokehuechange") {
                settings.insert("stroke_hue_jitter".into(), hue);
            }
            if num("brushchangepatterncolor") == Some(1.0)
                && blob("brushhuechangeeffector").and_then(random_minimum) == Some((BY_CHANCE, -100))
                && let Some(hue) = turn("brushhuechange")
            {
                settings.insert("stamp_hue_jitter".into(), hue);
            }
        }
        let share = |k: &str| num(k).filter(|v| *v > 0.0 && *v <= 100.0).map(|v| (v / 100.0) as f32);
        if !["brushchangepatterncolor", "brushchangestrokecolor"].into_iter().any(|k| vc.0.contains_key(k))
            && blob("brushsubcoloreffector").and_then(random_minimum) == Some((BY_CHANCE, 0))
            && let Some(amount) = share("brushsubcolor")
        {
            settings.insert("stamp_secondary_jitter".into(), amount);
        }
        if num("brushchangestrokecolor") == Some(1.0) && num("brushsubcolor") == Some(0.0) && let Some(amount) = share("brushstrokesubcolor") {
            settings.insert("stroke_secondary_jitter".into(), amount);
        }
        let steady = ["flickerreductionbyspeed", "brushsharpencorner"].into_iter().all(|k| num(k) == Some(0.0));
        let revision = num("brushuserevision").filter(|v| *v == 0.0 || *v == 1.0);
        let strength = num("flickerreduction").filter(|v| (0.0..=100.0).contains(v));
        if steady && let (Some(revision), Some(strength)) = (revision, strength) && (strength > 0.0 || revision == 0.0) {
            settings.insert("smoothing_strength".into(), (strength / 100.0) as f32);
        }
        let patterned = num("brushusepatternimage").is_none_or(|v| v != 0.0);
        let mut tip_dims = None;
        let tip = if patterned && let Some(raw_arr) = blob("brushpatternimagearray") {
            let keys = pattern_keys(raw_arr);
            if keys.is_empty() {
                SavedBrushTip::Round
            } else {
                let mut tip_assets = Vec::new();
                for key in &keys {
                    let hit = lookup_cached(&mut tip_cache, key, || -> Result<_, BrushImportRefusal> {
                        let Some(mats) = materials.as_ref() else { return Ok(None); };
                        let found = material_ink(mats, key, budget.max_bytes.saturating_sub(budget.used_bytes), cancelled);
                        check_cancelled(cancelled)?;
                        let Some((w, h, pixels, _, is_thumb)) = found else { return Ok(None); };
                        let (asset, ds) = store_tip_asset(w, h, &pixels, &mut assets, budget)?;
                        any_downsampled |= ds;
                        Ok(Some((asset, w, h, is_thumb)))
                    })?;
                    if let Some((asset, w, h, is_thumb)) = hit {
                        tip_dims = tip_dims.or(Some((*w, *h)));
                        any_thumb_tip |= *is_thumb;
                        tip_assets.push(asset.clone());
                    } else {
                        missing_materials += 1;
                    }
                }
                match tip_assets.len() {
                    0 => SavedBrushTip::Round,
                    1 => SavedBrushTip::Image { asset: tip_assets.remove(0) },
                    _ => {
                        let order = match num("brushpatternordertype").map(|v| v as i64) {
                            Some(1) => BrushTipOrder::Reverse,
                            Some(2) => BrushTipOrder::Once,
                            Some(3) => BrushTipOrder::Random,
                            _ => BrushTipOrder::Repeat,
                        };
                        SavedBrushTip::Images { assets: tip_assets, order }
                    }
                }
            }
        } else {
            SavedBrushTip::Round
        };
        if matches!(tip, SavedBrushTip::Round) && let Some(h) = num("brushhardness").filter(|v| (0.0..=100.0).contains(v)) {
            settings.insert("hardness".into(), (h / 100.0) as f32);
        }
        let mut vert = num("brushverticalthicknes").is_some_and(|v| v != 0.0);
        if let Some(t) = num("brushthickness").filter(|v| *v >= 1.0 && *v <= 2000.0) {
            let roundness = if t > 100.0 { vert = !vert; (100.0 / t) as f32 } else { (t / 100.0) as f32 };
            settings.insert("roundness".into(), roundness.clamp(0.02, 1.0));
            settings.insert("squash_direction".into(), if vert { 0.0 } else { 1.0 });
        }
        let turns = num("brushrotationeffector").map_or(0, |v| v as i64);
        let ribbon = num("brushribbon").is_some_and(|v| v != 0.0);
        let follows = ribbon || (turns & TURNS_WITH_STROKE != 0);
        if follows {
            settings.insert("angle_follow".into(), 1.0);
        } else if turns & TURNS_WITH_TILT != 0 {
            settings.insert("angle_follow".into(), 2.0);
        }
        let plain_spray = num("brushusespray") == Some(1.0) && num("brushribbon") == Some(0.0) && num("brushrotation") == Some(0.0);
        let modes = (num("brushrotationeffector"), num("brushrotationeffectorinspray"));
        let fixed_particles = plain_spray && turns == 3 && modes.1 == Some(1.0);
        let random_particles = (plain_spray && modes == (Some(3.0), Some(129.0)))
            .then(|| num("brushrotationinspray").zip(num("brushrotationrandominspray")))
            .flatten()
            .filter(|&(angle, share)| (0.0..=360.0).contains(&angle) && (0.0..=100.0).contains(&share));
        let whole_spray_turns = plain_spray && modes == (Some(195.0), Some(259.0)) && num("brushrotationinspray") == Some(0.0);
        let particle_angle = num("brushrotationinspray").filter(|v| fixed_particles && (0.0..=360.0).contains(v));
        let raw_angle = random_particles.map(|(angle, share)| angle + 1.8 * share)
            .or(particle_angle)
            .or_else(|| num("brushrotation"))
            .map_or(0.0, |v| (v as f32).to_radians());
        let adj_angle = raw_angle - if ribbon { FRAC_PI_2 } else { 0.0 };
        settings.insert("angle".into(), normalize_angle_radians(adj_angle));
        if let Some((_, share)) = random_particles {
            settings.insert("rotation_jitter".into(), (share / 200.0) as f32);
        } else if turns & TURNS_AT_RANDOM != 0 {
            let full_turn = if whole_spray_turns || num("brushusespray") == Some(0.0) && num("brushribbon") == Some(0.0) { 200.0 } else { 100.0 };
            let rand = num("brushrotationrandomscale").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / full_turn) as f32);
            settings.insert("rotation_jitter".into(), rand);
        }
        let fixed_interval = num("brushautointervaltype").is_none_or(|v| v == 0.0);
        let mut stamp_size = brush_size;
        if ribbon && let Some((w, h)) = tip_dims {
            let (c, s) = (adj_angle.cos().abs(), adj_angle.sin().abs());
            let (w, h) = (w as f32, h as f32);
            let longest = w.max(h).max(1.0);
            let (along, across) = (c * w + s * h, s * w + c * h);
            settings.insert("spacing".into(), (along / longest).clamp(0.005, 10.0));
            if across >= 1.0 {
                stamp_size = (brush_size * longest / across).clamp(0.5, largest_brush_size());
                settings.insert("size".into(), stamp_size);
            }
        } else if fixed_interval && let Some(iv) = num("brushinterval").filter(|v| *v > 0.0) {
            settings.insert("spacing".into(), ((iv / 100.0) as f32).clamp(0.005, 10.0));
            if !ribbon
                && num("brushusespray").is_none_or(|v| v == 0.0)
                && let Some(eff) = blob("brushintervaleffector").and_then(parse_effector)
            {
                apply_effector(&mut settings, &mut responses, "spacing", &eff, 6);
            }
        } else {
            let auto_sp = match num("brushautointervaltype").map(|v| v as i64) {
                Some(1) => 0.25, Some(2) => 0.10, Some(3) => 0.05, _ => 0.12,
            };
            settings.insert("spacing".into(), auto_sp);
        }
        if num("brushusespray").is_some_and(|v| v != 0.0) {
            let sync = num("brushspraysizesyncbrushsize").is_some_and(|v| v != 0.0);
            let particle = if sync {
                num("brushspraysize").map(|pct| (brush_size * (pct as f32 / 100.0)).clamp(0.5, 2048.0))
            } else { length("brushspraysize", "brushspraysizeunit").map(|v| v.clamp(0.5, 2048.0)) };
            if let Some(p_size) = particle {
                let reach = (brush_size / p_size.max(0.5) * 0.5).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS);
                settings.insert("size".into(), p_size);
                settings.insert("scatter_across".into(), reach);
                settings.insert("scatter_along".into(), reach);
                settings.insert("scatter_radial".into(), 1.0);
            }
            let density = num("brushspraydensity").map_or(1.0, |v| v.round().clamp(1.0, f64::from(MAX_BRUSH_STAMP_COUNT)) as f32);
            settings.insert("count".into(), density);
            if let Some(bias) = num("brushspraybias") {
                settings.insert("scatter_bias".into(), ((bias / 100.0) as f32).clamp(-1.0, 1.0));
            }
            if let Some(eff) = blob("brushspraydensityeffector").and_then(parse_effector) {
                apply_effector(&mut settings, &mut responses, "count", &eff, 4);
            }
        }
        for (priority, (col, target)) in [
            ("brushsizeeffector", "size"),
            ("brushopacityeffector", "opacity"),
            ("brushfloweffector", "flow"),
            ("brushthicknesseffector", "roundness"),
        ].into_iter().enumerate() {
            if let Some(eff) = blob(col).and_then(parse_effector) {
                apply_effector(&mut settings, &mut responses, target, &eff, priority as u8);
            }
        }
        let thinnest = (num("brushthickness") == Some(100.0) && num("brushverticalthicknes") == Some(1.0) && !ribbon
            && num("brushusespray").is_some_and(|v| v == 0.0 || v == 1.0))
            .then(|| blob("brushthicknesseffector").and_then(random_minimum))
            .flatten()
            .filter(|&(on, least)| on == BY_CHANCE && (2..=99).contains(&least))
            .map(|(_, least)| least as f32 / 100.0);
        if let Some(least) = thinnest {
            settings.insert("roundness".into(), least);
            let even_heights = (0..16).map(|i| i as f32 / 15.0).map(|u| [u, least * u / ((1.0 - u) + least * u)]).collect();
            responses.push((3, PenInput::Random, "roundness@random", even_heights));
        }
        let of_stroke = num("brushinouttype").is_some_and(|v| v == 1.0);
        let taper_start = if num("brushusein").is_some_and(|v| v != 0.0) {
            if of_stroke { num("brushinratio").map(|v| (v / 100.0) as f32) } else { length("brushinlength", "brushinlengthunit") }
        } else { None };
        let taper_end = if num("brushuseout").is_some_and(|v| v != 0.0) {
            if of_stroke { num("brushoutratio").map(|v| (v / 100.0) as f32) } else { length("brushoutlength", "brushoutlengthunit") }
        } else { None };
        if (taper_start.is_some() || taper_end.is_some())
            && let Some((size_taper, _)) = blob("brushinouttarget").map_or(Some((1.0, 0.0)), parse_taper_targets)
            && size_taper > 0.0
        {
            if of_stroke {
                settings.insert("taper".into(), TaperMode::Proportional as u8 as f32);
                settings.insert("taper_start_share".into(), taper_start.unwrap_or(0.0).clamp(0.0, BrushTaper::MAX_PROPORTIONAL_SHARE));
                settings.insert("taper_end_share".into(), taper_end.unwrap_or(0.0).clamp(0.0, BrushTaper::MAX_PROPORTIONAL_SHARE));
            } else {
                settings.insert("taper".into(), TaperMode::Fixed as u8 as f32);
                settings.insert("taper_start_widths".into(), (taper_start.unwrap_or(0.0) / stamp_size.max(1.0)).clamp(0.0, BrushTaper::MAX_FIXED_WIDTHS));
                settings.insert("taper_end_widths".into(), (taper_end.unwrap_or(0.0) / stamp_size.max(1.0)).clamp(0.0, BrushTaper::MAX_FIXED_WIDTHS));
            }
            settings.insert("taper_pointiness".into(), size_taper.clamp(0.0, 1.0));
        } else if (num("brushusein") == Some(0.0) && num("brushuseout") == Some(0.0))
            || ([num("brushusein"), num("brushuseout")].contains(&Some(1.0)) && blob("brushinouttarget").is_some_and(ends_select_nothing))
        {
            settings.insert("taper".into(), TaperMode::Off as u8 as f32);
        }
        if num("brushusespray") == Some(0.0)
            && settings.get("taper") == Some(&(TaperMode::Off as u8 as f32))
            && let Some((_, least)) = blob("brushsizeeffector").and_then(random_minimum).filter(|&(on, least)| on & BY_CHANCE != 0 && (0..100).contains(&least))
        {
            settings.remove("size_jitter");
            settings.insert("size@random".into(), 1.0 - least as f32 / 100.0);
        }
        let random_floor = |column: &str, off_means_full: bool, allowed: std::ops::RangeInclusive<i32>| {
            blob(column).and_then(random_minimum).and_then(|(on, least)| match on {
                0 if off_means_full => Some(100.0),
                BY_CHANCE if allowed.contains(&least) => Some(f64::from(least)),
                _ => None,
            })
        };
        let separate_particles = (num("brushusespray") == Some(1.0) && num("brushribbon") == Some(0.0)
            && settings.get("taper") == Some(&(TaperMode::Off as u8 as f32))
            && num("brushspraysizesyncbrushsize").is_none_or(|v| v == 0.0)
            && ["brushsizeunit", "brushspraysizeunit", "brushautointervaltype", "brushsprayusefixedpoint", "brushadjustflowbyinterval"].into_iter().all(|k| num(k) == Some(0.0)))
            .then(|| {
                let pixels = |column: &str| num(column).filter(|v| (0.5..=2048.0).contains(v));
                let (width, particle) = (pixels("brushsize")?, pixels("brushspraysize")?);
                let (smallest, narrowest) = (random_floor("brushspraysizeeffector", false, 1..=99)?, random_floor("brushsizeeffector", true, 0..=100)?);
                let interval = num("brushinterval")?;
                let span = particle * (100.0 + smallest);
                let size = span / 200.0;
                let (reach, swing, spacing) = (100.0 * width / span, width * (100.0 - narrowest) / span, 2.0 * interval / (100.0 + smallest));
                (size >= 0.5 && [interval / 100.0, spacing].iter().all(|v| (0.005..=10.0).contains(v)) && reach <= f64::from(MAX_BRUSH_SCATTER_DIAMETERS) && swing <= 2.0)
                    .then(|| [size, (100.0 - smallest) / (100.0 + smallest), spacing, width * narrowest / span, swing / 2.0].map(|v| v as f32))
            })
            .flatten();
        if let Some([size, jitter, spacing, across, swing]) = separate_particles {
            settings.insert("size".into(), size);
            settings.insert("size_jitter".into(), jitter);
            settings.insert("spacing".into(), spacing);
            settings.remove("scatter_along");
            settings.insert("scatter_across".into(), across);
            if swing > 0.0 {
                settings.insert("scatter_across@random".into(), swing);
            }
        }
        let darkens_once = num("brushblendpatternbydarken") == Some(1.0)
            && num("brushusepatternimage") == Some(1.0)
            && matches!(tip, SavedBrushTip::Image { .. } | SavedBrushTip::Images { .. })
            && ["compositemode", "brushusevectoreraser", "brusherasealllayer", "brushusewatercolor", "brushusewateredge", "brushusespray", "brushribbon"].into_iter().all(|k| num(k) == Some(0.0))
            && ["brushusewatercolor2", "usedualbrush", "brushchangepatterncolor"].into_iter().all(|k| num(k).is_none_or(|v| v == 0.0))
            && !["stamp_hue_jitter", "stamp_secondary_jitter"].into_iter().any(|k| settings.get(k).is_some_and(|v| *v != 0.0));
        if darkens_once {
            settings.insert("overlap".into(), BrushAccumulation::Max as u8 as f32);
        }
        if num("brushusewatercolor").is_some_and(|v| v != 0.0) {
            let amt = num("brushmixcolor").map_or(0.5, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
            let ext = num("brushmixcolorextension").map_or(0.5, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
            settings.insert("dilution".into(), (1.0 - amt).clamp(0.0, 1.0));
            settings.insert("charge".into(), amt);
            if ext > 0.0 {
                settings.insert("pull".into(), ext);
            }
            if num("brushwatercolor").is_some_and(|v| v == 1.0) {
                let blur = num("brushblur").map_or(0.3, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
                if blur > 0.0 {
                    settings.insert("blur".into(), blur);
                }
            }
            let mix_space = if num("brushcolormixingmode").is_some_and(|v| v == 1.0)
                || num("brushlmslinearity").is_some_and(|v| v > 0.0)
            {
                layer_core::ColorMixSpace::Paint
            } else {
                layer_core::ColorMixSpace::Classic
            };
            settings.insert("color_mixing".into(), f32::from(mix_space as u8));
        }
        let mut texture = None;
        if let Some(tex_blob) = blob("textureimage") && let Some(tex_key) = pattern_keys(tex_blob).into_iter().next() {
            let loaded = lookup_cached(&mut tex_cache, &tex_key, || -> Result<_, BrushImportRefusal> {
                let Some(mats) = materials.as_ref() else { return Ok(None); };
                let found = material_ink(mats, &tex_key, budget.max_bytes.saturating_sub(budget.used_bytes), cancelled);
                check_cancelled(cancelled)?;
                let Some((w, h, pixels, own_size, is_thumb)) = found else { return Ok(None); };
                let asset = store_texture_asset(w, h, &pixels, &mut assets, budget)?;
                Ok(Some((asset, texture_scale_factor(own_size.unwrap_or((w, h)), paper_extent(w, h)), is_thumb)))
            })?.cloned();
            if let Some((asset, own_scale, is_thumb)) = loaded {
                any_thumb_tip |= is_thumb;
                texture = Some(SavedBrushTexture::Image { asset });
                let em = num("texturestressdensity").is_some_and(|v| v != 0.0);
                let density = num("texturedensity").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / 100.0) as f32);
                settings.insert("grain_depth".into(), (density * if em { 2.0 } else { 1.0 }).clamp(0.0, 1.0));
                let scale = num("texturescale2").filter(|v| *v > 0.0).map_or(1.0, |v| (v / 100.0) as f32);
                settings.insert("grain_scale".into(), (scale * own_scale).clamp(0.05, 16.0));
                if num("texturereversedensity").is_some_and(|v| v != 0.0) { settings.insert("grain_invert".into(), 1.0); }
                let mode = csp_grain_mode(num("texturecompositemode").map_or(0, |v| v as i64));
                settings.insert("grain_mode".into(), mode as u8 as f32);
                let placement = if num("textureforplot").is_some_and(|v| v != 0.0) { GrainPlacement::CanvasFixed } else { GrainPlacement::PerStroke };
                settings.insert("grain_placement".into(), placement as u8 as f32);
                if let Some(rot) = num("texturerotate") {
                    settings.insert("grain_rotation".into(), normalize_angle_radians((rot as f32).to_radians()));
                }
                if let Some(br) = num("texturebrightness").filter(|v| (-100.0..=100.0).contains(v)) {
                    settings.insert("grain_brightness".into(), (br / 100.0) as f32);
                }
                if let Some(ct) = num("texturecontrast").filter(|v| (-100.0..=100.0).contains(v)) {
                    settings.insert("grain_contrast".into(), (ct / 100.0) as f32);
                }
                if let Some(eff) = blob("texturedensityeffector").and_then(parse_effector) {
                    apply_effector(&mut settings, &mut responses, "grain_depth", &eff, 5);
                }
            } else {
                missing_materials += 1;
            }
        }
        responses.sort_by_key(|response| response.0);
        let curves = [PenInput::Pressure, PenInput::Tilt, PenInput::Speed, PenInput::Random].into_iter()
            .flat_map(|input| {
                let shared = (input == PenInput::Random).then_some(LINEAR_CURVE.as_slice());
                input_curves(input, shared, responses.iter().filter(|r| r.1 == input).map(|r| (r.2, r.3.as_slice())))
            })
            .collect();
        let set = ensure_folder_set(&folder_path, &mut manifest.sets, &mut sets_by_path);
        budget.charge_brushes(1)?;
        manifest.brushes.push(PackBrush {
            uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: name.to_string(), set, settings, colors: BTreeMap::new(), curves,
            tip: Some(tip), second_tip: None, texture, brush_type: None, meta: None,
        });
    }

    if skipped_non_brush > 0 {
        push_note(&mut notes, BrushImportNote::SutSkippedNonBrushes { count: skipped_non_brush });
    }
    if missing_materials > 0 {
        push_note(&mut notes, BrushImportNote::SutMissingMaterials);
    }
    if used_default_mm_ppi {
        push_note(&mut notes, BrushImportNote::SutPhysicalSizeDefaultPpi);
    }
    if any_thumb_tip {
        push_note(&mut notes, BrushImportNote::SutPreviewTips);
    }
    if any_downsampled {
        push_note(&mut notes, BrushImportNote::TipsScaledDown);
    }
    if truncated {
        push_note(&mut notes, BrushImportNote::SutBrushLimit { limit: MOST_BRUSHES });
    }
    if manifest.brushes.is_empty() {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }
    finalize_pack(&mut manifest, &assets);
    manifest.validate().map_err(manifest_refusal)?;
    Ok(ReadBrushArchive { manifest, assets, notes })
}
