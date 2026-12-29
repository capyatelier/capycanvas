use super::{HostCompletion, HostRequests, OpenBatch, OpenOrigin, RequestId, ResultKind, Session, psd_worker};
use crate::OwnerMsg;
use ctk_runtime::platform::{MaybeSend, Outcome, TurnYielder, WorkerLane};
use ctk_runtime::services::{AppData, ClipboardSource, Completion, DataKinds, DataPayload, FileHandle, ServiceError};
use layer_ui::{DocumentDeliveryMessage, DocumentRequest, DropFileKind, ImagePlacementContext, PasteMode, PixelClip, PlacedItem, PreparedImages, RetainedClipboard};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use layer_render_wgpu::snapshot::CaptureControl;

pub(super) const CLIP_MEDIA_TYPE: &str = "application/x-capycanvas-clip";

pub(super) enum ClipResult {
    Copied(Result<PixelClip, String>),
    Published(Result<(PixelClip, u64), ServiceError>),
    Read(Result<Option<DataPayload>, ServiceError>),
    Converted(Result<PixelClip, String>, ImagePlacementContext),
    Imported(Result<Imported, String>, ImagePlacementContext),
    SvgImported(Result<SvgPasted, String>, ImagePlacementContext),
}

pub(super) enum SvgPasted {
    Items(Vec<PlacedItem>, Option<String>),
    Raster(PreparedImages),
}

