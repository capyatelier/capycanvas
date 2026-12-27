use super::{HostCompletion, HostRequests, OpenBatch, OpenOrigin, RequestId, ResultKind, Session, psd_worker};
use crate::OwnerMsg;
use ctk_runtime::platform::{MaybeSend, Outcome, TurnYielder, WorkerLane};
use ctk_runtime::services::{AppData, ClipboardSource, Completion, DataKinds, DataPayload, FileHandle, ServiceError};
use layer_ui::{DocumentDeliveryMessage, DocumentRequest, DropFileKind, ImagePlacementContext, PasteMode, PixelClip, PreparedImages, RetainedClipboard};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use layer_render_wgpu::snapshot::CaptureControl;

pub(super) const CLIP_MEDIA_TYPE: &str = "application/x-capycanvas-clip";

pub(super) enum ClipResult {
    Copied(Result<PixelClip, String>),
    Published(Result<(PixelClip, u64), ServiceError>),
    Read(Result<Option<DataPayload>, ServiceError>),
    Converted(Result<PixelClip, String>, ImagePlacementContext),
    Imported(Result<Imported, String>, ImagePlacementContext),
}

pub(super) enum Imported {
    Ready(PreparedImages),
    Ask(Box<layer_ui::ImageImportBatch>, Vec<ImageSource>),
}

pub(super) enum ImageSource {
    File(FileHandle),
    Png(Arc<[u8]>),
}

fn unsupported_clipboard(localization: &layer_ui::Localizer) -> String {
    DocumentDeliveryMessage::ClipboardFormats { formats: layer_color::photo::format_names() }.message(localization)
}

fn encode_limit() -> usize {
    layer_color::photo::PhotoMemoryBudget::from_limit(layer_core::MemoryBudget::process().import_headroom_bytes()).encode_bytes
}

pub(super) async fn read_images_async(
    mut images: layer_ui::ImageImportBatch,
    sources: Vec<ImageSource>,
    psd_worker: Option<WorkerLane>,
    require_worker_for_layered: bool,
    localization: Arc<layer_ui::Localizer>,
    cancelled: CaptureControl,
    yielder: TurnYielder,
) -> Result<Imported, String> {
    let mut sources = sources.into_iter();
    while let Some(source) = sources.next() {
        match source {
            ImageSource::File(file) => {
                let name = std::path::Path::new(file.name()).file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
                if (require_worker_for_layered || psd_worker.is_some())
                    && psd_worker::is_psd_file_async(&file, psd_worker.as_ref()).await?
                {
                    let Some(lane) = psd_worker.as_ref() else {
                        return Err(localization.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE).to_string());
                    };
                    let input_file = psd_worker::worker_input_file(&file);
                    match lane.call_file(psd_worker::psd_place_file_worker_job, Vec::new(), input_file).await {
                        Outcome::Done(output) => {
                            let composite = psd_worker::decode_place_response_async(output, &cancelled, yielder).await?;
                            images.append(name, (*composite.image).clone(), cancelled.is_cancelled())?;
                        }
                        Outcome::Cancelled => return Err("Image import cancelled".into()),
                        Outcome::Failed(error) => return Err(error),
                    }
                } else {
                    let _ = file.ensure_readable().await;
                    images.read(file.read().map_err(|error| error.to_string())?, &name, cancelled.cancellation_flag())?;
                }
            }
            ImageSource::Png(bytes) => images.read(std::io::Cursor::new(bytes), "Clipboard image", cancelled.cancellation_flag())?,
        }
        if images.pending_source().is_some() { return Ok(Imported::Ask(Box::new(images), sources.collect())); }
    }
    images.take_sources(cancelled.is_cancelled()).map(Imported::Ready)
}

pub(super) fn read_images(
    mut images: layer_ui::ImageImportBatch,
    sources: Vec<ImageSource>,
    decoder: layer_host::photo_reader::Decoder,
    cancelled: &AtomicBool,
) -> Result<Imported, String> {
    let mut sources = sources.into_iter();
    while let Some(source) = sources.next() {
        match source {
            ImageSource::File(file) => {
                let name = std::path::Path::new(file.name()).file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
                images.read_with_decoder(
                    file.read().map_err(|error| error.to_string())?,
                    &name,
                    cancelled,
                    |mut input, limits, cancelled| decoder(&mut input, limits, cancelled),
                )?;
            }
            ImageSource::Png(bytes) => {
                images.read_with_decoder(
                    std::io::Cursor::new(bytes),
                    "Clipboard image",
                    cancelled,
                    |mut input, limits, cancelled| decoder(&mut input, limits, cancelled),
                )?;
            }
        }
        if images.pending_source().is_some() { return Ok(Imported::Ask(Box::new(images), sources.collect())); }
    }
    images.take_sources(cancelled.load(Ordering::Relaxed)).map(Imported::Ready)
}

