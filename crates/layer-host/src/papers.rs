use layer_core::color::source::SourceImage;
use layer_core::package::session_store::atomic_publish;
use layer_ui::paper_library::{
    BRUSH_ASSET_BYTES, BRUSH_ASSET_ENTRIES, BrushAssetCapacity, BrushAssetKind, PaperCapture,
    PaperEntry, PaperLibraryError, PaperRequest, PaperResult, paper_identity, sha256_hex, valid_paper_id,
};
pub use layer_ui::paper_library::canonical_source;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type BrushAssetKey = (Option<BrushAssetKind>, String);
const BRUSH_ASSET_PREFIXES: [(Option<BrushAssetKind>, &str); 3] = [(Some(BrushAssetKind::Tip), "tip"), (Some(BrushAssetKind::Texture), "tex"), (None, "src")];
pub const BRUSH_PICTURE_STEP_BYTES: usize = 1024 * 1024;
pub const BRUSH_PICTURE_STEP_COUNT: usize = 128;

fn brush_asset_name(kind: Option<BrushAssetKind>, separator: char, id: &str) -> String {
    let (_, prefix) = BRUSH_ASSET_PREFIXES.into_iter().find(|(known, _)| *known == kind).unwrap();
    format!("{prefix}{separator}{id}")
}
fn parse_brush_asset_name(name: &str, separator: char) -> Option<BrushAssetKey> {
    let (prefix, id) = name.split_once(separator).filter(|(_, id)| valid_paper_id(id))?;
    BRUSH_ASSET_PREFIXES.into_iter().find(|(_, known)| *known == prefix).map(|(kind, _)| (kind, id.to_owned()))
}

fn check_new_picture(existing: &HashSet<BrushAssetKey>, added_bytes: &mut u64, name: &str, png: &[u8]) -> Result<bool, PaperLibraryError> {
    if existing.contains(&(None, name.to_owned())) { return Ok(false); }
    if sha256_hex(png) != name { return Err(PaperLibraryError::Unsupported); }
    *added_bytes = added_bytes.saturating_add(png.len() as u64);
    Ok(true)
}
fn check_brush_capacity(existing: &HashSet<BrushAssetKey>, used_bytes: u64, added_entries: usize, added_bytes: u64) -> Result<(), PaperLibraryError> {
    BrushAssetCapacity { used_entries: existing.len(), max_entries: BRUSH_ASSET_ENTRIES, used_bytes, max_bytes: BRUSH_ASSET_BYTES }
        .fits(added_entries, added_bytes).then_some(()).ok_or(PaperLibraryError::Full)
}

static LIBRARY: Mutex<()> = Mutex::new(());
const INDEX: &str = "index.json";
const MAX_INDEX_BYTES: u64 = 1 << 20;
const MAX_PAPER_BYTES: u64 = 64 << 20;

#[derive(Default, Serialize, Deserialize)]
struct Index {
    papers: Vec<Named>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tips: Vec<Named>,
}
#[derive(Serialize, Deserialize)]
struct Named {
    id: String,
    name: String,
}

fn load_stored_texture(id: &str, png: &[u8], retained: &[layer_core::authored::Image]) -> Result<PaperResult, String> {
    match layer_ui::paper_library::stored_paper(id, png) {
        Ok(paper) => {
            let source = canonical_source(id, paper, retained)?;
            let mask = layer_ui::paper_library::texture_mask(&source);
            Ok(PaperResult::Loaded(id.to_owned(), source, mask))
        }
        Err(error) => match layer_ui::paper_library::stored_strip_picture(id, png) {
            Ok(picture) => Ok(PaperResult::TextureLoaded(
                id.to_owned(),
                picture.kind,
                picture.width,
                picture.height,
                picture.pixels.into(),
            )),
            Err(_) => Err(error),
        },
    }
}

fn image(directory: &Path, id: &str) -> PathBuf { directory.join(format!("{id}.png")) }
fn preview(directory: &Path, id: &str) -> PathBuf { directory.join(format!("{id}.preview")) }
fn tip_image(directory: &Path, id: &str) -> PathBuf { directory.join(format!("tip-{id}.png")) }
fn tip_preview(directory: &Path, id: &str) -> PathBuf { directory.join(format!("tip-{id}.preview")) }
fn brush_assets_dir(directory: &Path) -> PathBuf { directory.join("brush-assets") }
fn brush_asset_path(directory: &Path, kind: Option<BrushAssetKind>, id: &str) -> PathBuf {
    brush_assets_dir(directory).join(format!("{}.png", brush_asset_name(kind, '-', id)))
}
#[cfg(not(target_arch = "wasm32"))]
fn lock_brush_assets(directory: &Path) -> Result<std::fs::File, String> {
    let dir = brush_assets_dir(directory);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let f = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dir.join(".lock")).map_err(|e| e.to_string())?;
    f.lock().map_err(|e| e.to_string())?;
    Ok(f)
}
#[cfg(not(target_arch = "wasm32"))]
fn scan_brush_assets(directory: &Path) -> Result<(HashSet<BrushAssetKey>, u64), String> {
    let Ok(entries) = std::fs::read_dir(brush_assets_dir(directory)) else { return Ok((HashSet::new(), 0)); };
    let (mut existing, mut bytes) = (HashSet::new(), 0u64);
    for entry in entries.flatten() {
        let Some(key) = entry.file_name().to_str().and_then(|s| s.strip_suffix(".png")).and_then(|s| parse_brush_asset_name(s, '-')) else { continue };
        if let Ok(meta) = entry.metadata() && meta.is_file() { existing.insert(key); bytes = bytes.saturating_add(meta.len()); }
    }
    Ok((existing, bytes))
}
#[cfg(not(target_arch = "wasm32"))]
pub fn brush_asset_inventory(directory: &Path) -> Result<(BrushAssetCapacity, HashSet<String>), String> {
    let (_g, _l) = (LIBRARY.lock().map_err(|_| "Paper library is unavailable")?, lock_brush_assets(directory)?);
    let (existing, used_bytes) = scan_brush_assets(directory)?;
    let capacity = BrushAssetCapacity { used_entries: existing.len(), max_entries: BRUSH_ASSET_ENTRIES, used_bytes, max_bytes: BRUSH_ASSET_BYTES };
    let ids = existing.into_iter().filter_map(|(kind, id)| kind.is_none().then_some(id)).collect();
    Ok((capacity, ids))
}
#[cfg(not(target_arch = "wasm32"))]
pub fn brush_asset_capacity(directory: &Path) -> Result<BrushAssetCapacity, String> {
    brush_asset_inventory(directory).map(|(capacity, _)| capacity)
}
#[cfg(not(target_arch = "wasm32"))]
fn admit_brush_assets_checked(directory: &Path, pictures: &BTreeMap<String, Vec<u8>>, cancelled: impl Fn() -> bool) -> Result<bool, PaperLibraryError> {
    if cancelled() { return Ok(false); }
    let (_g, _l) = (LIBRARY.lock().map_err(|_| "Paper library is unavailable".to_string())?, lock_brush_assets(directory).map_err(PaperLibraryError::Failed)?);
    let (existing, used_bytes) = scan_brush_assets(directory).map_err(PaperLibraryError::Failed)?;
    let (mut staged, mut added_bytes) = (Vec::new(), 0u64);
    for (name, png) in pictures {
        if cancelled() { return Ok(false); }
        if check_new_picture(&existing, &mut added_bytes, name, png)? { staged.push((name, png)); }
    }
    check_brush_capacity(&existing, used_bytes, staged.len(), added_bytes)?;
    if cancelled() { return Ok(false); }
    for (name, png) in staged {
        atomic_publish(&brush_asset_path(directory, None, name), |f| std::io::Write::write_all(f, png).map_err(|e| e.to_string()), || Ok(()))?;
    }
    Ok(true)
}
#[cfg(not(target_arch = "wasm32"))]
pub fn admit_brush_assets(directory: &Path, pictures: &BTreeMap<String, Vec<u8>>) -> Result<(), PaperLibraryError> {
    admit_brush_assets_checked(directory, pictures, || false).map(|_| ())
}
#[cfg(not(target_arch = "wasm32"))]
pub fn sweep_brush_assets(directory: &Path, referenced: &BTreeSet<String>) -> Result<usize, String> {
    let (_g, _l) = (LIBRARY.lock().map_err(|_| "Paper library is unavailable")?, lock_brush_assets(directory)?);
    let mut removed = 0usize;
    for (kind, id) in scan_brush_assets(directory)?.0 {
        if !referenced.contains(&id) {
            match std::fs::remove_file(brush_asset_path(directory, kind, &id)) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(removed)
}
pub fn read_tip_png(directory: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid_paper_id(id) { return Err("Unknown tip image".into()); }
    read_bounded(&tip_image(directory, id), MAX_PAPER_BYTES).or_else(|_| read_brush_asset(directory, BrushAssetKind::Tip, id))
}
pub fn read_texture_png(directory: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid_paper_id(id) { return Err("Unknown paper".into()); }
    read_bounded(&image(directory, id), MAX_PAPER_BYTES).or_else(|_| read_brush_asset(directory, BrushAssetKind::Texture, id))
}
fn read_brush_asset(directory: &Path, kind: BrushAssetKind, id: &str) -> Result<Vec<u8>, String> {
    let read = |kind| read_bounded(&brush_asset_path(directory, kind, id), MAX_PAPER_BYTES);
    read(Some(kind)).or_else(|_| read(None))
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).map_err(|e| e.to_string())?.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit { return Err("Stored paper is too large".into()); }
    Ok(bytes)
}

fn parse_named_list(value: Option<&serde_json::Value>) -> Vec<Named> {
    let Some(items) = value.and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let named: Named = serde_json::from_value(item.clone()).ok()?;
            let name = layer_ui::paper_library::paper_name(&named.name)?;
            valid_paper_id(&named.id).then_some(Named { id: named.id, name })
        })
        .collect()
}

fn parse_index(bytes: &[u8]) -> Index {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Index::default();
    };
    let Some(object) = value.as_object() else {
        return Index::default();
    };
    Index {
        papers: parse_named_list(object.get("papers")),
        tips: parse_named_list(object.get("tips")),
    }
}

fn read_index(directory: &Path) -> Result<Index, String> {
    match read_bounded(&directory.join(INDEX), MAX_INDEX_BYTES) {
        Ok(bytes) => Ok(parse_index(&bytes)),
        Err(_) if !directory.join(INDEX).exists() => Ok(Index::default()),
        Err(error) => Err(error),
    }
}

fn write_index(directory: &Path, index: &Index) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    atomic_publish(&directory.join(INDEX), |file| serde_json::to_writer(file, index).map_err(|e| e.to_string()), || Ok(()))
}

fn entries(directory: &Path, index: &Index) -> Vec<PaperEntry> {
    index.papers.iter().filter(|named| valid_paper_id(&named.id)).filter_map(|named| {
        let bytes = std::fs::metadata(image(directory, &named.id)).ok()?.len();
        let size = layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE;
        let preview = read_bounded(&preview(directory, &named.id), size as u64).ok().filter(|p| p.len() == size)
            .or_else(|| {
                let paper = layer_core::paper::decode_png(&read_bounded(&image(directory, &named.id), MAX_PAPER_BYTES).ok()?).ok()?;
                layer_core::paper::image_preview(&paper).ok()
            })?;
        Some(PaperEntry { id: named.id.clone(), name: named.name.clone(), bytes, preview: preview.into() })
    }).collect()
}