pub(super) enum MixedInput {
    SvgBytes {
        bytes: Vec<u8>,
        name: String,
        fallback_png: Option<Arc<[u8]>>,
    },
    File(FileHandle),
    Png(Arc<[u8]>),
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
        let _ = self.platform.read_clipboard(
            ClipboardSource::Clipboard,
            DataKinds::APP | DataKinds::SVG | DataKinds::PNG | DataKinds::FILES | DataKinds::TEXT,
            self.clip_completion(id, ClipResult::Read),
        );
    }

    pub(super) fn import_images(&mut self, id: RequestId, sources: Vec<ImageSource>, session: &Session, context: ImagePlacementContext) {
        self.track(id, session);
        let photo_open = session.state().settings.photo_open;
        let target_color = session.engine().document().composition().color;
        let photo_limits = layer_ui::photo_decode_limits();
        let mode = match session.document_request(id.request) {
            Ok(DocumentRequest::Paste { mode }) => *mode,
            _ => PasteMode::Paste,
        };
        let as_raster = mode == PasteMode::Into
            || (mode != PasteMode::NewImage
                && matches!(
                    session.engine().document().working.target,
                    Some(layer_core::authored::SourceTarget::Coverage(_))
                ));
        let convert_color = !as_raster && mode != PasteMode::NewImage;
        let max_convert_bytes = encode_limit();
        let fonts = self.fonts.clone();
        let language = Some(session.localization().language().tag().to_owned());
        let cancelled = self.running.get(&id).cloned().unwrap_or_default();
        if cfg!(target_arch = "wasm32") {
            let lane = self.psd_worker.clone();
            let yielder = self.worker.turn_yielder();
            let localization = session.localization().clone();
            if let Some(lane) = &lane {
                self.worker_jobs.insert(id, lane.clone());
            }
            self.submit_async(id, move || async move {
                let has_svg = sources_have_svg(&sources).await;
                if has_svg {
                    let inputs = sources
                        .into_iter()
                        .map(|s| match s {
                            ImageSource::File(f) => MixedInput::File(f),
                            ImageSource::Png(b) => MixedInput::Png(b),
                        })
                        .collect();
                    let result = decode_mixed_inputs_async(
                        inputs,
                        photo_open,
                        target_color,
                        as_raster,
                        convert_color,
                        layer_host::photo_reader::local,
                        photo_limits,
                        max_convert_bytes,
                        Some(&fonts),
                        language.as_deref(),
                        cancelled.cancellation_flag(),
                    )
                    .await;
                    return ResultKind::Clip(ClipResult::SvgImported(result, context));
                }
                let images = layer_ui::ImageImportBatch::new(photo_open, target_color.space, photo_limits)
                    .with_language(localization.language().tag());
                ResultKind::Clip(ClipResult::Imported(read_images_async(images, sources, lane, true, localization, cancelled, yielder).await, context))
            });
            return;
        }
        let decoder = self.services.photo_decoder();
        self.submit_async(id, move || async move {
            for source in &sources { if let ImageSource::File(file) = source { let _ = file.ensure_readable().await; } }
            let has_svg = sources_have_svg(&sources).await;
            if has_svg {
                let inputs = sources
                    .into_iter()
                    .map(|s| match s {
                        ImageSource::File(f) => MixedInput::File(f),
                        ImageSource::Png(b) => MixedInput::Png(b),
                    })
                    .collect();
                let result = decode_mixed_inputs_async(
                    inputs,
                    photo_open,
                    target_color,
                    as_raster,
                    convert_color,
                    decoder,
                    photo_limits,
                    max_convert_bytes,
                    Some(&fonts),
                    language.as_deref(),
                    cancelled.cancellation_flag(),
                )
                .await;
                return ResultKind::Clip(ClipResult::SvgImported(result, context));
            }
            let mut images = layer_ui::ImageImportBatch::new(photo_open, target_color.space, photo_limits);
            if let Some(ref lang) = language {
                images = images.with_language(lang.clone());
            }
            ResultKind::Clip(ClipResult::Imported(read_images(images, sources, decoder, cancelled.cancellation_flag()), context))
        });
    }

    fn import_mixed_inputs(
        &mut self,
        id: RequestId,
        inputs: Vec<MixedInput>,
        mode: PasteMode,
        session: &Session,
        context: ImagePlacementContext,
    ) {
        self.track(id, session);
        let cancelled = self.running.get(&id).cloned().unwrap_or_default();
        let photo_open = session.state().settings.photo_open;
        let target_color = session.engine().document().composition().color;
        let as_raster = mode == PasteMode::Into
            || (mode != PasteMode::NewImage
                && matches!(
                    session.engine().document().working.target,
                    Some(layer_core::authored::SourceTarget::Coverage(_))
                ));
        let convert_color = !as_raster && mode != PasteMode::NewImage;
        let photo_limits = layer_ui::photo_decode_limits();
        let max_convert_bytes = encode_limit();
        let decoder = self.services.photo_decoder();
        let fonts = self.fonts.clone();
        let language = Some(session.localization().language().tag().to_owned());
        self.submit_async(id, move || async move {
            let result = decode_mixed_inputs_async(
                inputs,
                photo_open,
                target_color,
                as_raster,
                convert_color,
                decoder,
                photo_limits,
                max_convert_bytes,
                Some(&fonts),
                language.as_deref(),
                cancelled.cancellation_flag(),
            )
            .await;
            ResultKind::Clip(ClipResult::SvgImported(result, context))
        });
    }

    fn apply_imported_images(
        &mut self,
        session: &mut Session,
        id: RequestId,
        mode: PasteMode,
        images: PreparedImages,
        context: &ImagePlacementContext,
    ) -> Result<Option<bool>, String> {
        if let Some(log) = layer_core::run_log::running() {
            for (_, image) in images.iter() { log.note(layer_core::run_log::Note::PicturePlaced(image.extent)); }
        }
        match session.document_request(id.request)? {
            DocumentRequest::Paste { mode: PasteMode::NewImage } => {
                let (policy, localization) = (session.state().settings.photo_open, session.localization().clone());
                self.load(OpenOrigin::Request(OpenBatch::single(id)), None,
                    move |_, _| layer_ui::clipboard_document(images, policy, &localization).map(|document| super::Opened::Drawing(Box::new(super::OpenedDrawing::plain(document, None, None)))));
                Ok(None)
            }
            DocumentRequest::Paste { .. } => {
                session.paste_layer_sources(images, mode, context)?;
                Ok(Some(true))
            }
            _ => {
                session.validate_image_placement(context)?;
                session.place_layer_sources(images, context.center, context.destination)?;
                Ok(Some(true))
            }
        }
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
                self.apply_imported_images(session, id, mode, images, &context)
            }
            ClipResult::SvgImported(pasted, context) => {
                match pasted? {
                    SvgPasted::Raster(images) => self.apply_imported_images(session, id, mode, images, &context),
                    SvgPasted::Items(items, first_svg_name) => match session.document_request(id.request)? {
                        DocumentRequest::Paste { mode: PasteMode::NewImage } => {
                            if items.is_empty() {
                                return Err(unsupported_clipboard(session.localization()));
                            }
                            let single_svg = items.len() == 1
                                && matches!(items.first(), Some(PlacedItem::Svg(_)));
                            let (policy, localization) = (
                                session.state().settings.photo_open,
                                session.localization().clone(),
                            );
                            let source_name =
                                first_svg_name.unwrap_or_else(|| "Clipboard.svg".to_owned());
                            self.load(OpenOrigin::Request(OpenBatch::single(id)), None, move |_, _| {
                                let document =
                                    layer_ui::clipboard_placed_document(items, policy, &localization)?;
                                Ok(super::Opened::Drawing(Box::new(if single_svg {
                                    super::OpenedDrawing {
                                        project: document,
                                        location: None,
                                        fingerprint: None,
                                        psd: Some(super::OpenedPsd {
                                            source_name,
                                            saved_composite: None,
                                        }),
                                        source: Some(layer_ui::ImportSource::Svg),
                                    }
                                } else {
                                    super::OpenedDrawing::plain(document, None, None)
                                })))
                            });
                            Ok(None)
                        }
                        DocumentRequest::Paste { .. } => {
                            session.paste_placed_items(items, mode, &context, false)?;
                            Ok(Some(true))
                        }
                        _ => {
                            session.paste_placed_items(items, PasteMode::Paste, &context, true)?;
                            Ok(Some(true))
                        }
                    },
                }
            }
        }
    }

    fn paste(&mut self, session: &mut Session, id: RequestId, mode: PasteMode, payload: DataPayload) -> Result<Option<bool>, String> {
        let retained = payload.app.as_ref().and_then(|app| RetainedClipboard.get().filter(|clip| *app.bytes == *clip.nonce.as_bytes()));
        let Some(mut clip) = retained else {
            if let Some(svg_bytes) = payload.svg {
                let context = session.image_placement_context(None, None)?;
                self.import_mixed_inputs(
                    id,
                    vec![MixedInput::SvgBytes {
                        bytes: svg_bytes.to_vec(),
                        name: "Clipboard.svg".to_owned(),
                        fallback_png: payload.png,
                    }],
                    mode,
                    session,
                    context,
                );
                return Ok(None);
            }
            let (files, packages): (Vec<_>, Vec<_>) = payload.files.into_iter()
                .partition(|file| matches!(DropFileKind::from_path(std::path::Path::new(file.name())), DropFileKind::Image | DropFileKind::Drawing));
            let sources: Vec<_> = files.into_iter().map(ImageSource::File).chain(payload.png.map(ImageSource::Png)).collect();
            if !packages.is_empty() {
                self.classify_files(packages, None);
                if sources.is_empty() { return Ok(Some(true)); }
            }
            if sources.is_empty() {
                if let Some(text) = payload.text
                    && layer_svg::sniff_svg(text.as_bytes())
                {
                    let context = session.image_placement_context(None, None)?;
                    self.import_mixed_inputs(
                        id,
                        vec![MixedInput::SvgBytes {
                            bytes: text.into_bytes(),
                            name: "Clipboard.svg".to_owned(),
                            fallback_png: None,
                        }],
                        mode,
                        session,
                        context,
                    );
                    return Ok(None);
                }
                return Err(unsupported_clipboard(session.localization()));
            }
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

fn is_svg_path(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

async fn file_is_svg(file: &FileHandle) -> bool {
    if is_svg_path(file.name()) {
        return true;
    }
    file.read_prefix(4096)
        .await
        .is_ok_and(|prefix| layer_svg::sniff_svg(&prefix))
}

async fn sources_have_svg(sources: &[ImageSource]) -> bool {
    for source in sources {
        if let ImageSource::File(file) = source
            && file_is_svg(file).await
        {
            return true;
        }
    }
    false
}

fn decode_photo_source(
    input: impl std::io::Read + std::io::Seek,
    name: &str,
    photo_open: layer_ui::PhotoOpenPolicy,
    target_space: layer_core::color::RgbSpace,
    decoder: layer_host::photo_reader::Decoder,
    photo_limits: layer_color::photo::DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<(String, layer_core::color::source::SourceImage), String> {
    let mut batch = layer_ui::ImageImportBatch::new(photo_open, target_space, photo_limits);
    batch.read_with_decoder(input, name, cancelled, |mut reader, limits, cancel| {
        decoder(&mut reader, limits, cancel)
    })?;
    if batch.pending_source().is_some() {
        batch.interpret(layer_core::color::ColorProfile::default(), cancelled.load(Ordering::Acquire))?;
    }
    let prepared = batch.take_sources(cancelled.load(Ordering::Acquire))?;
    prepared
        .first()
        .cloned()
        .ok_or_else(|| "No images to import".to_owned())
}

async fn decode_svg_document(
    bytes: &[u8],
    name: &str,
    convert: Option<(layer_core::color::DocumentColor, usize)>,
    limits: &layer_svg::SvgImportLimits,
    fonts: Option<&crate::fonts::FontShop>,
    cancelled: &AtomicBool,
) -> Result<layer_core::Document, String> {
    let outcome = match fonts {
        Some(shop) => shop.import_svg_bytes(bytes, name, limits, cancelled).await,
        None => layer_svg::import_svg_bytes(bytes, name, limits, cancelled),
    }
    .map_err(|err| layer_ui::encode_svg_import_error(&err))?;
    let mut doc = outcome.document;
    doc.admit(limits.project)?;
    layer_color::validate_document_color(&doc)?;
    if let Some((target_color, max_convert_bytes)) = convert
        && doc.composition().color != target_color
    {
        for change in layer_ui::clipboard_color_changes(doc.composition().color, target_color) {
            doc = layer_color::prepare_document_color(
                &doc,
                change,
                max_convert_bytes,
                &mut || cancelled.load(Ordering::Acquire),
            )?
            .document;
        }
    }
    Ok(doc)
}

#[expect(clippy::too_many_arguments, reason = "Mixed SVG and raster decode forwards inputs, photo policy, color, mode, decoder, limits, fonts, language and cancellation")]
async fn decode_mixed_inputs_async(
    inputs: Vec<MixedInput>,
    photo_open: layer_ui::PhotoOpenPolicy,
    target_color: layer_core::color::DocumentColor,
    as_raster: bool,
    convert_color: bool,
    decoder: layer_host::photo_reader::Decoder,
    photo_limits: layer_color::photo::DecodeLimits,
    max_convert_bytes: usize,
    fonts: Option<&crate::fonts::FontShop>,
    language: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<SvgPasted, String> {
    let mut limits = layer_svg::SvgImportLimits::from_app_limits(
        layer_core::ProjectLimits::for_import(),
        photo_limits,
    );
    if let Some(lang) = language {
        limits = limits.with_language(lang);
    }
    let mut items: Vec<PlacedItem> = Vec::with_capacity(inputs.len());
    let mut raster_sources: Vec<(String, layer_core::color::source::SourceImage)> = Vec::new();
    let mut first_svg_name: Option<String> = None;

    for input in inputs {
        if cancelled.load(Ordering::Acquire) {
            return Err("Image import cancelled".into());
        }
        match input {
            MixedInput::SvgBytes { bytes, name, fallback_png } => {
                if as_raster {
                    let rendered = match fonts {
                        Some(shop) => shop.render_svg_source_image(&bytes, &limits, cancelled).await,
                        None => layer_svg::render_svg_source_image(&bytes, &limits, cancelled, None),
                    };
                    match rendered {
                        Ok(src) => raster_sources.push((name, (*src).clone())),
                        Err(err) if !matches!(err, layer_svg::SvgImportError::Cancelled) && fallback_png.is_some() => {
                            let png = fallback_png.unwrap();
                            let pair = decode_photo_source(
                                std::io::Cursor::new(png),
                                "Clipboard image",
                                photo_open,
                                target_color.space,
                                decoder,
                                photo_limits,
                                cancelled,
                            )?;
                            raster_sources.push(pair);
                        }
                        Err(err) => return Err(layer_ui::encode_svg_import_error(&err)),
                    }
                } else {
                    match decode_svg_document(&bytes, &name, convert_color.then_some((target_color, max_convert_bytes)), &limits, fonts, cancelled).await {
                        Ok(doc) => {
                            first_svg_name.get_or_insert(name);
                            items.push(PlacedItem::Svg(Box::new(doc)));
                        }
                        Err(_) if !cancelled.load(Ordering::Acquire) && fallback_png.is_some() => {
                            let png = fallback_png.unwrap();
                            let pair = decode_photo_source(
                                std::io::Cursor::new(png),
                                "Clipboard image",
                                photo_open,
                                target_color.space,
                                decoder,
                                photo_limits,
                                cancelled,
                            )?;
                            items.push(PlacedItem::Image(pair.0, pair.1));
                        }
                        Err(err) => return Err(err),
                    }
                }
            }
            MixedInput::File(file) => {
                let _ = file.ensure_readable().await;
                let file_name = if file.name().is_empty() {
                    "Image".to_owned()
                } else {
                    file.name().to_owned()
                };
                let stem = std::path::Path::new(&file_name)
                    .file_stem()
                    .map_or_else(|| file_name.clone(), |s| s.to_string_lossy().into_owned());
                if file_is_svg(&file).await {
                    let reader = file.read().map_err(|e| e.to_string())?;
                    let bytes = layer_svg::read_bounded(reader, &limits, cancelled)
                        .map_err(|err| layer_ui::encode_svg_import_error(&err))?;
                    if as_raster {
                        let rendered = match fonts {
                            Some(shop) => shop.render_svg_source_image(&bytes, &limits, cancelled).await,
                            None => layer_svg::render_svg_source_image(&bytes, &limits, cancelled, None),
                        };
                        let src = rendered
                            .map_err(|err| layer_ui::encode_svg_import_error(&err))?;
                        raster_sources.push((stem, (*src).clone()));
                    } else {
                        let doc = decode_svg_document(&bytes, &file_name, convert_color.then_some((target_color, max_convert_bytes)), &limits, fonts, cancelled).await?;
                        first_svg_name.get_or_insert(file_name);
                        items.push(PlacedItem::Svg(Box::new(doc)));
                    }
                } else {
                    let reader = file.read().map_err(|e| e.to_string())?;
                    let pair = decode_photo_source(
                        reader,
                        &stem,
                        photo_open,
                        target_color.space,
                        decoder,
                        photo_limits,
                        cancelled,
                    )?;
                    if as_raster {
                        raster_sources.push(pair);
                    } else {
                        items.push(PlacedItem::Image(pair.0, pair.1));
                    }
                }
            }
            MixedInput::Png(bytes) => {
                let pair = decode_photo_source(
                    std::io::Cursor::new(bytes),
                    "Clipboard image",
                    photo_open,
                    target_color.space,
                    decoder,
                    photo_limits,
                    cancelled,
                )?;
                if as_raster {
                    raster_sources.push(pair);
                } else {
                    items.push(PlacedItem::Image(pair.0, pair.1));
                }
            }
        }
    }

    if as_raster {
        Ok(SvgPasted::Raster(PreparedImages::from(raster_sources)))
    } else {
        Ok(SvgPasted::Items(items, first_svg_name))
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
        assert!(open.contains(&"svg") && open.contains(&"svgz"));
        assert!(place.contains(&"svg") && place.contains(&"svgz"));
        assert!(gallery.contains(&"svg") && gallery.contains(&"svgz"));
        let svg_listed: Vec<&str> = accept
            .get("image/svg+xml")
            .expect("manifest.webmanifest missing image/svg+xml")
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(svg_listed.contains(&".svg") && svg_listed.contains(&".svgz"));
    }

    #[test]
    fn svg_clipboard_mixed_order_and_corrupt_svg_png_fallback() {
        use super::*;
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90"><title>StarSvg</title><rect x="10" y="10" width="80" height="50" fill="#aa3344"/></svg>"##;
        let png_src = layer_core::color::source::rgba8_source([12, 10], |_, _| [40, 180, 90, 255]);
        let mut png_bytes = Vec::new();
        layer_color::photo::write_png(&mut png_bytes, &png_src).unwrap();
        let png_arc: Arc<[u8]> = png_bytes.into();

        let dir = std::env::temp_dir().join(format!("capy-clip-mixed-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("01_photo.png");
        let svg_path = dir.join("02_art.svg");
        let png2_path = dir.join("03_photo2.png");
        std::fs::write(&png_path, &*png_arc).unwrap();
        std::fs::write(&svg_path, svg).unwrap();
        std::fs::write(&png2_path, &*png_arc).unwrap();

        let cancel = AtomicBool::new(false);
        let color = layer_core::color::DocumentColor::default();
        let limits = layer_ui::photo_decode_limits();

        let mixed = pollster::block_on(decode_mixed_inputs_async(
            vec![
                MixedInput::File(FileHandle::local(&png_path)),
                MixedInput::File(FileHandle::local(&svg_path)),
                MixedInput::File(FileHandle::local(&png2_path)),
            ],
            layer_ui::PhotoOpenPolicy::default(),
            color,
            false,
            true,
            layer_host::photo_reader::local,
            limits,
            encode_limit(),
            None,
            None,
            &cancel,
        ))
        .unwrap();
        match mixed {
            SvgPasted::Items(items, _) => {
                assert_eq!(items.len(), 3);
                assert!(matches!(&items[0], PlacedItem::Image(name, _) if name == "01_photo"));
                assert!(matches!(&items[1], PlacedItem::Svg(doc) if doc.artwork.vectors.iter().count() == 1));
                assert!(matches!(&items[2], PlacedItem::Image(name, _) if name == "03_photo2"));
            }
            SvgPasted::Raster(_) => panic!("expected mixed vector and image items"),
        }

        let fallback = pollster::block_on(decode_mixed_inputs_async(
            vec![MixedInput::SvgBytes {
                bytes: b"<svg><unclosed".to_vec(),
                name: "Clipboard.svg".into(),
                fallback_png: Some(png_arc.clone()),
            }],
            layer_ui::PhotoOpenPolicy::default(),
            color,
            false,
            true,
            layer_host::photo_reader::local,
            limits,
            encode_limit(),
            None,
            None,
            &cancel,
        ))
        .unwrap();
        match fallback {
            SvgPasted::Items(items, _) => {
                assert_eq!(items.len(), 1);
                assert!(matches!(&items[0], PlacedItem::Image(_, src) if src.extent == [12, 10]));
            }
            SvgPasted::Raster(_) => panic!("expected fallback PNG item"),
        }

        let mask_res = pollster::block_on(decode_mixed_inputs_async(
            vec![MixedInput::SvgBytes {
                bytes: svg.to_vec(),
                name: "Clipboard.svg".into(),
                fallback_png: None,
            }],
            layer_ui::PhotoOpenPolicy::default(),
            color,
            true,
            false,
            layer_host::photo_reader::local,
            limits,
            encode_limit(),
            None,
            None,
            &cancel,
        ))
        .unwrap();
        match mask_res {
            SvgPasted::Raster(images) => assert_eq!(images.len(), 1),
            SvgPasted::Items(..) => panic!("expected rasterized source for mask paste"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn svg_text_paste_as_picture_and_preview_draw_words() {
        use super::*;
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="80"><text x="16" y="54" font-family="Arimo" font-size="36" fill="#000000">WORD</text></svg>"##;
        let cancel = AtomicBool::new(false);
        let color = layer_core::color::DocumentColor::default();
        let limits = layer_ui::photo_decode_limits();

        let shop = crate::fonts::FontShop::for_tests();
        let pasted = pollster::block_on(decode_mixed_inputs_async(
            vec![MixedInput::SvgBytes {
                bytes: svg.to_vec(),
                name: "word.svg".into(),
                fallback_png: None,
            }],
            layer_ui::PhotoOpenPolicy::default(),
            color,
            true,
            false,
            layer_host::photo_reader::local,
            limits,
            encode_limit(),
            Some(&shop),
            None,
            &cancel,
        ))
        .unwrap();
        let SvgPasted::Raster(images) = pasted else {
            panic!("expected rasterized source for paste as picture");
        };
        assert_eq!(images.len(), 1);
        let pasted_rgba = layer_color::photo::source_preview(&images[0].1, 256, &cancel).unwrap().rgba;
        let pasted_ink = pasted_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 32 && px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count();
        assert!(pasted_ink > 200, "pasted SVG picture lost word ink ({pasted_ink})");

        let fresh_shop = crate::fonts::FontShop::for_tests();
        let preview = layer_host::photo_reader::thumbnail(
            &mut std::io::Cursor::new(svg.as_slice()),
            layer_host::photo_reader::local_preview,
            limits,
            &cancel,
            Some(&fresh_shop.fonts.loaded_only()),
        )
        .unwrap();
        let prev_rgba = layer_host::photo_reader::local_preview(
            &mut std::io::Cursor::new(preview.encoded()),
            limits,
            &cancel,
        )
        .unwrap()
        .rgba;
        let prev_ink = prev_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 32 && px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count();
        assert!(prev_ink > 200, "SVG preview lost word ink ({prev_ink})");

        let mut batch = layer_ui::ImageImportBatch::new(
            layer_ui::PhotoOpenPolicy::default(),
            color.space,
            limits,
        )
        .with_fonts(shop.fonts.clone());
        batch.read(std::io::Cursor::new(svg.as_slice()), "word", &cancel).unwrap();
        let prepared = batch.take_sources(false).unwrap();
        let batch_rgba = layer_color::photo::source_preview(&prepared[0].1, 256, &cancel).unwrap().rgba;
        let batch_ink = batch_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 32 && px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count();
        assert!(batch_ink > 200, "ImageImportBatch SVG lost word ink ({batch_ink})");
    }
}
