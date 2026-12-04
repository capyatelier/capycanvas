//! The paper library lives in the raster worker's origin store, where library
//! policy decodes, converts and encodes papers. The owner captures a request,
//! exchanges compressed tiles with the worker and adopts the result.
use super::*;
use layer_core::{PortableId, color::source::{SourceImage, SourceInterpretation}, raster::TileBlob};
use layer_ui::paper_library::{PaperCapture, PaperEntry, PaperLibraryError, PaperMaterial, PaperRequest, PaperResult};
use std::{rc::Rc, sync::Arc};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, future_to_promise};

const MAX_IMAGE_BYTES: f64 = 512. * 1024. * 1024.;
const FULL: &str = "paper:full";
const UNSUPPORTED: &str = "paper:unsupported";

#[derive(Serialize, Deserialize)]
struct Transfer {
    extent: [u32; 2],
    resolution: Option<layer_core::ImageResolution>,
    interpretation: SourceInterpretation,
    tiles: Vec<[u32; 2]>,
}
impl Transfer {
    async fn send(source: &SourceImage, buffers: &js_sys::Array) -> Result<Self, String> {
        for tile in source.tiles.values() { buffers.push(&js_sys::Uint8Array::from(tile.read_compressed().await?.as_ref())); }
        Ok(Self::describe(source))
    }
    fn send_memory(source: &SourceImage, buffers: &js_sys::Array) -> Result<Self, String> {
        for tile in source.tiles.values() { buffers.push(&js_sys::Uint8Array::from(tile.memory_compressed()?.ok_or("Paper worker input is not prepared")?.as_ref())); }
        Ok(Self::describe(source))
    }
    fn describe(source: &SourceImage) -> Self {
        Self { extent: source.extent, resolution: source.resolution, interpretation: source.interpretation.clone(), tiles: source.tiles.keys().copied().collect() }
    }
    fn receive(self, buffers: &js_sys::Array, first: u32) -> Result<SourceImage, String> {
        let descriptor = self.interpretation.descriptor();
        let tiles = self.tiles.into_iter().zip(first..).map(|(coordinate, index)| {
            let bytes = buffers.get(index).dyn_into::<js_sys::Uint8Array>().map_err(|_| "Missing paper tile".to_string())?.to_vec();
            Ok((coordinate, Arc::new(TileBlob::from_verified_resource(PortableId::random(), descriptor, bytes.into())?)))
        }).collect::<Result<_, String>>()?;
        Ok(SourceImage { extent: self.extent, resolution: self.resolution, interpretation: self.interpretation, tiles })
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum WorkerPaper {
    Import { name: String, stored: Vec<serde_json::Value> },
    Store { name: String, stored: Vec<serde_json::Value>, paper: Transfer },
    Load { id: String, retained: Option<Transfer> },
    Name { name: String },
    ImportTip { name: String, stored: Vec<serde_json::Value> },
    LoadTip { id: String },
}

fn parse_stored_entries(items: Vec<serde_json::Value>) -> Vec<PaperEntry> {
    items
        .into_iter()
        .filter_map(|item| {
            let entry: PaperEntry = serde_json::from_value(item).ok()?;
            (layer_ui::paper_library::valid_paper_id(&entry.id)
                && layer_ui::paper_library::paper_name(&entry.name).is_some())
            .then_some(entry)
        })
        .collect()
}

fn library_error(error: PaperLibraryError) -> JsValue {
    match error {
        PaperLibraryError::Full => js(FULL),
        PaperLibraryError::Unsupported => js(UNSUPPORTED),
        PaperLibraryError::Failed(detail) => js(detail),
    }
}

/// Library policy for the worker store: one request in, metadata and buffers out.
#[wasm_bindgen]
pub fn raster_worker_paper(metadata: &str, buffers: js_sys::Array,file:Option<web_sys::Blob>) -> Result<js_sys::Object, JsValue> {
    let (metadata, buffers) = match serde_json::from_str(metadata).map_err(js)? {
        WorkerPaper::Import { name, stored } => {
            let stored = parse_stored_entries(stored);
            let input=blob::Backing::new(file.ok_or_else(||js(UNSUPPORTED))?)?;
            if input.source.byte_len()>MAX_IMAGE_BYTES as u64 {return Err(js(UNSUPPORTED));}
            let cancelled=Default::default();
            let reader=layer_core::package::transport::BackingReader::new(&input.source,&cancelled);
            let mut images = layer_ui::ImageImportBatch::new(Default::default(), layer_core::color::RgbSpace::ProPhoto, layer_color::photo::DecodeLimits::from_memory_budget(artwork_transfer::photo_memory_budget()));
            images.read(reader, &name, &cancelled).map_err(js)?;
            let sources = images.take_sources(false).map_err(js)?;
            let (_, source) = sources.first().ok_or_else(|| js(UNSUPPORTED))?;
            let paper = layer_ui::paper_library::library_paper(source, &|| false).map_err(library_error)?;
            prepared(&paper, &name, &stored)?
        }
        WorkerPaper::Store { name, stored, paper } => {
            let stored = parse_stored_entries(stored);
            prepared(&paper.receive(&buffers, 0).map_err(js)?, &name, &stored)?
        }
        WorkerPaper::Load { id, retained } => {
            let png = buffers.get(0).dyn_into::<js_sys::Uint8Array>()?.to_vec();
            let paper = layer_ui::paper_library::stored_paper(&id, &png).map_err(js)?;
            let retained = retained.map(|transfer| transfer.receive(&buffers, 1)).transpose().map_err(js)?;
            let kept = retained.as_ref().map(|image| layer_core::Image::with_id(layer_ui::paper_library::paper_image_id(&id).unwrap_or_else(PortableId::random), Arc::new(image.clone())));
            let canonical = layer_ui::paper_library::canonical_source(&id, paper, kept.as_slice()).map_err(js)?;
            let out = js_sys::Array::new();
            let paper = if kept.is_some() { None } else { Some(Transfer::send_memory(&canonical, &out).map_err(js)?) };
            let mask = layer_ui::paper_library::texture_mask(&canonical).map(|(width, height, pixels)| {
                out.push(&js_sys::Uint8Array::from(pixels.as_ref()));
                [width, height]
            });
            (serde_json::json!({"id": id, "retained": kept.is_some(), "paper": paper, "mask": mask}), out)
        }
        WorkerPaper::Name { name } => (serde_json::json!({"name": layer_ui::paper_library::paper_name(&name).ok_or_else(|| js("Name the paper"))?}), js_sys::Array::new()),
        WorkerPaper::ImportTip { name, stored } => {
            let stored = parse_stored_entries(stored);
            let input = blob::Backing::new(file.ok_or_else(|| js(UNSUPPORTED))?)?;
            if input.source.byte_len() > MAX_IMAGE_BYTES as u64 { return Err(js(UNSUPPORTED)); }
            let cancelled = Default::default();
            let reader = layer_core::package::transport::BackingReader::new(&input.source, &cancelled);
            let mut images = layer_ui::ImageImportBatch::new(Default::default(), layer_core::color::RgbSpace::ProPhoto, layer_color::photo::DecodeLimits::from_memory_budget(artwork_transfer::photo_memory_budget()));
            images.read(reader, &name, &cancelled).map_err(js)?;
            let sources = images.take_sources(false).map_err(js)?;
            let (_, source) = sources.first().ok_or_else(|| js(UNSUPPORTED))?;
            let (width, height, pixels) = layer_ui::paper_library::library_tip(source, &|| false).map_err(library_error)?;
            let id = layer_core::tip_masks::tip_identity(width, height, &pixels);
            let exists = stored.iter().any(|entry| entry.id == id);
            let buffers = js_sys::Array::new();
            let named = if exists { None } else {
                let stored = layer_ui::paper_library::prepare_tip(&id, width, height, &pixels, &name, &stored).map_err(library_error)?;
                buffers.push(&js_sys::Uint8Array::from(stored.png.as_slice()));
                buffers.push(&js_sys::Uint8Array::from(stored.preview.as_slice()));
                Some(stored.name)
            };
            buffers.push(&js_sys::Uint8Array::from(pixels.as_slice()));
            (serde_json::json!({"id": id, "exists": exists, "name": named, "width": width, "height": height}), buffers)
        }
        WorkerPaper::LoadTip { id } => {
            let png = buffers.get(0).dyn_into::<js_sys::Uint8Array>()?.to_vec();
            let (width, height, pixels) = layer_ui::paper_library::stored_tip(&id, &png).map_err(js)?;
            let out = js_sys::Array::new();
            out.push(&js_sys::Uint8Array::from(pixels.as_slice()));
            (serde_json::json!({"id": id, "width": width, "height": height}), out)
        }
    };
    let result = js_sys::Object::new();
    js_sys::Reflect::set(&result, &js("metadata"), &js_sys::JSON::parse(&metadata.to_string())?)?;
    js_sys::Reflect::set(&result, &js("buffers"), &buffers)?;
    Ok(result)
}

fn prepared(paper: &SourceImage, name: &str, stored: &[PaperEntry]) -> Result<(serde_json::Value, js_sys::Array), JsValue> {
    let id = layer_ui::paper_library::paper_identity(paper).map_err(js)?;
    let buffers = js_sys::Array::new();
    let exists = stored.iter().any(|entry| entry.id == id);
    let named = if exists { None } else {
        let stored = layer_ui::paper_library::prepare_paper(&id, paper, name, stored).map_err(library_error)?;
        buffers.push(&js_sys::Uint8Array::from(stored.png.as_slice()));
        buffers.push(&js_sys::Uint8Array::from(stored.preview.as_slice()));
        Some(stored.name)
    };
    let mask = layer_ui::paper_library::texture_mask(paper);
    let paper = Transfer::send_memory(paper, &buffers).map_err(js)?;
    let mask = mask.map(|(width, height, pixels)| {
        buffers.push(&js_sys::Uint8Array::from(pixels.as_ref()));
        [width, height]
    });
    Ok((serde_json::json!({"id": id, "exists": exists, "name": named, "paper": paper, "mask": mask}), buffers))
}

#[wasm_bindgen]
pub struct WebPaperTask {
    capture: Rc<PaperCapture>,
    localization: Arc<layer_ui::Localizer>,
    tips: bool,
}
#[wasm_bindgen]
impl WebPaperTask {
    pub fn imports(&self) -> bool { matches!(self.capture.action, Some(PaperRequest::Import { .. } | PaperRequest::ImportTip)) }
}
#[wasm_bindgen]
pub struct WebPaperResult {
    result: Option<Result<PaperResult, String>>,
}

fn entries_sized(reply: &JsValue, side: usize) -> Result<Vec<PaperEntry>, String> {
    let listed = js_sys::Reflect::get(reply, &js("entries"))
        .map_err(|_| "Missing paper entries")?
        .dyn_into::<js_sys::Array>()
        .map_err(|_| "Missing paper entries")?;
    let previews = js_sys::Reflect::get(reply, &js("previews"))
        .map_err(|_| "Missing paper previews")?
        .dyn_into::<js_sys::Array>()
        .map_err(|_| "Missing paper previews")?;
    let size = side * side;
    Ok(listed
        .iter()
        .zip(previews.iter())
        .filter_map(|(item, preview)| {
            let entry: PaperEntry = serde_wasm_bindgen::from_value(item).ok()?;
            if !layer_ui::paper_library::valid_paper_id(&entry.id)
                || layer_ui::paper_library::paper_name(&entry.name).is_none()
            {
                return None;
            }
            let preview = preview.dyn_into::<js_sys::Uint8Array>().ok()?.to_vec();
            (preview.len() == size).then(|| PaperEntry { preview: preview.into(), ..entry })
        })
        .collect())
}

fn entries(reply: &JsValue) -> Result<Vec<PaperEntry>, String> {
    entries_sized(reply, layer_core::paper::PREVIEW_SIZE)
}

fn tip_entries(reply: &JsValue) -> Result<Vec<PaperEntry>, String> {
    entries_sized(reply, layer_core::tip_masks::TIP_PREVIEW_SIZE as usize)
}

fn mask_at(metadata: &JsValue, tiles: &js_sys::Array, index: u32) -> Option<layer_ui::paper_library::TextureMask> {
    let dims: [u32; 2] = serde_wasm_bindgen::from_value(js_sys::Reflect::get(metadata, &js("mask")).ok()?).ok()?;
    let bytes = tiles.get(index).dyn_into::<js_sys::Uint8Array>().ok()?.to_vec();
    (dims[0] > 0 && dims[1] > 0 && bytes.len() == (dims[0] as usize).saturating_mul(dims[1] as usize))
        .then(|| (dims[0], dims[1], bytes.into()))
}

fn paper(reply: &JsValue) -> Result<(SourceImage, Option<layer_ui::paper_library::TextureMask>), String> {
    let metadata = js_sys::Reflect::get(reply, &js("metadata")).map_err(|_| "Missing paper")?;
    let transfer: Transfer = serde_wasm_bindgen::from_value(js_sys::Reflect::get(&metadata, &js("paper")).map_err(|_| "Missing paper")?).map_err(|e| e.to_string())?;
    let tiles = js_sys::Reflect::get(reply, &js("tiles")).map_err(|_| "Missing paper")?.dyn_into::<js_sys::Array>().map_err(|_| "Missing paper")?;
    let mask_index = transfer.tiles.len() as u32;
    let source = transfer.receive(&tiles, 0)?;
    let mask = mask_at(&metadata, &tiles, mask_index);
    Ok((source, mask))
}

async fn library(request: serde_json::Value, buffers: js_sys::Array,file:Option<web_sys::Blob>, localization: &layer_ui::Localizer) -> Result<JsValue, String> {
    let packet=js_sys::Object::new();
    js_sys::Reflect::set(&packet,&js("operation"),&js("paper-library")).map_err(|error|format!("{error:?}"))?;
    js_sys::Reflect::set(&packet,&js("metadata"),&js(request.to_string())).map_err(|error|format!("{error:?}"))?;
    js_sys::Reflect::set(&packet,&js("buffers"),&buffers).map_err(|error|format!("{error:?}"))?;
    if let Some(file)=file {js_sys::Reflect::set(&packet,&js("file"),&file).map_err(|error|format!("{error:?}"))?;}
    JsFuture::from(raster_worker::request(&packet).map_err(|e|format!("{e:?}"))?).await.map_err(|error| {
        let text = color_preferences::diagnostic_text(&error);
        match text.as_str() {
            FULL => PaperLibraryError::Full.message(localization),
            UNSUPPORTED => PaperLibraryError::Unsupported.message(localization),
            _ => text,
        }
    })
}

async fn load(id: &str, retained: &[layer_core::Image], localization: &layer_ui::Localizer) -> Result<(SourceImage, Option<layer_ui::paper_library::TextureMask>), String> {
    let buffers = js_sys::Array::new();
    let parent = layer_ui::paper_library::paper_image_id(id).ok_or("Unknown paper")?;
    let retained = retained.iter().find(|image| image.id() == parent);
    let transfer = match retained {Some(image)=>Some(Transfer::send(image.storage(), &buffers).await?),None=>None};
    let reply = library(serde_json::json!({"operation": "load", "id": id, "retained": transfer}), buffers,None, localization).await?;
    let metadata = js_sys::Reflect::get(&reply, &js("metadata")).ok();
    let kept = metadata.as_ref().and_then(|m| js_sys::Reflect::get(m, &js("retained")).ok()).and_then(|v| v.as_bool()).unwrap_or(false);
    match retained.filter(|_| kept) {
        Some(image) => {
            let mask = metadata.as_ref().and_then(|m| {
                let tiles = js_sys::Reflect::get(&reply, &js("tiles")).ok()?.dyn_into::<js_sys::Array>().ok()?;
                mask_at(m, &tiles, 0)
            });
            Ok((image.storage().as_ref().clone(), mask))
        }
        None => paper(&reply),
    }
}

/// The texture New chose; a stored paper the library cannot read falls back with a warning.
pub(super) async fn texture(material: &PaperMaterial, retained: &[layer_core::Image], localization: &layer_ui::Localizer) -> (Option<layer_core::TextureSource>, Option<String>) {
    let PaperMaterial::Stored { id, fallback } = material else { return (material.fallback(), None) };
    match (layer_ui::paper_library::paper_image_id(id), load(id, retained, localization).await) {
        (Some(parent), Ok((image, _))) => (Some(layer_core::TextureSource::Image(layer_core::Image::with_id(parent, Arc::new(image)))), None),
        _ => (fallback.clone(), Some(layer_ui::file_open_failure(localization, &format!("{id}.png")))),
    }
}

async fn run(capture: &PaperCapture, tips: bool, file: JsValue, localization: &layer_ui::Localizer) -> Result<PaperResult, String> {
    let none = js_sys::Array::new;
    Ok(match &capture.action {
        None if tips => PaperResult::TipEntries(tip_entries(&library(serde_json::json!({"operation": "list_tips"}), none(), None, localization).await?)?),
        None => PaperResult::Entries(entries(&library(serde_json::json!({"operation": "list"}), none(),None, localization).await?)?),
        Some(PaperRequest::Load { id }) => {
            let (source, mask) = load(id, &capture.retained, localization).await?;
            PaperResult::Loaded(id.clone(), source, mask)
        }
        Some(PaperRequest::Import { layer }) => {
            let failed = || PaperLibraryError::Unsupported.message(localization);
            if file.is_null() || file.is_undefined() { return Err(failed()); }
            let name = js_sys::Reflect::get(&file, &js("name")).ok().and_then(|n| n.as_string()).unwrap_or_default();
            let name = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem).to_string();
            let file=file.dyn_into::<web_sys::Blob>().map_err(|_|failed())?;
            let size=file.size();if !size.is_finite() || size<0. || size>MAX_IMAGE_BYTES {return Err(failed());}
            let reply=library(serde_json::json!({"operation":"import","name":name}),none(),Some(file),localization).await?;
            let metadata = js_sys::Reflect::get(&reply, &js("metadata")).map_err(|_| failed())?;
            let id = js_sys::Reflect::get(&metadata, &js("id")).ok().and_then(|id| id.as_string()).ok_or_else(failed)?;
            let (source, mask) = paper(&reply)?;
            let image = layer_ui::paper_library::canonical_source(&id, source, &capture.retained)?;
            PaperResult::Imported(*layer, id, image, mask, entries(&reply)?)
        }
        Some(PaperRequest::Add { name, .. }) => {
            let image = capture.image.as_ref().ok_or_else(|| PaperLibraryError::Unsupported.message(localization))?;
            let buffers = none();
            let transfer = Transfer::send(image, &buffers).await?;
            PaperResult::Entries(entries(&library(serde_json::json!({"operation": "store", "name": name, "paper": transfer}), buffers,None, localization).await?)?)
        }
        Some(PaperRequest::Rename { id, name }) => PaperResult::Entries(entries(&library(serde_json::json!({"operation": "rename", "id": id, "name": name}), none(),None, localization).await?)?),
        Some(PaperRequest::Delete { id }) => PaperResult::Entries(entries(&library(serde_json::json!({"operation": "delete", "id": id}), none(),None, localization).await?)?),
        Some(PaperRequest::ImportTip) => {
            let failed = || PaperLibraryError::Unsupported.message(localization);
            if file.is_null() || file.is_undefined() { return Err(failed()); }
            let name = js_sys::Reflect::get(&file, &js("name")).ok().and_then(|n| n.as_string()).unwrap_or_default();
            let name = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem).to_string();
            let file = file.dyn_into::<web_sys::Blob>().map_err(|_| failed())?;
            let size = file.size();
            if !size.is_finite() || size < 0. || size > MAX_IMAGE_BYTES { return Err(failed()); }
            let reply = library(serde_json::json!({"operation": "import_tip", "name": name}), none(), Some(file), localization).await?;
            let metadata = js_sys::Reflect::get(&reply, &js("metadata")).map_err(|_| failed())?;
            let id = js_sys::Reflect::get(&metadata, &js("id")).ok().and_then(|v| v.as_string()).ok_or_else(failed)?;
            let width = js_sys::Reflect::get(&metadata, &js("width")).ok().and_then(|v| v.as_f64()).ok_or_else(failed)? as u32;
            let height = js_sys::Reflect::get(&metadata, &js("height")).ok().and_then(|v| v.as_f64()).ok_or_else(failed)? as u32;
            let pixels = js_sys::Reflect::get(&reply, &js("pixels")).map_err(|_| failed())?.dyn_into::<js_sys::Uint8Array>().map_err(|_| failed())?.to_vec();
            PaperResult::TipImported(id, width, height, pixels, tip_entries(&reply)?)
        }
        Some(PaperRequest::LoadTip { id }) => {
            let failed = || PaperLibraryError::Unsupported.message(localization);
            let reply = library(serde_json::json!({"operation": "load_tip", "id": id}), none(), None, localization).await?;
            let metadata = js_sys::Reflect::get(&reply, &js("metadata")).map_err(|_| failed())?;
            let width = js_sys::Reflect::get(&metadata, &js("width")).ok().and_then(|v| v.as_f64()).ok_or_else(failed)? as u32;
            let height = js_sys::Reflect::get(&metadata, &js("height")).ok().and_then(|v| v.as_f64()).ok_or_else(failed)? as u32;
            let pixels = js_sys::Reflect::get(&reply, &js("pixels")).map_err(|_| failed())?.dyn_into::<js_sys::Uint8Array>().map_err(|_| failed())?.to_vec();
            PaperResult::TipLoaded(id.clone(), width, height, pixels)
        }
    })
}

