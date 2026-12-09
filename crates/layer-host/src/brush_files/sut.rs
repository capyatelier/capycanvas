use super::sqlite::{self, Table, Value};
use super::{
    BrushJobBudget, ReadBrushArchive, check_cancelled, ensure_folder_set, finalize_pack_assets,
    normalize_angle_radians, push_note, stamp_brush_base, store_texture_asset, store_tip_asset,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::authored::PortableId;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::{
    BrushTaper, BrushTipOrder, DefaultBrushPreset, GrainBlendMode, GrainPlacement,
    MAX_BRUSH_SCATTER_DIAMETERS, MAX_BRUSH_STAMP_COUNT, MAX_BRUSH_TIP_IMAGES, TaperMode,
};
use layer_ui::brush_library::SET_NAME_LIMIT;
use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef};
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
    let p_curve = (p_bytes > 0).then(|| parse_curve(blob, head, p_bytes)).flatten();
    let t_curve = head.checked_add(p_bytes)
        .filter(|_| t_bytes > 0 && (p_bytes == 0 || p_curve.is_some()))
        .and_then(|at| parse_curve(blob, at, t_bytes));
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

fn parse_curve(blob: &[u8], at: usize, bytes: usize) -> Option<Vec<(f32, f32)>> {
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
        pts.push((x.clamp(0.0, 1.0) as f32, y.clamp(0.0, 1.0) as f32));
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|later, earlier| (later.0 - earlier.0).abs() < 1e-5);
    (pts.len() >= 2).then_some(pts)
}

fn normalize_capy_curve(points: &[(f32, f32)]) -> Option<Vec<[f32; 2]>> {
    if points.len() < 2 { return None; }
    let mut out: Vec<[f32; 2]> = points.iter().map(|&(x, y)| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]).collect();
    if out.first().is_some_and(|p| p[0] > 0.0) { out.insert(0, [0.0, out[0][1]]); }
    if out.last().is_some_and(|p| p[0] < 1.0) { let y = out[out.len() - 1][1]; out.push([1.0, y]); }
    out.dedup_by(|later, earlier| (later[0] - earlier[0]).abs() < 1e-4);
    if out.len() > 32 {
        let last = *out.last()?;
        let step = (out.len() - 1) as f32 / 31.0;
        let mut sampled: Vec<[f32; 2]> = (0..31).map(|i| out[(i as f32 * step).round() as usize]).collect();
        sampled.push(last);
        out = sampled;
    }
    if out.len() < 2 { return None; }
    out[0][0] = 0.0;
    let last_idx = out.len() - 1;
    out[last_idx][0] = 1.0;
    let is_linear = out.len() == 2 && out[0] == [0.0, 0.0] && out[1] == [1.0, 1.0];
    (!is_linear && out.windows(2).all(|w| w[0][0] < w[1][0])).then_some(out)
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
                if s.contains(":data:") && seen.insert(s.clone()) {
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

type MaterialPng = (Vec<u8>, Option<(u32, u32)>, bool);
type TipCacheEntry = (String, u32, u32, bool);
type TexCacheEntry = (String, u32, Option<u32>, bool);

fn material_png(table: &Table, key: &str) -> Option<MaterialPng> {
    let blobs: Vec<&[u8]> = table.rows.iter()
        .filter(|r| r.iter().any(|v| v.as_text().is_some_and(|t| t.contains(key))))
        .flat_map(|r| r.iter().filter_map(Value::as_blob))
        .collect();
    if blobs.is_empty() { return None; }
    let (mut thumb, mut layer_size) = (None, None);
    for files in blobs.iter().filter_map(|b| tar_files(b)) {
        for (name, file) in files {
            if thumb.is_none() && name.ends_with(b".png") && file.starts_with(&PNG_MAGIC) {
                thumb = Some(file.to_vec());
            } else if name.ends_with(b".layer") {
                layer_size = layer_size.or_else(|| png_size(file));
            }
        }
    }
    if let Some(png) = thumb {
        let is_thumb = layer_size.is_some() || png_size(&png).is_some_and(|(w, h)| w.max(h) <= 300);
        return Some((png, layer_size, is_thumb));
    }
    let mut found: Vec<(u64, &[u8])> = blobs.into_iter().flat_map(scan_pngs).take(MOST_PNGS).collect();
    found.sort_by_key(|(area, _)| std::cmp::Reverse(*area));
    let png = found.first()?.1.to_vec();
    Some((png, layer_size, false))
}

fn decode_csp_ink(png: &[u8], cancelled: &AtomicBool) -> Option<(u32, u32, Vec<u8>)> {
    let limits = DecodeLimits { source_bytes: 32 << 20, codec_bytes: 64 << 20, dimension: 4096 };
    let source = read_photo_detailed_with_cancel(Cursor::new(png), limits, cancelled).ok()?.source;
    let [w, h] = source.extent;
    if w == 0 || h == 0 || source.interpretation.channels == SourceChannels::Cmyk { return None; }
    let channels = source.interpretation.channels.count();
    let depth = source.interpretation.depth;
    let mut rows = source.rows();
    let mut buf = vec![0u8; source.row_bytes()];
    let mut dark = Vec::with_capacity((w as usize).saturating_mul(h as usize));
    let mut cover = Vec::with_capacity((w as usize).saturating_mul(h as usize));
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
                3 => ((at_u8(base) * 299 + at_u8(base + 1) * 587 + at_u8(base + 2) * 114) / 1000, 255),
                _ => ((at_u8(base) * 299 + at_u8(base + 1) * 587 + at_u8(base + 2) * 114) / 1000, at_u8(base + 3)),
            };
            dark.push(((255 - grey.min(255)) * alpha.min(255) / 255) as u8);
            cover.push(alpha.min(255) as u8);
        }
    }
    let sum = |v: &[u8]| v.iter().map(|&x| u64::from(x)).sum::<u64>();
    let pixels = if sum(&dark) * 50 < sum(&cover) { cover } else { dark };
    pixels.iter().any(|&v| v > 0).then_some((w, h, pixels))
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