impl HostRequests {
    fn clip_completion<T: MaybeSend + 'static>(&self, id: RequestId, result: impl FnOnce(Result<T, ServiceError>) -> ClipResult + MaybeSend + 'static)
        -> Completion<T> {
        let owner = self.owner.clone();
        Box::new(move |value| owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Clip(result(value)) })))
    }

    pub(super) fn copy(&self, session: &mut Session, id: RequestId) {
        let capture = session.engine().backend().snapshot_gpu().and_then(|gpu| {
            let context = session.engine().backend().capture_context()?;
            Ok((layer_host::clipboard::ClipTask::new(session, id.request, gpu)?, context))
        });
        self.submit_async(id, move || async move {
            let copied = match capture {
                Ok((mut task, context)) => match context.resolve().await {
                    Ok(context) => {
                        task.set_evaluation_context(context);
                        task.run(layer_core::PortableId::random().to_string(), Default::default())
                    }
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            };
            ResultKind::Clip(ClipResult::Copied(copied))
        });
    }

    pub(super) fn read_clipboard(&self, id: RequestId) {
        let _ = self.platform.read_clipboard(ClipboardSource::Clipboard, DataKinds::APP | DataKinds::PNG | DataKinds::FILES,
            self.clip_completion(id, ClipResult::Read));
    }

    pub(super) fn import_images(&mut self, id: RequestId, sources: Vec<ImageSource>, session: &Session, context: ImagePlacementContext) {
        self.track(id, session);
        let images = layer_ui::ImageImportBatch::new(session.state().settings.photo_open, session.engine().document().composition().color.space,
            layer_ui::photo_decode_limits());
        let cancelled = self.running.get(&id).cloned().unwrap_or_default();
        if cfg!(target_arch = "wasm32") {
            let lane = self.psd_worker.clone();
            let yielder = self.worker.turn_yielder();
            let localization = session.localization().clone();
            if let Some(lane) = &lane {
                self.worker_jobs.insert(id, lane.clone());
            }
            self.submit_async(id, move || async move {
                ResultKind::Clip(ClipResult::Imported(read_images_async(images, sources, lane, true, localization, cancelled, yielder).await, context))
            });
            return;
        }
        let decoder = self.services.photo_decoder();
        self.submit_async(id, move || async move {
            for source in &sources { if let ImageSource::File(file) = source { let _ = file.ensure_readable().await; } }
            ResultKind::Clip(ClipResult::Imported(read_images(images, sources, decoder, cancelled.cancellation_flag()), context))
        });
    }

    pub(super) fn finish_clip(&mut self, session: &mut Session, id: RequestId, result: ClipResult, job: CaptureControl) -> Option<Result<bool, String>> {
        if job.is_cancelled() && !matches!(result, ClipResult::Published(_)) { return Some(Ok(false)); }
        self.running.insert(id, job);
        match self.advance_clip(session, id, result) {
            Ok(None) => None,
            outcome => {
                self.retire(&id);
                Some(outcome.map(|done| done == Some(true)))
            }
        }
    }

    fn advance_clip(&mut self, session: &mut Session, id: RequestId, result: ClipResult) -> Result<Option<bool>, String> {
        let mode = match session.document_request(id.request)? {
            DocumentRequest::Paste { mode } => *mode,
            _ => PasteMode::default(),
        };
        match result {
            ClipResult::Copied(clip) => {
                let clip = clip?;
                let publication = RetainedClipboard::publication();
                let payload = DataPayload {
                    png: Some(clip.png.clone()),
                    app: Some(AppData { media_type: CLIP_MEDIA_TYPE, bytes: clip.nonce.as_bytes().into() }),
                    ..DataPayload::default()
                };
                self.platform.write_clipboard(ClipboardSource::Clipboard, payload,
                    self.clip_completion(id, move |result: Result<(), ServiceError>| ClipResult::Published(result.map(|()| (clip, publication)))));
                Ok(None)
            }
            ClipResult::Published(published) => {
                let (clip, publication) = published?;
                RetainedClipboard.set_published(clip, publication);
                Ok(Some(true))
            }
            ClipResult::Read(payload) => match payload? {
                Some(payload) => self.paste(session, id, mode, payload),
                None => Err(unsupported_clipboard(session.localization())),
            },
            ClipResult::Converted(clip, context) => {
                let clip = clip?;
                session.validate_image_placement(&context)?;
                session.paste_clip(&clip, mode)?;
                Ok(Some(true))
            }
            ClipResult::Imported(images, context) => {
                let Imported::Ready(images) = images? else { return Err("An image still needs its profile".into()) };
                match session.document_request(id.request)? {
                    DocumentRequest::Paste { mode: PasteMode::NewImage } => {
                        let (policy, localization) = (session.state().settings.photo_open, session.localization().clone());
                        self.load(OpenOrigin::Request(OpenBatch::single(id)), None,
                            move |_, _| layer_ui::clipboard_document(images, policy, &localization).map(|document| super::Opened::Drawing(Box::new(super::OpenedDrawing::plain(document, None, None)))));
                        return Ok(None);
                    }
                    DocumentRequest::Paste { .. } => session.paste_layer_sources(images, mode, &context)?,
                    _ => {
                        session.validate_image_placement(&context)?;
                        session.place_layer_sources(images, context.center, context.destination)?;
                    }
                }
                Ok(Some(true))
            }
        }
    }

    fn paste(&mut self, session: &mut Session, id: RequestId, mode: PasteMode, payload: DataPayload) -> Result<Option<bool>, String> {
        let retained = payload.app.as_ref().and_then(|app| RetainedClipboard.get().filter(|clip| *app.bytes == *clip.nonce.as_bytes()));
        let Some(mut clip) = retained else {
            let (files, packages): (Vec<_>, Vec<_>) = payload.files.into_iter()
                .partition(|file| matches!(DropFileKind::from_path(std::path::Path::new(file.name())), DropFileKind::Image | DropFileKind::Drawing));
            let sources: Vec<_> = files.into_iter().map(ImageSource::File).chain(payload.png.map(ImageSource::Png)).collect();
            if !packages.is_empty() {
                self.classify_files(packages, None);
                if sources.is_empty() { return Ok(Some(true)); }
            }
            if sources.is_empty() { return Err(unsupported_clipboard(session.localization())); }
            let context = session.image_placement_context(None, None)?;
            self.import_images(id, sources, session, context);
            return Ok(None);
        };
        if mode == PasteMode::NewImage {
            let localization = session.localization().clone();
            self.load(OpenOrigin::Request(OpenBatch::single(id)), None, move |_, _| clip.document(&localization).map(|document| super::Opened::Drawing(Box::new(super::OpenedDrawing::plain(document, None, None)))));
            return Ok(None);
        }
        let color = session.engine().document().composition().color;
        if mode == PasteMode::Into || clip.layers.as_ref().is_none_or(|layers| layers.scene.view().composition().color == color) {
            session.paste_clip(&clip, mode)?;
            return Ok(Some(true));
        }
        let context = session.image_placement_context(None, None)?;
        self.submit(id, move || ResultKind::Clip(ClipResult::Converted(clip.convert_layers(color, encode_limit(), || false).map(|()| clip), context)));
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn act19_clipboard_image_types_are_the_photo_decoder_types() {
        assert!(layer_color::photo::mime_types().eq(ctk_runtime::services::IMAGE_TYPES));
        let exts: Vec<&str> = layer_color::photo::extensions().collect();
        assert!(exts.contains(&"jfif"));
        let en = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let open = layer_ui::DocumentRequest::Open.file_types(&en).1;
        let place = layer_ui::DocumentRequest::Place.file_types(&en).1;
        let gallery = crate::owner::gallery::gallery_import_chooser(&en).filters.remove(0).extensions;
        let paper = super::super::paper_chooser(&en, &layer_ui::paper_library::PaperRequest::Import { layer: None }).request.filters.remove(0).extensions;
        for ext in &exts {
            assert!(open.contains(ext), "Open filter missing {ext}");
            assert!(place.contains(ext), "Place filter missing {ext}");
            assert!(gallery.contains(ext), "Gallery filter missing {ext}");
            assert!(paper.contains(ext), "Paper filter missing {ext}");
            assert_eq!(
                layer_ui::gallery::listed_import_kind(&format!("photo.{ext}")),
                Some(layer_ui::GalleryImportFileKind::Image),
                "listed_import_kind missing {ext}"
            );
        }
        let manifest: serde_json::Value = serde_json::from_str(include_str!("../../../../../apps/layer-web-gpu/manifest.webmanifest")).unwrap();
        let accept = manifest["file_handlers"][0]["accept"].as_object().unwrap();
        for format in layer_color::photo::formats() {
            for mime in format.mime_types {
                let listed: Vec<&str> = accept.get(*mime)
                    .unwrap_or_else(|| panic!("manifest.webmanifest missing {mime}"))
                    .as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
                for ext in format.extensions {
                    let dot = format!(".{ext}");
                    assert!(listed.contains(&dot.as_str()), "manifest.webmanifest {mime} missing {dot}");
                }
            }
        }
    }
}