pub fn list(directory: &Path) -> Result<Vec<PaperEntry>, String> {
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable")?;
    Ok(entries(directory, &read_index(directory)?))
}

pub fn store(directory: &Path, paper: &SourceImage, name: &str) -> Result<(String, Vec<PaperEntry>), PaperLibraryError> {
    let id = paper_identity(paper)?;
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable".to_string())?;
    let mut index = read_index(directory)?;
    let present = index.papers.iter().any(|named| named.id == id);
    if !present || load(directory, &id).is_err() {
        let prepared = layer_ui::paper_library::prepare_paper(&id, paper, name, &entries(directory, &index))?;
        std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        atomic_publish(&image(directory, &id), |file| std::io::Write::write_all(file, &prepared.png).map_err(|e| e.to_string()), || Ok(()))?;
        std::fs::write(preview(directory, &id), &prepared.preview).map_err(|e| e.to_string())?;
        if !present {
            index.papers.push(Named { id: id.clone(), name: prepared.name });
            write_index(directory, &index)?;
        }
    }
    Ok((id, entries(directory, &index)))
}

pub fn import(directory: &Path, source: &SourceImage, name: &str, cancelled: &dyn Fn() -> bool) -> Result<(String, SourceImage, Vec<PaperEntry>), PaperLibraryError> {
    let paper = layer_ui::paper_library::library_paper(source, cancelled)?;
    let (id, entries) = store(directory, &paper, name)?;
    Ok((id, paper, entries))
}

fn tip_entries(directory: &Path, index: &Index) -> Vec<PaperEntry> {
    let max_preview = (layer_core::tip_masks::TIP_PREVIEW_SIZE * layer_core::tip_masks::TIP_PREVIEW_SIZE * 4) as u64;
    index.tips.iter().filter(|named| valid_paper_id(&named.id)).filter_map(|named| {
        let bytes = std::fs::metadata(tip_image(directory, &named.id)).ok()?.len();
        let preview = read_bounded(&tip_preview(directory, &named.id), max_preview)
            .ok()
            .filter(|p| layer_core::tip_masks::preview_kind(p.len()).is_some())
            .or_else(|| {
                let picture = layer_core::tip_masks::decode_tip_picture_png(&read_bounded(&tip_image(directory, &named.id), MAX_PAPER_BYTES).ok()?).ok()?;
                Some(picture.preview_pixels())
            })?;
        Some(PaperEntry { id: named.id.clone(), name: named.name.clone(), bytes, preview: preview.into() })
    }).collect()
}

pub fn list_tips(directory: &Path) -> Result<Vec<PaperEntry>, String> {
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable")?;
    Ok(tip_entries(directory, &read_index(directory)?))
}

pub fn store_tip_picture(
    directory: &Path,
    picture: &layer_core::tip_masks::TipPicture,
    name: &str,
) -> Result<(String, Vec<PaperEntry>), PaperLibraryError> {
    let id = picture.identity();
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable".to_string())?;
    let mut index = read_index(directory)?;
    let present = index.tips.iter().any(|named| named.id == id);
    if !present || load_tip_picture(directory, &id).is_err() {
        let prepared = layer_ui::paper_library::prepare_tip_picture(&id, picture, name, &tip_entries(directory, &index))?;
        std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        atomic_publish(&tip_image(directory, &id), |file| std::io::Write::write_all(file, &prepared.png).map_err(|e| e.to_string()), || Ok(()))?;
        std::fs::write(tip_preview(directory, &id), &prepared.preview).map_err(|e| e.to_string())?;
        if !present {
            index.tips.push(Named { id: id.clone(), name: prepared.name });
            write_index(directory, &index)?;
        }
    }
    Ok((id, tip_entries(directory, &index)))
}

pub fn store_tip(directory: &Path, width: u32, height: u32, pixels: &[u8], name: &str) -> Result<(String, Vec<PaperEntry>), PaperLibraryError> {
    let picture = layer_core::tip_masks::TipPicture {
        kind: layer_core::tip_masks::PictureKind::Gray,
        width,
        height,
        pixels: pixels.to_vec(),
    };
    store_tip_picture(directory, &picture, name)
}

pub type ImportedTip = (String, layer_core::tip_masks::TipPicture, Vec<PaperEntry>);

pub fn import_tip(directory: &Path, source: &SourceImage, name: &str, cancelled: &dyn Fn() -> bool) -> Result<ImportedTip, PaperLibraryError> {
    let picture = layer_ui::paper_library::library_tip(source, cancelled)?;
    let (id, entries) = store_tip_picture(directory, &picture, name)?;
    Ok((id, picture, entries))
}

pub fn load_tip_picture(directory: &Path, id: &str) -> Result<layer_core::tip_masks::TipPicture, String> {
    if !valid_paper_id(id) { return Err("Unknown tip image".into()); }
    layer_ui::paper_library::stored_tip_picture(id, &read_tip_png(directory, id)?)
}

pub fn load_tip(directory: &Path, id: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let picture = load_tip_picture(directory, id)?;
    Ok((picture.width, picture.height, picture.alpha_mask()))
}

#[derive(Clone)]
pub struct PreparedPaper {
    pub texture: Option<layer_core::TextureSource>,
    pub identity: Option<String>,
    pub warning: Option<String>,
}
impl PreparedPaper {
    pub fn apply<R: layer_render::CanvasRenderer>(self, session: &mut layer_ui::UiSession<R>) -> layer_ui::UiChange {
        session.initialize_paper(self.identity, self.texture, self.warning)
    }
}
pub fn resolve(material: &layer_ui::paper_library::PaperMaterial, directory: Option<&Path>, localization: &layer_ui::Localizer) -> PreparedPaper {
    use layer_ui::paper_library::PaperMaterial;
    match material {
        PaperMaterial::Ready(texture) => PreparedPaper { texture: texture.clone(), identity: None, warning: None },
        PaperMaterial::Stored { id, fallback } => {
            let loaded = directory.and_then(|directory| load(directory, id).ok());
            let texture = loaded.map(|image| layer_core::TextureSource::Image(layer_core::authored::Image::with_id(
                layer_ui::paper_library::paper_image_id(id).unwrap(), std::sync::Arc::new(image))));
            let warning = texture.is_none().then(|| layer_ui::file_open_failure(localization, &format!("{id}.png")));
            PreparedPaper { texture: texture.or_else(|| fallback.clone()), identity: Some(id.clone()), warning }
        }
    }
}

pub fn load(directory: &Path, id: &str) -> Result<SourceImage, String> {
    if !valid_paper_id(id) { return Err("Unknown paper".into()); }
    layer_ui::paper_library::stored_paper(id, &read_texture_png(directory, id)?)
}

pub fn rename(directory: &Path, id: &str, name: &str) -> Result<Vec<PaperEntry>, String> {
    let name = layer_ui::paper_library::paper_name(name).ok_or("Name the paper")?;
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable")?;
    let mut index = read_index(directory)?;
    index.papers.iter_mut().find(|named| named.id == id).ok_or("Unknown paper")?.name = name;
    write_index(directory, &index)?;
    Ok(entries(directory, &index))
}

pub fn delete(directory: &Path, id: &str) -> Result<Vec<PaperEntry>, String> {
    if !valid_paper_id(id) { return Err("Unknown paper".into()); }
    let _guard = LIBRARY.lock().map_err(|_| "Paper library is unavailable")?;
    let mut index = read_index(directory)?;
    index.papers.retain(|named| named.id != id);
    write_index(directory, &index)?;
    for path in [image(directory, id), preview(directory, id)] {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
            _ => {}
        }
    }
    Ok(entries(directory, &index))
}

#[derive(Clone, Debug)]
pub struct PaperStore {
    #[cfg(not(target_arch = "wasm32"))]
    directory: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl PaperStore {
    pub fn directory(directory: PathBuf) -> Self { Self { directory } }
    pub fn in_roots(roots: Option<crate::StorageRoots>) -> Option<Self> {
        roots.map(|roots| Self::directory(roots.papers()))
    }
    pub async fn list_both(&self) -> (Result<PaperResult, String>, Result<PaperResult, String>) {
        (list(&self.directory).map(PaperResult::Entries), list_tips(&self.directory).map(PaperResult::TipEntries))
    }
    pub async fn brush_asset_inventory(&self) -> Result<(BrushAssetCapacity, HashSet<String>), String> {
        brush_asset_inventory(&self.directory)
    }
    pub async fn brush_asset_capacity(&self) -> Result<BrushAssetCapacity, String> {
        brush_asset_capacity(&self.directory)
    }
    pub async fn admit_brush_assets<F: std::future::Future<Output = ()>>(&self, pictures: BTreeMap<String, Vec<u8>>, cancelled: impl Fn() -> bool, _yield_turn: impl Fn() -> F) -> Result<bool, PaperLibraryError> {
        admit_brush_assets_checked(&self.directory, &pictures, cancelled)
    }
    pub async fn sweep_brush_assets(&self, referenced: &BTreeSet<String>) -> Result<usize, String> {
        sweep_brush_assets(&self.directory, referenced)
    }
    pub async fn read_asset_png(&self, kind: BrushAssetKind, id: &str) -> Result<Vec<u8>, String> {
        match kind {
            BrushAssetKind::Tip => read_tip_png(&self.directory, id),
            BrushAssetKind::Texture => read_texture_png(&self.directory, id),
        }
    }
    pub async fn work(
        &self,
        capture: &PaperCapture,
        localization: &layer_ui::Localizer,
        file: Option<(impl std::io::Read + std::io::Seek, &str)>,
        cancelled: &std::sync::atomic::AtomicBool,
        decode: crate::photo_reader::Decoder,
    ) -> Result<PaperResult, String> {
        work_native(&self.directory, capture, localization, file, cancelled, decode)
    }
}

#[cfg(target_arch = "wasm32")]
impl PaperStore {
    pub fn browser() -> Self { Self {} }
    pub fn in_roots(_roots: Option<crate::StorageRoots>) -> Option<Self> { None }
    pub async fn list_both(&self) -> (Result<PaperResult, String>, Result<PaperResult, String>) {
        (browser::list_store(browser::PAPERS, false).await.map(PaperResult::Entries),
         browser::list_store(browser::TIPS, true).await.map(PaperResult::TipEntries))
    }
    pub async fn brush_asset_inventory(&self) -> Result<(BrushAssetCapacity, HashSet<String>), String> {
        browser::brush_asset_inventory().await
    }
    pub async fn brush_asset_capacity(&self) -> Result<BrushAssetCapacity, String> {
        browser::brush_asset_capacity().await
    }
    pub async fn admit_brush_assets<F: std::future::Future<Output = ()> + 'static>(&self, pictures: BTreeMap<String, Vec<u8>>, cancelled: impl Fn() -> bool + 'static, yield_turn: impl Fn() -> F + 'static) -> Result<bool, PaperLibraryError> {
        browser::admit_brush_assets(pictures, cancelled, yield_turn).await
    }
    pub async fn sweep_brush_assets(&self, referenced: &BTreeSet<String>) -> Result<usize, String> {
        browser::sweep_brush_assets(referenced).await
    }
    pub async fn read_asset_png(&self, kind: BrushAssetKind, id: &str) -> Result<Vec<u8>, String> {
        browser::read_asset_png(kind, id).await
    }
    pub async fn work(
        &self,
        capture: &PaperCapture,
        localization: &layer_ui::Localizer,
        file: Option<(impl std::io::Read + std::io::Seek, &str)>,
        cancelled: &std::sync::atomic::AtomicBool,
        decode: crate::photo_reader::Decoder,
    ) -> Result<PaperResult, String> {
        browser::work(capture, localization, file, cancelled, decode).await
    }
}

