use super::sqlite::{self, Table, Value};
use super::{
    Assets, BrushJobBudget, FALLING_CURVE, GrainLevels, LINEAR_CURVE, PictureNames, ReadBrushArchive, ReadBrushes, box_resize_gray, check_cancelled, ensure_folder_set,
    finish_import, imported_brush, input_curves, largest_brush_size, lossless_png, named, normalize_angle_radians, normalize_capy_curve, push_note, stamp_brush_base,
    FLATTEST_TIP, flatten_aspect_rules, sampled_effect,
    paper_extent, store_texture_asset, store_texture_picture_asset, store_tip_asset, store_tip_picture_asset, texture_scale_factor, values,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::package::archive::crc32;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::recipe::{Curve, Effect, How, Input, Response, Rule, When};
use layer_core::tip_masks::{
    MAX_COLOR_STRIP_TEXELS, MAX_STORED_TIP_SIDE, MAX_TIP_SIDE, PictureKind, TipPicture,
    alpha_plane, resample_picture,
};
use layer_core::{
    BrushAccumulation, BrushBlendMode, BrushTaper, BrushTipOrder, BrushWetMix, GrainBlendMode, GrainPlacement,
    MAX_BRUSH_SCATTER_DIAMETERS, MAX_BRUSH_STAMP_COUNT, MAX_BRUSH_TIP_IMAGES, PictureColor, TaperMode, WetTransparency,
};
use layer_psd::clip::container::parse_exta_blocks;
use layer_psd::clip::strokes::curve_at;
use layer_psd::clip::tiles::{OffscreenAttr, Packing, TILE_SIDE, decode_clip_tiles, packing, parse_offscreen_attribute};
use layer_ui::brush_library::SET_NAME_LIMIT;
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, PackBrush,
};
use layer_ui::{PenInput, SavedBrushTexture, SavedBrushTip};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

const PNG_CANDIDATES: usize = 32;
const TAR_ENTRIES_PER_ARCHIVE: usize = 64;
const CURVE_POINT_LIMIT: u32 = 64;
const TAPER_TARGET_LIMIT: u32 = 64;
const SIZE_TAPER_TARGET: u32 = 1001;
const MAX_FOLDER_DEPTH: usize = 32;
const MAX_KEY_LEN: usize = 512;
const DEFAULT_CSP_PPI: f64 = 350.0;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const C2F_MAGIC: [u8; 8] = [0x89, b'C', b'2', b'F', 0x0D, 0x0A, 0x1A, 0x0A];
const MATERIAL_SCRATCH: u64 = 1 << 20;
const PALE_INK_RATIO: u64 = 50;
const RIBBON_BAR: (u32, u32) = (32, 256);
const LARGE_TIP_COUNT_LIMIT: usize = 4;
const RIBBON_SPACING: f32 = 0.02;
const CONTINUOUS_PLOT_RATE_HZ: f32 = 100.0;
const SHORTEST_STRIP: f64 = 0.25;
const STRAIGHT_RESPONSE: [(f32, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

struct Reader<'a> { rest: &'a [u8] }

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self { Self { rest: bytes } }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(len)?;
        self.rest = tail;
        Some(head)
    }

    fn words<const WORDS: usize>(&mut self) -> Option<[u32; WORDS]> {
        let (words, _) = self.take(4 * WORDS)?.as_chunks::<4>();
        Some(std::array::from_fn(|i| u32::from_be_bytes(words[i])))
    }
}

#[derive(Clone, Copy)]
enum Dynamic { Pressure, Tilt, Motion, Random }

impl Dynamic {
    fn bit(self) -> u32 { 0x10 << self as u32 }

    fn drives(self, bits: i64) -> bool { bits & i64::from(self.bit()) != 0 }
}

struct Effector { drivers: u32, floors: [i32; 4], tilt_max: i32, curves: [Option<Vec<(f32, f32)>>; 2] }

impl Effector {
    fn read(blob: &[u8]) -> Option<Self> {
        let [size, _, drivers, pressure, tilt, motion, random, _, pressure_curve, tilt_curve] = Reader::new(blob).words()?;
        let size = size as usize;
        if !matches!(size, 40 | 44 | 48) || size > blob.len() { return None; }
        let tilt_max = if size >= 44 {
            Reader::new(&blob[40..]).words::<1>().map_or(100, |[word]| word as i32)
        } else {
            100
        };
        let mut curves = [None, None];
        let mut records = Reader::new(&blob[size..]);
        for (dynamic, length) in [(Dynamic::Pressure, pressure_curve), (Dynamic::Tilt, tilt_curve)] {
            if length == 0 { continue; }
            let shaped = records.take(length as usize).and_then(curve_record).and_then(|raw| match dynamic {
                Dynamic::Pressure => bent_curve(&raw).or_else(|| tidy_curve(raw)),
                _ => tidy_curve(raw),
            });
            let Some(points) = shaped else { break };
            curves[dynamic as usize] = Some(points);
        }
        Some(Self { drivers, floors: [pressure, tilt, motion, random].map(|floor| floor as i32), tilt_max, curves })
    }

    fn floor(&self, dynamic: Dynamic) -> Option<f32> {
        dynamic.drives(self.drivers.into()).then(|| self.floors[dynamic as usize].clamp(0, 100) as f32 / 100.0)
    }

    fn tilt(&self, base: &'static str) -> Option<TiltRule> {
        Dynamic::Tilt.drives(self.drivers.into()).then(|| TiltRule {
            base,
            least_pct: self.floors[Dynamic::Tilt as usize].clamp(0, 100),
            most_pct: self.tilt_max.clamp(0, 10000),
            curve: self.curves[Dynamic::Tilt as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE).to_vec(),
        })
    }

    fn only_pressure(&self) -> bool { self.drivers & !Dynamic::Pressure.bit() == 0 }

    fn under_pressure(&self) -> Option<Vec<(f32, f32)>> {
        let floor = self.floor(Dynamic::Pressure).filter(|floor| *floor < 1.0)?;
        let drawn = self.curves[Dynamic::Pressure as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE);
        let line = |x: f32| (x, drawn[0].1 + (drawn[drawn.len() - 1].1 - drawn[0].1) * x);
        let drawn = if drawn.len() > 2 { drawn.to_vec() } else { (0..16).map(|i| line(i as f32 / 15.0)).collect() };
        Some(drawn.into_iter().map(|(x, y)| (x, floor + (1.0 - floor) * y)).collect())
    }

    fn random_floor_alone(&self) -> Option<i32> { (self.drivers == Dynamic::Random.bit()).then_some(self.floors[Dynamic::Random as usize]) }
}

fn curve_record(record: &[u8]) -> Option<Vec<(f64, f64)>> {
    let mut fields = Reader::new(record);
    let [12, count @ 2..=CURVE_POINT_LIMIT, 16] = fields.words()? else { return None };
    let (values, []) = fields.rest.as_chunks::<8>() else { return None };
    let (points, []) = values.as_chunks::<2>() else { return None };
    if points.len() != count as usize { return None; }
    points.iter().map(|&[x, y]| {
        let (x, y) = (f64::from_be_bytes(x), f64::from_be_bytes(y));
        (x.is_finite() && y.is_finite()).then_some((x, y))
    }).collect()
}

fn bent_curve(raw: &[(f64, f64)]) -> Option<Vec<(f32, f32)>> {
    let points: Vec<[f64; 2]> = raw.iter().map(|&(x, y)| [x, y]).collect();
    (points.len() > 2 && points[0][0] == 0.0 && points[points.len() - 1][0] == 1.0
        && points.windows(2).all(|pair| pair[0][0] < pair[1][0]) && points.iter().all(|point| (0.0..=1.0).contains(&point[1])))
        .then(|| (0..16).map(|i| f64::from(i) / 15.0).map(|x| (x as f32, curve_at(&points, x) as f32)).collect())
}

fn tidy_curve(raw: Vec<(f64, f64)>) -> Option<Vec<(f32, f32)>> {
    let unit = |v: f64| v.clamp(0.0, 1.0) as f32;
    let mut by_x: Vec<(f32, f32)> = raw.into_iter().map(|(x, y)| (unit(x), unit(y))).collect();
    by_x.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kept: Vec<(f32, f32)> = Vec::with_capacity(by_x.len());
    for point in by_x {
        if kept.last().is_none_or(|last| point.0 > last.0) { kept.push(point); }
    }
    (kept.len() > 1).then_some(kept)
}

struct TaperTarget { id: u32, enabled: bool, percent: u32 }

fn taper_targets(blob: &[u8]) -> Option<(u32, Vec<TaperTarget>)> {
    let [first, declared, 12] = Reader::new(blob).words()? else { return None };
    let mut records = Reader::new(blob.get(first as usize..)?);
    let targets = (0..declared.min(TAPER_TARGET_LIMIT))
        .map_while(|_| records.words().map(|[id, enabled, percent]| TaperTarget { id, enabled: enabled != 0, percent }))
        .collect();
    Some((declared, targets))
}

fn size_taper(blob: &[u8]) -> Option<f32> {
    let (_, targets) = taper_targets(blob)?;
    let strongest = targets.iter().filter(|t| t.enabled && t.id == SIZE_TAPER_TARGET).map(|t| t.percent.min(100)).max()?;
    Some(strongest as f32 / 100.0)
}

fn ends_change_nothing(blob: &[u8]) -> bool {
    taper_targets(blob).is_some_and(|(declared, targets)| (1..=TAPER_TARGET_LIMIT).contains(&declared) && targets.len() == declared as usize
        && targets.iter().any(|t| t.id == SIZE_TAPER_TARGET) && targets.iter().all(|t| !t.enabled))
}

pub(super) fn pattern_keys(blob: &[u8]) -> Vec<String> {
    let listed = listed_pattern_keys(blob);
    if listed.is_empty() { scanned_pattern_keys(blob) } else { listed }
}

fn listed_pattern_keys(blob: &[u8]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut list = Reader::new(blob);
    let Some([8, count]) = list.words() else { return keys };
    for _ in 0..(count as i32).clamp(0, MAX_BRUSH_TIP_IMAGES as i32) {
        let Some(record) = list.words().map(|[len]| len as i32).filter(|&len| len > 8).and_then(|len| list.take(len as usize - 4)) else { break };
        let mut record = Reader::new(record);
        let path_len = record.words().map_or(0, |[len]| len as i32).max(0) as usize;
        if path_len <= MAX_KEY_LEN * 2 && let Some(path) = record.take(path_len) {
            let units: Vec<u16> = path.as_chunks::<2>().0.iter().map(|&unit| u16::from_le_bytes(unit)).collect();
            let key = String::from_utf16_lossy(&units).trim_end_matches('\0').to_string();
            if key.contains(":data:") {
                keys.push(key);
                if keys.len() >= MAX_BRUSH_TIP_IMAGES { break; }
            }
        }
    }
    keys
}

fn scanned_pattern_keys(blob: &[u8]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let (units, _) = blob.as_chunks::<2>();
    for run in units.split(|unit| !matches!(unit, [b, 0] if b.is_ascii_graphic())) {
        if !(8..=MAX_KEY_LEN).contains(&run.len()) { continue; }
        let key: String = run.iter().map(|&[b, _]| char::from(b)).collect();
        if key.contains(":data:") && !keys.contains(&key) {
            keys.push(key);
            if keys.len() >= MAX_BRUSH_TIP_IMAGES { break; }
        }
    }
    keys
}

struct TarEntries<'a> { rest: &'a [u8] }

impl<'a> TarEntries<'a> {
    fn new(archive: &'a [u8]) -> Option<Self> {
        (archive.get(257..262)? == b"ustar").then_some(Self { rest: archive })
    }
}

impl<'a> Iterator for TarEntries<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (header, body) = self.rest.split_at_checked(512)?;
        let name = &header[..header[..100].iter().position(|&b| b == 0).unwrap_or(100)];
        let size = octal_field(&header[124..136])?;
        let file = body.get(..size).filter(|_| !name.is_empty())?;
        self.rest = body.get(size.next_multiple_of(512)..).unwrap_or_default();
        Some((name, file))
    }
}

