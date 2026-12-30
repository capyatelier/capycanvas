use super::{Losses, Reader};
use super::mixing::TipPrint;
use super::super::sqlite::{self, Table, Value};
use super::super::{
    Assets, BrushJobBudget, box_resize_gray, check_cancelled, lossless_png, paper_extent, store_texture_asset, store_texture_picture_asset, store_tip_asset,
    store_tip_picture_asset, texture_scale_factor,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::package::archive::crc32;
use layer_core::tip_masks::{MAX_COLOR_STRIP_TEXELS, MAX_STORED_TIP_SIDE, MAX_TIP_SIDE, PictureKind, TipPicture, alpha_plane, resample_picture};
use layer_core::{BrushTipOrder, MAX_BRUSH_TIP_IMAGES, PictureColor};
use layer_psd::clip::container::parse_exta_blocks;
use layer_psd::clip::tiles::{OffscreenAttr, Packing, TILE_SIDE, decode_clip_tiles, packing, parse_offscreen_attribute};
use layer_ui::SavedBrushTip;
use layer_ui::brush_pack::BrushImportRefusal;
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

const PNG_CANDIDATES: usize = 32;
const TAR_ENTRIES_PER_ARCHIVE: usize = 64;
const MAX_KEY_LEN: usize = 512;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const C2F_MAGIC: [u8; 8] = [0x89, b'C', b'2', b'F', 0x0D, 0x0A, 0x1A, 0x0A];
const MATERIAL_SCRATCH: u64 = 1 << 20;
const PALE_INK_RATIO: u64 = 50;
const RIBBON_BAR: (u32, u32) = (32, 256);
const LARGE_TIP_COUNT_LIMIT: usize = 4;
const SHORTEST_STRIP: f64 = 0.25;

pub(super) struct Strip { pub(super) asset: String, pub(super) color: Option<PictureColor>, pub(super) repeat: f32 }

pub(super) struct ReadTip { pub(super) tip: SavedBrushTip, pub(super) prints: Vec<Rc<TipPrint>>, pub(super) strip: Option<Strip> }

pub(super) struct Materials<'a> {
    pub(super) table: Option<&'a Table>,
    pub(super) assets: Assets,
    tips: HashMap<String, Option<TipCacheEntry>>,
    papers: HashMap<String, Option<TexCacheEntry>>,
    full_headroom: u64,
    cancelled: &'a AtomicBool,
}

impl<'a> Materials<'a> {
    pub(super) fn new(table: Option<&'a Table>, full_headroom: u64, cancelled: &'a AtomicBool) -> Self {
        Self { table, assets: Assets::new(), tips: HashMap::new(), papers: HashMap::new(), full_headroom, cancelled }
    }

    pub(super) fn ribbon(
        &mut self, keys: &[String], turn: f32, there_and_back: bool, mixing: bool, budget: &mut BrushJobBudget, losses: &mut Losses,
    ) -> Result<Option<ReadTip>, BrushImportRefusal> {
        let Some(table) = self.table else { return Ok(None) };
        let full_headroom = self.full_headroom;
        let mut tips: Vec<TipPicture> = Vec::new();
        for key in keys {
            let held = budget.used_bytes + tips.iter().map(|tip| tip.pixels.len() as u64).sum::<u64>();
            let found = Material::find(table, key).tip_picture(budget.max_bytes.saturating_sub(held), full_headroom, self.cancelled)?;
            check_cancelled(self.cancelled)?;
            let turned = if let Some((picture, preview)) = found {
                losses.preview_tips |= preview;
                let held = held.saturating_add(picture.pixels.len() as u64);
                turned_picture(picture, turn, budget.max_bytes.saturating_sub(held), full_headroom)?
            } else { None };
            losses.missing_materials |= turned.is_none();
            tips.extend(turned);
        }
        let held = budget.used_bytes + tips.iter().map(|tip| tip.pixels.len() as u64).sum::<u64>();
        let Some(strip) = ribbon_strip(&tips, there_and_back, budget.max_bytes.saturating_sub(held), full_headroom)? else { return Ok(None) };
        losses.ribbon_colors |= strip.one_ink_fallback;
        losses.scaled_down |= strip.downsampled;
        let (along, across, kind) = (strip.picture.width, strip.picture.height, strip.picture.kind);
        let asset = store_texture_picture_asset(kind, along, across, &strip.picture.pixels, &mut self.assets, budget)?;
        let (bar, _) = store_tip_asset(RIBBON_BAR.0, RIBBON_BAR.1, &[255; (RIBBON_BAR.0 * RIBBON_BAR.1) as usize], MAX_STORED_TIP_SIDE, &mut self.assets, budget)?;
        let strip = Strip { asset, color: imported_picture_color(kind, mixing), repeat: along as f32 / across as f32 };
        Ok(Some(ReadTip { tip: SavedBrushTip::image(bar), prints: Vec::new(), strip: Some(strip) }))
    }