fn decode_source(
    file: impl std::io::Read + std::io::Seek,
    name: &str,
    cancelled: &std::sync::atomic::AtomicBool,
    decode: crate::photo_reader::Decoder,
    localization: &layer_ui::Localizer,
) -> Result<SourceImage, String> {
    let stopped = || cancelled.load(std::sync::atomic::Ordering::Relaxed);
    let mut images = layer_ui::ImageImportBatch::new(Default::default(), layer_core::color::RgbSpace::ProPhoto, layer_ui::photo_decode_limits());
    images.read_with_decoder(layer_core::Cancellable { inner: file, cancelled: stopped }, name, cancelled, |mut input, limits, cancelled| decode(&mut input, limits, cancelled))
        .map_err(|e| e.to_string())?;
    let prepared = images.take_sources(false)?;
    prepared.first().map(|(_, source)| source.clone()).ok_or_else(|| PaperLibraryError::Unsupported.message(localization))
}

#[cfg(not(target_arch = "wasm32"))]
fn work_native(
    directory: &Path,
    capture: &PaperCapture,
    localization: &layer_ui::Localizer,
    file: Option<(impl std::io::Read + std::io::Seek, &str)>,
    cancelled: &std::sync::atomic::AtomicBool,
    decode: crate::photo_reader::Decoder,
) -> Result<PaperResult, String> {
    let failed = |error: PaperLibraryError| error.message(localization);
    let stopped = || cancelled.load(std::sync::atomic::Ordering::Relaxed);
    if stopped() { return Ok(PaperResult::Entries(list(directory)?)); }
    let retained = &capture.retained;
    Ok(match &capture.action {
        None => PaperResult::Entries(list(directory)?),
        Some(PaperRequest::Load { id }) => {
            let png = read_texture_png(directory, id)?;
            load_stored_texture(id, &png, retained)?
        }
        Some(PaperRequest::Import { layer }) => {
            let (file, name) = file.ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
            let source = decode_source(file, name, cancelled, decode, localization)?;
            let (id, image, entries) = import(directory, &source, name, &stopped).map_err(failed)?;
            let canonical = canonical_source(&id, image, retained)?;
            let mask = layer_ui::paper_library::texture_mask(&canonical);
            PaperResult::Imported(*layer, id.clone(), canonical, mask, entries)
        }
        Some(PaperRequest::Add { name, .. }) => {
            let image = capture.image.as_ref().ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
            PaperResult::Entries(store(directory, image, name).map_err(failed)?.1)
        }
        Some(PaperRequest::Rename { id, name }) => PaperResult::Entries(rename(directory, id, name)?),
        Some(PaperRequest::Delete { id }) => PaperResult::Entries(delete(directory, id)?),
        Some(PaperRequest::ImportTip) => {
            let (file, name) = file.ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
            let source = decode_source(file, name, cancelled, decode, localization)?;
            let (id, picture, entries) = import_tip(directory, &source, name, &stopped).map_err(failed)?;
            PaperResult::TipImported(id, picture.kind, picture.width, picture.height, picture.pixels.into(), entries)
        }
        Some(PaperRequest::LoadTip { id }) => {
            let picture = load_tip_picture(directory, id)?;
            PaperResult::TipLoaded(id.clone(), picture.kind, picture.width, picture.height, picture.pixels.into())
        }
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) mod browser {
    use super::{
        BRUSH_ASSET_BYTES, BRUSH_ASSET_ENTRIES, BrushAssetCapacity,
        BrushAssetKey, BrushAssetKind, brush_asset_name, load_stored_texture, parse_brush_asset_name, MAX_PAPER_BYTES, PaperCapture, PaperEntry, PaperLibraryError,
        PaperRequest, PaperResult, canonical_source, decode_source, paper_identity, valid_paper_id,
    };
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::rc::Rc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    const DATABASE: &str = "capy-paper-library";
    const VERSION: u32 = 4;
    pub(super) const PAPERS: &str = "papers";
    pub(super) const TIPS: &str = "tips";
    pub(super) const BRUSH_ASSETS: &str = "brush_assets";
    const FONTS: &str = "fonts";

    async fn with_paper_lock<T: 'static, E: From<String> + 'static, F: std::future::Future<Output = Result<T, E>> + 'static>(work: F) -> Result<T, E> {
        let Some(locks) = web_sys::window().and_then(|w| js_sys::Reflect::get(&w.navigator(), &"locks".into()).ok()).filter(|l| !l.is_undefined() && !l.is_null()) else { return work.await; };
        let Ok(request): Result<js_sys::Function, _> = js_sys::Reflect::get(&locks, &"request".into()).and_then(JsCast::dyn_into) else { return work.await; };
        let (slot, work_cell) = (Rc::new(RefCell::new(None)), Rc::new(RefCell::new(Some(work))));
        let out = Rc::clone(&slot);
        let cb = Closure::once(move || {
            let fut = work_cell.borrow_mut().take();
            wasm_bindgen_futures::future_to_promise(async move { if let Some(f) = fut { *out.borrow_mut() = Some(f.await); } Ok(JsValue::UNDEFINED) })
        });
        let promise: js_sys::Promise = request.call2(&locks, &JsValue::from_str(DATABASE), cb.as_ref().unchecked_ref())
            .and_then(JsCast::dyn_into).map_err(|e| E::from(describe(e)))?;
        let awaited = wasm_bindgen_futures::JsFuture::from(promise).await;
        drop(cb);
        awaited.map_err(|e| E::from(describe(e)))?;
        slot.borrow_mut().take().ok_or_else(|| E::from("Browser storage lock did not complete".into()))?
    }

    fn describe(error: JsValue) -> String {
        error
            .dyn_ref::<js_sys::Error>()
            .map(|error| String::from(error.message()))
            .or_else(|| error.as_string())
            .unwrap_or_else(|| "Browser storage is unavailable".into())
    }

    async fn settle(target: &web_sys::EventTarget, done: &str, failed: &[&str]) -> Result<(), String> {
        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            let _ = js_sys::Reflect::set(target, &format!("on{done}").into(), &resolve);
            for failed in failed {
                let _ = js_sys::Reflect::set(target, &format!("on{failed}").into(), &reject);
            }
        });
        wasm_bindgen_futures::JsFuture::from(promise).await.map(drop).map_err(|_| "Browser storage is unavailable".to_owned())
    }

    async fn open_existing() -> Result<Option<web_sys::IdbDatabase>, String> {
        let factory = web_sys::window().ok_or("No browser window")?.indexed_db().map_err(describe)?.ok_or("Browser storage is unavailable")?;
        let request = factory.open(DATABASE).map_err(describe)?;
        let absent = Rc::new(Cell::new(false));
        let mark = absent.clone();
        let upgrading = request.clone();
        let upgrade = Closure::once(move || {
            mark.set(true);
            if let Some(transaction) = upgrading.transaction() {
                let _ = transaction.abort();
            }
        });
        request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
        let opened = settle(&request, "success", &["error", "blocked"]).await;
        request.set_onupgradeneeded(None);
        drop(upgrade);
        if absent.get() {
            return Ok(None);
        }
        opened?;
        request.result().and_then(JsCast::dyn_into).map(Some).map_err(describe)
    }

    async fn open_for_write() -> Result<web_sys::IdbDatabase, String> {
        if let Some(database) = open_existing().await? {
            let names = database.object_store_names();
            if database.version() >= f64::from(VERSION)
                && names.contains(PAPERS)
                && names.contains(TIPS)
                && names.contains(BRUSH_ASSETS)
                && names.contains(FONTS)
            {
                return Ok(database);
            }
            database.close();
        }
        let factory = web_sys::window().ok_or("No browser window")?.indexed_db().map_err(describe)?.ok_or("Browser storage is unavailable")?;
        let request = factory.open_with_u32(DATABASE, VERSION).map_err(describe)?;
        let upgrading = request.clone();
        let upgrade = Closure::once(move || {
            let Ok(database) = upgrading.result().and_then(JsCast::dyn_into::<web_sys::IdbDatabase>) else { return };
            for store in [PAPERS, TIPS, BRUSH_ASSETS, FONTS] {
                if !database.object_store_names().contains(store) {
                    let _ = database.create_object_store(store);
                }
            }
        });
        request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
        let opened = settle(&request, "success", &["error", "blocked"]).await;
        request.set_onupgradeneeded(None);
        drop(upgrade);
        opened?;
        request.result().and_then(JsCast::dyn_into).map_err(describe)
    }

    fn begin_tx(database: &web_sys::IdbDatabase, store_name: &str, mode: &str) -> Result<(web_sys::IdbTransaction, web_sys::IdbObjectStore), String> {
        let options = js_sys::Object::new();
        js_sys::Reflect::set(&options, &"durability".into(), &"strict".into()).map_err(describe)?;
        let begin: js_sys::Function = js_sys::Reflect::get(database, &"transaction".into()).and_then(JsCast::dyn_into).map_err(describe)?;
        let transaction: web_sys::IdbTransaction =
            begin.call3(database, &store_name.into(), &mode.into(), &options).and_then(JsCast::dyn_into).map_err(describe)?;
        let store = transaction.object_store(store_name).map_err(describe)?;
        Ok((transaction, store))
    }

    fn parse_entry(id: String, value: &JsValue, tip: bool) -> Option<PaperEntry> {
        if !valid_paper_id(&id) || !value.is_object() { return None; }
        let name = js_sys::Reflect::get(value, &"name".into()).ok()?.as_string()?;
        let name = layer_ui::paper_library::paper_name(&name)?;
        let png = js_sys::Reflect::get(value, &"png".into()).ok()?.dyn_into::<js_sys::Uint8Array>().ok()?;
        let len = png.length() as u64;
        if len == 0 || len > MAX_PAPER_BYTES { return None; }
        let preview = js_sys::Reflect::get(value, &"preview".into())
            .ok()
            .and_then(|value| value.dyn_into::<js_sys::Uint8Array>().ok())
            .map(|bytes| bytes.to_vec())
            .filter(|bytes| {
                if tip {
                    layer_core::tip_masks::preview_kind(bytes.len()).is_some()
                } else {
                    bytes.len() == layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE
                }
            })
            .or_else(|| {
                let bytes = png.to_vec();
                if tip {
                    let picture = layer_ui::paper_library::stored_tip_picture(&id, &bytes).ok()?;
                    Some(picture.preview_pixels())
                } else {
                    let paper = layer_ui::paper_library::stored_paper(&id, &bytes).ok()?;
                    layer_core::paper::image_preview(&paper).ok()
                }
            })?;
        Some(PaperEntry { id, name, bytes: len, preview: preview.into() })
    }

    pub(super) async fn list_store(store_name: &str, tip: bool) -> Result<Vec<PaperEntry>, String> {
        let Some(database) = open_existing().await? else { return Ok(Vec::new()) };
        if !database.object_store_names().contains(store_name) {
            database.close();
            return Ok(Vec::new());
        }
        let result = async {
            let (transaction, store) = begin_tx(&database, store_name, "readonly")?;
            let request = store.open_cursor().map_err(describe)?;
            let entries = Rc::new(RefCell::new(Vec::new()));
            let out = entries.clone();
            let reading = request.clone();
            let on_cursor = Closure::<dyn FnMut()>::new(move || {
                let Ok(result) = reading.result() else { return };
                let Ok(cursor) = result.dyn_into::<web_sys::IdbCursorWithValue>() else { return };
                if let (Ok(key), Ok(value)) = (cursor.key(), cursor.value())
                    && let Some(id) = key.as_string()
                    && let Some(entry) = parse_entry(id, &value, tip)
                {
                    out.borrow_mut().push(entry);
                }
                let _ = cursor.continue_();
            });
            request.set_onsuccess(Some(on_cursor.as_ref().unchecked_ref()));
            let settled = settle(&transaction, "complete", &["abort", "error"]).await;
            request.set_onsuccess(None);
            drop(on_cursor);
            settled?;
            Ok(entries.take())
        }
        .await;
        database.close();
        result
    }

    async fn read_record(store_name: &str, id: &str) -> Result<Option<(String, Vec<u8>, Option<Vec<u8>>)>, String> {
        let Some(database) = open_existing().await? else { return Ok(None) };
        if !database.object_store_names().contains(store_name) {
            database.close();
            return Ok(None);
        }
        let result = async {
            let (transaction, store) = begin_tx(&database, store_name, "readonly")?;
            let request = store.get(&id.into()).map_err(describe)?;
            let reading = request.clone();
            let found = Rc::new(RefCell::new(None));
            let slot = found.clone();
            let on_success = Closure::once(move || {
                let Ok(value) = reading.result() else { return };
                if !value.is_object() { return; }
                let Some(name) = js_sys::Reflect::get(&value, &"name".into()).ok().and_then(|v| v.as_string()) else { return };
                let Some(png) = js_sys::Reflect::get(&value, &"png".into()).ok().and_then(|v| v.dyn_into::<js_sys::Uint8Array>().ok()) else { return };
                if png.length() == 0 || png.length() as u64 > MAX_PAPER_BYTES { return; }
                let preview = js_sys::Reflect::get(&value, &"preview".into())
                    .ok()
                    .and_then(|v| v.dyn_into::<js_sys::Uint8Array>().ok())
                    .map(|bytes| bytes.to_vec());
                *slot.borrow_mut() = Some((name, png.to_vec(), preview));
            });
            request.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));
            let settled = settle(&transaction, "complete", &["abort", "error"]).await;
            request.set_onsuccess(None);
            drop(on_success);
            settled?;
            Ok(found.take())
        }
        .await;
        database.close();
        result
    }

    async fn put_record(store_name: &str, id: &str, name: &str, png: &[u8], preview: &[u8]) -> Result<(), String> {
        let database = open_for_write().await?;
        let result = async {
            let (transaction, store) = begin_tx(&database, store_name, "readwrite")?;
            let record = js_sys::Object::new();
            js_sys::Reflect::set(&record, &"name".into(), &name.into()).map_err(describe)?;
            js_sys::Reflect::set(&record, &"png".into(), &js_sys::Uint8Array::from(png)).map_err(describe)?;
            js_sys::Reflect::set(&record, &"preview".into(), &js_sys::Uint8Array::from(preview)).map_err(describe)?;
            store.put_with_key(&record, &id.into()).map_err(describe)?;
            settle(&transaction, "complete", &["abort", "error"]).await
        }
        .await;
        database.close();
        result
    }

    async fn delete_record(store_name: &str, id: &str) -> Result<(), String> {
        let Some(database) = open_existing().await? else { return Ok(()) };
        if !database.object_store_names().contains(store_name) {
            database.close();
            return Ok(());
        }
        let result = async {
            let (transaction, store) = begin_tx(&database, store_name, "readwrite")?;
            store.delete(&id.into()).map_err(describe)?;
            settle(&transaction, "complete", &["abort", "error"]).await
        }
        .await;
        database.close();
        result
    }

    async fn store_paper(paper: &layer_core::color::source::SourceImage, name: &str) -> Result<(String, Vec<PaperEntry>), PaperLibraryError> {
        let id = paper_identity(paper)?;
        let existing = read_record(PAPERS, &id).await.map_err(PaperLibraryError::Failed)?;
        let readable = existing.as_ref().is_some_and(|(_, png, _)| layer_ui::paper_library::stored_paper(&id, png).is_ok());
        if !readable {
            let current = list_store(PAPERS, false).await.map_err(PaperLibraryError::Failed)?;
            let prepared = layer_ui::paper_library::prepare_paper(&id, paper, name, &current)?;
            put_record(PAPERS, &id, &prepared.name, &prepared.png, &prepared.preview).await.map_err(PaperLibraryError::Failed)?;
        }
        Ok((id, list_store(PAPERS, false).await.map_err(PaperLibraryError::Failed)?))
    }

    async fn store_tip(picture: &layer_core::tip_masks::TipPicture, name: &str) -> Result<(String, Vec<PaperEntry>), PaperLibraryError> {
        let id = picture.identity();
        let existing = read_record(TIPS, &id).await.map_err(PaperLibraryError::Failed)?;
        let readable = existing.as_ref().is_some_and(|(_, png, _)| layer_ui::paper_library::stored_tip_picture(&id, png).is_ok());
        if !readable {
            let current = list_store(TIPS, true).await.map_err(PaperLibraryError::Failed)?;
            let prepared = layer_ui::paper_library::prepare_tip_picture(&id, picture, name, &current)?;
            put_record(TIPS, &id, &prepared.name, &prepared.png, &prepared.preview).await.map_err(PaperLibraryError::Failed)?;
        }
        Ok((id, list_store(TIPS, true).await.map_err(PaperLibraryError::Failed)?))
    }

    pub(crate) async fn font_ids() -> Result<Vec<String>, String> {
        let Some(database) = open_existing().await? else { return Ok(Vec::new()) };
        if !database.object_store_names().contains(FONTS) { database.close(); return Ok(Vec::new()); }
        let ids = async {
            let (_, store) = begin_tx(&database, FONTS, "readonly")?;
            let request = store.get_all_keys().map_err(describe)?;
            settle(&request, "success", &["error"]).await?;
            let keys: js_sys::Array = request.result().and_then(JsCast::dyn_into).map_err(describe)?;
            Ok(keys.iter().filter_map(|key| key.as_string()).collect())
        }.await;
        database.close();
        ids
    }

    pub(crate) async fn read_font(id: &str) -> Result<Vec<u8>, String> {
        read_bytes(FONTS, id).await?.ok_or_else(|| "Unknown font".into())
    }

    pub(crate) async fn store_font(id: &str, font: &[u8]) -> Result<(), String> {
        let database = open_for_write().await?;
        let result = async {
            let (transaction, store) = begin_tx(&database, FONTS, "readwrite")?;
            store.put_with_key(&js_sys::Uint8Array::from(font), &id.into()).map_err(describe)?;
            settle(&transaction, "complete", &["abort", "error"]).await
        }.await;
        database.close();
        result
    }

    async fn read_brush_asset_bytes(kind: Option<BrushAssetKind>, id: &str) -> Result<Option<Vec<u8>>, String> {
        read_bytes(BRUSH_ASSETS, &brush_asset_name(kind, ':', id)).await
    }

    async fn read_bytes(store_name: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(db) = open_existing().await? else { return Ok(None) };
        if !db.object_store_names().contains(store_name) { db.close(); return Ok(None); }
        let res = async {
            let (tx, store) = begin_tx(&db, store_name, "readonly")?;
            let req = store.get(&key.into()).map_err(describe)?;
            let (reading, found) = (req.clone(), Rc::new(RefCell::new(None)));
            let slot = found.clone();
            let on_ok = Closure::once(move || {
                if let Ok(png) = reading.result().and_then(JsCast::dyn_into::<js_sys::Uint8Array>)
                    && png.length() > 0 && png.length() as u64 <= MAX_PAPER_BYTES { *slot.borrow_mut() = Some(png.to_vec()); }
            });
            req.set_onsuccess(Some(on_ok.as_ref().unchecked_ref()));
            let settled = settle(&tx, "complete", &["abort", "error"]).await;
            req.set_onsuccess(None); drop(on_ok); settled?;
            Ok(found.take())
        }.await;
        db.close();
        res
    }

    pub(super) async fn read_asset_png(kind: BrushAssetKind, id: &str) -> Result<Vec<u8>, String> {
        if !valid_paper_id(id) { return Err("Unknown brush asset".into()); }
        let store = match kind { BrushAssetKind::Tip => TIPS, BrushAssetKind::Texture => PAPERS };
        if let Some((_, png, _)) = read_record(store, id).await? { return Ok(png); }
        if let Some(png) = read_brush_asset_bytes(Some(kind), id).await? { return Ok(png); }
        read_brush_asset_bytes(None, id).await?.ok_or_else(|| "Unknown brush asset".into())
    }

    async fn scan_brush_assets_in(db: &web_sys::IdbDatabase) -> Result<(HashSet<BrushAssetKey>, u64), String> {
        if !db.object_store_names().contains(BRUSH_ASSETS) { return Ok((HashSet::new(), 0)); }
        let (tx, store) = begin_tx(db, BRUSH_ASSETS, "readonly")?;
        let req = store.open_cursor().map_err(describe)?;
        let (state, reading) = (Rc::new(RefCell::new((HashSet::new(), 0u64))), req.clone());
        let out = state.clone();
        let on_cursor = Closure::<dyn FnMut()>::new(move || {
            let Ok(cursor) = reading.result().and_then(JsCast::dyn_into::<web_sys::IdbCursorWithValue>) else { return };
            if let (Ok(k), Ok(v)) = (cursor.key(), cursor.value())
                && let Some(parsed) = k.as_string().as_deref().and_then(|s| parse_brush_asset_name(s, ':'))
                && let Ok(png) = v.dyn_into::<js_sys::Uint8Array>() { let mut g = out.borrow_mut(); g.0.insert(parsed); g.1 = g.1.saturating_add(png.length() as u64); }
            let _ = cursor.continue_();
        });
        req.set_onsuccess(Some(on_cursor.as_ref().unchecked_ref()));
        let settled = settle(&tx, "complete", &["abort", "error"]).await;
        req.set_onsuccess(None); drop(on_cursor); settled?;
        Ok(state.take())
    }

    pub(super) async fn brush_asset_inventory() -> Result<(BrushAssetCapacity, HashSet<String>), String> {
        let (existing, used_bytes) = match open_existing().await? {
            Some(db) => { let r = scan_brush_assets_in(&db).await; db.close(); r? }
            None => (HashSet::new(), 0),
        };
        let capacity = BrushAssetCapacity { used_entries: existing.len(), max_entries: BRUSH_ASSET_ENTRIES, used_bytes, max_bytes: BRUSH_ASSET_BYTES };
        let ids = existing.into_iter().filter_map(|(kind, id)| kind.is_none().then_some(id)).collect();
        Ok((capacity, ids))
    }

    pub(super) async fn brush_asset_capacity() -> Result<BrushAssetCapacity, String> {
        brush_asset_inventory().await.map(|(capacity, _)| capacity)
    }

    pub(super) async fn admit_brush_assets<F: std::future::Future<Output = ()> + 'static>(
        pictures: BTreeMap<String, Vec<u8>>, cancelled: impl Fn() -> bool + 'static, yield_turn: impl Fn() -> F + 'static,
    ) -> Result<bool, PaperLibraryError> {
        with_paper_lock::<bool, PaperLibraryError, _>(async move {
            if cancelled() { return Ok(false); }
            let db = open_for_write().await.map_err(PaperLibraryError::Failed)?;
            let res = async {
                let (existing, used_bytes) = scan_brush_assets_in(&db).await.map_err(PaperLibraryError::Failed)?;
                let (mut staged, mut added_bytes, mut step_bytes, mut step_count) = (Vec::new(), 0u64, 0usize, 0usize);
                for (name, png) in pictures {
                    if step_bytes >= super::BRUSH_PICTURE_STEP_BYTES || step_count >= super::BRUSH_PICTURE_STEP_COUNT { (step_bytes, step_count) = (0, 0); yield_turn().await; }
                    if cancelled() { return Ok(false); }
                    if super::check_new_picture(&existing, &mut added_bytes, &name, &png)? {
                        step_bytes = step_bytes.saturating_add(png.len());
                        step_count += 1;
                        staged.push((brush_asset_name(None, ':', &name), js_sys::Uint8Array::from(png.as_slice())));
                    }
                }
                super::check_brush_capacity(&existing, used_bytes, staged.len(), added_bytes)?;
                if cancelled() { return Ok(false); }
                if staged.is_empty() { return Ok(true); }
                let (tx, store) = begin_tx(&db, BRUSH_ASSETS, "readwrite").map_err(PaperLibraryError::Failed)?;
                for (key, value) in &staged { store.put_with_key(value, &key.into()).map_err(|e| PaperLibraryError::Failed(describe(e)))?; }
                settle(&tx, "complete", &["abort", "error"]).await.map_err(PaperLibraryError::Failed)?;
                Ok(true)
            }.await;
            db.close();
            res
        }).await
    }

    pub(super) async fn sweep_brush_assets(referenced: &BTreeSet<String>) -> Result<usize, String> {
        let referenced = referenced.clone();
        with_paper_lock::<usize, String, _>(async move {
            let Some(db) = open_existing().await? else { return Ok(0) };
            let res = async {
                let stale: Vec<_> = scan_brush_assets_in(&db).await?.0.into_iter().filter(|(_, id)| !referenced.contains(id)).collect();
                if stale.is_empty() { return Ok(0); }
                let (tx, store) = begin_tx(&db, BRUSH_ASSETS, "readwrite")?;
                for (kind, id) in &stale { store.delete(&brush_asset_name(*kind, ':', id).into()).map_err(describe)?; }
                settle(&tx, "complete", &["abort", "error"]).await?;
                Ok(stale.len())
            }.await;
            db.close();
            res
        }).await
    }

    pub(super) async fn work(
        capture: &PaperCapture,
        localization: &layer_ui::Localizer,
        file: Option<(impl std::io::Read + std::io::Seek, &str)>,
        cancelled: &std::sync::atomic::AtomicBool,
        decode: crate::photo_reader::Decoder,
    ) -> Result<PaperResult, String> {
        let failed = |error: PaperLibraryError| error.message(localization);
        let stopped = || cancelled.load(std::sync::atomic::Ordering::Relaxed);
        if stopped() { return Ok(PaperResult::Entries(list_store(PAPERS, false).await?)); }
        let retained = &capture.retained;
        Ok(match &capture.action {
            None => PaperResult::Entries(list_store(PAPERS, false).await?),
            Some(PaperRequest::Load { id }) => {
                if !valid_paper_id(id) { return Err("Unknown paper".into()); }
                let png = read_asset_png(BrushAssetKind::Texture, id).await?;
                load_stored_texture(id, &png, retained)?
            }
            Some(PaperRequest::Import { layer }) => {
                let (file, name) = file.ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
                let source = decode_source(file, name, cancelled, decode, localization)?;
                let paper = layer_ui::paper_library::library_paper(&source, &stopped).map_err(failed)?;
                let (id, entries) = store_paper(&paper, name).await.map_err(failed)?;
                let canonical = canonical_source(&id, paper, retained)?;
                let mask = layer_ui::paper_library::texture_mask(&canonical);
                PaperResult::Imported(*layer, id, canonical, mask, entries)
            }
            Some(PaperRequest::Add { name, .. }) => {
                let image = capture.image.as_ref().ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
                PaperResult::Entries(store_paper(image, name).await.map_err(failed)?.1)
            }
            Some(PaperRequest::Rename { id, name }) => {
                if !valid_paper_id(id) { return Err("Unknown paper".into()); }
                let name = layer_ui::paper_library::paper_name(name).ok_or("Name the paper")?;
                let (_, png, preview) = read_record(PAPERS, id).await?.ok_or("Unknown paper")?;
                let preview = match preview {
                    Some(preview) if preview.len() == layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE => preview,
                    _ => layer_core::paper::image_preview(&layer_ui::paper_library::stored_paper(id, &png)?)?,
                };
                put_record(PAPERS, id, &name, &png, &preview).await?;
                PaperResult::Entries(list_store(PAPERS, false).await?)
            }
            Some(PaperRequest::Delete { id }) => {
                if !valid_paper_id(id) { return Err("Unknown paper".into()); }
                delete_record(PAPERS, id).await?;
                PaperResult::Entries(list_store(PAPERS, false).await?)
            }
            Some(PaperRequest::ImportTip) => {
                let (file, name) = file.ok_or_else(|| failed(PaperLibraryError::Unsupported))?;
                let source = decode_source(file, name, cancelled, decode, localization)?;
                let picture = layer_ui::paper_library::library_tip(&source, &stopped).map_err(failed)?;
                let (id, entries) = store_tip(&picture, name).await.map_err(failed)?;
                PaperResult::TipImported(id, picture.kind, picture.width, picture.height, picture.pixels.into(), entries)
            }
            Some(PaperRequest::LoadTip { id }) => {
                if !valid_paper_id(id) { return Err("Unknown tip image".into()); }
                let png = read_asset_png(BrushAssetKind::Tip, id).await?;
                let picture = layer_ui::paper_library::stored_tip_picture(id, &png)?;
                PaperResult::TipLoaded(id.clone(), picture.kind, picture.width, picture.height, picture.pixels.into())
            }
        })
    }
}