fn octal_field(field: &[u8]) -> Option<usize> {
    let digits = &field[field.iter().take_while(|&&b| b == b' ').count()..];
    let digits = &digits[..digits.iter().take_while(|b| matches!(b, b'0'..=b'7')).count()];
    if digits.is_empty() { return Some(0); }
    usize::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    (0..=haystack.len().checked_sub(needle.len())?).find(|&at| haystack[at..].starts_with(needle))
}

fn png_extent(from_signature: &[u8]) -> Option<(u32, u32)> {
    Reader::new(from_signature.get(16..)?).words().map(|[w, h]| (w, h))
}

fn first_png_extent(bytes: &[u8]) -> Option<(u32, u32)> {
    png_extent(&bytes[find(bytes, PNG_SIGNATURE)?..]).filter(|&(w, h)| w.min(h) > 0)
}

struct EmbeddedPngs<'a> { rest: &'a [u8] }

impl<'a> Iterator for EmbeddedPngs<'a> {
    type Item = (u64, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let from_signature = &self.rest[find(self.rest, PNG_SIGNATURE)?..];
            let end = 16 + find(&from_signature[8..], b"IEND")?;
            let png = from_signature.get(..end)?;
            self.rest = &from_signature[end..];
            if let Some((w, h)) = png_extent(from_signature) {
                return Some((u64::from(w) * u64::from(h), png));
            }
        }
    }
}

type InkImage = (u32, u32, Vec<u8>);
type MaterialInk = (u32, u32, Vec<u8>, Option<(u32, u32)>, bool);
type MaterialPicture = (TipPicture, bool);
type ReadLayer = (Option<(u32, u32)>, Option<DecodedLayer>);
type TexCacheEntry = (String, f32, bool);
type TipCacheEntry = (String, PictureKind, bool, bool, Rc<TipPrint>);

fn layer_channels(packing: Packing) -> usize {
    match packing {
        Packing::Ink | Packing::Mask | Packing::MaskBits => 1,
        Packing::Gray | Packing::Monochrome => 2,
        Packing::Color => 4,
    }
}

fn imported_picture_color(kind: PictureKind, mixing: bool) -> Option<PictureColor> {
    match (kind, mixing) {
        (PictureKind::Gray, _) => None,
        (_, true) => Some(PictureColor::Main),
        (PictureKind::GrayAlpha, false) => Some(PictureColor::SecondColor),
        (PictureKind::Rgba, false) => Some(PictureColor::Picture),
    }
}

struct DecodedLayer {
    packing: Packing,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl DecodedLayer {
    fn has_alpha(&self) -> bool {
        match layer_channels(self.packing) {
            1 => self.pixels.iter().any(|&a| a > 0),
            2 => self.pixels.as_chunks::<2>().0.iter().any(|px| px[1] > 0),
            _ => self.pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
        }
    }

    fn into_ink(self) -> Option<InkImage> {
        let (w, h) = (self.width, self.height);
        match self.packing {
            Packing::Ink | Packing::Mask | Packing::MaskBits => self.has_alpha().then_some((w, h, self.pixels)),
            Packing::Gray | Packing::Monochrome => Ink(self.pixels.as_chunks::<2>().0.to_vec()).finish(w, h),
            Packing::Color => {
                let pairs = self.pixels.as_chunks::<4>().0.iter()
                    .map(|&[r, g, b, a]| [luma(r.into(), g.into(), b.into()) as u8, a])
                    .collect();
                Ink(pairs).finish(w, h)
            }
        }
    }

    fn into_tip_picture(self) -> Option<TipPicture> {
        if !self.has_alpha() { return None; }
        match self.packing {
            Packing::Ink => Some(TipPicture { kind: PictureKind::Gray, width: self.width, height: self.height, pixels: self.pixels }),
            Packing::Gray => Some(TipPicture { kind: PictureKind::GrayAlpha, width: self.width, height: self.height, pixels: self.pixels }),
            Packing::Color => Some(TipPicture { kind: PictureKind::Rgba, width: self.width, height: self.height, pixels: self.pixels }),
            Packing::Monochrome | Packing::Mask | Packing::MaskBits => {
                self.into_ink().map(|(width, height, pixels)| TipPicture { kind: PictureKind::Gray, width, height, pixels })
            }
        }
    }

    fn into_original_png(self) -> Option<Vec<u8>> {
        if !self.has_alpha() { return None; }
        match self.packing {
            Packing::Color => lossless_png([self.width, self.height], SourceChannels::Rgba, SampleDepth::U8, &self.pixels),
            Packing::Gray | Packing::Monochrome => {
                lossless_png([self.width, self.height], SourceChannels::GrayAlpha, SampleDepth::U8, &self.pixels)
            }
            Packing::Ink | Packing::Mask | Packing::MaskBits => {
                let gray: Vec<u8> = self.pixels.iter().flat_map(|&alpha| [0, alpha]).collect();
                lossless_png([self.width, self.height], SourceChannels::GrayAlpha, SampleDepth::U8, &gray)
            }
        }
    }
}

fn picture_to_one_ink(pic: &TipPicture) -> Option<InkImage> {
    let packing = match pic.kind {
        PictureKind::Gray => return Some((pic.width, pic.height, pic.pixels.clone())),
        PictureKind::GrayAlpha => Packing::Gray,
        PictureKind::Rgba => Packing::Color,
    };
    DecodedLayer { packing, width: pic.width, height: pic.height, pixels: pic.pixels.clone() }.into_ink()
}

fn material_blobs<'t>(table: &'t Table, key: &str) -> Vec<&'t [u8]> {
    if let (Some(path), Some(data)) = (table.col("OriginalPath"), table.col("FileData")) {
        let own: Vec<&[u8]> = table.rows.iter()
            .filter(|row| row.get(path).and_then(Value::as_text) == Some(key))
            .filter_map(|row| row.get(data).and_then(Value::as_blob))
            .collect();
        if !own.is_empty() { return own; }
    }
    let mentions_key = |row: &&Vec<Value>| row.iter().filter_map(Value::as_text).any(|text| text.contains(key));
    table.rows.iter().filter(mentions_key).flat_map(|row| row.iter().filter_map(Value::as_blob)).collect()
}

struct Material<'t> { blobs: Vec<&'t [u8]>, files: Vec<(&'t [u8], &'t [u8])> }

impl<'t> Material<'t> {
    fn find(table: &'t Table, key: &str) -> Self {
        let blobs = material_blobs(table, key);
        let files = blobs.iter().filter_map(|blob| TarEntries::new(blob)).flat_map(|archive| archive.take(TAR_ENTRIES_PER_ARCHIVE)).collect();
        Self { blobs, files }
    }

    fn layers(&self) -> impl Iterator<Item = &'t [u8]> { self.files.iter().filter(|(name, _)| name.ends_with(b".layer")).map(|(_, layer)| *layer) }

    fn png(&self, layer_size: Option<(u32, u32)>) -> Option<(&'t [u8], bool)> {
        let preview = self.files.iter().find(|(name, file)| name.ends_with(b".png") && file.starts_with(PNG_SIGNATURE));
        if let Some(&(_, png)) = preview { return Some((png, layer_size.is_some() || first_png_extent(png).is_some_and(|(w, h)| w.max(h) <= 300))); }
        let candidates = self.blobs.iter().flat_map(|blob| EmbeddedPngs { rest: blob }).take(PNG_CANDIDATES);
        Some((candidates.min_by_key(|&(area, _)| std::cmp::Reverse(area))?.1, false))
    }

    fn ink(&self, headroom: u64, full_headroom: u64, cancelled: &AtomicBool) -> Result<Option<MaterialInk>, BrushImportRefusal> {
        let mut layer_size = None;
        for layer in self.layers() {
            let (extent, decoded) = layer_pixels(layer, headroom, full_headroom, cancelled)?;
            if let Some((w, h, pixels)) = decoded.and_then(DecodedLayer::into_ink) {
                return Ok(Some((w, h, pixels, Some((w, h)), false)));
            }
            layer_size = layer_size.or(extent).or_else(|| first_png_extent(layer));
        }
        let Some((png, is_thumb)) = self.png(layer_size) else { return Ok(None); };
        let Some((w, h, pixels)) = decode_csp_ink(png, headroom, full_headroom, cancelled)? else { return Ok(None); };
        Ok(Some((w, h, pixels, layer_size, is_thumb)))
    }

    fn tip_picture(&self, headroom: u64, full_headroom: u64, cancelled: &AtomicBool) -> Result<Option<MaterialPicture>, BrushImportRefusal> {
        let mut layer_size = None;
        for layer in self.layers() {
            let (extent, decoded) = layer_pixels(layer, headroom, full_headroom, cancelled)?;
            if let Some(picture) = decoded.and_then(DecodedLayer::into_tip_picture) {
                return Ok(Some((picture, false)));
            }
            layer_size = layer_size.or(extent).or_else(|| first_png_extent(layer));
        }
        let Some((png, is_thumb)) = self.png(layer_size) else { return Ok(None); };
        let Some((width, height, pixels)) = decode_csp_ink(png, headroom, full_headroom, cancelled)? else { return Ok(None); };
        Ok(Some((TipPicture { kind: PictureKind::Gray, width, height, pixels }, is_thumb)))
    }

    fn original(&self, headroom: u64, cancelled: &AtomicBool) -> Option<(Vec<u8>, bool)> {
        let layer = self.layers().find_map(|layer| {
            layer_pixels(layer, headroom, headroom, cancelled).ok()?.1?.into_original_png()
        });
        layer.map(|png| (png, true)).or_else(|| Some((self.png(None)?.0.to_vec(), self.layers().next().is_none())))
    }
}

fn material_ink(table: &Table, key: &str, headroom: u64, full_headroom: u64, cancelled: &AtomicBool) -> Result<Option<MaterialInk>, BrushImportRefusal> {
    Material::find(table, key).ink(headroom, full_headroom, cancelled)
}

fn material_tip_picture(table: &Table, key: &str, headroom: u64, full_headroom: u64, cancelled: &AtomicBool) -> Result<Option<MaterialPicture>, BrushImportRefusal> {
    Material::find(table, key).tip_picture(headroom, full_headroom, cancelled)
}

fn decode_csp_ink(png: &[u8], headroom: u64, full_headroom: u64, cancelled: &AtomicBool) -> Result<Option<InkImage>, BrushImportRefusal> {
    let Some((header_w, header_h)) = first_png_extent(png) else { return Ok(None); };
    let pixels = u64::from(header_w) * u64::from(header_h);
    let working = (png.len() as u64).saturating_add(MATERIAL_SCRATCH);
    let Some(need) = pixels.checked_mul(size_of::<[u8; 2]>() as u64 + 1).and_then(|n| n.checked_add(working)) else {
        return Ok(None);
    };
    let fits_main = header_w.max(header_h) <= layer_core::MAX_PAPER_IMAGE_EXTENT;
    if !fits_main {
        if usize::try_from(pixels).is_err() || need > full_headroom { return Ok(None); }
        if need > headroom { return Err(BrushImportRefusal::MemoryBudget); }
    }
    let codec_bytes = if fits_main {
        64 << 20
    } else {
        usize::try_from(headroom - need).unwrap_or(usize::MAX).min(256 << 20)
    };
    let limits = DecodeLimits { source_bytes: 32 << 20, codec_bytes, dimension: layer_core::MAX_EXTENT };
    let source = match read_photo_detailed_with_cancel(Cursor::new(png), limits, cancelled) {
        Ok(decoded) => decoded.source,
        Err(msg) if !fits_main && full_headroom > headroom && (msg == layer_core::DRAWING_MEMORY_EXCEEDED || msg.contains("limit")) => {
            return Err(BrushImportRefusal::MemoryBudget);
        }
        Err(_) => return Ok(None),
    };
    let [w, h] = source.extent;
    if (w, h) != (header_w, header_h) || source.interpretation.channels == SourceChannels::Cmyk { return Ok(None); }
    let channels = source.interpretation.channels.count();
    let depth = source.interpretation.depth;
    let mut rows = source.rows();
    let mut buf = vec![0u8; source.row_bytes()];
    let mut ink = Ink(vec![[255, 0]; (w as usize).saturating_mul(h as usize)]);
    for y in 0..h {
        let Ok(()) = rows.read(y, &mut buf) else { return Ok(None); };
        let samples: Vec<u32> = match depth {
            SampleDepth::U8 => buf.iter().map(|&sample| u32::from(sample)).collect(),
            SampleDepth::U16 => buf.as_chunks::<2>().0.iter().map(|&sample| u32::from(u16::from_le_bytes(sample) >> 8)).collect(),
            _ => vec![0; buf.len()],
        };
        let row_start = y as usize * w as usize;
        for (x, pixel) in samples.chunks_exact(channels).take(w as usize).enumerate() {
            let (grey, alpha) = match *pixel {
                [grey] => (grey, 255),
                [grey, alpha] => (grey, alpha),
                [red, green, blue] => (luma(red, green, blue), 255),
                [red, green, blue, alpha, ..] => (luma(red, green, blue), alpha),
                [] => continue,
            };
            ink.set(row_start + x, grey, alpha);
        }
    }
    Ok(ink.finish(w, h))
}