#[wasm_bindgen]
impl WebApp {
    pub fn paper_task(&self, request: Option<u32>) -> Result<WebPaperTask, JsValue> {
        Ok(WebPaperTask { capture: Rc::new(self.session.capture_paper(request).map_err(js)?), localization: self.session.localization().clone(), tips: false })
    }
    pub fn tip_library_list(&self) -> Result<WebPaperTask, JsValue> {
        Ok(WebPaperTask { capture: Rc::new(self.session.capture_paper(None).map_err(js)?), localization: self.session.localization().clone(), tips: true })
    }
    pub fn paper_run(&self, task: &WebPaperTask, file: JsValue) -> js_sys::Promise {
        let (capture, tips, localization) = (task.capture.clone(), task.tips, task.localization.clone());
        future_to_promise(async move { Ok(WebPaperResult { result: Some(run(&capture, tips, file, &localization).await) }.into()) })
    }
    pub fn paper_adopt(&mut self, task: &WebPaperTask, result: &mut WebPaperResult, cancelled: bool) -> Result<JsValue, JsValue> {
        let result = result.result.take().ok_or_else(|| js("This paper request already finished"))?;
        let change = self.session.adopt_paper(&task.capture, result, cancelled).map_err(js)?;
        change.map_or(Ok(JsValue::NULL), |change| serialize(&change))
    }
    pub fn paper_library_import(&self) -> WebPaperTask {
        WebPaperTask { capture: Rc::new(self.session.capture_library_import()), localization: self.session.localization().clone(), tips: false }
    }
}