pub struct PaperTask {
    capture: PaperCapture,
    store: PaperStore,
    localization: Arc<layer_ui::Localizer>,
}
impl PaperTask {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn capture<R: layer_render::CanvasRenderer>(session: &layer_ui::UiSession<R>, request: Option<u32>, directory: PathBuf) -> Result<Self, String> {
        Self::with_store(session, request, PaperStore::directory(directory))
    }
    pub fn with_store<R: layer_render::CanvasRenderer>(session: &layer_ui::UiSession<R>, request: Option<u32>, store: PaperStore) -> Result<Self, String> {
        Ok(Self { capture: session.capture_paper(request)?, store, localization: session.localization().clone() })
    }
    pub fn action(&self) -> Option<&PaperRequest> { self.capture.action.as_ref() }
    pub fn imports(&self) -> bool { matches!(self.capture.action, Some(PaperRequest::Import { .. } | PaperRequest::ImportTip)) }
    pub async fn list_library(&self) -> (Result<PaperResult, String>, Result<PaperResult, String>) {
        self.store.list_both().await
    }
    pub async fn work_async(&self, file: Option<(impl std::io::Read + std::io::Seek, &str)>, cancelled: &std::sync::atomic::AtomicBool, decode: crate::photo_reader::Decoder) -> Result<PaperResult, String> {
        self.store.work(&self.capture, &self.localization, file, cancelled, decode).await
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn work(&self, file: Option<(impl std::io::Read + std::io::Seek, &str)>, cancelled: &std::sync::atomic::AtomicBool, decode: crate::photo_reader::Decoder) -> Result<PaperResult, String> {
        work_native(&self.store.directory, &self.capture, &self.localization, file, cancelled, decode)
    }
    pub fn adopt<R: layer_render::CanvasRenderer>(&self, session: &mut layer_ui::UiSession<R>, result: Result<PaperResult, String>, cancelled: bool) -> Result<Option<layer_ui::UiChange>, String> {
        session.adopt_paper(&self.capture, result, cancelled)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn apply(&self, host: &mut crate::NativeHost, result: Result<PaperResult, String>, cancelled: bool) -> Result<(), String> {
        let previous = host.session.state().revision;
        if let Some(change) = self.adopt(&mut host.session, result, cancelled)? { host.apply_change(previous, change); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    mod compat {include!("paper_compat.rs");}

    fn photo(seed: u8) -> SourceImage {
        let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: layer_core::color::SampleDepth::U8, profile: Default::default(), profile_assumed: false };
        let mut builder = SourceBuilder::new([40, 30], interpretation, 1 << 24).unwrap();
        for y in 0..30u8 { builder.push_row(&(0..40u8).flat_map(|x| [seed.wrapping_add(x * 3), y * 4, x ^ y]).collect::<Vec<_>>()).unwrap(); }
        builder.finish().unwrap()
    }

    #[test]
    fn paper_tasks_list_import_rename_and_delete_through_the_session() {
        use layer_ui::{EffectAction, HostRequestKind, UiAction};
        let directory = std::env::temp_dir().join(format!("capy-paper-tasks-{}", layer_core::PortableId::random()));
        let mut host = crate::NativeHost::new(layer_ui::Platform::Android).unwrap();
        let layer = layer_ui::occurrence_token(layer_core::paper::paper_occurrence(host.session.engine().document().scene(), None).unwrap());
        host.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
        let picker = |host: &crate::NativeHost| host.session.state().layer_properties.controls.iter().find_map(|control| control.paper.clone()).unwrap();
        let pending = |host: &crate::NativeHost| host.session.state().requests.iter()
            .find_map(|item| matches!(item.kind, HostRequestKind::Paper { .. }).then_some(item.id));
        let run = |host: &mut crate::NativeHost, request: Option<u32>, file: Option<&std::fs::File>| {
            let task = PaperTask::capture(&host.session, request, directory.clone()).unwrap();
            assert_eq!(task.imports(), file.is_some());
            let result = task.work(file.map(|file| (file, "Scan")), &std::sync::atomic::AtomicBool::new(false), crate::photo_reader::local);
            task.apply(host, result, false).unwrap();
            assert_eq!(pending(host), None);
        };
        assert!(picker(&host).import.is_none());
        run(&mut host, None, None);
        assert!(picker(&host).import.is_some());
        assert!(!host.session.state().document_file.modified);
        let mut file = tempfile(&directory);
        std::io::Write::write_all(&mut file, &layer_core::paper::encode_png(&photo_paper()).unwrap()).unwrap();
        std::io::Seek::rewind(&mut file).unwrap();
        host.dispatch(UiAction::Effect { action: EffectAction::ImportPaper { layer } }).unwrap();
        let request = pending(&host);
        run(&mut host, request, Some(&file));
        let entries = list(&directory).unwrap();
        assert_eq!(entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["Scan"]);
        assert!(host.session.state().document_file.modified);
        let id = entries[0].id.clone();
        assert_eq!(paper_identity(&host.session.paper_image(layer).unwrap()).unwrap(), id);
        for (action, names) in [
            (EffectAction::RenamePaper { id: id.clone(), name: "Cotton rag".into() }, vec!["Cotton rag"]),
            (EffectAction::DeletePaper { id: id.clone() }, vec![]),
        ] {
            host.dispatch(UiAction::Effect { action }).unwrap();
            let request = pending(&host);
            run(&mut host, request, None);
            assert_eq!(list(&directory).unwrap().iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), names);
        }
        assert_eq!(paper_identity(&host.session.paper_image(layer).unwrap()).unwrap(), id, "deleting an entry keeps the drawing's paper");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    fn photo_paper() -> SourceImage {
        layer_core::paper::paper_image(&photo(7), &|| false).unwrap()
    }

    fn tempfile(directory: &Path) -> std::fs::File {
        std::fs::create_dir_all(directory).unwrap();
        std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(directory.join("scan.png")).unwrap()
    }

    #[test]
    fn imported_papers_are_stored_once_named_renamed_and_deleted() {
        let directory = std::env::temp_dir().join(format!("capy-papers-{}", layer_core::PortableId::random()));
        assert!(list(&directory).unwrap().is_empty());
        let (id, paper, entries) = import(&directory, &photo(7), "scan_0042", &|| false).unwrap();
        assert_eq!(entries.iter().map(|e| (e.id.as_str(), e.name.as_str())).collect::<Vec<_>>(), [(id.as_str(), "scan_0042")]);
        assert_eq!(entries[0].preview.len(), layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE);
        assert_eq!(paper_identity(&load(&directory, &id).unwrap()).unwrap(), paper_identity(&paper).unwrap());
        let (again, entries) = store(&directory, &paper, "copy").unwrap();
        assert_eq!((again.as_str(), entries.len(), entries[0].name.as_str()), (id.as_str(), 1, "scan_0042"), "an equal image is stored once");
        let (second, _, _) = import(&directory, &photo(90), "linen", &|| false).unwrap();
        assert_eq!(rename(&directory, &id, " Cotton rag ").unwrap().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Cotton rag", "linen"]);
        std::fs::remove_file(preview(&directory, &second)).unwrap();
        assert_eq!(list(&directory).unwrap()[1].preview.len(), layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE, "a lost preview is rebuilt");
        assert_eq!(delete(&directory, &id).unwrap().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [second.as_str()]);
        assert!(load(&directory, &id).is_err());
        assert!(load(&directory, "../index").is_err());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn locked_index_preserves_paper_names_until_publication_succeeds() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = std::env::temp_dir().join(format!("capy-papers-{}", layer_core::PortableId::random()));
        let (id, _, _) = import(&directory, &photo(7), "scan", &|| false).unwrap();
        let path = directory.join(INDEX);
        let original = std::fs::read(&path).unwrap();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        assert!(rename(&directory, &id, "Cotton rag").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(list(&directory).unwrap()[0].name, "scan");
        drop(locked);
        assert_eq!(rename(&directory, &id, "Cotton rag").unwrap()[0].name, "Cotton rag");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn remembered_material_prepares_initial_source_defaults_and_clean_history_before_construction() {
        let directory=std::env::temp_dir().join(format!("capy-paper-launch-{}",layer_core::PortableId::random()));
        let (id,image,_)=import(&directory,&photo(37),"Cotton",&||false).unwrap();
        let mut settings=layer_ui::Settings::default();settings.new_document.paper=Some(id.clone());
        let material=layer_ui::paper_library::PaperMaterial::capture(&settings.new_document,None);
        assert!(matches!(material,layer_ui::paper_library::PaperMaterial::Stored {..}));
        let localization=layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let prepared=std::thread::spawn({let directory=directory.clone();let localization=localization.clone();
            move || resolve(&material,Some(&directory),&localization)}).join().unwrap();
        assert!(prepared.warning.is_none());assert_eq!(prepared.identity.as_deref(),Some(id.as_str()));
        std::fs::write(super::image(&directory,&id),b"changed after worker preparation").unwrap();
        for platform in [layer_ui::Platform::Mac,layer_ui::Platform::Ios] {
            let host=crate::NativeHost::launch_prepared(platform,settings.clone(),localization.clone(),prepared.clone(),None).unwrap();
            let document=host.session.engine().document();
            assert_eq!(document.paper(None).texture,layer_core::paper::built_in_paper("cold_press").unwrap().texture.clone().unwrap());
            let Some(layer_core::TextureSource::Image(source))=host.session.new_drawing_paper() else {panic!("prepared image paper")};
            assert_eq!(Some(layer_core::TextureSource::Image(source.clone())),prepared.texture);
            let actual=source.storage();
            assert_eq!((actual.extent,actual.resolution,actual.interpretation.channels,actual.interpretation.depth,actual.interpretation.profile_assumed),
                (image.extent,image.resolution,image.interpretation.channels,image.interpretation.depth,image.interpretation.profile_assumed));
            assert_eq!(layer_color::profile_bytes(&actual.interpretation.profile).unwrap(),layer_color::profile_bytes(&image.interpretation.profile).unwrap());
            assert!(actual.tiles.keys().eq(image.tiles.keys()));
            for (coordinate,tile) in &image.tiles {
                let found=&actual.tiles[coordinate];
                assert_eq!(found.descriptor,tile.descriptor);
                assert_eq!(found.decode_on_worker().unwrap(),tile.decode_on_worker().unwrap());
            }
            assert_eq!(document.composition().size,[1440,1080]);
            assert_eq!(document.composition().resolution,Some(layer_core::ImageResolution::ppi(144)));
            assert!(!host.session.state().document_file.modified);
            assert!(!host.session.engine().can_undo());assert!(!host.session.engine().can_redo());
            assert_eq!(host.session.state().settings.new_document.paper.as_deref(),Some(id.as_str()));
            assert!(!host.session.state().requests.iter().any(|request|matches!(request.kind,layer_ui::HostRequestKind::SaveSettings {..})));
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_corrupt_and_unavailable_remembered_material_falls_back_once_without_forgetting_or_retry_loop() {
        for failure in 0..3 {
            let directory=std::env::temp_dir().join(format!("capy-paper-failure-{}",layer_core::PortableId::random()));
            let (id,_,entries)=import(&directory,&photo(77),"Cotton",&||false).unwrap();
            if failure==0 {std::fs::remove_file(image(&directory,&id)).unwrap();}
            if failure==1 {std::fs::write(image(&directory,&id),b"invalid PNG").unwrap();}
            let mut settings=layer_ui::Settings::default();settings.new_document.paper=Some(id.clone());
            let localization=layer_ui::Localizer::shared(layer_ui::UiLanguage::Japanese);
            let material=layer_ui::paper_library::PaperMaterial::capture(&settings.new_document,None);
            let prepared=resolve(&material,(failure!=2).then_some(directory.as_path()),&localization);
            let expected=layer_ui::file_open_failure(&localization,&format!("{id}.png"));
            assert_eq!(prepared.warning.as_deref(),Some(expected.as_str()));assert_eq!(prepared.texture,settings.new_document.paper());
            let mut host=crate::NativeHost::launch_prepared(layer_ui::Platform::Mac,settings.clone(),localization,prepared,None).unwrap();
            let document=host.session.engine().document().clone();let mark=host.session.engine().checkpoint();
            let notice=host.session.last_notice_id();
            assert!(host.session.state().notice.is_none(),"the launch cover holds the paper warning");
            for _ in 0..2 {host.session.set_paper_library(entries.clone()).unwrap();}
            host.set_launch_interaction(true);
            assert_eq!(host.session.engine().document(),&document);assert_eq!(host.session.engine().checkpoint(),mark);
            assert_eq!(host.session.state().notice.as_ref().unwrap().id,notice);
            assert_eq!(host.session.state().notice.as_ref().unwrap().text,expected);
            assert_eq!(host.session.state().settings.new_document.paper,settings.new_document.paper);
            assert!(!host.session.state().requests.iter().any(|request|matches!(request.kind,
                layer_ui::HostRequestKind::Paper {..}|layer_ui::HostRequestKind::SaveSettings {..})));
            assert!(!host.session.state().document_file.modified);assert!(!host.session.engine().can_undo());
            let layer=layer_ui::occurrence_token(layer_core::paper::paper_occurrence(host.session.engine().document().scene(),None).unwrap());
            host.dispatch(layer_ui::UiAction::SelectLayer {id:layer}).unwrap();
            host.dispatch(layer_ui::UiAction::Effect {action:layer_ui::EffectAction::Set {layer,key:"texture".into(),value:layer_core::EffectValue::Choice(layer_core::paper::built_in_papers().len() as u32)}}).unwrap();
            assert_eq!(host.session.state().requests.iter().filter(|request|matches!(&request.kind,
                layer_ui::HostRequestKind::Paper {request:layer_ui::paper_library::PaperRequest::Load {id:requested}} if requested==&id)).count(),1,
                "an explicit user retry must remain available");
            std::fs::remove_dir_all(directory).unwrap();
        }
    }


    #[test]
    fn verified_paper_worker_reuses_retained_tiles_and_rejects_forged_full_keys_and_profiles() {
        use layer_core::Image;
        use std::sync::Arc;
        let source=|seed|layer_core::paper::paper_image(&photo(seed),&||false).unwrap();
        let original=source(42);let id=paper_identity(&original).unwrap();
        let parent=layer_ui::paper_library::paper_image_id(&id).unwrap();
        let retained=Image::with_id(parent,Arc::new(original));
        let decoded=layer_core::paper::decode_png(&layer_core::paper::encode_png(retained.storage()).unwrap()).unwrap();
        let actual=canonical_source(&id,decoded,std::slice::from_ref(&retained)).unwrap();
        for (coordinate,tile) in &actual.tiles {assert!(Arc::ptr_eq(tile,&retained.tiles[coordinate]));}
        let wrong=Image::with_id(parent,Arc::new(source(91)));
        assert!(canonical_source(&id,source(42),&[wrong]).is_err());
        let mut changed=retained.storage().as_ref().clone();changed.interpretation.profile_assumed=true;
        assert_eq!(paper_identity(&changed).unwrap(),id,"sample hash does not establish interpretation");
        assert!(canonical_source(&id,source(42),&[Image::with_id(parent,Arc::new(changed))]).is_err());
        let mut forged=id.clone();let byte=if &id[63..]=="0" {"1"}else{"0"};forged.replace_range(63..64,byte);
        assert_eq!(layer_ui::paper_library::paper_image_id(&forged),Some(parent));
        assert!(layer_ui::paper_library::stored_paper(&forged,&layer_core::paper::encode_png(retained.storage()).unwrap()).is_err(),"the whole256-bit Paper key is verified on the worker");
    }

    #[test]
    fn tip_import_through_paper_task_shows_in_well_and_paints() {
        use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
        use layer_ui::{BrushSettingsAction, HostRequestKind, UiAction};
        let directory = std::env::temp_dir().join(format!("capy-tip-tasks-{}", layer_core::PortableId::random()));
        let (_gpu_ref, mut stored) = crate::tests::gpu_host(layer_ui::Platform::Gtk, [256, 256]);
        let host: &mut crate::NativeHost = &mut stored;
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0u64);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.complete || host.frame_demand() != layer_render::FrameDemand::Wait {
            crate::tests::frame_step(host, &clock, deadline);
        }
        let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
        host.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        host.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        host.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: layer_ui::TipTarget::Primary } }).unwrap();

        let request = host.session.state().requests.iter()
            .find_map(|item| matches!(item.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(item.id))
            .expect("ImportTip host request");
        let task = PaperTask::capture(&host.session, Some(request), directory.clone()).unwrap();
        assert!(task.imports());

        let mut tip_pixels = vec![255u8; 32 * 32];
        for y in 6..26 {
            for x in 6..26 {
                tip_pixels[y * 32 + x] = 0;
            }
        }
        let mut file = tempfile(&directory);
        let tip_png = layer_core::tip_masks::encode_tip_png(32, 32, &tip_pixels).unwrap();
        std::io::Write::write_all(&mut file, &tip_png).unwrap();
        std::io::Seek::rewind(&mut file).unwrap();

        let result = task.work(
            Some((&file, "Square Stamp")),
            &std::sync::atomic::AtomicBool::new(false),
            crate::photo_reader::local,
        );
        task.apply(host, result, false).unwrap();

        let tips = list_tips(&directory).unwrap();
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].name, "Square Stamp");
        let expected_asset = layer_core::tip_masks::tip_asset_id(&tips[0].id);
        let well = host.session.state().brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
        let tile = well.pictures.as_ref().unwrap().tiles.iter().find(|t| t.id.as_ref() == expected_asset).expect("imported tile in tip well");
        assert!(tile.imported && tile.selected);
        assert_eq!(host.session.tip_preview(&tile.id).unwrap().len(), 64 * 64);
        assert_eq!(
            host.session.engine().configured_brush().tip,
            layer_core::BrushTip::Mask(layer_core::AssetId::from(expected_asset.as_str()))
        );

        let before_px = host.session.renderer_mut().0.as_mut().unwrap().readback_srgb_rgba8().unwrap();
        let rev_before = host.session.engine().document().revision;
        let view_revision = host.session.state().camera.revision;
        let event = |sequence, timestamp_ns, x, y, pressure, phase| PenEvent {
            device_id: 1,
            sequence,
            timestamp_ns,
            view_revision,
            surface_position: layer_core::Point { x, y },
            pressure,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        };
        let [wx, wy, ww, wh] = host.session.state().camera.work_area;
        let t0 = clock.get() + 10_000_000;
        host.session.pen(event(1, t0, wx + ww * 0.25, wy + wh * 0.5, 1.0, PenPhase::Down));
        host.session.pen(event(2, t0 + 16_000_000, wx + ww * 0.75, wy + wh * 0.5, 1.0, PenPhase::Move));
        host.session.pen(event(3, t0 + 32_000_000, wx + ww * 0.75, wy + wh * 0.5, 0.0, PenPhase::Up));
        clock.set(t0 + 40_000_000);
        loop {
            crate::tests::frame_step(host, &clock, deadline);
            if !host.session.engine().has_pending_input()
                && !host.session.engine().has_active_stroke()
                && !host.session.engine().has_pending_document_edits()
                && !host.session.engine().raster_backing_pending()
                && host.frame_demand() == layer_render::FrameDemand::Wait
            {
                break;
            }
        }
        assert!(host.session.engine().can_undo() && host.session.engine().document().revision > rev_before, "painting with imported tip commits a stroke");
        let after_px = host.session.renderer_mut().0.as_mut().unwrap().readback_srgb_rgba8().unwrap();
        assert_ne!(before_px, after_px, "imported tip paints visible pixels on the canvas");

        let saved = host.session.editing_state();
        let mut reopened = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        reopened.session.set_tip_library(list_tips(&directory).unwrap()).unwrap();
        reopened.session.restore_editing(saved).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        let load_req = reopened.session.state().requests.iter()
            .find_map(|item| matches!(&item.kind, HostRequestKind::Paper { request: PaperRequest::LoadTip { id } } if id == &tips[0].id).then_some(item.id))
            .expect("LoadTip request on restore");
        let load_task = PaperTask::capture(&reopened.session, Some(load_req), directory.clone()).unwrap();
        let load_res = load_task.work(None::<(&std::fs::File, &str)>, &std::sync::atomic::AtomicBool::new(false), crate::photo_reader::local);
        load_task.apply(&mut reopened, load_res, false).unwrap();
        assert_eq!(
            reopened.session.engine().configured_brush().tip,
            layer_core::BrushTip::Mask(layer_core::AssetId::from(expected_asset.as_str()))
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn damaged_index_entries_and_missing_pngs_follow_saved_state_rules() {
        let directory = std::env::temp_dir().join(format!("capy-paper-lenient-{}", layer_core::PortableId::random()));
        let (paper_id, _, _) = import(&directory, &photo(19), "Good Paper", &|| false).unwrap();
        let tip_pixels = vec![180u8; 24 * 24];
        let (tip_id, _) = store_tip(&directory, 24, 24, &tip_pixels, "Good Tip").unwrap();

        let bad_id = "ab".repeat(32);
        let damaged = serde_json::json!({
            "future_root": 1,
            "papers": [
                { "id": paper_id, "name": "Good Paper", "future_field": true },
                { "id": bad_id, "name": 42 },
                { "id": "not-a-hash", "name": "Bad Id" },
                "not-an-object"
            ],
            "tips": [
                { "id": tip_id, "name": "Good Tip" },
                { "id": bad_id, "name": null },
                { "id": bad_id, "name": "   " }
            ]
        });
        std::fs::write(directory.join(INDEX), serde_json::to_vec(&damaged).unwrap()).unwrap();

        let listed_papers = list(&directory).unwrap();
        assert_eq!(listed_papers.len(), 1);
        assert_eq!(listed_papers[0].id, paper_id);
        let listed_tips = list_tips(&directory).unwrap();
        assert_eq!(listed_tips.len(), 1);
        assert_eq!(listed_tips[0].id, tip_id);

        std::fs::remove_file(preview(&directory, &paper_id)).unwrap();
        std::fs::remove_file(tip_preview(&directory, &tip_id)).unwrap();
        assert_eq!(list(&directory).unwrap()[0].preview.len(), layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE);
        assert_eq!(list_tips(&directory).unwrap()[0].preview.len(), (layer_core::tip_masks::TIP_PREVIEW_SIZE * layer_core::tip_masks::TIP_PREVIEW_SIZE) as usize);
        assert!(!preview(&directory, &paper_id).exists(), "listing papers must not write preview sidecars");
        assert!(!tip_preview(&directory, &tip_id).exists(), "listing tips must not write preview sidecars");

        std::fs::remove_file(tip_image(&directory, &tip_id)).unwrap();
        assert!(list_tips(&directory).unwrap().is_empty(), "missing tip PNG is dropped when listing");
        let (repaired_id, repaired_tips) = store_tip(&directory, 24, 24, &tip_pixels, "Good Tip").unwrap();
        assert_eq!(repaired_id, tip_id);
        assert!(tip_image(&directory, &tip_id).is_file(), "reimporting a tip whose PNG is missing writes the PNG");
        assert_eq!(repaired_tips.len(), 1);
        assert!(load_tip(&directory, &tip_id).is_ok());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn brush_asset_bucket_quota_is_separate_from_picker_and_sweeps_unreferenced() {
        let directory = std::env::temp_dir().join(format!("capy-brush-bucket-{}", layer_core::PortableId::random()));
        let tip_a_pixels = vec![210u8; 16 * 16];
        let tip_a_png = layer_core::tip_masks::encode_tip_png(16, 16, &tip_a_pixels).unwrap();

        let tip_b_pixels = vec![140u8; 16 * 16];
        let tip_b_png = layer_core::tip_masks::encode_tip_png(16, 16, &tip_b_pixels).unwrap();

        let tex_source = layer_ui::paper_library::library_paper(&photo(55), &|| false).unwrap();
        let tex_png = layer_core::paper::encode_png(&tex_source).unwrap();
        let [tip_a_id, tip_b_id, tex_id] = [&tip_a_png, &tip_b_png, &tex_png].map(|png| sha256_hex(png));

        admit_brush_assets(&directory, &BTreeMap::from([
            (tip_a_id.clone(), tip_a_png.clone()), (tip_b_id.clone(), tip_b_png), (tex_id.clone(), tex_png.clone()),
        ])).unwrap();

        assert!(list_tips(&directory).unwrap().is_empty());
        assert!(list(&directory).unwrap().is_empty());
        let (cap, ids) = brush_asset_inventory(&directory).unwrap();
        assert_eq!(cap.used_entries, 3);
        assert_eq!(cap.max_entries, layer_ui::paper_library::BRUSH_ASSET_ENTRIES);
        assert!(cap.used_bytes >= (tip_a_png.len() + tex_png.len()) as u64);
        assert_eq!(ids, HashSet::from([tip_a_id.clone(), tip_b_id.clone(), tex_id.clone()]));
        admit_brush_assets(&directory, &BTreeMap::from([(tip_a_id.clone(), tip_a_png.clone())])).unwrap();
        assert_eq!(brush_asset_capacity(&directory).unwrap().used_entries, 3);

        let (w, h, decoded) = load_tip(&directory, &tip_a_id).unwrap();
        assert_eq!((w, h), (16, 16));
        assert_eq!(decoded.as_slice(), tip_a_pixels.as_slice());
        assert!(load(&directory, &tex_id).is_ok());
        assert_eq!(read_tip_png(&directory, &tip_a_id).unwrap(), tip_a_png);
        assert_eq!(read_texture_png(&directory, &tex_id).unwrap(), tex_png);

        let referenced = BTreeSet::from([tip_a_id.clone(), tex_id]);
        let removed = sweep_brush_assets(&directory, &referenced).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(brush_asset_capacity(&directory).unwrap().used_entries, 2);
        assert!(load_tip(&directory, &tip_a_id).is_ok());
        assert!(load_tip(&directory, &tip_b_id).is_err());

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn brush_files_are_named_by_checksum_and_the_cleanup_asks_every_recipe() {
        use layer_core::tip_masks::{encode_tip_png, tip_asset_id, tip_identity};
        use layer_ui::paper_library::paper_image_id;
        use serde_json::json;
        let directory = std::env::temp_dir().join(format!("capy-brush-files-{}", layer_core::PortableId::random()));
        let png = |value: u8| encode_tip_png(16, 16, &[value; 256]).unwrap();
        let files = [png(10), png(20), png(30), b"what another app saved".to_vec(), png(50)];
        let [tip, second, newer, original, unused] = files.each_ref().map(|file| sha256_hex(file));
        let old = tip_identity(16, 16, &[60; 256]);
        admit_brush_assets(&directory, &files.iter().map(|file| (sha256_hex(file), file.clone())).collect()).unwrap();
        std::fs::write(brush_asset_path(&directory, Some(BrushAssetKind::Tip), &old), png(60)).unwrap();
        assert_eq!(admit_brush_assets(&directory, &BTreeMap::from([(old.clone(), png(10))])), Err(PaperLibraryError::Unsupported), "a file under another file's checksum");

        let part = |id: &str, image: &str| json!({"id": id, "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": image}]}});
        let recipe = |version: u32, parts, source| json!({"format": "capy.brush", "version": version, "id": "0".repeat(32), "name": "A", "tool": "brush", "parts": parts, "source": source}).to_string();
        let mut mask = part("second", &second);
        mask["combine"] = json!("multiply");
        let source = json!({"app": "procreate", "importer": "1", "values": {}, "images": [{"id": "shape", "image": original}]});
        let own = layer_ui::OWN_BRUSH_FIRST;
        let tools: layer_ui::ToolMemory = serde_json::from_value(json!({"brushes": {
            own.to_string(): {"base": 1, "name": "Two brushes", "recipe": recipe(1, json!([part("main", &tip), mask]), source)},
            (own + 1).to_string(): {"base": 1, "name": "Later", "recipe": recipe(layer_core::recipe::KNOWN_VERSION as u32 + 1, json!([{"later": {"image": newer}}]), json!(null))},
            (own + 2).to_string(): {"base": 1, "name": "Beta", "settings": {}, "tip": {"kind": "image", "asset": tip_asset_id(&old)}},
        }})).unwrap();
        assert_eq!(sweep_brush_assets(&directory, &tools.collect_referenced_brush_assets()), Ok(1));
        let kept = std::fs::read_dir(brush_assets_dir(&directory)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).filter(|name| name != ".lock");
        assert_eq!(kept.collect::<BTreeSet<_>>(), [&tip, &second, &newer, &original].map(|name| format!("src-{name}.png")).into_iter().chain([format!("tip-{old}.png")]).collect());
        assert!(load_tip(&directory, &unused).is_err());

        assert_eq!(load_tip(&directory, &newer).unwrap(), (16, 16, vec![30; 256]), "an updated app paints with the file it kept");
        let texture = load(&directory, &tip).unwrap();
        let open = layer_core::Image::with_id(paper_image_id(&tip).unwrap(), Arc::new(texture.clone()));
        assert!(canonical_source(&tip, texture, &[open]).is_ok(), "a texture that a drawing holds loads again");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn admit_brush_assets_honors_cancel_before_publish_only() {
        use layer_core::tip_masks::encode_tip_png;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let directory = std::env::temp_dir().join(format!("capy-brush-cancel-admit-{}", layer_core::PortableId::random()));
        let png_a = encode_tip_png(16, 16, &[11; 256]).unwrap();
        let png_b = encode_tip_png(16, 16, &[22; 256]).unwrap();
        let (id_a, id_b) = (sha256_hex(&png_a), sha256_hex(&png_b));
        let pictures = BTreeMap::from([(id_a.clone(), png_a), (id_b.clone(), png_b)]);

        let checks = AtomicUsize::new(0);
        let store = PaperStore::directory(directory.clone());
        let admitted = pollster::block_on(store.admit_brush_assets(
            pictures.clone(),
            || checks.fetch_add(1, Ordering::Relaxed) >= 2,
            || std::future::ready(()),
        )).unwrap();
        assert!(!admitted, "cancel between pictures while hashing must stop before publishing");
        assert!(read_tip_png(&directory, &id_a).is_err());
        assert!(read_tip_png(&directory, &id_b).is_err());

        let admitted = pollster::block_on(store.admit_brush_assets(
            pictures,
            || false,
            || std::future::ready(()),
        )).unwrap();
        assert!(admitted);
        assert!(read_tip_png(&directory, &id_a).is_ok());
        assert!(read_tip_png(&directory, &id_b).is_ok());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn colored_tip_and_strip_pictures_store_list_silhouettes_and_load_alpha_as_one_ink() {
        use layer_core::tip_masks::{PictureKind, TipPicture, encode_strip_picture_png};
        let directory = std::env::temp_dir().join(format!("capy-colored-pictures-{}", layer_core::PortableId::random()));
        let alpha: Vec<u8> = (0..16 * 16).map(|i| if (i / 16) < 8 { 220 } else { 40 }).collect();
        let ga = TipPicture {
            kind: PictureKind::GrayAlpha,
            width: 16,
            height: 16,
            pixels: alpha.iter().flat_map(|&a| [180u8, a]).collect(),
        };
        let rgba = TipPicture {
            kind: PictureKind::Rgba,
            width: 16,
            height: 16,
            pixels: alpha.iter().flat_map(|&a| [240u8, 60, 20, a]).collect(),
        };
        let (ga_id, _) = store_tip_picture(&directory, &ga, "Two Ink").unwrap();
        let (rgba_id, entries) = store_tip_picture(&directory, &rgba, "Own Color").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(load_tip_picture(&directory, &ga_id).unwrap(), ga);
        assert_eq!(load_tip_picture(&directory, &rgba_id).unwrap(), rgba);
        let expected_ga = ga.preview_pixels();
        let expected_rgba = rgba.preview_pixels();
        assert_eq!(expected_ga.len(), 64 * 64 * 2);
        assert_eq!(expected_rgba.len(), 64 * 64 * 4);
        for (id, expected) in [(&ga_id, &expected_ga), (&rgba_id, &expected_rgba)] {
            let entry = entries.iter().find(|e| &e.id == id).unwrap();
            assert_eq!(entry.preview.as_ref(), expected.as_slice());
            assert_eq!(load_tip(&directory, id).unwrap(), (16, 16, alpha.clone()));
            std::fs::remove_file(tip_preview(&directory, id)).unwrap();
        }
        let listed = list_tips(&directory).unwrap();
        for (id, expected) in [(&ga_id, &expected_ga), (&rgba_id, &expected_rgba)] {
            let entry = listed.iter().find(|e| &e.id == id).unwrap();
            assert_eq!(entry.preview.as_ref(), expected.as_slice());
            assert!(!tip_preview(&directory, id).exists());
        }

        let strip_alpha: Vec<u8> = (0..64 * 8).map(|i| ((i % 64) * 4) as u8).collect();
        let strip_rgba: Vec<u8> = strip_alpha.iter().flat_map(|&a| [20u8, 120, 220, a]).collect();
        let strip_png = encode_strip_picture_png(PictureKind::Rgba, 64, 8, &strip_rgba).unwrap();
        let strip_sha = sha256_hex(&strip_png);
        admit_brush_assets(&directory, &BTreeMap::from([(strip_sha.clone(), strip_png.clone())])).unwrap();
        assert!(load(&directory, &strip_sha).is_err());

        let mut host = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut editing = host.session.editing_state();
        editing.tools.textures.insert(pb, layer_ui::SavedBrushTexture::Image {
            asset: layer_core::paper::paper_asset_id(&strip_sha),
            color: Some(layer_core::PictureColor::Picture),
        });
        editing.tools.set_override(pb, "grain_placement", f32::from(layer_core::GrainPlacement::FollowsStroke as u8), &loc).unwrap();
        host.session.restore_editing(editing).unwrap();
        host.dispatch(layer_ui::UiAction::SelectBrush { id: pb }).unwrap();
        let request = host.session.state().requests.iter().find_map(|item| matches!(
            &item.kind,
            layer_ui::HostRequestKind::Paper { request: PaperRequest::Load { id } } if id == &strip_sha
        ).then_some(item.id)).unwrap();
        let task = PaperTask::capture(&host.session, Some(request), directory.clone()).unwrap();
        let result = task.work(None::<(std::io::Cursor<&[u8]>, &str)>, &std::sync::atomic::AtomicBool::new(false), crate::photo_reader::local).unwrap();
        match &result {
            PaperResult::TextureLoaded(id, kind, w, h, pixels) => {
                assert_eq!((id.as_str(), *kind, *w, *h), (strip_sha.as_str(), PictureKind::Rgba, 64, 8));
                assert_eq!(pixels.as_ref(), strip_rgba.as_slice());
            }
            _ => panic!("expected PaperResult::TextureLoaded for colored strip"),
        }
        task.apply(&mut host, Ok(result), false).unwrap();
        assert!(host.session.paint_ready());
        assert_eq!(read_texture_png(&directory, &strip_sha).unwrap(), strip_png);

        let colored_source = {
            let mut b = SourceBuilder::new([12, 8], SourceInterpretation { channels: SourceChannels::Rgba, depth: layer_core::color::SampleDepth::U8, profile: Default::default(), profile_assumed: false }, 1 << 20).unwrap();
            for y in 0..8 {
                let row: Vec<u8> = (0..12).flat_map(|x| if x < 8 && y < 6 { [220u8, 40, 20, 200] } else { [0, 0, 0, 0] }).collect();
                b.push_row(&row).unwrap();
            }
            b.finish().unwrap()
        };
        let (imp_id, imp_pic, imp_entries) = import_tip(&directory, &colored_source, "Red Drop", &|| false).unwrap();
        assert_eq!((imp_pic.kind, imp_pic.width, imp_pic.height), (PictureKind::Rgba, 12, 12));
        let imp_entry = imp_entries.iter().find(|e| e.id == imp_id).unwrap();
        assert_eq!(imp_entry.preview.len(), 64 * 64 * 4);
        assert_eq!(load_tip_picture(&directory, &imp_id).unwrap(), imp_pic);
        std::fs::remove_file(tip_preview(&directory, &imp_id)).unwrap();
        assert_eq!(list_tips(&directory).unwrap().iter().find(|e| e.id == imp_id).unwrap().preview, imp_entry.preview);

        let opaque_tinted = {
            let mut b = SourceBuilder::new([8, 8], SourceInterpretation { channels: SourceChannels::Rgba, depth: layer_core::color::SampleDepth::U8, profile: Default::default(), profile_assumed: false }, 1 << 20).unwrap();
            for _ in 0..8 { b.push_row(&[220u8, 40, 20, 255].repeat(8)).unwrap(); }
            b.finish().unwrap()
        };
        let (gray_id, gray_pic, gray_entries) = import_tip(&directory, &opaque_tinted, "Tinted Scan", &|| false).unwrap();
        assert_eq!(gray_pic.kind, PictureKind::Gray);
        assert_eq!(gray_entries.iter().find(|e| e.id == gray_id).unwrap().preview.len(), 64 * 64);

        std::fs::remove_file(tip_image(&directory, &imp_id)).unwrap();
        assert!(load_tip_picture(&directory, &imp_id).is_err());
        assert!(list_tips(&directory).unwrap().iter().all(|e| e.id != imp_id));
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