fn luma(red: u32, green: u32, blue: u32) -> u32 { (299 * red + 587 * green + 114 * blue) / 1000 }

fn darkness(grey: u8, alpha: u8) -> u8 { ((255 - u32::from(grey)) * u32::from(alpha) / 255) as u8 }

struct Ink(Vec<[u8; 2]>);

impl Ink {
    fn set(&mut self, at: usize, grey: u32, alpha: u32) { self.0[at] = [grey, alpha].map(|v| v.min(255) as u8); }

    fn finish(self, w: u32, h: u32) -> Option<InkImage> {
        let (dark, covered) = self.0.iter()
            .fold((0u64, 0u64), |(dark, covered), &[g, a]| (dark + u64::from(darkness(g, a)), covered + u64::from(a)));
        if covered == 0 { return None; }
        let pale = dark * PALE_INK_RATIO < covered;
        Some((w, h, self.0.iter().map(|&[g, a]| if pale { a } else { darkness(g, a) }).collect()))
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

fn layer_pixels(
    layer: &[u8],
    headroom: u64,
    full_headroom: u64,
    cancelled: &AtomicBool,
) -> Result<ReadLayer, BrushImportRefusal> {
    let working = (layer.len() as u64).saturating_mul(3).saturating_add(MATERIAL_SCRATCH);
    if working > headroom {
        if layer.starts_with(C2F_MAGIC.as_slice()) && working <= full_headroom {
            return Err(BrushImportRefusal::MemoryBudget);
        }
        return Ok((None, None));
    }
    let Some(bytes) = c2f_database(layer) else { return Ok((None, None)); };
    let Some(db) = sqlite::open_without_header(&bytes) else { return Ok((None, None)); };
    let mut best: Option<((usize, u64), Vec<Value>)> = None;
    db.scan_leaf_rows(cancelled, |row| {
        let Some(rank) = offscreen(&row, cancelled).map(|(attr, blocks)| (blocks.iter().flatten().count(), u64::from(attr.width) * u64::from(attr.height))) else { return };
        if best.as_ref().is_none_or(|(most, _)| rank > *most) { best = Some((rank, row)); }
    });
    let Some((attr, blocks)) = best.as_ref().and_then(|(_, row)| offscreen(row, cancelled)) else { return Ok((None, None)); };
    let Some(packing) = packing(&attr, false, true) else { return Ok((Some((attr.width, attr.height)), None)); };
    let channels = layer_channels(packing);
    let pixels = u64::from(attr.width) * u64::from(attr.height);
    let need = usize::try_from(pixels.saturating_mul(channels as u64)).ok()
        .and_then(|_| pixels.checked_mul(channels as u64 + 1)?.checked_add(working));
    if need.is_none_or(|n| n > headroom) {
        if need.is_some_and(|n| n <= full_headroom) {
            return Err(BrushImportRefusal::MemoryBudget);
        }
        return Ok((Some((attr.width, attr.height)), None));
    }
    let mut image = vec![attr.default_fill; pixels as usize * channels];
    let stride = attr.width as usize;
    let decoded = decode_clip_tiles(&attr, &blocks, packing, cancelled, |x, y, cols, rows, planes| {
        let [alpha, red, green, blue] = planes else { return };
        for (row, col) in (0..rows).flat_map(|row| (0..cols).map(move |col| (row, col))) {
            let at = row * TILE_SIDE + col;
            let dst = ((y + row) * stride + x + col) * channels;
            match channels {
                1 => image[dst] = alpha[at],
                2 => {
                    image[dst] = red[at];
                    image[dst + 1] = alpha[at];
                }
                _ => {
                    image[dst] = red[at];
                    image[dst + 1] = green[at];
                    image[dst + 2] = blue[at];
                    image[dst + 3] = alpha[at];
                }
            }
        }
    });
    Ok((
        Some((attr.width, attr.height)),
        decoded.ok().map(|()| DecodedLayer { packing, width: attr.width, height: attr.height, pixels: image }),
    ))
}

fn turned_picture(
    pic: TipPicture,
    turn: f32,
    headroom: u64,
    full_headroom: u64,
) -> Result<Option<TipPicture>, BrushImportRefusal> {
    if turn == 0.0 {
        return Ok(Some(pic));
    }
    let (sin, cos) = turn.sin_cos();
    let (w, h, ch) = (pic.width, pic.height, pic.kind.channels());
    let (half_w, half_h) = (w as f32 / 2.0, h as f32 / 2.0);
    let side = |x: f32, y: f32| (2.0 * ((x * half_w).abs() + (y * half_h).abs())).round().max(1.0) as u32;
    let (along, across) = (side(cos, sin), side(sin, cos));
    let bytes = u64::from(along).saturating_mul(u64::from(across)).saturating_mul(ch as u64);
    if usize::try_from(bytes).is_err() || bytes > headroom {
        if bytes <= full_headroom {
            return Err(BrushImportRefusal::MemoryBudget);
        }
        return Ok(None);
    }
    let mut turned = vec![0u8; bytes as usize];
    for y in 0..across {
        for x in 0..along {
            let (fx, fy) = (x as f32 + 0.5 - along as f32 / 2.0, y as f32 + 0.5 - across as f32 / 2.0);
            let (u, v) = (cos * fx + sin * fy + half_w, cos * fy - sin * fx + half_h);
            if u >= 0.0 && v >= 0.0 && u < w as f32 && v < h as f32 {
                let src = (v as usize * w as usize + u as usize) * ch;
                let dst = (y as usize * along as usize + x as usize) * ch;
                turned[dst..dst + ch].copy_from_slice(&pic.pixels[src..src + ch]);
            }
        }
    }
    Ok(Some(TipPicture { kind: pic.kind, width: along, height: across, pixels: turned }))
}

struct RibbonStrip {
    picture: TipPicture,
    one_ink_fallback: bool,
    downsampled: bool,
}

fn ribbon_strip(
    tips: &[TipPicture],
    there_and_back: bool,
    headroom: u64,
    full_headroom: u64,
) -> Result<Option<RibbonStrip>, BrushImportRefusal> {
    let Some(across) = tips.iter().map(|tip| tip.height).max() else { return Ok(None); };
    let length = |tip: &TipPicture| f64::from(tip.width) * f64::from(across) / f64::from(tip.height);
    let mut base_order: Vec<usize> = (0..tips.len()).collect();
    if there_and_back { base_order.extend((1..tips.len().max(1) - 1).rev()); }
    let once: f64 = base_order.iter().map(|&tip| length(&tips[tip])).sum();
    if !(once.is_finite() && once > 0.0) { return Ok(None); }
    let repeat_f = (SHORTEST_STRIP * f64::from(across) / once).ceil().max(1.0);
    let repeat_count = if repeat_f >= u64::MAX as f64 { u64::MAX } else { repeat_f as u64 };
    let total = once * repeat_f;
    let max_side = layer_core::MAX_PAPER_IMAGE_EXTENT;
    let strip_sizes = |colored: bool| {
        let mut scale = (f64::from(max_side) / total.max(f64::from(across))).min(1.0);
        if colored {
            scale = scale.min((MAX_COLOR_STRIP_TEXELS as f64 / (total * f64::from(across))).sqrt().min(1.0));
        }
        let side = |v: f64| (v * scale).floor().max(1.0) as u32;
        let height = side(f64::from(across));
        let widths: Vec<u32> = tips.iter().map(|tip| side(length(tip))).collect();
        let total_w = base_order.iter().map(|&i| u64::from(widths[i])).sum::<u64>().saturating_mul(repeat_count);
        (scale, height, widths, total_w)
    };
    let any_rgba = tips.iter().any(|tip| tip.kind == PictureKind::Rgba);
    let any_ga = tips.iter().any(|tip| tip.kind == PictureKind::GrayAlpha);
    let any_gray = tips.iter().any(|tip| tip.kind == PictureKind::Gray);
    let (mut kind, mut one_ink_fallback) = match (any_rgba, any_ga, any_gray) {
        (true, false, false) => (PictureKind::Rgba, false),
        (true, _, _) => (PictureKind::Gray, true),
        (false, true, _) => (PictureKind::GrayAlpha, false),
        (false, false, _) => (PictureKind::Gray, false),
    };
    let (mut scale, mut height, mut widths, mut total_w) = strip_sizes(kind != PictureKind::Gray);
    if kind != PictureKind::Gray
        && (height > max_side
            || total_w > u64::from(max_side)
            || u64::from(height).saturating_mul(total_w) > MAX_COLOR_STRIP_TEXELS)
    {
        kind = PictureKind::Gray;
        one_ink_fallback = true;
        (scale, height, widths, total_w) = strip_sizes(false);
    }
    if total_w == 0 || height == 0 || u32::try_from(total_w).is_err() {
        return Ok(None);
    }
    let ch = kind.channels();
    let scaled_bytes: u64 = widths.iter().map(|&w| u64::from(w).saturating_mul(u64::from(height)).saturating_mul(ch as u64)).sum();
    let strip_bytes: u64 = total_w.saturating_mul(u64::from(height)).saturating_mul(ch as u64);
    let need = scaled_bytes.saturating_add(strip_bytes);
    if usize::try_from(strip_bytes).is_err() || need > headroom {
        if need <= full_headroom {
            return Err(BrushImportRefusal::MemoryBudget);
        }
        return Ok(None);
    }
    let scaled: Vec<(u32, Vec<u8>)> = tips.iter().zip(&widths).map(|(tip, &width)| {
        let bytes = match kind {
            PictureKind::Gray => {
                let (w, h, ink) = picture_to_one_ink(tip).unwrap_or_else(|| (tip.width, tip.height, tip.alpha_mask()));
                box_resize_gray(w, h, &ink, width, height)
            }
            PictureKind::GrayAlpha => {
                if tip.kind == PictureKind::Gray {
                    let widened: Vec<u8> = tip.pixels.iter().flat_map(|&a| [0u8, a]).collect();
                    resample_picture(PictureKind::GrayAlpha, tip.width, tip.height, &widened, width, height)
                } else {
                    resample_picture(PictureKind::GrayAlpha, tip.width, tip.height, &tip.pixels, width, height)
                }
            }
            PictureKind::Rgba => resample_picture(PictureKind::Rgba, tip.width, tip.height, &tip.pixels, width, height),
        };
        (width, bytes)
    }).collect();
    let mut strip = Vec::with_capacity(strip_bytes as usize);
    for y in 0..height as usize {
        for _ in 0..repeat_count {
            for &tip in &base_order {
                let (width, bytes) = &scaled[tip];
                let row_bytes = *width as usize * ch;
                strip.extend_from_slice(&bytes[y * row_bytes..(y + 1) * row_bytes]);
            }
        }
    }
    let downsampled = kind != PictureKind::Gray && scale < 1.0;
    Ok(Some(RibbonStrip {
        picture: TipPicture { kind, width: total_w as u32, height, pixels: strip },
        one_ink_fallback,
        downsampled,
    }))
}

fn csp_texture(code: i64, density: f32, levels: GrainLevels, [reversed, emphasize, mixing_whole]: [bool; 3], headroom: f32) -> Option<(GrainBlendMode, f32, GrainLevels, f32)> {
    let code = if (0..=9).contains(&code) { code } else { 0 };
    let d = density.clamp(0.0, 1.0);
    if mixing_whole && matches!(code, 4 | 9) { return None; }
    let emphasized = |levels: GrainLevels| levels.affine(10.0 * d, 0.75 * (1.0 - 10.0 * d));
    let steep = if reversed { emphasized(levels.swapped(1.0, 0.0)).swapped(1.0, 0.0) } else { emphasized(levels) };
    if emphasize && matches!(code, 1..=4) { return Some((GrainBlendMode::Multiply, 1.0, steep, 1.0)); }
    if d <= 0.0 { return None; }
    if code == 0 {
        let (least, reach, levels) = if emphasize { (if reversed { 0.75 } else { 0.25 }, 1.0, steep) } else { (1.5 - d, d, levels) };
        let lift = headroom.clamp(1.0, least + reach);
        let depth = (1.0 - least / lift).max(0.0);
        return (depth > 0.0 || lift > 1.0).then(|| (GrainBlendMode::Multiply, depth, levels.affine(reach / (lift - least).max(f32::EPSILON), 0.0), lift));
    }
    if mixing_whole && matches!(code, 1..=3) { return Some((GrainBlendMode::Multiply, d, levels, 1.0)); }
    match code {
        1 => Some((GrainBlendMode::Multiply, d, levels, 1.0)),
        2 => Some((GrainBlendMode::Subtract, d, levels, 1.0)),
        4 => Some((GrainBlendMode::Height, d * 0.25, levels, 1.0)),
        3 | 5 | 6 | 7 | 8 => {
            let h = (if d < 1.0 { levels.capped_at_zero() } else { levels }).affine(d, 1.0 - d);
            let (mode, depth) = match code {
                3 => (GrainBlendMode::Darken, 1.0),
                5 => (GrainBlendMode::Overlay, 1.0),
                6 => (GrainBlendMode::Dodge, 1.0),
                7 => (GrainBlendMode::Burn, 1.0),
                _ => (GrainBlendMode::Height, 0.25),
            };
            Some((mode, depth, h, 1.0))
        }
        9 => {
            let gain = 10.0 * d;
            let (mode, depth, stretch, flow) = if gain >= 2.0 {
                let k = ((gain - 1.0) * 0.25).min(1.0);
                (GrainBlendMode::Height, k, (1.0 + 4.0 * k) / (4.0 * k * gain), 1.0)
            } else {
                (GrainBlendMode::Subtract, 1.0, 1.0 / gain, gain.min(1.0))
            };
            let levels = if stretch < 1.0 { levels.capped_at_one() } else { levels };
            Some((mode, depth, levels.swapped(stretch, 0.0), flow))
        }
        _ => unreachable!(),
    }
}

type ContactTexture = (GrainLevels, [(&'static str, f32); 6], Vec<Rule>);

fn csp_contact_texture(
    code: i64, density: f32, levels: GrainLevels, base_flow: f32, density_eff: Option<&Effector>, flow_eff: Option<&Effector>,
) -> Option<ContactTexture> {
    let d = density.clamp(0.0, 1.0);
    if d <= 0.0 { return None; }
    let (big_d, scale_a, a_eff, pos) = if code == 9 {
        (1.0, 10.0 * d, density_eff?, levels.swapped(1.0, 0.0))
    } else {
        if base_flow <= 0.0 || density_eff.is_some_and(|e| e.drivers != 0) { return None; }
        (d, base_flow * match code { 4 => 1.0 + d, 8 => 2.0, _ => 1.0 }, flow_eff?, levels)
    };
    let p_min = a_eff.floor(Dynamic::Pressure).filter(|&floor| floor < 1.0)?;
    let t_hi = a_eff.tilt("").map_or(1.0, |t| t.least_pct.max(t.most_pct) as f32 / 100.0);
    let cap_a = match code { 9 => 10.0, 4 => 1.0 + big_d, 8 => 2.0, _ => 1.0 };
    let (lowest_a, highest_a) = ((scale_a * p_min).min(cap_a), (scale_a * t_hi).min(cap_a));
    if lowest_a >= 0.5 * big_d || highest_a > 3.0 * big_d || highest_a <= 0.0 { return None; }
    let b0 = (0.5 * big_d / (big_d - lowest_a)).clamp(0.5, 1.0);
    let shift = big_d - big_d / (2.0 * b0);
    let lam = 1.0f32.min(2.0 / (highest_a - shift).max(1e-6)).min(2.0 / highest_a).min(4.0 * b0 / big_d);
    let fl_const = if code == 9 { base_flow } else { highest_a.min(1.0) };
    let fs = if code == 9 { 1.0 } else { fl_const };
    let fill = (2.0 * lam * (highest_a - shift)).clamp(0.0, 4.0);
    let mul = |id: &str, target, effect| Rule { id: id.into(), target, how: How::Multiply, effect, when: When::new(), scale: None };
    let mut rules: Vec<Rule> = (fl_const > 0.0 && fl_const < 1.0).then(|| mul("contact-flow", "flow", Effect::Value(f64::from(fl_const)))).into_iter().collect();
    rules.extend(
        a_eff.curves[Dynamic::Pressure as usize].as_deref().and_then(normalize_capy_curve)
            .filter(|curve| fill > 0.0 && curve.as_slice() != LINEAR_CURVE)
            .and_then(|curve| sampled_effect(Input::Pressure, Response::FULL, |p| {
                let x = p.max(1e-3);
                (layer_core::curve_value(&curve, x).clamp(0.0, 1.0) / x).min(4.0 / fill)
            }))
            .map(|effect| mul("contact-pressure", "grain_fill_gaps", effect)),
    );
    Some((pos.affine(b0, 0.0), [
        ("grain_contact_gain", 1.0), ("grain_contact_contrast", (lam * big_d / b0).clamp(0.0, 4.0)),
        ("grain_contact_rim_relief", 0.0), ("grain_contact_rim_fade", (fs / highest_a).clamp(0.01, 1.0)),
        ("grain_edge_softness", (0.75 * lam * fs).clamp(0.005, 1.0)), ("grain_fill_gaps", fill),
    ], rules))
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

const RUNNING: i64 = 1;
const SMEAR: i64 = 2;
const CLOSEST_STAMPS: f32 = 0.02;
const GAP_FLOW: f32 = 3.0;
const STAMPS_KEPT_AT_FULL_STRETCH: f32 = 14.0;

pub(super) fn paint_mixing(amount: f32, density: f32, stretch: f32, spacing: f32, bare: BareCanvas) -> [(&'static str, f32); 5] {
    let kept_stamps = STAMPS_KEPT_AT_FULL_STRETCH * stretch;
    let kept_per_stamp = kept_stamps / (1.0 + kept_stamps);
    let kept = kept_per_stamp.powf(BrushWetMix::PULL_STEP_DIAMETERS / spacing);
    let (laid, picked_up) = (density * bare.weighted, (1.0 - density) * bare.whole_footprint);
    let fresh = (1.0 - kept) * laid / (laid + picked_up).max(f32::EPSILON);
    let mut pull = (kept / (1.0 - fresh).max(f32::EPSILON)).min(1.0);
    if fresh > 1.0 - 0.8 * pull {
        pull = (kept / 0.8).sqrt().min(1.0);
    }
    let room = 1.0 - 0.8 * pull;
    let load = fresh / room;
    let (charge, dilution) = if load < density {
        let dilution = (1.0 - load / density) / (1.0 - 0.75 * load / density);
        let charge = density / (1.0 - 0.75 * dilution);
        if charge < 1.0 { (charge, dilution) } else { (1.0, 1.0 - load) }
    } else {
        ((density + load.min(1.0)) / 2.0, 0.0)
    };
    let (laid, over) = (charge * (1.0 - dilution) * room, amount.powf(2.5) * (1.0 - kept));
    let over_paint = if amount >= 1.0 { 1.0 } else if over < laid { over / laid - 1.0 } else { (over - laid) / (1.0 - laid).max(f32::EPSILON) };
    [("charge", charge), ("dilution", dilution), ("pull", pull), ("over_paint", over_paint), ("average_pickup", 1.0)]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BareCanvas {
    pub weighted: f32,
    pub whole_footprint: f32,
}

impl BareCanvas {
    fn mean(all: impl Iterator<Item = Self>) -> Self {
        let (count, sum) = all.fold((0.0, [0.0; 2]), |(count, [a, b]), one| (count + 1.0, [a + one.weighted, b + one.whole_footprint]));
        if count == 0.0 { return Self { weighted: 1.0, whole_footprint: 1.0 }; }
        Self { weighted: sum[0] / count, whole_footprint: sum[1] / count }
    }
}

const PRINT_SIDE: u32 = 48;

pub(super) struct TipPrint(Vec<f32>);

impl TipPrint {
    pub(super) fn of_image(w: u32, h: u32, ink: &[u8]) -> Self {
        let scale = PRINT_SIDE as f32 / w.max(h).max(1) as f32;
        let [across, down] = [w, h].map(|side| ((side as f32 * scale).round() as u32).max(1));
        let small = box_resize_gray(w, h, ink, across, down);
        let [left, top] = [across, down].map(|side| (PRINT_SIDE - side) / 2);
        let mut print = vec![0.0; (PRINT_SIDE * PRINT_SIDE) as usize];
        for (at, ink) in small.into_iter().enumerate() {
            let (x, y) = (left + at as u32 % across, top + at as u32 / across);
            print[(y * PRINT_SIDE + x) as usize] = f32::from(ink) / 255.0;
        }
        Self(print)
    }

    pub(super) fn round(hardness: f32) -> Self {
        let radius = PRINT_SIDE as f32 / 2.0;
        Self((0..PRINT_SIDE * PRINT_SIDE).map(|at| {
            let [x, y] = [at % PRINT_SIDE, at / PRINT_SIDE].map(|v| v as f32 + 0.5 - radius);
            let edge = ((radius - x.hypot(y)) / (radius * (1.0 - hardness)).max(1.0)).clamp(0.0, 1.0);
            edge * edge * (3.0 - 2.0 * edge)
        }).collect())
    }

    fn ink_at(&self, x: f32, y: f32) -> f32 {
        let (left, top) = (x.floor(), y.floor());
        let ink = |x: f32, y: f32| {
            let inside = [x, y].iter().all(|v| (0.0..PRINT_SIDE as f32).contains(v));
            if inside { self.0[y as usize * PRINT_SIDE as usize + x as usize] } else { 0.0 }
        };
        let row = |y: f32| ink(left, y) + (ink(left + 1.0, y) - ink(left, y)) * (x - left);
        row(top) + (row(top + 1.0) - row(top)) * (y - top)
    }

    pub(super) fn bare_canvas(&self, spacing: f32, heading: f32) -> BareCanvas {
        let bare = |spacing: f32, at_once: u32| {
            let step = spacing * PRINT_SIDE as f32;
            let (sin, cos) = heading.sin_cos();
            let stamps = (std::f32::consts::SQRT_2 / spacing).ceil() as u32;
            self.0.iter().enumerate().filter(|(_, ink)| **ink > 0.0).map(move |(at, &ink)| {
                let [x, y] = [at as u32 % PRINT_SIDE, at as u32 / PRINT_SIDE].map(|v| v as f32);
                let missed = |n: u32| 1.0 - self.ink_at(x + cos * step * n as f32, y - sin * step * n as f32);
                let (all, _) = (1..=stamps + at_once).rev().fold((0.0, 1.0), |(all, clear), n| {
                    let clear = clear * missed(n);
                    (all + if n <= at_once { clear } else { 0.0 }, clear)
                });
                (ink, all / at_once as f32)
            })
        };
        let step = spacing / BrushWetMix::substeps(spacing) as f32;
        let (kept, inked) = bare(step, BrushWetMix::stamps_at_once(step) as u32).fold((0.0, 0.0), |(kept, inked), (ink, missed)| (kept + ink * ink * missed, inked + ink));
        let (whole, touched) = bare(spacing, 1).fold((0.0, 0.0), |(whole, touched), (_, missed)| (whole + missed, touched + 1.0));
        BareCanvas { weighted: kept / inked.max(f32::EPSILON), whole_footprint: whole / f32::max(touched, 1.0) }
    }
}

type Responses = Vec<(u8, PenInput, &'static str, Vec<[f32; 2]>)>;

#[derive(Debug, PartialEq)]
struct TiltRule {
    base: &'static str,
    least_pct: i32,
    most_pct: i32,
    curve: Vec<(f32, f32)>,
}

fn apply_effector(
    settings: &mut BTreeMap<String, f32>,
    responses: &mut Responses,
    tilt_rules: &mut Vec<TiltRule>,
    base: &'static str,
    eff: &Effector,
    priority: u8,
) {
    for (input, dynamic) in [(PenInput::Pressure, Dynamic::Pressure), (PenInput::Speed, Dynamic::Motion)] {
        let Some(floor) = eff.floor(dynamic) else { continue };
        let key = format!("{base}@{}", input.key());
        let amount = (1.0 - floor).clamp(0.0, 1.0);
        settings.insert(key.clone(), amount);
        if amount > 0.0 && let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) {
            let curve = match dynamic {
                Dynamic::Motion => FALLING_CURVE.to_vec(),
                _ => {
                    let drawn = eff.curves.get(dynamic as usize).and_then(Option::as_deref).unwrap_or(&STRAIGHT_RESPONSE);
                    normalize_capy_curve(drawn).unwrap_or_else(|| LINEAR_CURVE.to_vec())
                }
            };
            responses.push((priority, input, key, curve));
        }
    }
    if let Some(rule) = eff.tilt(base) {
        tilt_rules.push(rule);
    }
    if let Some(r) = eff.floor(Dynamic::Random) {
        let amt = (1.0 - r).clamp(0.0, 1.0);
        if base != "size" || amt > 0.0 {
            settings.insert(format!("{base}@random"), amt);
        }
    }
}

fn tilt_rule(rule: &TiltRule, base_roundness: f32) -> Option<Rule> {
    let target = match rule.base {
        "opacity" => "stamp_opacity",
        "roundness" => "aspect",
        other => other,
    };
    let flipped_raw: Vec<(f32, f32)> = rule.curve.iter().map(|&(x, y)| (1.0 - x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))).collect();
    let flipped = normalize_capy_curve(&flipped_raw).unwrap_or_else(|| FALLING_CURVE.to_vec());
    if target == "aspect" {
        let (least, most) = (rule.least_pct as f32 / 100.0, rule.most_pct as f32 / 100.0);
        return sampled_effect(Input::Tilt, [0.0, 90.0], |t| {
            let share = least + (most - least) * layer_core::curve_value(&flipped, t).clamp(0.0, 1.0);
            base_roundness / (base_roundness * share).clamp(FLATTEST_TIP, 1.0)
        }).map(|effect| Rule { id: "tilt-aspect".into(), target: "aspect", how: How::Multiply, effect, when: When::new(), scale: None });
    }
    let (least, most) = (f64::from(rule.least_pct) / 100.0, f64::from(rule.most_pct) / 100.0);
    if (most - least).abs() <= 1e-6 {
        return ((least - 1.0).abs() > 1e-6).then(|| Rule {
            id: format!("tilt-{target}"), target, how: How::Multiply,
            effect: Effect::Value(least), when: When::new(), scale: None,
        });
    }
    let (out, points) = if most >= least {
        ([least, most], flipped)
    } else {
        ([most, least], flipped.into_iter().map(|[x, y]| [x, 1.0 - y]).collect())
    };
    let curve = (points != LINEAR_CURVE).then(|| Curve {
        points: points.into_iter().map(|[x, y]| [f64::from(x), f64::from(y)]).collect(),
        straight: false,
    });
    Some(Rule {
        id: format!("tilt-{target}"), target, how: How::Multiply,
        effect: Effect::Driven(Response { by: Input::Tilt, range: [0.0, 90.0], curve }, out),
        when: When::new(), scale: None,
    })
}

fn follow_pressure(settings: &mut BTreeMap<String, f32>, responses: &mut Responses, base: &'static str, shares: &[(f32, f32)]) {
    let (least, most) = shares.iter().fold((f32::INFINITY, 0.0f32), |(least, most), &(_, y)| (least.min(y), most.max(y)));
    settings.insert(base.into(), most);
    if most <= least { return; }
    let key = format!("{base}@pressure");
    settings.insert(key.clone(), (most - least) / most);
    let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) else { return };
    let curve: Vec<_> = shares.iter().map(|&(x, y)| (x, (y - least) / (most - least))).collect();
    responses.push((5, PenInput::Pressure, key, normalize_capy_curve(&curve).unwrap_or_else(|| LINEAR_CURVE.to_vec())));
}

fn spray_reach_rules(eff: &Effector, random_min: Option<f64>) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mul = |id: &str, by, curve, least| Rule {
        id: id.into(), target: "scatter_across", how: How::Multiply,
        effect: Effect::Driven(Response { by, range: [0.0, 1.0], curve }, [least, 1.0]),
        when: When::new(), scale: None,
    };
    if Dynamic::Pressure.drives(eff.drivers.into()) {
        let floor = f64::from(eff.floors[Dynamic::Pressure as usize].clamp(0, 100)) / 100.0;
        if (1.0 - floor).abs() > 1e-6 {
            let drawn = eff.curves[Dynamic::Pressure as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE);
            let points = normalize_capy_curve(drawn).unwrap_or_else(|| LINEAR_CURVE.to_vec());
            let curve = (points != LINEAR_CURVE).then(|| Curve {
                points: points.into_iter().map(|[x, y]| [f64::from(x), f64::from(y)]).collect(),
                straight: false,
            });
            rules.push(mul("pressure-scatter_across", Input::Pressure, curve, floor));
        }
    }
    if let Some(least) = random_min && least < 100.0 {
        rules.push(mul("random-scatter_across", Input::Random, None, least / 100.0));
    }
    rules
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
    let full_headroom = budget.max_bytes.saturating_sub(bytes.len() as u64);
    let db = sqlite::open(bytes).ok_or(BrushImportRefusal::Unreadable)?;
    let [nodes, variants, materials] = ["Node", "Variant", "MaterialFile"].map(|name| db.table(name));
    let nodes = nodes.ok_or(BrushImportRefusal::DamagedFile)?;
    let ppi = document_ppi.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(DEFAULT_CSP_PPI);
    let px_per_mm = ppi / 25.4;

    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut assets = Assets::new();
    let mut picture_names = PictureNames::new();
    let (mut imported, mut recipes) = (ReadBrushes::default(), Vec::new());
    let mut notes = Vec::new();
    let mut sets_by_path = HashMap::new();
    let mut tip_cache: HashMap<String, Option<TipCacheEntry>> = HashMap::new();
    let mut tex_cache: HashMap<String, Option<TexCacheEntry>> = HashMap::new();
    let (mut skipped_non_brush, mut missing_materials, mut budget_truncated) = (0usize, false, false);
    let (mut used_default_mm_ppi, mut any_thumb_tip, mut any_downsampled, mut any_ribbon_one_ink) = (false, false, false, false);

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
    'brushes: for (row_idx, folder_path) in ordered {
        check_cancelled(cancelled)?;
        let row = &nodes.rows[row_idx];
        let Some(name) = col_node_name.and_then(|c| row.get(c)).and_then(Value::as_text).map(str::trim).filter(|n| !n.is_empty()) else { continue };
        let vid = col_node_vid.and_then(|c| row.get(c)).and_then(Value::as_int).unwrap_or(0);
        if vid == 0 { continue; }
        let (Some(vt), Some(vc), Some(&vr_idx)) = (variants.as_ref(), var_cols.as_ref(), variants_by_id.get(&vid)) else { continue };
        let vr = &vt.rows[vr_idx];
        let num = |k: &str| vc.get(vr, k).and_then(Value::as_real).filter(|v| v.is_finite());
        let blob = |k: &str| vc.get(vr, k).and_then(Value::as_blob);
        let percent = |k: &str, least: f64| num(k).filter(|v| (least..=100.0).contains(v)).map(|v| (v / 100.0) as f32);
        let effector = |k: &str| blob(k).and_then(Effector::read);
        if num("brushsize").is_none() {
            skipped_non_brush += 1;
            continue;
        }
        if budget.used_bytes >= budget.max_bytes {
            if manifest.brushes.is_empty() { return Err(BrushImportRefusal::MemoryBudget); }
            budget_truncated = true;
            break;
        }
        let saved_flags = (notes.len(), missing_materials, used_default_mm_ppi, any_thumb_tip, any_downsampled, any_ribbon_one_ink);
        macro_rules! fit_or_stop {
            ($expr:expr) => {
                match $expr {
                    Ok(value) => value,
                    Err(BrushImportRefusal::MemoryBudget) if !manifest.brushes.is_empty() => {
                        notes.truncate(saved_flags.0);
                        (missing_materials, used_default_mm_ppi, any_thumb_tip, any_downsampled, any_ribbon_one_ink) =
                            (saved_flags.1, saved_flags.2, saved_flags.3, saved_flags.4, saved_flags.5);
                        budget_truncated = true;
                        break 'brushes;
                    }
                    Err(err) => return Err(err),
                }
            };
        }
        let mut settings = stamp_brush_base();
        let mut responses = Responses::new();
        let mut tilt_rules = Vec::new();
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
        if num("brushsizesyncviewscale") == Some(1.0) { settings.insert("screen_size".into(), 1.0); }
        for (column, key) in [("opacity", "opacity"), ("brushflow", "flow")] {
            if let Some(share) = percent(column, 0.0) { settings.insert(key.into(), share); }
        }
        if num("brushcontinuousplot") == Some(1.0) {
            settings.insert("timed_emission".into(), CONTINUOUS_PLOT_RATE_HZ);
        }
        if num("compositemode") == Some(2.0) && num("brushusewatercolor") == Some(0.0) && num("brushusewatercolor2").is_none_or(|v| v == 0.0) {
            settings.insert("blend_mode".into(), BrushBlendMode::Multiply as u8 as f32);
        }
        let share = |k: &str| num(k).filter(|v| *v > 0.0 && *v <= 100.0).map(|v| (v / 100.0) as f32);
        if num("brushsubcolor") == Some(0.0) && num("brushstrokesubcolor") == Some(0.0) {
            let turn = |k: &str| num(k).filter(|v| *v > 0.0 && *v <= 180.0).map(|v| (v / 360.0) as f32);
            if num("brushchangestrokecolor") == Some(1.0) {
                for (key, value) in [
                    ("stroke_hue_jitter", turn("brushstrokehuechange")),
                    ("stroke_saturation_jitter", share("brushstrokesaturationchange")),
                    ("stroke_lightness_jitter", share("brushstrokevaluechange")),
                ] {
                    if let Some(amount) = value { settings.insert(key.into(), amount); }
                }
            }
            if num("brushchangepatterncolor") == Some(1.0) {
                for (eff, key, value) in [
                    ("brushhuechangeeffector", "stamp_hue_jitter", turn("brushhuechange")),
                    ("brushsaturationchangeeffector", "stamp_saturation_jitter", share("brushsaturationchange")),
                    ("brushvaluechangeeffector", "stamp_lightness_jitter", share("brushvaluechange")),
                ] {
                    if effector(eff).and_then(|e| e.random_floor_alone()) == Some(-100)
                        && let Some(amount) = value
                    {
                        settings.insert(key.into(), amount);
                    }
                }
            }
        }
        if !["brushchangepatterncolor", "brushchangestrokecolor"].into_iter().any(|k| vc.0.contains_key(k))
            && effector("brushsubcoloreffector").and_then(|e| e.random_floor_alone()) == Some(0)
            && let Some(amount) = share("brushsubcolor")
        {
            settings.insert("stamp_secondary_jitter".into(), amount);
        }
        if num("brushchangestrokecolor") == Some(1.0) && num("brushsubcolor") == Some(0.0) && let Some(amount) = share("brushstrokesubcolor") {
            settings.insert("stroke_secondary_jitter".into(), amount);
        }
        let stabilization = percent("flickerreduction", 0.0);
        let post_correction = percent("brushrevision", 0.0).filter(|_| num("brushuserevision") == Some(1.0));
        if let Some(strength) = stabilization.into_iter().chain(post_correction).reduce(f32::hypot) {
            settings.insert("smoothing_strength".into(), strength.min(1.0));
        }
        let patterned = num("brushusepatternimage").is_none_or(|v| v != 0.0);
        let keys = if patterned { blob("brushpatternimagearray").map_or_else(Vec::new, pattern_keys) } else { Vec::new() };
        let order = match num("brushpatternordertype").map(|v| v as i64) {
            Some(1) => BrushTipOrder::Reverse,
            Some(2) => BrushTipOrder::Once,
            Some(3) => BrushTipOrder::Random,
            _ => BrushTipOrder::Repeat,
        };
        let mixing = num("brushusewatercolor").is_some_and(|v| v != 0.0);
        let thickness = num("brushthickness").filter(|v| (1.0..=2000.0).contains(v)).map_or(1.0, |v| v as f32 / 100.0);
        let flat = thickness != 1.0 || effector("brushthicknesseffector").is_some_and(|e| e.drivers != 0);
        let vertical = (thickness > 1.0) != num("brushverticalthicknes").is_some_and(|v| v != 0.0);
        let turned = if flat && !vertical { FRAC_PI_2 } else { 0.0 };
        let mut ribbon = None;
        if num("brushribbon").is_some_and(|v| v != 0.0) && num("brushusespray").is_none_or(|v| v == 0.0) && let Some(mats) = materials.as_ref() {
            let turn = num("brushrotation").map_or(0.0, |v| (v as f32).to_radians()) - FRAC_PI_2;
            let mut tips: Vec<TipPicture> = Vec::new();
            for key in &keys {
                let held = budget.used_bytes + tips.iter().map(|tip| tip.pixels.len() as u64).sum::<u64>();
                let found = fit_or_stop!(material_tip_picture(mats, key, budget.max_bytes.saturating_sub(held), full_headroom, cancelled));
                check_cancelled(cancelled)?;
                if let Some((pic, is_thumb)) = found {
                    any_thumb_tip |= is_thumb;
                    let held_with_pic = held.saturating_add(pic.pixels.len() as u64);
                    if let Some(rotated) = fit_or_stop!(turned_picture(pic, turn, budget.max_bytes.saturating_sub(held_with_pic), full_headroom)) {
                        tips.push(rotated);
                    } else {
                        missing_materials = true;
                    }
                } else {
                    missing_materials = true;
                }
            }
            let held = budget.used_bytes + tips.iter().map(|tip| tip.pixels.len() as u64).sum::<u64>();
            if let Some(strip_out) = fit_or_stop!(ribbon_strip(&tips, order == BrushTipOrder::Reverse, budget.max_bytes.saturating_sub(held), full_headroom)) {
                any_ribbon_one_ink |= strip_out.one_ink_fallback;
                any_downsampled |= strip_out.downsampled;
                let (along, across, kind) = (strip_out.picture.width, strip_out.picture.height, strip_out.picture.kind);
                let strip = fit_or_stop!(store_texture_picture_asset(kind, along, across, &strip_out.picture.pixels, &mut assets, budget));
                let (bar, _) = fit_or_stop!(store_tip_asset(RIBBON_BAR.0, RIBBON_BAR.1, &[255; (RIBBON_BAR.0 * RIBBON_BAR.1) as usize], MAX_STORED_TIP_SIDE, &mut assets, budget));
                ribbon = Some((bar, strip, imported_picture_color(kind, mixing), along as f32 / across as f32));
            }
        }
        let mut prints = Vec::new();
        let tip = if let Some((bar, ..)) = &ribbon {
            SavedBrushTip::image(bar.clone())
        } else {
            let tip_cap = if keys.len() > LARGE_TIP_COUNT_LIMIT { MAX_TIP_SIDE } else { MAX_STORED_TIP_SIDE };
            let (mut tip_assets, mut tip_colors) = (Vec::new(), Vec::new());
            for key in &keys {
                let hit = fit_or_stop!(lookup_cached(&mut tip_cache, &format!("{turned} {tip_cap} {key}"), || -> Result<_, BrushImportRefusal> {
                    let Some(mats) = materials.as_ref() else { return Ok(None); };
                    let found = material_tip_picture(mats, key, budget.max_bytes.saturating_sub(budget.used_bytes), full_headroom, cancelled)?;
                    check_cancelled(cancelled)?;
                    let Some((pic, is_thumb)) = found else { return Ok(None); };
                    let held = budget.used_bytes.saturating_add(pic.pixels.len() as u64);
                    let Some(pic) = turned_picture(pic, turned, budget.max_bytes.saturating_sub(held), full_headroom)? else {
                        return Ok(None);
                    };
                    let (asset, ds) = store_tip_picture_asset(pic.kind, pic.width, pic.height, &pic.pixels, tip_cap, &mut assets, budget)?;
                    let alpha = alpha_plane(pic.kind, pic.width, pic.height, &pic.pixels);
                    Ok(Some((asset, pic.kind, is_thumb, ds, Rc::new(TipPrint::of_image(pic.width, pic.height, &alpha)))))
                }));
                if let Some((asset, kind, is_thumb, ds, print)) = hit {
                    any_thumb_tip |= *is_thumb;
                    any_downsampled |= *ds;
                    tip_assets.push(asset.clone());
                    tip_colors.push(imported_picture_color(*kind, mixing));
                    prints.push(print.clone());
                } else {
                    missing_materials = true;
                }
            }
            match tip_assets.len() {
                0 => SavedBrushTip::Round,
                1 => SavedBrushTip::Image { asset: tip_assets.remove(0), color: tip_colors[0], slot_id: None },
                _ => {
                    let colors = if tip_colors.iter().any(Option::is_some) { tip_colors } else { Vec::new() };
                    SavedBrushTip::Images { assets: tip_assets, order, weights: Vec::new(), colors, slot_ids: Vec::new() }
                }
            }
        };
        let thin_side = if thickness > 1.0 { 1.0 / thickness } else { thickness.max(FLATTEST_TIP) };
        let mut gap_scale = thin_side;
        if matches!(tip, SavedBrushTip::Round) && let Some(hardness) = percent("brushhardness", 0.0) {
            settings.insert("hardness".into(), hardness);
            prints = vec![Rc::new(TipPrint::round(hardness))];
            gap_scale *= (3.5 - 2.5 * hardness).min(3.0);
        }
        settings.insert("roundness".into(), thin_side);
        let turns = num("brushrotationeffector").map_or(0, |v| v as i64);
        if Dynamic::Motion.drives(turns) {
            settings.insert("angle_follow".into(), 1.0);
        } else if Dynamic::Tilt.drives(turns) {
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
        settings.insert("angle".into(), normalize_angle_radians(raw_angle - turned));
        if let Some((_, share)) = random_particles {
            settings.insert("rotation_jitter".into(), (share / 200.0) as f32);
        } else if Dynamic::Random.drives(turns) {
            let full_turn = if whole_spray_turns || num("brushusespray") == Some(0.0) && num("brushribbon") == Some(0.0) { 200.0 } else { 100.0 };
            let rand = num("brushrotationrandomscale").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / full_turn) as f32);
            settings.insert("rotation_jitter".into(), rand);
        }
        let auto_interval = num("brushautointervaltype").map(|v| v as i64);
        let auto_spacing = match auto_interval {
            Some(1) => Some(0.12_f64), Some(2) => Some(0.08), Some(3) => Some(0.04), _ => None,
        }.map(|gap| (gap * f64::from(gap_scale)).max(0.005));
        let fixed_interval = auto_interval.is_none_or(|v| v == 0);
        let spray_gap = if fixed_interval {
            num("brushinterval").filter(|v| *v > 0.0).map(|iv| iv / 100.0)
        } else {
            auto_spacing
        };
        if fixed_interval && let Some(gap) = spray_gap {
            settings.insert("spacing".into(), (gap as f32).clamp(0.005, 10.0));
            if num("brushusespray").is_none_or(|v| v == 0.0) && let Some(eff) = effector("brushintervaleffector") {
                apply_effector(&mut settings, &mut responses, &mut tilt_rules, "spacing", &eff, 6);
            }
        } else {
            settings.insert("spacing".into(), auto_spacing.unwrap_or(0.12) as f32);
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
            if let Some(eff) = effector("brushspraydensityeffector") {
                apply_effector(&mut settings, &mut responses, &mut tilt_rules, "count", &eff, 4);
            }
        }
        for (priority, (col, target)) in [
            ("brushsizeeffector", "size"),
            ("brushopacityeffector", "opacity"),
            ("brushfloweffector", "flow"),
            ("brushthicknesseffector", "roundness"),
        ].into_iter().enumerate() {
            if let Some(eff) = effector(col) {
                apply_effector(&mut settings, &mut responses, &mut tilt_rules, target, &eff, priority as u8);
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
            && let Some(size_taper) = blob("brushinouttarget").map_or(Some(1.0), size_taper).filter(|share| *share > 0.0)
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
        } else if (num("brushusein") == Some(0.0) && num("brushuseout") == Some(0.0))
            || ([num("brushusein"), num("brushuseout")].contains(&Some(1.0)) && blob("brushinouttarget").is_some_and(ends_change_nothing))
        {
            settings.insert("taper".into(), TaperMode::Off as u8 as f32);
        }
        let optional_effector = |column: &str| match blob(column) {
            Some(bytes) => Effector::read(bytes).map(Some),
            None => Some(None),
        };
        let mut spray_rules = Vec::new();
        let separate_particles = (num("brushusespray") == Some(1.0) && num("brushribbon") == Some(0.0)
            && settings.get("taper") == Some(&(TaperMode::Off as u8 as f32))
            && num("brushspraysizesyncbrushsize").is_none_or(|v| v == 0.0)
            && auto_interval.is_some()
            && ["brushsizeunit", "brushspraysizeunit", "brushsprayusefixedpoint"].into_iter().all(|k| num(k) == Some(0.0)))
            .then(|| {
                let pixels = |column: &str| num(column).filter(|v| (0.5..=2048.0).contains(v));
                let (width, particle) = (pixels("brushsize")?, pixels("brushspraysize")?);
                let smallest = match optional_effector("brushspraysizeeffector")? {
                    None => 100.0,
                    Some(e) if e.drivers == 0 => 100.0,
                    Some(e) => match e.random_floor_alone() {
                        Some(least) if (1..=100).contains(&least) => f64::from(least),
                        _ => return None,
                    },
                };
                let size_eff = optional_effector("brushsizeeffector")?;
                let allowed = Dynamic::Pressure.bit() | Dynamic::Tilt.bit() | Dynamic::Random.bit();
                if size_eff.as_ref().is_some_and(|e| e.drivers & !allowed != 0) { return None; }
                let (has_p, has_t, has_r) = size_eff.as_ref().map_or((false, false, false), |e| (
                    Dynamic::Pressure.drives(e.drivers.into()),
                    Dynamic::Tilt.drives(e.drivers.into()),
                    Dynamic::Random.drives(e.drivers.into()),
                ));
                let narrowest = if has_r {
                    let least = size_eff.as_ref()?.floors[Dynamic::Random as usize];
                    if !(0..=100).contains(&least) { return None; }
                    f64::from(least)
                } else {
                    100.0
                };
                let gap = spray_gap?;
                let span = particle * (100.0 + smallest);
                let size = span / 200.0;
                let (reach, spacing) = (100.0 * width / span, 200.0 * gap / (100.0 + smallest));
                if size < 0.5 || ![gap, spacing].iter().all(|v| (0.005..=10.0).contains(v)) || reach > f64::from(MAX_BRUSH_SCATTER_DIAMETERS) {
                    return None;
                }
                let jitter = (100.0 - smallest) / (100.0 + smallest);
                if has_p || has_t {
                    Some(([size, jitter, spacing, reach, 0.0].map(|v| v as f32), size_eff.map(|e| (e, has_r.then_some(narrowest)))))
                } else {
                    let swing = width * (100.0 - narrowest) / span;
                    (swing <= 2.0).then(|| ([size, jitter, spacing, width * narrowest / span, swing / 2.0].map(|v| v as f32), None))
                }
            })
            .flatten();
        let one_particle = separate_particles.is_some() && num("brushspraydensity") == Some(1.0) && effector("brushspraydensityeffector").is_none_or(|eff| eff.drivers == 0);
        if let Some(([size, jitter, spacing, across, swing], reach_eff)) = separate_particles {
            settings.insert("size@pressure".into(), 0.0);
            settings.remove("size@speed");
            settings.remove("size@random");
            responses.retain(|response| !response.2.starts_with("size@"));
            tilt_rules.retain(|rule| rule.base != "size");
            settings.insert("size".into(), size);
            if jitter > 0.0 {
                settings.insert("size_jitter".into(), jitter);
            } else {
                settings.remove("size_jitter");
            }
            settings.insert("spacing".into(), spacing);
            settings.remove("scatter_along");
            settings.insert("scatter_across".into(), across);
            if swing > 0.0 {
                settings.insert("scatter_across@random".into(), swing);
            }
            if let Some((eff, random_min)) = reach_eff {
                if let Some(rule) = eff.tilt("scatter_across") {
                    tilt_rules.push(rule);
                }
                spray_rules = spray_reach_rules(&eff, random_min);
            }
        }
        let darkens_once = num("brushblendpatternbydarken") == Some(1.0)
            && ["compositemode", "brushusevectoreraser", "brusherasealllayer", "brushusewatercolor", "brushusewateredge", "brushusespray", "brushribbon"].into_iter().all(|k| num(k) == Some(0.0))
            && ["brushusewatercolor2", "usedualbrush", "brushchangepatterncolor"].into_iter().all(|k| num(k).is_none_or(|v| v == 0.0))
            && !["stamp_hue_jitter", "stamp_saturation_jitter", "stamp_lightness_jitter", "stamp_secondary_jitter"].into_iter().any(|k| settings.get(k).is_some_and(|v| *v != 0.0));
        if darkens_once {
            settings.insert("overlap".into(), BrushAccumulation::Max as u8 as f32);
        }
        match num("antialias") {
            Some(0.0) if !matches!(tip, SavedBrushTip::Round) => push_note(&mut notes, BrushImportNote::SutPixelEdgesLeftOff),
            Some(level @ (0.0 | 2.0 | 3.0)) => { settings.insert("anti_aliasing".into(), level as f32); }
            _ => {}
        }
        if num("brushusewateredge").is_some_and(|v| v != 0.0) {
            push_note(&mut notes, BrushImportNote::SutWatercolorEdgesLeftOff);
        }
        if num("usedualbrush").is_some_and(|v| v != 0.0) {
            push_note(&mut notes, BrushImportNote::SutDualBrushLeftOut);
        }
        let thinned_by_gap = num("brushadjustflowbyinterval") == Some(1.0) && !darkens_once && (num("brushribbon") != Some(1.0) || num("brushusespray") == Some(1.0));
        let gap_flow = |settings: &BTreeMap<String, f32>| if thinned_by_gap { (settings.get("spacing").copied().unwrap_or(0.1) / thin_side * GAP_FLOW).min(1.0) } else { 1.0 };
        let mut texture = Some(SavedBrushTexture::Off);
        let mut contact_rules = Vec::new();
        if let Some((_, strip, strip_color, repeat)) = ribbon {
            let stamped = |key: &str| ["spacing", "roundness", "rotation_jitter"].iter().any(|own| key.starts_with(own));
            settings.retain(|key, _| !stamped(key));
            responses.retain(|response| !stamped(response.2));
            tilt_rules.retain(|rule| !stamped(rule.base));
            settings.extend([
                ("spacing", RIBBON_SPACING), ("roundness", 1.0), ("angle", 0.0), ("angle_follow", 1.0), ("overlap", BrushAccumulation::Max as u8 as f32),
                ("grain_depth", 1.0), ("grain_mode", GrainBlendMode::Multiply as u8 as f32), ("grain_placement", GrainPlacement::FollowsStroke as u8 as f32),
                ("grain_texture_width", 1.0), ("grain_repeat_length", repeat.clamp(0.25, 64.0)), ("grain_start_at_stroke_start", 1.0),
            ].map(|(key, value)| (key.to_string(), value)));
            texture = Some(SavedBrushTexture::Image { asset: strip, color: strip_color });
        } else if let Some(tex_blob) = blob("textureimage") && let Some(tex_key) = pattern_keys(tex_blob).into_iter().next() {
            let placement = if num("textureforplot").is_some_and(|v| v != 0.0) { GrainPlacement::CanvasFixed } else { GrainPlacement::PerStroke };
            let (code, density, emphasize) = (num("texturecompositemode").map_or(0, |v| v as i64), percent("texturedensity", 0.0).unwrap_or(1.0), num("texturestressdensity").is_some_and(|v| v != 0.0));
            let reversed = num("texturereversedensity").is_some_and(|v| v != 0.0);
            let levels = GrainLevels::of_clip_studio(percent("texturebrightness", -100.0).unwrap_or(0.0), percent("texturecontrast", -100.0).unwrap_or(0.0), reversed);
            let (density_eff, flow_eff, base_flow) = (effector("texturedensityeffector"), effector("brushfloweffector"), settings.get("flow").copied().unwrap_or(1.0));
            let contact = (if placement == GrainPlacement::CanvasFixed { code == 9 || (matches!(code, 2 | 4 | 8) && !emphasize) } else { mixing && code == 8 })
                .then(|| csp_contact_texture(code, density, levels, base_flow, density_eff.as_ref(), flow_eff.as_ref())).flatten();
            let whole = placement == GrainPlacement::PerStroke;
            let headroom = if whole { 1.0 } else { 1.0 / (base_flow * gap_flow(&settings)).max(f32::EPSILON) };
            let plain = contact.is_none().then(|| csp_texture(code, density, levels, [reversed, emphasize, mixing && whole], headroom)).flatten();
            let placement = if contact.is_some() { GrainPlacement::CanvasFixed } else { placement };
            if contact.is_some() || plain.is_some() {
                let loaded = fit_or_stop!(lookup_cached(&mut tex_cache, &tex_key, || -> Result<_, BrushImportRefusal> {
                    let Some(mats) = materials.as_ref() else { return Ok(None); };
                    let found = material_ink(mats, &tex_key, budget.max_bytes.saturating_sub(budget.used_bytes), full_headroom, cancelled)?;
                    check_cancelled(cancelled)?;
                    let Some((w, h, pixels, own_size, is_thumb)) = found else { return Ok(None); };
                    let asset = store_texture_asset(w, h, &pixels, &mut assets, budget)?;
                    Ok(Some((asset, texture_scale_factor(own_size.unwrap_or((w, h)), paper_extent(w, h)), is_thumb)))
                })).cloned();
                if let Some((asset, own_scale, is_thumb)) = loaded {
                    any_thumb_tip |= is_thumb;
                    texture = Some(SavedBrushTexture::image(asset));
                    let scale = num("texturescale2").filter(|v| *v > 0.0).map_or(1.0, |v| (v / 100.0) as f32);
                    settings.insert("grain_scale".into(), (scale * own_scale).clamp(0.05, 16.0));
                    settings.insert("grain_placement".into(), placement as u8 as f32);
                    if let Some(rot) = num("texturerotate") {
                        settings.insert("grain_rotation".into(), normalize_angle_radians((rot as f32).to_radians()));
                    }
                    if let Some((levels, values, rules)) = contact {
                        levels.write_settings(&mut settings, GrainBlendMode::Contact, 1.0);
                        settings.extend(values.map(|(k, v)| (k.into(), v)));
                        if code != 9 || base_flow > 0.0 { settings.insert("flow".into(), 1.0); }
                        if code != 9 {
                            settings.retain(|key, _| !key.starts_with("flow@"));
                            settings.insert("flow@pressure".into(), 0.0);
                            responses.retain(|response| !response.2.starts_with("flow@"));
                            tilt_rules.retain(|rule| rule.base != "flow");
                        }
                        if let Some(eff) = if code == 9 { density_eff.as_ref() } else { flow_eff.as_ref() } {
                            apply_effector(&mut settings, &mut responses, &mut tilt_rules, "grain_fill_gaps", eff, 5);
                            settings.remove("grain_fill_gaps@pressure");
                            responses.retain(|response| response.2 != "grain_fill_gaps@pressure");
                        }
                        contact_rules = rules;
                    } else if let Some((mode, depth, levels, flow_scale)) = plain {
                        levels.write_settings(&mut settings, mode, depth);
                        if flow_scale != 1.0 { settings.insert("flow".into(), base_flow * flow_scale); }
                        if let Some(eff) = density_eff {
                            apply_effector(&mut settings, &mut responses, &mut tilt_rules, "grain_depth", &eff, 5);
                            if placement == GrainPlacement::PerStroke { tilt_rules.retain(|rule| rule.base != "grain_depth"); }
                        }
                    }
                } else {
                    missing_materials = true;
                }
            }
        }
        let mut mix_as_one = false;
        if mixing {
            let share = |column: &str| num(column).map_or(0.5, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
            let mode = num("brushwatercolor").map_or(0, |v| v as i64);
            let density = if mode == SMEAR { 1.0 } else { share("brushmixalpha") };
            let pigment = num("brushcolormixingmode").is_some_and(|v| v == 1.0)
                || num("brushlmslinearity").is_some_and(|v| v > 0.0);
            let bare_stamps = matches!(texture, Some(SavedBrushTexture::Off)) || settings.get("grain_placement") == Some(&(GrainPlacement::PerStroke as u8 as f32));
            let driven = |column: &str| effector(column).filter(|eff| eff.drivers != 0);
            let one_load = bare_stamps
                && mode == 0
                && density > 0.0
                && !pigment
                && num("usedualbrush").is_none_or(|v| v == 0.0)
                && num("compositemode").is_none_or(|v| v == 0.0)
                && (one_particle || num("brushusespray").is_none_or(|v| v == 0.0))
                && ["brushmixcoloreffector", "brushmixalphaeffector"].into_iter().filter_map(driven).all(|eff| eff.only_pressure())
                && driven("brushmixcolorextensioneffector").is_none();
            if one_load {
                let (amount, stretch) = (share("brushmixcolor"), share("brushmixcolorextension"));
                let kept = 20.0 * stretch;
                let pressed = |column: &str| driven(column).and_then(|eff| eff.under_pressure()).unwrap_or_else(|| vec![(0.0, 1.0), (1.0, 1.0)]);
                let charge: Vec<_> = pressed("brushmixcoloreffector").into_iter().map(|(x, y)| (x, (amount * y).powi(2))).collect();
                let dilution: Vec<_> = pressed("brushmixalphaeffector").into_iter().map(|(x, y)| (x, 1.0 - density * y)).collect();
                follow_pressure(&mut settings, &mut responses, "charge", &charge);
                follow_pressure(&mut settings, &mut responses, "dilution", &dilution);
                settings.extend([
                    ("pull", kept / (1.0 + kept)),
                    ("attack", 1.0),
                    ("overlap", BrushAccumulation::Flow as u8 as f32),
                    ("color_mixing", f32::from(layer_core::ColorMixSpace::Classic as u8)),
                ].map(|(key, value)| (key.into(), value)));
                mix_as_one = true;
            } else {
                let spacing = settings.get("spacing").copied().unwrap_or(0.1).max(CLOSEST_STAMPS);
                settings.insert("spacing".into(), spacing);
                let angle = settings.get("angle").copied().unwrap_or(0.0);
                let headings = if settings.get("angle_follow") == Some(&1.0) { vec![angle] } else { vec![angle, angle + FRAC_PI_2] };
                let bare = BareCanvas::mean(prints.iter().flat_map(|print| headings.iter().map(|&heading| print.bare_canvas(spacing, heading))));
                let mixing = paint_mixing(share("brushmixcolor"), density, share("brushmixcolorextension"), spacing, bare);
                settings.extend(mixing.map(|(key, value)| (key.into(), value)));
                settings.insert("overlap".into(), BrushAccumulation::Flow as u8 as f32);
                if density == 0.0 {
                    settings.insert("wet_transparency".into(), WetTransparency::Smear as u8 as f32);
                }
                if density > 0.0 && mode != SMEAR && let Some(eff) = effector("brushmixalphaeffector") {
                    apply_effector(&mut settings, &mut responses, &mut tilt_rules, "charge", &eff, 5);
                }
                if mode == RUNNING {
                    let blur = num("brushblur").map_or(0.3, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
                    if blur > 0.0 {
                        settings.insert("blur".into(), blur);
                    }
                }
                let mix_space = if pigment {
                    layer_core::ColorMixSpace::Paint
                } else {
                    layer_core::ColorMixSpace::Classic
                };
                settings.insert("color_mixing".into(), f32::from(mix_space as u8));
            }
        }
        if thinned_by_gap {
            let flow = settings.get("flow").copied().unwrap_or(1.0) * gap_flow(&settings);
            settings.insert("flow".into(), flow.min(1.0));
        }
        responses.sort_by_key(|response| response.0);
        let curves = [PenInput::Pressure, PenInput::Speed, PenInput::Random].into_iter()
            .flat_map(|input| {
                let shared = (input == PenInput::Random).then_some(LINEAR_CURVE.as_slice());
                input_curves(input, shared, responses.iter().filter(|r| r.1 == input).map(|r| (r.2, r.3.as_slice())))
            })
            .collect();
        let base_roundness = settings.get("roundness").copied().unwrap_or(1.0);
        let mut brush = PackBrush { curves, texture, ..imported_brush(name.to_string(), settings, tip) };
        let mut recipe = fit_or_stop!(imported.convert_with(&mut brush, &assets, &mut picture_names, budget, |snapshot| {
            if mix_as_one {
                snapshot.wet_mix.mix_as_one = true;
            }
        }));
        budget.charge_brushes(1)?;
        brush.set = ensure_folder_set(&folder_path, &mut manifest.sets, &mut sets_by_path);
        flatten_aspect_rules(&mut recipe);
        if ["stamp_secondary_jitter", "stroke_secondary_jitter"].into_iter().any(|key| brush.settings.contains_key(key)) {
            recipe.main.settings.insert("classic_second_color_mix", layer_core::recipe::table::Value::Switch(true));
        }
        for rule in &tilt_rules {
            recipe.main.rules.extend(tilt_rule(rule, base_roundness));
        }
        recipe.main.rules.extend(contact_rules);
        recipe.main.rules.extend(spray_rules);
        let pictures = ["brushpatternimagearray", "textureimage", "dualpatternimagearray", "dualtextureimage"].into_iter().filter_map(blob).flat_map(pattern_keys);
        recipe.source = named("clip_studio", values::of_row(vt, vr), pictures);
        recipes.push(recipe);
        manifest.brushes.push(brush);
    }

    if skipped_non_brush > 0 {
        push_note(&mut notes, BrushImportNote::SutSkippedNonBrushes { count: skipped_non_brush });
    }
    if missing_materials {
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
    if any_ribbon_one_ink {
        push_note(&mut notes, BrushImportNote::SutRibbonColorLeftOff);
    }
    if budget_truncated {
        push_note(&mut notes, BrushImportNote::ProcreateMemoryBudgetPartial { count: manifest.brushes.len() });
    }
    let headroom = budget.max_bytes.saturating_sub(budget.used_bytes);
    imported.add_with_originals(recipes, &mut manifest, budget, |id| Material::find(materials.as_ref()?, id).original(headroom, cancelled));
    check_cancelled(cancelled)?;
    if manifest.brushes.is_empty() {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }
    finish_import(manifest, assets, notes, imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn be_words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    fn curve_bytes(points: &[(f64, f64)]) -> Vec<u8> {
        let mut out = be_words(&[12, points.len() as u32, 16]);
        out.extend(points.iter().flat_map(|&(x, y)| [x.to_be_bytes(), y.to_be_bytes()]).flatten());
        out
    }

    fn effector_bytes(drivers: u32, floors: [i32; 4], pressure: &[u8], tilt: &[u8]) -> Vec<u8> {
        let [p, t, m, r] = floors.map(|floor| floor as u32);
        let mut out = be_words(&[40, 0, drivers, p, t, m, r, 0, pressure.len() as u32, tilt.len() as u32]);
        out.extend_from_slice(pressure);
        out.extend_from_slice(tilt);
        out
    }

    fn tar_entry(name: &str, size_field: &[u8], file: &[u8]) -> Vec<u8> {
        let mut entry = vec![0u8; 512];
        entry[..name.len()].copy_from_slice(name.as_bytes());
        entry[124..124 + size_field.len()].copy_from_slice(size_field);
        entry[257..262].copy_from_slice(b"ustar");
        entry.extend_from_slice(file);
        entry.resize(entry.len().next_multiple_of(512), 0);
        entry
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend(be_words(&[13]));
        png.extend_from_slice(b"IHDR");
        png.extend(be_words(&[width, height]));
        png.extend_from_slice(&[8, 6, 0, 0, 0, 1, 2, 3, 4]);
        png.extend(be_words(&[0]));
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[5, 6, 7, 8]);
        png
    }

    #[test]
    fn reader_takes_big_endian_words_and_leaves_short_tails_unread() {
        let bytes = [0, 0, 0, 12, 0xff, 0xff, 0xff, 0xfe, 1, 2];
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.words(), Some([12, 0xffff_fffe]));
        assert_eq!(reader.words::<1>(), None);
        assert_eq!(reader.rest, [1, 2]);
        assert_eq!(reader.take(3), None);
        assert_eq!(reader.take(2), Some([1u8, 2].as_slice()));
        assert_eq!(reader.words::<0>(), Some([]));
    }

    #[test]
    fn tar_walk_yields_padded_files_until_an_empty_name_or_a_short_file() {
        let layer = vec![7u8; 512];
        let mut archive = tar_entry("thumbnail.png", b"00000000003\0", b"abc");
        archive.extend(tar_entry("data/material.layer", b"  1000 \0", &layer));
        archive.extend(tar_entry("empty", b"\0", b""));
        archive.extend(vec![0u8; 512]);
        archive.extend(tar_entry("after-the-end.png", b"1", b"x"));
        let entries: Vec<(&[u8], &[u8])> = TarEntries::new(&archive).unwrap().collect();
        assert_eq!(entries, [
            (b"thumbnail.png".as_slice(), b"abc".as_slice()),
            (b"data/material.layer".as_slice(), layer.as_slice()),
            (b"empty".as_slice(), b"".as_slice()),
        ]);

        let mut short = tar_entry("whole.png", b"2", b"ok");
        short.extend(&tar_entry("cut.png", b"20", b"")[..512]);
        short.extend_from_slice(b"partial");
        assert_eq!(TarEntries::new(&short).unwrap().map(|(name, _)| name).collect::<Vec<_>>(), [b"whole.png".as_slice()]);

        let mut overflowing = tar_entry("huge.png", b"77777777777777777777", b"");
        overflowing.truncate(512);
        assert_eq!(TarEntries::new(&overflowing).unwrap().count(), 0);
        assert!(TarEntries::new(&archive[..300]).is_some());
        assert!(TarEntries::new(&archive[..261]).is_none());
        assert!(TarEntries::new(&[0u8; 512]).is_none());
    }

    #[test]
    fn embedded_pngs_run_from_signature_to_end_chunk_and_stop_at_an_unended_one() {
        let (small, large) = (png_bytes(3, 2), png_bytes(5, 5));
        let mut blob = b"header".to_vec();
        blob.extend(&small);
        blob.extend_from_slice(b"between");
        blob.extend(&large);
        blob.extend(&PNG_SIGNATURE[..]);
        blob.extend_from_slice(b"never ends");
        let found: Vec<(u64, &[u8])> = EmbeddedPngs { rest: &blob }.collect();
        assert_eq!(found, [(6, small.as_slice()), (25, large.as_slice())]);
        assert_eq!(first_png_extent(&blob), Some((3, 2)));
        assert_eq!(first_png_extent(&png_bytes(0, 4)), None);
    }

    #[test]
    fn effector_reads_floors_and_stops_at_the_first_unreadable_curve() {
        let pressure = curve_bytes(&[(1.5, 0.2), (0.5, 0.5), (1.2, 0.9), (0.0, 0.1)]);
        let tilt = curve_bytes(&[(0.0, 1.0), (1.0, 0.0)]);
        let broken = curve_bytes(&[(0.0, 1.0)]);
        let drivers = Dynamic::Pressure.bit() | Dynamic::Random.bit();

        let both = Effector::read(&effector_bytes(drivers, [20, 150, 0, -100], &pressure, &tilt)).unwrap();
        assert_eq!(both.curves, [Some(vec![(0.0, 0.1), (0.5, 0.5), (1.0, 0.2)]), Some(vec![(0.0, 1.0), (1.0, 0.0)])]);
        assert_eq!([Dynamic::Pressure, Dynamic::Tilt, Dynamic::Random].map(|d| both.floor(d)), [Some(0.2), None, Some(0.0)]);
        assert_eq!(both.tilt_max, 100);
        assert_eq!(both.random_floor_alone(), None);

        let after_broken = Effector::read(&effector_bytes(Dynamic::Random.bit(), [0; 4], &broken, &tilt)).unwrap();
        assert_eq!((after_broken.random_floor_alone(), after_broken.curves), (Some(0), [None, None]));
        let tilt_only = Effector::read(&effector_bytes(0, [0; 4], &[], &tilt)).unwrap();
        assert_eq!(tilt_only.curves, [None, Some(vec![(0.0, 1.0), (1.0, 0.0)])]);

        let mut oversized = effector_bytes(Dynamic::Tilt.bit(), [0, 25, 0, 0], &[], &[]);
        oversized[3] = 44;
        assert!(Effector::read(&oversized).is_none());
        oversized.extend(400u32.to_be_bytes());
        let extended = Effector::read(&oversized).unwrap();
        assert_eq!(extended.tilt("size"), Some(TiltRule { base: "size", least_pct: 25, most_pct: 400, curve: STRAIGHT_RESPONSE.to_vec() }));
        oversized[3] = 48;
        oversized.extend(0u32.to_be_bytes());
        assert_eq!(Effector::read(&oversized).unwrap().tilt_max, 400);
        oversized[3] = 42;
        assert!(Effector::read(&oversized).is_none());
    }

    #[test]
    fn taper_records_choose_the_strongest_enabled_size_target() {
        let targets = |records: &[[u32; 3]], declared: u32| {
            let mut out = be_words(&[12, declared, 12]);
            out.extend(records.iter().flat_map(|record| be_words(record)));
            out
        };
        let mixed = targets(&[[SIZE_TAPER_TARGET, 1, 40], [112, 1, 90], [SIZE_TAPER_TARGET, 1, 250], [SIZE_TAPER_TARGET, 0, 100]], 4);
        assert_eq!(size_taper(&mixed), Some(1.0));
        assert_eq!(size_taper(&targets(&[[112, 1, 90]], 1)), None);
        assert!(!ends_change_nothing(&mixed));

        let off = [[SIZE_TAPER_TARGET, 0, 100], [1021, 0, 100]];
        assert!(ends_change_nothing(&targets(&off, 2)));
        assert!(!ends_change_nothing(&targets(&off, 3)));
        assert_eq!(size_taper(&targets(&[[SIZE_TAPER_TARGET, 1, 30]], 3)), Some(0.3));
    }
}