    pub(super) fn tips(
        &mut self, keys: &[String], turned: f32, order: BrushTipOrder, mixing: bool, budget: &mut BrushJobBudget, losses: &mut Losses,
    ) -> Result<ReadTip, BrushImportRefusal> {
        let Self { table, assets, tips, full_headroom, cancelled, .. } = self;
        let cap = if keys.len() > LARGE_TIP_COUNT_LIMIT { MAX_TIP_SIDE } else { MAX_STORED_TIP_SIDE };
        let (mut tip_assets, mut colors, mut prints) = (Vec::new(), Vec::new(), Vec::new());
        for key in keys {
            let hit = lookup_cached(tips, &format!("{turned} {cap} {key}"), || -> Result<_, BrushImportRefusal> {
                let Some(table) = table else { return Ok(None) };
                let found = Material::find(table, key).tip_picture(budget.max_bytes.saturating_sub(budget.used_bytes), *full_headroom, cancelled)?;
                check_cancelled(cancelled)?;
                let Some((picture, preview)) = found else { return Ok(None) };
                let held = budget.used_bytes.saturating_add(picture.pixels.len() as u64);
                let Some(picture) = turned_picture(picture, turned, budget.max_bytes.saturating_sub(held), *full_headroom)? else { return Ok(None) };
                let (asset, scaled_down) = store_tip_picture_asset(picture.kind, picture.width, picture.height, &picture.pixels, cap, assets, budget)?;
                let alpha = alpha_plane(picture.kind, picture.width, picture.height, &picture.pixels);
                Ok(Some((asset, picture.kind, preview, scaled_down, Rc::new(TipPrint::of_image(picture.width, picture.height, &alpha)))))
            })?;
            if let Some((asset, kind, preview, scaled_down, print)) = hit {
                losses.preview_tips |= *preview;
                losses.scaled_down |= *scaled_down;
                tip_assets.push(asset.clone());
                colors.push(imported_picture_color(*kind, mixing));
                prints.push(print.clone());
            } else {
                losses.missing_materials = true;
            }
        }
        let tip = match tip_assets.len() {
            0 => SavedBrushTip::Round,
            1 => SavedBrushTip::Image { asset: tip_assets.remove(0), color: colors[0], slot_id: None },
            _ => {
                let colors = if colors.iter().any(Option::is_some) { colors } else { Vec::new() };
                SavedBrushTip::Images { assets: tip_assets, order, weights: Vec::new(), colors, slot_ids: Vec::new() }
            }
        };
        Ok(ReadTip { tip, prints, strip: None })
    }

    pub(super) fn paper(&mut self, key: &str, budget: &mut BrushJobBudget, losses: &mut Losses) -> Result<Option<(String, f32)>, BrushImportRefusal> {
        let Self { table, assets, papers, full_headroom, cancelled, .. } = self;
        let found = lookup_cached(papers, key, || -> Result<_, BrushImportRefusal> {
            let Some(table) = table else { return Ok(None) };
            let found = Material::find(table, key).ink(budget.max_bytes.saturating_sub(budget.used_bytes), *full_headroom, cancelled)?;
            check_cancelled(cancelled)?;
            let Some((w, h, pixels, own_size, preview)) = found else { return Ok(None) };
            let asset = store_texture_asset(w, h, &pixels, assets, budget)?;
            Ok(Some((asset, texture_scale_factor(own_size.unwrap_or((w, h)), paper_extent(w, h)), preview)))
        })?;
        losses.missing_materials |= found.is_none();
        Ok(found.map(|(asset, scale, preview)| {
            losses.preview_tips |= *preview;
            (asset.clone(), *scale)
        }))
    }
}

pub(in crate::brush_files) fn lookup_cached<'a, T, E>(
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

pub(in crate::brush_files) fn pattern_keys(blob: &[u8]) -> Vec<String> {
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

pub(super) struct Material<'t> { blobs: Vec<&'t [u8]>, files: Vec<(&'t [u8], &'t [u8])> }

impl<'t> Material<'t> {
    pub(super) fn find(table: &'t Table, key: &str) -> Self {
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

    pub(super) fn original(&self, headroom: u64, cancelled: &AtomicBool) -> Option<(Vec<u8>, bool)> {
        let layer = self.layers().find_map(|layer| {
            layer_pixels(layer, headroom, headroom, cancelled).ok()?.1?.into_original_png()
        });
        layer.map(|png| (png, true)).or_else(|| Some((self.png(None)?.0.to_vec(), self.layers().next().is_none())))
    }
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

#[cfg(test)]
mod tests {
    use super::super::tests::be_words;
    use super::*;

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
}