fn apply_effector(
    settings: &mut BTreeMap<String, f32>,
    curves: &mut BTreeMap<PenInput, Vec<[f32; 2]>>,
    base: &str,
    eff: &Effector,
    capture_curve: bool,
) {
    if let Some(p) = &eff.pressure {
        settings.insert(format!("{base}@pressure"), (1.0 - p.least).clamp(0.0, 1.0));
        if capture_curve && !curves.contains_key(&PenInput::Pressure)
            && let Some(pts) = normalize_capy_curve(&p.points)
        {
            curves.insert(PenInput::Pressure, pts);
        }
    }
    if let Some(t) = &eff.tilt {
        settings.insert(format!("{base}@tilt"), (1.0 - t.least).clamp(0.0, 1.0));
        if capture_curve && !curves.contains_key(&PenInput::Tilt)
            && let Some(pts) = normalize_capy_curve(&t.points)
        {
            curves.insert(PenInput::Tilt, pts);
        }
    }
    if let Some(s) = eff.speed {
        settings.insert(format!("{base}@speed"), (1.0 - s).clamp(0.0, 1.0));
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
) -> Result<ReadBrushArchive, String> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    budget.charge_bytes(bytes.len() as u64)?;
    let db = sqlite::open(bytes).ok_or("Not a readable Clip Studio brush database")?;
    let nodes = db.table("Node").ok_or("Clip Studio brush file is missing its Node table")?;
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
        let mut curves = BTreeMap::new();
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
        let brush_size = length("brushsize", "brushsizeunit").unwrap_or(24.0).clamp(0.5, 2048.0);
        settings.insert("size".into(), brush_size);
        if let Some(op) = num("opacity").filter(|v| (0.0..=100.0).contains(v)) {
            settings.insert("opacity".into(), (op / 100.0) as f32);
        }
        if let Some(fl) = num("brushflow").filter(|v| (0.0..=100.0).contains(v)) {
            settings.insert("flow".into(), (fl / 100.0) as f32);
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
                    let hit = lookup_cached(&mut tip_cache, key, || -> Result<_, String> {
                        let Some(mats) = materials.as_ref() else { return Ok(None); };
                        let Some((png, _, is_thumb)) = material_png(mats, key) else { return Ok(None); };
                        let Some((w, h, pixels)) = decode_csp_ink(&png, cancelled) else { return Ok(None); };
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
        let raw_angle = num("brushrotation").map_or(0.0, |v| (v as f32).to_radians());
        let adj_angle = raw_angle - if follows { FRAC_PI_2 } else { 0.0 };
        settings.insert("angle".into(), normalize_angle_radians(adj_angle));
        if turns & TURNS_AT_RANDOM != 0 {
            let rand = num("brushrotationrandomscale").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / 100.0) as f32);
            settings.insert("rotation_jitter".into(), rand);
        }
        let fixed_interval = num("brushautointervaltype").is_none_or(|v| v == 0.0);
        if ribbon && let Some((w, h)) = tip_dims {
            let (c, s) = (adj_angle.cos().abs(), adj_angle.sin().abs());
            let sp = ((c * w as f32 + s * h as f32) / w.max(h).max(1) as f32).clamp(0.005, 10.0);
            settings.insert("spacing".into(), sp);
        } else if fixed_interval && let Some(iv) = num("brushinterval").filter(|v| *v > 0.0) {
            settings.insert("spacing".into(), ((iv / 100.0) as f32).clamp(0.005, 10.0));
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
                apply_effector(&mut settings, &mut curves, "count", &eff, false);
            }
        }
        for (col, target, capture) in [
            ("brushsizeeffector", "size", true),
            ("brushopacityeffector", "opacity", true),
            ("brushfloweffector", "flow", true),
            ("brushthicknesseffector", "roundness", false),
        ] {
            if let Some(eff) = blob(col).and_then(parse_effector) {
                apply_effector(&mut settings, &mut curves, target, &eff, capture);
            }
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
                settings.insert("taper_start_widths".into(), (taper_start.unwrap_or(0.0) / brush_size.max(1.0)).clamp(0.0, BrushTaper::MAX_FIXED_WIDTHS));
                settings.insert("taper_end_widths".into(), (taper_end.unwrap_or(0.0) / brush_size.max(1.0)).clamp(0.0, BrushTaper::MAX_FIXED_WIDTHS));
            }
            settings.insert("taper_pointiness".into(), size_taper.clamp(0.0, 1.0));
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
            if num("brushcolormixingmode").is_some_and(|v| v == 1.0)
                || num("brushlmslinearity").is_some_and(|v| v > 0.0)
            {
                settings.insert(
                    "color_mixing".into(),
                    f32::from(layer_core::ColorMixSpace::Paint as u8),
                );
            }
        }
        let mut texture = None;
        if let Some(tex_blob) = blob("textureimage") && let Some(tex_key) = pattern_keys(tex_blob).into_iter().next() {
            let loaded = lookup_cached(&mut tex_cache, &tex_key, || -> Result<_, String> {
                let Some(mats) = materials.as_ref() else { return Ok(None); };
                let Some((png, layer_size, is_thumb)) = material_png(mats, &tex_key) else { return Ok(None); };
                let Some((w, h, pixels)) = decode_csp_ink(&png, cancelled) else { return Ok(None); };
                let asset = store_texture_asset(w, h, &pixels, &mut assets, budget)?;
                Ok(Some((asset, w, layer_size.map(|(lw, _)| lw), is_thumb)))
            })?.cloned();
            if let Some((asset, w, own_w, is_thumb)) = loaded {
                any_thumb_tip |= is_thumb;
                texture = Some(SavedBrushTexture::Image { asset });
                let em = num("texturestressdensity").is_some_and(|v| v != 0.0);
                let density = num("texturedensity").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / 100.0) as f32);
                settings.insert("grain_depth".into(), (density * if em { 2.0 } else { 1.0 }).clamp(0.0, 1.0));
                let own_scale = own_w.filter(|&ow| ow > 0).map_or(1.0, |ow| ow as f32 / w.max(1) as f32);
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
                    apply_effector(&mut settings, &mut curves, "grain_depth", &eff, false);
                }
            } else {
                missing_materials += 1;
            }
        }
        let set = ensure_folder_set(&folder_path, &mut manifest.sets, &mut sets_by_path);
        budget.charge_brushes(1)?;
        manifest.brushes.push(PackBrush {
            uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: name.to_string(), set, settings, colors: BTreeMap::new(), curves,
            tip: Some(tip), texture, brush_type: None, meta: None,
        });
    }

    if skipped_non_brush > 0 {
        push_note(&mut notes, format!("Skipped {skipped_non_brush} non-brush subtool(s) in this Clip Studio file."));
    }
    if missing_materials > 0 {
        push_note(&mut notes, "Some referenced Clip Studio materials weren't included; round tips or plain strokes stand in.");
    }
    if used_default_mm_ppi {
        push_note(&mut notes, "Physical millimeter sizes were converted at 350 PPI.");
    }
    if any_thumb_tip {
        push_note(&mut notes, "Brush tips use thumbnail previews from the Clip Studio file.");
    }
    if any_downsampled {
        push_note(&mut notes, "Tips larger than 512 px were downsampled while keeping each brush's size.");
    }
    if truncated {
        push_note(&mut notes, format!("Only the first {MOST_BRUSHES} brushes in this Clip Studio file were imported."));
    }
    if manifest.brushes.is_empty() {
        return Err("This Clip Studio file holds no importable brushes".into());
    }
    finalize_pack_assets(&mut manifest, &assets);
    manifest.validate().map_err(|e| e.to_string())?;
    Ok(ReadBrushArchive { manifest, assets, notes })
}
