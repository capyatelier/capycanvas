use layer_core::authored::{Image, PortableId};
use layer_core::color::source::SourceImage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::{Arc, Weak}};

pub const PAPER_LIBRARY_ENTRIES: usize = 64;
pub const PAPER_LIBRARY_BYTES: u64 = 256 * 1024 * 1024;
pub const TIP_LIBRARY_ENTRIES: usize = 64;
pub const TIP_LIBRARY_BYTES: u64 = 64 * 1024 * 1024;
pub const BRUSH_ASSET_ENTRIES: usize = 4096;
pub const BRUSH_ASSET_BYTES: u64 = 256 * 1024 * 1024;
pub const RESIDENT_MASK_BYTES: usize = 64 * 1024 * 1024;
const LOADED_IMAGES: usize = 3;
const MAX_NAME_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushAssetKind { Tip, Texture }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrushAssetCapacity { pub used_entries: usize, pub max_entries: usize, pub used_bytes: u64, pub max_bytes: u64 }

impl BrushAssetCapacity {
    pub fn remaining_entries(self) -> usize { self.max_entries.saturating_sub(self.used_entries) }
    pub fn remaining_bytes(self) -> u64 { self.max_bytes.saturating_sub(self.used_bytes) }
    pub fn fits(self, new_entries: usize, new_bytes: u64) -> bool {
        self.used_entries.saturating_add(new_entries) <= self.max_entries && self.used_bytes.saturating_add(new_bytes) <= self.max_bytes
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaperEntry {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    #[serde(skip)]
    pub preview: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PaperRequest {
    Import { layer: Option<u64> },
    Add { layer: u64, name: String },
    Load { id: String },
    Rename { id: String, name: String },
    Delete { id: String },
    ImportTip,
    LoadTip { id: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaperMaterial {
    Ready(Option<layer_core::TextureSource>),
    Stored { id: String, fallback: Option<layer_core::TextureSource> },
}
impl PaperMaterial {
    pub fn capture(settings: &crate::NewDocumentSettings, cached: Option<Image>) -> Self {
        if let Some(image) = cached { return Self::Ready(Some(layer_core::TextureSource::Image(image))); }
        let fallback = settings.paper();
        match settings.paper.as_ref().filter(|id| valid_paper_id(id)) {
            Some(id) => Self::Stored { id: id.clone(), fallback },
            None => Self::Ready(fallback),
        }
    }
    pub fn fallback(&self) -> Option<layer_core::TextureSource> {
        match self { Self::Ready(texture) | Self::Stored { fallback: texture, .. } => texture.clone() }
    }
}

pub fn paper_identity(image: &SourceImage) -> Result<String, String> {
    let mut hash = Sha256::new();
    for v in image.extent { hash.update(v.to_le_bytes()); }
    for v in layer_core::paper::image_ppi(image.resolution) { hash.update(v.to_le_bytes()); }
    let mut rows = image.rows();
    let mut row = vec![0; image.row_bytes()];
    for y in 0..image.extent[1] {
        rows.read(y, &mut row)?;
        hash.update(&row);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn valid_paper_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn paper_image_id(id: &str) -> Option<PortableId> {
    if !valid_paper_id(id) { return None; }
    let bytes: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&id[2 * i..2 * i + 2], 16).unwrap()).collect();
    Some(PortableId::from_bytes(bytes.try_into().unwrap()))
}

pub fn paper_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.chars().take(MAX_NAME_CHARS).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaperLibraryError {
    Full,
    Unsupported,
    Failed(String),
}
impl PaperLibraryError {
    pub fn message(&self, localization: &crate::Localizer) -> String {
        match self {
            Self::Full => localization.text(crate::MessageId::RESOURCES_PAPER_LIBRARY_FULL).to_string(),
            Self::Unsupported => localization.text(crate::MessageId::RESOURCES_PAPER_UNSUPPORTED).to_string(),
            Self::Failed(detail) => detail.clone(),
        }
    }
}
impl From<String> for PaperLibraryError {
    fn from(detail: String) -> Self { Self::Failed(detail) }
}

pub fn library_paper(source: &SourceImage, cancelled: &dyn Fn() -> bool) -> Result<SourceImage, PaperLibraryError> {
    layer_core::paper::paper_image(source, cancelled).map_err(|error|
        if error == layer_core::paper::CMYK { PaperLibraryError::Unsupported } else { PaperLibraryError::Failed(error) })
}

pub struct StoredPaper {
    pub name: String,
    pub png: Vec<u8>,
    pub preview: Vec<u8>,
}
/// Encodes a paper that is not yet in `stored`, within the library limits.
pub fn prepare_paper(id: &str, paper: &SourceImage, name: &str, stored: &[PaperEntry]) -> Result<StoredPaper, PaperLibraryError> {
    let png = layer_core::paper::encode_png(paper)?;
    let total = stored.iter().map(|entry| entry.bytes).sum::<u64>() + png.len() as u64;
    if stored.len() >= PAPER_LIBRARY_ENTRIES || total > PAPER_LIBRARY_BYTES { return Err(PaperLibraryError::Full); }
    Ok(StoredPaper { name: paper_name(name).unwrap_or_else(|| id[..8].into()), preview: layer_core::paper::image_preview(paper)?, png })
}

pub fn stored_paper(id: &str, png: &[u8]) -> Result<SourceImage, String> {
    if !valid_paper_id(id) { return Err("Unknown paper".into()); }
    let paper = layer_core::paper::decode_png(png)?;
    if sha256_hex(png) != id && paper_identity(&paper)? != id { return Err("The stored paper changed".into()); }
    Ok(paper)
}

pub struct StoredTip {
    pub name: String,
    pub png: Vec<u8>,
    pub preview: Vec<u8>,
}

fn srgb_tip_from_source(
    source: &SourceImage,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<layer_core::tip_masks::TipPicture>, PaperLibraryError> {
    use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::SourceChannels};
    if source.interpretation.channels != SourceChannels::Rgba { return Ok(None); }
    let [src_w, src_h] = source.extent;
    if src_w == 0 || src_h == 0 { return Err(PaperLibraryError::Failed("Tip image has no pixels".into())); }
    let direct_srgb = source.interpretation.depth == SampleDepth::U8
        && source.interpretation.profile == ColorProfile::Builtin(RgbSpace::Srgb);
    let decoder = (!direct_srgb)
        .then(|| layer_color::WorkingDecoder::new(&source.interpretation, RgbSpace::Srgb, Default::default()))
        .transpose()
        .map_err(PaperLibraryError::Failed)?;
    let max_dim = src_w.max(src_h);
    let side = max_dim.clamp(1, layer_core::tip_masks::MAX_TIP_SIDE);
    let scale = f64::from(side) / f64::from(max_dim);
    let scaled_w = (f64::from(src_w) * scale).round().clamp(1.0, f64::from(side)) as usize;
    let scaled_h = (f64::from(src_h) * scale).round().clamp(1.0, f64::from(side)) as usize;
    let (offset_x, offset_y, side_usize) = ((side as usize - scaled_w) / 2, (side as usize - scaled_h) / 2, side as usize);
    let mut accum = vec![[0.0_f64; 4]; side_usize * side_usize];
    let mut counts = vec![0u32; side_usize * side_usize];
    let (mut rows, mut raw_row) = (source.rows(), vec![0u8; source.row_bytes()]);
    let mut linear_row = vec![[0.0_f32; 4]; if direct_srgb { 0 } else { src_w as usize }];
    let (mut any_color, mut any_transparent) = (false, false);
    let to_u8 = |v: f32| (RgbSpace::Srgb.encode(f64::from(v).clamp(0.0, 1.0)) * 255.0).round() as u8;
    for sy in 0..src_h {
        if sy % 32 == 0 && cancelled() { return Err(PaperLibraryError::Failed("Tip import cancelled".into())); }
        rows.read(sy, &mut raw_row).map_err(PaperLibraryError::Failed)?;
        let row_base = (offset_y + ((u64::from(sy) * scaled_h as u64) / u64::from(src_h)) as usize).min(side_usize - 1) * side_usize;
        let mut push = |sx: usize, [r, g, b, a]: [u8; 4], af: f32| {
            any_transparent |= af < 0.995;
            any_color |= a > 0 && (r != g || g != b);
            let dst = row_base + (offset_x + ((sx as u64 * scaled_w as u64) / u64::from(src_w)) as usize).min(side_usize - 1);
            let af = f64::from(a) / 255.0;
            accum[dst] = [
                accum[dst][0] + af,
                accum[dst][1] + (f64::from(r) / 255.0) * af,
                accum[dst][2] + (f64::from(g) / 255.0) * af,
                accum[dst][3] + (f64::from(b) / 255.0) * af,
            ];
            counts[dst] += 1;
        };
        if let Some(decoder) = &decoder {
            decoder.decode_pixels(&raw_row, &mut linear_row).map_err(PaperLibraryError::Failed)?;
            for (sx, px) in linear_row.iter().enumerate() {
                let af = px[3].clamp(0.0, 1.0);
                push(sx, [to_u8(px[0]), to_u8(px[1]), to_u8(px[2]), (af * 255.0).round() as u8], af);
            }
        } else {
            for (sx, px) in raw_row.as_chunks::<4>().0.iter().enumerate() {
                push(sx, *px, f32::from(px[3]) / 255.0);
            }
        }
    }
    if !any_color || !any_transparent { return Ok(None); }
    let mut pixels = vec![0u8; side_usize * side_usize * 4];
    for (dst, (acc, count)) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(accum.into_iter().zip(counts)) {
        if count == 0 || acc[0] <= 0.0 { continue; }
        let a = ((acc[0] / f64::from(count)).clamp(0.0, 1.0) * 255.0).round() as u8;
        if a > 0 {
            *dst = [
                ((acc[1] / acc[0]).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((acc[2] / acc[0]).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((acc[3] / acc[0]).clamp(0.0, 1.0) * 255.0).round() as u8,
                a,
            ];
        }
    }
    Ok(Some(layer_core::tip_masks::TipPicture { kind: layer_core::tip_masks::PictureKind::Rgba, width: side, height: side, pixels }))
}

pub fn library_tip(source: &SourceImage, cancelled: &dyn Fn() -> bool) -> Result<layer_core::tip_masks::TipPicture, PaperLibraryError> {
    if source.interpretation.channels == layer_core::color::source::SourceChannels::Cmyk {
        return Err(PaperLibraryError::Unsupported);
    }
    if let Some(colored) = srgb_tip_from_source(source, cancelled)? {
        return Ok(colored);
    }
    let (width, height, pixels) = layer_core::tip_masks::tip_mask_from_source(source, cancelled).map_err(|error|
        if error == layer_core::paper::CMYK { PaperLibraryError::Unsupported } else { PaperLibraryError::Failed(error) })?;
    Ok(layer_core::tip_masks::TipPicture { kind: layer_core::tip_masks::PictureKind::Gray, width, height, pixels })
}

pub fn prepare_tip_picture(
    id: &str,
    picture: &layer_core::tip_masks::TipPicture,
    name: &str,
    stored: &[PaperEntry],
) -> Result<StoredTip, PaperLibraryError> {
    let png = layer_core::tip_masks::encode_tip_picture_png(picture.kind, picture.width, picture.height, &picture.pixels)?;
    let total = stored.iter().map(|entry| entry.bytes).sum::<u64>() + png.len() as u64;
    if stored.len() >= TIP_LIBRARY_ENTRIES || total > TIP_LIBRARY_BYTES { return Err(PaperLibraryError::Full); }
    Ok(StoredTip {
        name: paper_name(name).unwrap_or_else(|| id[..8].into()),
        preview: picture.preview_pixels(),
        png,
    })
}

pub fn stored_tip(id: &str, png: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if !valid_paper_id(id) { return Err("Unknown tip image".into()); }
    let (width, height, pixels) = layer_core::tip_masks::decode_tip_png(png)?;
    if sha256_hex(png) != id && layer_core::tip_masks::tip_identity(width, height, &pixels) != id {
        return Err("The stored tip image changed".into());
    }
    Ok((width, height, pixels))
}

pub fn stored_tip_picture(id: &str, png: &[u8]) -> Result<layer_core::tip_masks::TipPicture, String> {
    if !valid_paper_id(id) { return Err("Unknown tip image".into()); }
    let picture = layer_core::tip_masks::decode_tip_picture_png(png)?;
    if sha256_hex(png) != id && picture.identity() != id {
        return Err("The stored tip image changed".into());
    }
    Ok(picture)
}

pub fn stored_strip_picture(id: &str, png: &[u8]) -> Result<layer_core::tip_masks::TipPicture, String> {
    if !valid_paper_id(id) { return Err("Unknown paper".into()); }
    let picture = layer_core::tip_masks::decode_strip_picture_png(png)?;
    if sha256_hex(png) != id && picture.identity() != id {
        return Err("The stored paper changed".into());
    }
    Ok(picture)
}

pub fn canonical_source(id: &str, source: SourceImage, retained: &[Image]) -> Result<SourceImage, String> {
    let parent = paper_image_id(id).ok_or("Unknown paper")?;
    if let Some(image) = retained.iter().find(|image| image.id() == parent) {
        if image.extent != source.extent || layer_core::paper::image_ppi(image.resolution) != layer_core::paper::image_ppi(source.resolution)
            || image.interpretation != source.interpretation || paper_identity(image.storage())? != paper_identity(&source)? { return Err("The stored paper changed".into()); }
        return Ok(image.storage().as_ref().clone());
    }
    Ok(source)
}

pub type TextureMask = (u32, u32, Arc<[u8]>);
pub type TipMask = (layer_core::tip_masks::PictureKind, u32, u32, Arc<[u8]>);

pub fn texture_mask(image: &SourceImage) -> Option<TextureMask> {
    let [width, height] = image.extent;
    if width == 0
        || height == 0
        || image.interpretation.channels != layer_core::color::source::SourceChannels::Gray
        || image.interpretation.depth != layer_core::color::SampleDepth::U8
    {
        return None;
    }
    let mut pixels = Vec::with_capacity((width as usize).saturating_mul(height as usize));
    let mut rows = image.rows();
    let mut row = vec![0u8; image.row_bytes()];
    for y in 0..height {
        rows.read(y, &mut row).ok()?;
        pixels.extend_from_slice(&row[..width as usize]);
    }
    Some((width, height, pixels.into()))
}

pub enum PaperResult {
    Entries(Vec<PaperEntry>),
    Loaded(String, SourceImage, Option<TextureMask>),
    TextureLoaded(String, layer_core::tip_masks::PictureKind, u32, u32, Arc<[u8]>),
    Imported(Option<u64>, String, SourceImage, Option<TextureMask>, Vec<PaperEntry>),
    TipEntries(Vec<PaperEntry>),
    TipLoaded(String, layer_core::tip_masks::PictureKind, u32, u32, Arc<[u8]>),
    TipImported(String, layer_core::tip_masks::PictureKind, u32, u32, Arc<[u8]>, Vec<PaperEntry>),
}

pub enum PaperSync {
    MergeEntries(Vec<PaperEntry>),
    RenameEntry { id: String, entry: Option<PaperEntry> },
    DeleteEntry { id: String },
    PaperLoaded { id: String, image: SourceImage, mask: Option<TextureMask> },
    TextureLoaded { id: String, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: Arc<[u8]> },
    PaperImported { entry: Option<PaperEntry>, id: String, image: SourceImage, mask: Option<TextureMask> },
    MergeTipEntries(Vec<PaperEntry>),
    TipLoaded { id: String, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: Arc<[u8]> },
    TipImported { entry: Option<PaperEntry>, id: String, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: Arc<[u8]> },
}

impl PaperResult {
    pub fn sync_payload(&self, action: Option<&PaperRequest>) -> PaperSync {
        match self {
            Self::Entries(entries) => match action {
                Some(PaperRequest::Rename { id, .. }) => PaperSync::RenameEntry {
                    id: id.clone(),
                    entry: entries.iter().find(|entry| entry.id == *id).cloned(),
                },
                Some(PaperRequest::Delete { id }) => PaperSync::DeleteEntry { id: id.clone() },
                _ => PaperSync::MergeEntries(entries.clone()),
            },
            Self::Loaded(id, image, mask) => PaperSync::PaperLoaded {
                id: id.clone(),
                image: image.clone(),
                mask: mask.clone(),
            },
            Self::TextureLoaded(id, kind, width, height, pixels) => PaperSync::TextureLoaded {
                id: id.clone(),
                kind: *kind,
                width: *width,
                height: *height,
                pixels: pixels.clone(),
            },
            Self::Imported(_, id, image, mask, entries) => PaperSync::PaperImported {
                entry: entries.iter().find(|entry| entry.id == *id).cloned(),
                id: id.clone(),
                image: image.clone(),
                mask: mask.clone(),
            },
            Self::TipEntries(entries) => PaperSync::MergeTipEntries(entries.clone()),
            Self::TipLoaded(id, kind, width, height, pixels) => PaperSync::TipLoaded {
                id: id.clone(),
                kind: *kind,
                width: *width,
                height: *height,
                pixels: pixels.clone(),
            },
            Self::TipImported(id, kind, width, height, pixels, entries) => PaperSync::TipImported {
                entry: entries.iter().find(|entry| entry.id == *id).cloned(),
                id: id.clone(),
                kind: *kind,
                width: *width,
                height: *height,
                pixels: pixels.clone(),
            },
        }
    }
}

/// A library request as captured on the session owner. A request of `None`
/// lists the library.
pub struct PaperCapture {
    pub request: Option<u32>,
    pub action: Option<PaperRequest>,
    pub image: Option<Arc<SourceImage>>,
    pub retained: Vec<Image>,
    epoch: u64,
    document: PortableId,
    trial_serial: Option<u64>,
}
impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    pub fn capture_paper(&self, request: Option<u32>) -> Result<PaperCapture, String> {
        let action = request.map(|request| self.state().requests.iter().find_map(|item| match &item.kind {
            crate::HostRequestKind::Paper { request: action } if item.id == request => Some(action.clone()),
            _ => None,
        }).ok_or_else(|| PaperLibraryError::Unsupported.message(self.localization()))).transpose()?;
        let image = match &action { Some(PaperRequest::Add { layer, .. }) => self.paper_image(*layer), _ => None };
        let retained = if matches!(&action, Some(PaperRequest::Load { .. } | PaperRequest::Import { .. })) { self.paper_sources() } else { Vec::new() };
        let trial_serial = match &action {
            Some(PaperRequest::Import { layer: Some(layer) } | PaperRequest::Add { layer, .. }) => self.filter_trial_serial_for(*layer),
            _ => self.active_filter_trial_serial(),
        };
        Ok(PaperCapture { request, action, image, retained, epoch: self.state().document_file.epoch, document: self.engine().document().artwork.id, trial_serial })
    }
    /// An Import… that only adds a paper to the library, for New drawing.
    pub fn capture_library_import(&self) -> PaperCapture {
        PaperCapture { request: None, action: Some(PaperRequest::Import { layer: None }), image: None, retained: self.paper_sources(),
            epoch: self.state().document_file.epoch, document: self.engine().document().artwork.id, trial_serial: None }
    }
    /// Applies a finished library request and completes it. A late import
    /// into a changed drawing only refreshes the library.
    pub fn adopt_paper(&mut self, capture: &PaperCapture, result: Result<PaperResult, String>, cancelled: bool) -> Result<Option<crate::UiChange>, String> {
        if let Some(request) = capture.request && !self.state().requests.iter().any(|item| item.id == request) { return Ok(None); }
        let current = capture.epoch == self.state().document_file.epoch && capture.document == self.engine().document().artwork.id;
        let applied = match result {
            Ok(PaperResult::Entries(entries)) => self.set_paper_library(entries).map(Some),
            Ok(PaperResult::Loaded(id, image, mask)) if !cancelled => self.paper_loaded(&id, image, mask).map(Some),
            Ok(PaperResult::Loaded(..)) => Ok(None),
            Ok(PaperResult::TextureLoaded(id, kind, width, height, pixels)) if !cancelled => {
                self.texture_picture_loaded(&id, kind, width, height, pixels).map(Some)
            }
            Ok(PaperResult::TextureLoaded(..)) => Ok(None),
            Ok(PaperResult::Imported(layer, id, image, mask, entries))
                if current
                    && !cancelled
                    && (layer.is_none() || capture.trial_serial == layer.and_then(|l| self.filter_trial_serial_for(l))) =>
            {
                self.paper_imported(capture.request, layer, entries, &id, image, mask).map(Some)
            }
            Ok(PaperResult::Imported(_, _, _, _, entries)) => self.set_paper_library(entries).map(Some),
            Ok(PaperResult::TipEntries(entries)) => self.set_tip_library(entries).map(Some),
            Ok(PaperResult::TipLoaded(id, kind, width, height, pixels)) if !cancelled => self.tip_picture_loaded(&id, kind, width, height, pixels).map(Some),
            Ok(PaperResult::TipLoaded(..)) => Ok(None),
            Ok(PaperResult::TipImported(id, kind, width, height, pixels, entries)) if !cancelled => {
                self.tip_imported(capture.request, entries, &id, (kind, width, height, pixels)).map(Some)
            }
            Ok(PaperResult::TipImported(_, _, _, _, _, entries)) => self.set_tip_library(entries).map(Some),
            Err(_) if cancelled => Ok(None),
            Err(error) => Err(error),
        };
        let Some(id) = capture.request else { return applied };
        let (change, error) = match applied { Ok(change) => (change, None), Err(error) => (None, Some(error)) };
        let done = self.dispatch(crate::UiAction::CompleteRequest { id, error })?;
        Ok(Some(match change {
            Some(mut change) => { change.regions |= done.regions; change.revision = done.revision; change.canvas_wake |= done.canvas_wake; change.presentation_wake |= done.presentation_wake; change }
            None => done,
        }))
    }
}

pub(crate) struct PendingPaper {
    pub id: String,
    pub layer: u64,
    pub epoch: u64,
    pub trial_serial: Option<u64>,
    pub image: Option<Image>,
}

pub const COLOR_TILE_SUFFIX: &str = "#color";

pub fn tile_preview_base(key: &str) -> (&str, bool) {
    if key.starts_with(layer_core::paper::DOCUMENT_PAPER_ASSET) {
        return (key, false);
    }
    match key.strip_suffix(COLOR_TILE_SUFFIX) {
        Some(base) => (base, true),
        None => (key, false),
    }
}

#[derive(Clone, Debug)]
pub enum TilePixels {
    Builtin(&'static [u8]),
    Shared(Arc<[u8]>),
}

#[derive(Clone, Debug)]
pub enum TilePreview {
    Pixels(TilePixels),
    Picture(TipMask),
}

impl TilePreview {
    pub fn into_pixels(self) -> TilePixels {
        match self {
            Self::Pixels(pixels) => pixels,
            Self::Picture((kind, width, height, pixels)) => TilePixels::Shared(
                layer_core::tip_masks::TipPicture { kind, width, height, pixels: pixels.to_vec() }.preview_pixels().into(),
            ),
        }
    }
}

impl std::ops::Deref for TilePixels {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Builtin(pixels) => pixels,
            Self::Shared(pixels) => pixels,
        }
    }
}

pub(crate) enum BrushImportTarget {
    Apply(u32, crate::TipTarget),
    Stale,
    Other,
}

#[derive(Default)]
pub(crate) struct PaperLibrary {
    pub entries: Option<Vec<PaperEntry>>,
    images: Vec<(String, Image)>,
    sources: BTreeMap<String, Weak<SourceImage>>,
    pub pending: Option<PendingPaper>,
    pub prepared_default: Option<String>,
    pub tip_entries: Option<Vec<PaperEntry>>,
    tips: BTreeMap<String, TipMask>,
    textures: BTreeMap<String, TipMask>,
    mask_lru: VecDeque<(BrushAssetKind, String)>,
    resident_mask_bytes: usize,
    pub uploaded_tips: BTreeSet<String>,
    pub uploaded_textures: BTreeSet<String>,
    pub failed_tips: BTreeSet<String>,
    pub failed_textures: BTreeSet<String>,
    pub requested_masks: BTreeSet<(BrushAssetKind, String)>,
    pub swatch_brush: Option<u32>,
    pub active_missing_tips: BTreeSet<String>,
    pub active_missing_second_tips: BTreeSet<String>,
    pub active_missing_textures: BTreeSet<String>,
    pub active_asset_failed: bool,
    pub active_second_tip_failed: bool,
    pub second_tip_brush: Option<layer_core::BrushSnapshot>,
    pub held_asset_wait: Option<((u64, u64), u64)>,
    pub stroke_pinned_tips: BTreeSet<String>,
    pub stroke_pinned_textures: BTreeSet<String>,
    pending_tip_imports: BTreeMap<u32, (u32, crate::TipTarget, bool)>,
    latest_tip_import: BTreeMap<(u32, crate::TipTarget), u32>,
    pending_texture_imports: BTreeMap<u32, (u32, crate::TipTarget)>,
    latest_texture_import: BTreeMap<(u32, crate::TipTarget), u32>,
    recent_choices: BTreeMap<BrushAssetKind, Vec<String>>,
}
impl PaperLibrary {
    pub(crate) fn clear_active_assets(&mut self) {
        self.active_missing_tips.clear();
        self.active_missing_second_tips.clear();
        self.active_missing_textures.clear();
        self.active_asset_failed = false;
        self.active_second_tip_failed = false;
        self.second_tip_brush = None;
    }

    pub(crate) fn note_missing_tip(&mut self, id: &str, second_tip: bool, failed: bool) {
        if second_tip && !self.active_missing_tips.contains(id) {
            self.active_missing_second_tips.insert(id.to_owned());
            self.active_second_tip_failed |= failed;
        } else {
            self.active_missing_tips.insert(id.to_owned());
            self.active_asset_failed |= failed;
        }
    }

    pub(crate) fn note_failed_request(&mut self, id: &str, tip: bool) -> bool {
        let (missing, second) = if tip {
            self.failed_tips.insert(id.to_owned());
            (self.active_missing_tips.contains(id), self.active_missing_second_tips.contains(id))
        } else {
            self.failed_textures.insert(id.to_owned());
            (self.active_missing_textures.contains(id), false)
        };
        self.active_asset_failed |= missing;
        self.active_second_tip_failed |= second;
        missing || second
    }

    pub(crate) fn active_assets_pending(&self, second_tip: bool) -> bool {
        !self.active_missing_tips.is_empty() || !self.active_missing_textures.is_empty() || second_tip && !self.active_missing_second_tips.is_empty()
    }

    pub(crate) fn active_assets_failed(&self, second_tip: bool) -> bool {
        self.active_asset_failed || second_tip && self.active_second_tip_failed
    }

    pub fn inherit(&mut self, previous: &Self) {
        self.entries.clone_from(&previous.entries);
        self.images.clone_from(&previous.images);
        self.sources.retain(|_, source| source.strong_count() != 0);
        for (id,source) in previous.sources.iter().filter(|(_,source)|source.strong_count()!=0) {self.sources.entry(id.clone()).or_insert_with(||source.clone());}
        for (id,image) in &mut self.images {
            if let Some(source)=self.sources.get(id).and_then(Weak::upgrade) {*image=Image::with_id(image.id(),source);}
        }
        self.prepared_default.clone_from(&previous.prepared_default);
        self.tip_entries.clone_from(&previous.tip_entries);
        self.tips.clone_from(&previous.tips);
        self.textures.clone_from(&previous.textures);
        self.mask_lru.clone_from(&previous.mask_lru);
        self.resident_mask_bytes = previous.resident_mask_bytes;
        self.uploaded_tips.clear();
        self.uploaded_textures.clear();
        self.failed_tips.clear();
        self.failed_textures.clear();
        self.requested_masks.clear();
        self.clear_active_assets();
        self.held_asset_wait = None;
        self.stroke_pinned_tips.clear();
        self.stroke_pinned_textures.clear();
        self.pending_tip_imports.clone_from(&previous.pending_tip_imports);
        self.latest_tip_import.clone_from(&previous.latest_tip_import);
        self.pending_texture_imports.clone_from(&previous.pending_texture_imports);
        self.latest_texture_import.clone_from(&previous.latest_texture_import);
        self.recent_choices.clone_from(&previous.recent_choices);
    }
    pub fn merge_entry(&mut self, entry: PaperEntry) {
        let entries = self.entries.get_or_insert_with(Vec::new);
        if let Some(existing) = entries.iter_mut().find(|existing| existing.id == entry.id) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
    }
    pub fn merge_entries(&mut self, incoming: Vec<PaperEntry>) {
        if self.entries.is_none() {
            self.set_entries(incoming);
            return;
        }
        for entry in incoming {
            self.merge_entry(entry);
        }
    }
    pub fn remove_entry(&mut self, id: &str) {
        if let Some(entries) = &mut self.entries {
            entries.retain(|entry| entry.id != id);
        }
        self.images.retain(|(existing, _)| existing != id);
        if let Some((_, _, _, removed)) = self.textures.remove(id) {
            self.resident_mask_bytes = self.resident_mask_bytes.saturating_sub(removed.len());
            self.mask_lru.retain(|(kind, key)| !(*kind == BrushAssetKind::Texture && key == id));
            self.uploaded_textures.remove(id);
        }
        self.sources.retain(|_, source| source.strong_count() != 0);
    }
    pub fn merge_tip_entry(&mut self, entry: PaperEntry) {
        let entries = self.tip_entries.get_or_insert_with(Vec::new);
        if let Some(existing) = entries.iter_mut().find(|existing| existing.id == entry.id) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
    }
    pub fn merge_tip_entries(&mut self, incoming: Vec<PaperEntry>) {
        if self.tip_entries.is_none() {
            self.set_tip_entries(incoming);
            return;
        }
        for entry in incoming {
            self.merge_tip_entry(entry);
        }
    }
    pub fn note_choice(&mut self, kind: BrushAssetKind, picture: &str) {
        let recent = self.recent_choices.entry(kind).or_default();
        recent.retain(|id| id != picture);
        recent.insert(0, picture.into());
        recent.truncate(crate::brush_pictures::RECENT_PICTURES);
    }
    pub fn recent_choices(&self, kind: BrushAssetKind) -> &[String] {
        self.recent_choices.get(&kind).map_or(&[], Vec::as_slice)
    }
    pub fn record_tip_import(&mut self, request: u32, brush: u32, target: crate::TipTarget, replace_first: bool) {
        self.pending_tip_imports.insert(request, (brush, target, replace_first));
        self.latest_tip_import.insert((brush, target), request);
    }
    pub fn record_texture_import(&mut self, request: u32, brush: u32, target: crate::TipTarget) {
        self.pending_texture_imports.insert(request, (brush, target));
        self.latest_texture_import.insert((brush, target), request);
    }
    pub fn take_tip_import(&mut self, request: Option<u32>) -> Option<(u32, crate::TipTarget, bool)> {
        let request = request?;
        let (brush, target, replace_first) = self.pending_tip_imports.remove(&request)?;
        (self.latest_tip_import.get(&(brush, target)) == Some(&request)).then(|| {
            self.latest_tip_import.remove(&(brush, target));
            (brush, target, replace_first)
        })
    }
    pub fn take_texture_import(&mut self, request: Option<u32>) -> BrushImportTarget {
        let Some(request) = request else {
            return BrushImportTarget::Other;
        };
        let Some((brush, target)) = self.pending_texture_imports.remove(&request) else {
            return BrushImportTarget::Other;
        };
        if self.latest_texture_import.get(&(brush, target)) == Some(&request) {
            self.latest_texture_import.remove(&(brush, target));
            BrushImportTarget::Apply(brush, target)
        } else {
            BrushImportTarget::Stale
        }
    }
    pub fn retire_import(&mut self, request: u32) {
        if let Some((brush, target, _)) = self.pending_tip_imports.remove(&request)
            && self.latest_tip_import.get(&(brush, target)) == Some(&request)
        {
            self.latest_tip_import.remove(&(brush, target));
        }
        if let Some(texture) = self.pending_texture_imports.remove(&request)
            && self.latest_texture_import.get(&texture) == Some(&request)
        {
            self.latest_texture_import.remove(&texture);
        }
    }
    pub fn set_tip_entries(&mut self, entries: Vec<PaperEntry>) {
        self.tip_entries = Some(entries);
    }
    fn touch_mask(&mut self, kind: BrushAssetKind, id: &str) {
        if let Some(index) = self.mask_lru.iter().rposition(|(k, k_id)| *k == kind && k_id == id) { self.mask_lru.remove(index); }
        self.mask_lru.push_back((kind, id.to_string()));
    }
    fn keep_mask_entry(
        &mut self, asset: BrushAssetKind, id: &str, kind: layer_core::tip_masks::PictureKind,
        width: u32, height: u32, pixels: Arc<[u8]>,
    ) -> Option<TipMask> {
        let expected = (width as usize).saturating_mul(height as usize).saturating_mul(kind.channels());
        if !valid_paper_id(id) || width == 0 || height == 0 || pixels.len() != expected { return None; }
        let old = match asset {
            BrushAssetKind::Tip => self.tips.insert(id.to_string(), (kind, width, height, pixels.clone())).map(|t| t.3.len()),
            BrushAssetKind::Texture => self.textures.insert(id.to_string(), (kind, width, height, pixels.clone())).map(|t| t.3.len()),
        };
        self.resident_mask_bytes = self.resident_mask_bytes.saturating_sub(old.unwrap_or(0)).saturating_add(pixels.len());
        self.requested_masks.remove(&(asset, id.to_string()));
        match asset {
            BrushAssetKind::Tip => { self.failed_tips.remove(id); }
            BrushAssetKind::Texture => { self.failed_textures.remove(id); }
        }
        self.touch_mask(asset, id);
        Some((kind, width, height, pixels))
    }
    pub fn has_tip(&self, id: &str) -> bool { self.tips.contains_key(id) }
    pub fn has_texture(&self, id: &str) -> bool { self.textures.contains_key(id) }
    pub fn keep_tip_picture(&mut self, id: &str, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: Arc<[u8]>) -> Option<TipMask> {
        self.keep_mask_entry(BrushAssetKind::Tip, id, kind, width, height, pixels)
    }
    pub fn keep_texture_picture(&mut self, id: &str, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: Arc<[u8]>) -> Option<TipMask> {
        self.keep_mask_entry(BrushAssetKind::Texture, id, kind, width, height, pixels)
    }
    pub fn keep_texture(&mut self, id: &str, width: u32, height: u32, pixels: Arc<[u8]>) -> Option<TextureMask> {
        self.keep_mask_entry(BrushAssetKind::Texture, id, layer_core::tip_masks::PictureKind::Gray, width, height, pixels)
            .map(|(_, w, h, px)| (w, h, px))
    }
    pub fn evict_unpinned_masks(&mut self, pinned_tips: &BTreeSet<String>, pinned_textures: &BTreeSet<String>, budget_bytes: usize) -> Vec<layer_core::AssetId> {
        let (mut evicted, mut index) = (Vec::new(), 0);
        while self.resident_mask_bytes > budget_bytes && index < self.mask_lru.len() {
            let (kind, id) = &self.mask_lru[index];
            let pinned = match kind { BrushAssetKind::Tip => pinned_tips.contains(id), BrushAssetKind::Texture => pinned_textures.contains(id) };
            if pinned { index += 1; continue; }
            let (kind, id) = self.mask_lru.remove(index).unwrap();
            let (removed_bytes, asset_id) = match kind {
                BrushAssetKind::Tip => {
                    self.uploaded_tips.remove(&id);
                    (self.tips.remove(&id).map(|(_, _, _, px)| px.len()), layer_core::tip_masks::tip_asset_id(&id))
                }
                BrushAssetKind::Texture => {
                    self.uploaded_textures.remove(&id);
                    (self.textures.remove(&id).map(|(_, _, _, px)| px.len()), layer_core::paper::paper_asset_id(&id))
                }
            };
            if let Some(len) = removed_bytes { self.resident_mask_bytes = self.resident_mask_bytes.saturating_sub(len); }
            evicted.push(layer_core::AssetId::from(asset_id.as_str()));
        }
        evicted
    }
    pub fn tip_pixels(&mut self, id: &str) -> Option<TipMask> { let m = self.tips.get(id).cloned()?; self.touch_mask(BrushAssetKind::Tip, id); Some(m) }
    pub fn texture_pixels(&mut self, id: &str) -> Option<TipMask> { let m = self.textures.get(id).cloned()?; self.touch_mask(BrushAssetKind::Texture, id); Some(m) }
    pub fn texture_mask_ref(&self, id: &str) -> Option<TipMask> { self.textures.get(id).cloned() }
    pub fn tip_kind(&self, id: &str) -> Option<layer_core::tip_masks::PictureKind> {
        self.tips.get(id).map(|t| t.0).or_else(|| {
            self.tip_entries
                .iter()
                .flatten()
                .find(|entry| entry.id == id)
                .and_then(|entry| layer_core::tip_masks::preview_kind(entry.preview.len()))
        })
    }
    pub fn texture_kind(&self, id: &str) -> Option<layer_core::tip_masks::PictureKind> { self.textures.get(id).map(|t| t.0) }
    #[cfg(test)]
    pub fn resident_mask_bytes(&self) -> usize { self.resident_mask_bytes }
    pub fn cached_tips(&self) -> Vec<(String, TipMask)> {
        self.tips
            .iter()
            .map(|(id, tip)| (id.clone(), tip.clone()))
            .collect()
    }
    pub fn cached_textures(&self) -> Vec<(String, TipMask)> {
        self.textures
            .iter()
            .map(|(id, texture)| (id.clone(), texture.clone()))
            .collect()
    }
    pub fn tip_tile_preview(&self, id: &str) -> Option<TilePreview> {
        let (base, _) = tile_preview_base(id);
        if let Some(preview) = layer_core::tip_masks::builtin_tip_preview(base) {
            return Some(TilePreview::Pixels(TilePixels::Builtin(preview)));
        }
        let raw = layer_core::tip_masks::tip_id_from_asset(base).unwrap_or(base);
        let loaded = self.tips.get(raw);
        if let Some(entry) = self.tip_entries.iter().flatten().find(|entry| entry.id == raw)
            && loaded.is_none_or(|tip| layer_core::tip_masks::preview_kind(entry.preview.len()) == Some(tip.0))
        {
            return Some(TilePreview::Pixels(TilePixels::Shared(entry.preview.clone())));
        }
        loaded.cloned().map(TilePreview::Picture)
    }
    pub fn tip_preview(&self, id: &str) -> Option<TilePixels> {
        self.tip_tile_preview(id).map(TilePreview::into_pixels)
    }
    pub fn image(&self, id: &str) -> Option<&Image> {
        self.images.iter().find(|(entry, _)| entry == id).map(|(_, image)| image)
    }
    pub fn set_entries(&mut self, entries: Vec<PaperEntry>) {
        self.images.retain(|(id, _)| entries.iter().any(|entry| entry.id == *id));
        self.sources.retain(|_, source| source.strong_count() != 0);
        self.entries = Some(entries);
    }
    pub fn retain_source(&mut self, id: &str, image: &Image) {
        if Some(image.id()) == paper_image_id(id) {self.sources.insert(id.to_string(),Arc::downgrade(image.storage()));}
    }
    pub fn keep(&mut self, id: &str, image: SourceImage) -> Option<Image> {
        self.keep_image(id, Image::with_id(paper_image_id(id)?, Arc::new(image)))
    }
    pub fn keep_image(&mut self, id: &str, image: Image) -> Option<Image> {
        if Some(image.id()) != paper_image_id(id) { return None; }
        self.sources.retain(|_, source| source.strong_count() != 0);
        let image = match self.sources.get(id).and_then(Weak::upgrade) {
            Some(source) => Image::with_id(image.id(), source),
            None => image,
        };
        self.sources.insert(id.to_string(), Arc::downgrade(image.storage()));
        self.images.retain(|(entry, _)| entry != id);
        self.images.push((id.to_string(), image.clone()));
        if self.images.len() > LOADED_IMAGES { self.images.remove(0); }
        Some(image)
    }
    pub fn entry_of(&self, image: &Image) -> Option<&PaperEntry> {
        self.entries.iter().flatten().find(|entry| paper_image_id(&entry.id) == Some(image.id()))
    }
    pub fn preview(&self, id: &str) -> Option<Arc<[u8]>> {
        layer_core::paper::built_in_papers().iter().find(|paper| &*paper.id == id).map(|paper| paper.preview.clone())
            .or_else(|| self.entries.iter().flatten().find(|entry| entry.id == id).map(|entry| entry.preview.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_papers_keep_one_identity_and_names_are_plain_text() {
        let id = "0123456789abcdef".repeat(4);
        assert!(valid_paper_id(&id));
        assert!(!valid_paper_id("../escape"));
        assert_eq!(paper_image_id(&id).unwrap().bytes(), [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        assert_eq!(paper_name("  scan_0042 "), Some("scan_0042".into()));
        assert_eq!(paper_name(" \n"), None);
        assert_eq!(paper_name(&"x".repeat(100)).unwrap().len(), 64);
    }

    #[test]
    fn paper_source_registry_does_not_retain_pixels_after_owners_retire() {
        let mut builder = layer_core::color::source::SourceBuilder::new([1,1],
            layer_core::color::source::SourceInterpretation { channels:layer_core::color::source::SourceChannels::Gray,
                depth:layer_core::color::SampleDepth::U8,profile:Default::default(),profile_assumed:false },1 << 20).unwrap();
        builder.push_row(&[127]).unwrap();
        let mut library = PaperLibrary::default();
        let source = builder.finish().unwrap();let id = paper_identity(&source).unwrap();
        let image = library.keep(&id,source).unwrap();
        let source = Arc::downgrade(image.storage());
        library.set_entries(Vec::new());
        assert!(source.upgrade().is_some());
        let mut inherited = PaperLibrary::default(); inherited.inherit(&library);
        assert!(inherited.sources[&id].upgrade().is_some());
        drop(image);
        assert!(source.upgrade().is_none(),"weak canonical owners must not retain pixels");
        library.set_entries(Vec::new()); inherited.set_entries(Vec::new());
        assert!(library.sources.is_empty() && inherited.sources.is_empty());
        assert!(library.images.is_empty() && inherited.images.is_empty());
    }

    #[test]
    fn resident_mask_lru_caps_bytes_and_keeps_pinned_assets() {
        let mut library = PaperLibrary::default();
        let tip_a = "aa".repeat(32);
        let tip_b = "bb".repeat(32);
        let tex_c = "cc".repeat(32);
        let tip_d = "dd".repeat(32);
        library.keep_tip_picture(&tip_a, layer_core::tip_masks::PictureKind::Gray, 16, 16, vec![1u8; 256].into()).unwrap();
        library.keep_tip_picture(&tip_b, layer_core::tip_masks::PictureKind::Gray, 16, 16, vec![2u8; 256].into()).unwrap();
        library.keep_texture(&tex_c, 16, 16, vec![3u8; 256].into()).unwrap();
        assert!(library.tip_pixels(&tip_a).is_some());
        library.keep_tip_picture(&tip_d, layer_core::tip_masks::PictureKind::Gray, 16, 16, vec![4u8; 256].into()).unwrap();

        let mut pinned_tips = BTreeSet::new();
        pinned_tips.insert(tip_b.clone());
        let pinned_textures = BTreeSet::new();

        let evicted = library.evict_unpinned_masks(&pinned_tips, &pinned_textures, 512);
        assert_eq!(evicted.len(), 2);
        assert_eq!(evicted[0], layer_core::AssetId::from(layer_core::paper::paper_asset_id(&tex_c).as_str()));
        assert_eq!(evicted[1], layer_core::AssetId::from(layer_core::tip_masks::tip_asset_id(&tip_a).as_str()));
        assert_eq!(library.resident_mask_bytes(), 512);
        assert!(library.tip_pixels(&tip_b).is_some());
        assert!(library.tip_pixels(&tip_d).is_some());
        assert!(library.texture_pixels(&tex_c).is_none());
        assert!(library.tip_pixels(&tip_a).is_none());
    }

    #[test]
    fn library_tip_keeps_visible_srgb_colors_converts_profiles_and_keeps_monochrome_as_mask() {
        use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
        use layer_core::tip_masks::PictureKind;

        let make = |extent: [u32; 2], channels: SourceChannels, profile: ColorProfile, px: &dyn Fn(u32, u32) -> Vec<u8>| {
            let mut b = SourceBuilder::new(extent, SourceInterpretation { channels, depth: SampleDepth::U8, profile, profile_assumed: false }, 1 << 24).unwrap();
            for y in 0..extent[1] {
                let row: Vec<u8> = (0..extent[0]).flat_map(|x| px(x, y)).collect();
                b.push_row(&row).unwrap();
            }
            b.finish().unwrap()
        };

        let srgb_rgba = make([8, 6], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::Srgb), &|x, _| {
            if x < 4 { vec![230, 40, 20, 180] } else { vec![10, 200, 30, 0] }
        });
        let pic = library_tip(&srgb_rgba, &|| false).unwrap();
        assert_eq!((pic.kind, pic.width, pic.height), (PictureKind::Rgba, 8, 8));
        assert_eq!(&pic.pixels[0..4], &[0, 0, 0, 0]);
        assert_eq!(&pic.pixels[8 * 4..8 * 4 + 4], &[230, 40, 20, 180]);
        assert_eq!(&pic.pixels[(8 + 5) * 4..(8 + 5) * 4 + 4], &[0, 0, 0, 0]);

        let opaque_rgb = make([10, 6], SourceChannels::Rgb, ColorProfile::Builtin(RgbSpace::Srgb), &|x, _| {
            if x < 5 { vec![60, 40, 30] } else { vec![252, 248, 245] }
        });
        let (mw, mh, mp) = layer_core::tip_masks::tip_mask_from_source(&opaque_rgb, &|| false).unwrap();
        assert_eq!(library_tip(&opaque_rgb, &|| false).unwrap(), layer_core::tip_masks::TipPicture { kind: PictureKind::Gray, width: mw, height: mh, pixels: mp });

        let opaque_rgba = make([10, 6], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::Srgb), &|x, _| {
            if x < 5 { vec![60, 40, 30, 255] } else { vec![252, 248, 245, 255] }
        });
        let (mw, mh, mp) = layer_core::tip_masks::tip_mask_from_source(&opaque_rgba, &|| false).unwrap();
        assert_eq!(library_tip(&opaque_rgba, &|| false).unwrap(), layer_core::tip_masks::TipPicture { kind: PictureKind::Gray, width: mw, height: mh, pixels: mp });

        let hidden_only = make([8, 8], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::Srgb), &|x, _| {
            if x < 4 { vec![120, 120, 120, 200] } else { vec![255, 0, 0, 0] }
        });
        let pic_hidden = library_tip(&hidden_only, &|| false).unwrap();
        let (mw, mh, mp) = layer_core::tip_masks::tip_mask_from_source(&hidden_only, &|| false).unwrap();
        assert_eq!(pic_hidden, layer_core::tip_masks::TipPicture { kind: PictureKind::Gray, width: mw, height: mh, pixels: mp });

        let p3_gray = make([4, 4], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::DisplayP3), &|x, _| {
            if x < 2 { vec![140, 140, 140, 255] } else { vec![0, 0, 0, 0] }
        });
        assert_eq!(library_tip(&p3_gray, &|| false).unwrap().kind, PictureKind::Gray);

        let p3_green = make([4, 4], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::DisplayP3), &|x, _| {
            if x < 2 { vec![0, 200, 0, 255] } else { vec![0, 0, 0, 0] }
        });
        let p3_pic = library_tip(&p3_green, &|| false).unwrap();
        assert_eq!(p3_pic.kind, PictureKind::Rgba);
        assert!(p3_pic.pixels[1] > 190 && p3_pic.pixels[0] == 0 && p3_pic.pixels[3] == 255, "P3 green converted to sRGB: {:?}", &p3_pic.pixels[..4]);

        let big_edge = make([600, 300], SourceChannels::Rgba, ColorProfile::Builtin(RgbSpace::Srgb), &|x, _| {
            if x < 300 { vec![255, 0, 0, 255] } else { vec![0, 0, 0, 0] }
        });
        let scaled = library_tip(&big_edge, &|| false).unwrap();
        assert_eq!((scaled.kind, scaled.width, scaled.height), (PictureKind::Rgba, 512, 512));
        for px in scaled.pixels.as_chunks::<4>().0 {
            if px[3] > 0 {
                assert_eq!(&px[..3], &[255, 0, 0], "premultiplied downscale leaves no dark fringe");
            }
        }

        let cmyk = make([4, 4], SourceChannels::Cmyk, ColorProfile::Builtin(RgbSpace::Srgb), &|_, _| vec![0, 255, 255, 0]);
        assert_eq!(library_tip(&cmyk, &|| false), Err(PaperLibraryError::Unsupported));

        assert_eq!(tile_preview_base("tip://abc"), ("tip://abc", false));
        assert_eq!(tile_preview_base("tip://abc#color"), ("tip://abc", true));
        assert_eq!(tile_preview_base("paper://document#color"), ("paper://document#color", false));
    }
}
