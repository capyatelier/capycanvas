//! Native file transport and dialogs. Shared Rust authorizes every transition.
use crate::workspace::Workspace;
use adw::prelude::*;
use gtk::{gio, glib};
use layer_core::Document;
use layer_ui::*;
use std::rc::Rc;

pub(crate) mod export;
pub(crate) mod open;
pub(crate) mod launch;
mod properties;
mod color;
pub(crate) mod proof;
mod place;
pub(crate) mod paper;
pub(crate) mod clipboard;
pub(crate) mod drop;
pub(crate) mod profile;
mod source;
mod preview;
mod rasterize;
use layer_linux_common::files::reader;
mod chooser;
#[cfg(test)]
pub(crate) use chooser::choose_next_save;

pub(crate) type OpenDocument =
    Rc<dyn Fn(Document, Option<DocumentLocation>)>;

impl Workspace {
    pub(crate) fn install_document_close(self: &Rc<Self>) {
        self.window.connect_close_request(glib::clone!(
            #[weak(rename_to = w)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_| {
                w.documents.closing_window.set(true);
                if w.documents.changing.get() {
                    w.documents.close_pending.set(true);
                    w.documents.cancel_open.set(true);
                    return glib::Propagation::Stop;
                }
                if w.documents.loading.get() {
                    w.documents.cancel_open.set(true);
                    if let Some(dialog) = w.visible_dialog() { crate::page_dialog::force_close(&dialog); }
                    return glib::Propagation::Stop;
                }
                if w.servicing.get() {
                    w.documents.close_pending.set(true);
                    w.documents.cancel_open.set(true);
                    if let Some(dialog) = w.visible_dialog() { crate::page_dialog::force_close(&dialog); }
                    return glib::Propagation::Stop;
                }
                if w.documents.exit_ready.get() {
                    return if w.workspaces.request_close(&w) { glib::Propagation::Stop } else { glib::Propagation::Proceed };
                }
                if w.documents.exit_flushing.get() { return glib::Propagation::Stop; }
                if layer_ui::session_recovery::WindowClose::with_other_windows(crate::page_dialog::other_windows(&w)) == layer_ui::session_recovery::WindowClose::CloseDrawings {
                    let result=w.gpu.borrow_mut().as_mut().map(|gpu|gpu.session.request_document_close());
                    let Some(result)=result else {return glib::Propagation::Proceed;};
                    if result.is_ok() {w.documents.closing_tab.set(true);} else {w.documents.closing_window.set(false);}
                    w.changed(result);
                    return glib::Propagation::Stop;
                }
                let prepare=w.gpu.borrow_mut().as_mut().map(|gpu|gpu.session.request_session_close());
                match prepare {
                    Some(Err(error))=>{w.documents.closing_window.set(false);w.changed(Err(error));return glib::Propagation::Stop;}
                    None=>return glib::Propagation::Proceed,
                    Some(Ok(_))=>{},
                }
                w.documents.exit_flushing.set(true);
                w.restart.interrupt(&w);
                glib::spawn_future_local(glib::clone!(#[weak] w, async move {
                    while w.restart.busy() || w.gpu.borrow().as_ref().is_some_and(|gpu|gpu.session.capture_waiting()) {glib::timeout_future(std::time::Duration::from_millis(10)).await;}
                    let result=w.restart.checkpoint(&w,true).await;
                    w.documents.exit_flushing.set(false);
                    match result {
                        Ok(())=> {w.documents.exit_ready.set(true);w.window.close();}
                        Err(error)=> {
                            if let Some(gpu)=w.gpu.borrow_mut().as_mut() {gpu.session.reset_document_close();}
                            w.documents.closing_window.set(false);w.changed(Err(error));
                        }
                    }
                }));
                glib::Propagation::Stop
            }
        ));
    }

    pub(crate) fn service_requests(self: &Rc<Self>) {
        let workspace = self.gpu.borrow().as_ref().is_some_and(|g| {
            g.session
                .state()
                .requests
                .iter()
                .any(|r| matches!(r.kind, HostRequestKind::Workspace { .. }))
        });
        if workspace {
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = w)]
                self,
                move || w.workspaces.tick(&w)
            ));
        }
        if self.servicing.replace(true) {
            return;
        }
        let hold = self.window.application().map(|app| app.hold());
        glib::MainContext::default().spawn_local(glib::clone!(
            #[weak(rename_to = w)]
            self,
            async move {
                let _hold = hold;
                let mut selection = None;
                loop {
                    let next = w
                        .gpu
                        .borrow()
                        .as_ref()
                        .and_then(|g| {
                            g.session
                                .state()
                                .requests
                                .iter()
                                .find(|r| !matches!(r.kind, HostRequestKind::Workspace { .. }))
                                .cloned()
                        });
                    let Some(request) = next else {
                        break;
                    };
                    match request.kind {
                        HostRequestKind::Document { request: document } => {
                            if let DocumentRequest::ConfirmClose { .. } = document {
                                let spec = layer_ui::new_document_spec(&w.localization());
                                let dialog = adw::AlertDialog::builder()
                                    .heading(document.title(&w.localization()).as_ref())
                                    .body(spec.unsaved_description.as_ref())
                                    .build();
                                dialog.add_responses(&[
                                    ("cancel", spec.cancel.as_ref()),
                                    ("discard", spec.discard.as_ref()),
                                    ("save", w.localization().text(MessageId::COMMON_SAVE).as_ref()),
                                ]);
                                dialog.set_close_response("cancel");
                                dialog.set_default_response(Some("save"));
                                dialog.set_response_appearance(
                                    "save",
                                    adw::ResponseAppearance::Suggested,
                                );
                                dialog.set_response_appearance(
                                    "discard",
                                    adw::ResponseAppearance::Destructive,
                                );
                                let response = crate::alert::choose_intent(dialog, &w.window, spec.dialog, Some("save"), &["discard"]).await;
                                let decision = match response.as_str() {
                                    "save" => CloseDecision::Save,
                                    "discard" => CloseDecision::Discard,
                                    _ => CloseDecision::Cancel,
                                };
                                let result = w.gpu.borrow_mut().as_mut().map(|g| {
                                    g.session.respond_document_close(request.id, decision)
                                });
                                if let Some(result) = result {
                                    w.changed(result);
                                }
                            } else {
                                let outcome = document_request(&w, request.id, &document).await;
                                let result = w.gpu.borrow_mut().as_mut().map(|g| {
                                    g.session.complete_document_request(request.id, outcome)
                                });
                                if let Some(result) = result {
                                    if result.is_ok() {
                                        if let Some((location,fingerprint))=w.saved_fingerprint.borrow_mut().take()
                                            && let Some(gpu)=w.gpu.borrow_mut().as_mut() {let _=gpu.session.record_destination_fingerprint(&location,fingerprint);}
                                    } else {w.saved_fingerprint.borrow_mut().take();}
                                    w.changed(result);
                                }
                            }
                        }
                        kind => {
                            let result = match kind {
                                HostRequestKind::AdjacentDrawing { forward } => {
                                    glib::idle_add_local_once(glib::clone!(#[weak] w, move || w.documents.adjacent(&w, forward)));
                                    Ok(())
                                }
                                HostRequestKind::ColorSlot { slot, library } => {
                                    if library { crate::color_library::show(&w, slot); }
                                    else { crate::color_editor::show(&w, slot); }
                                    Ok(())
                                }
                                HostRequestKind::PropertyColor { target, color, opaque } => {
                                    crate::color_editor::edit_property(&w, target, color, opaque);
                                    Ok(())
                                }
                                HostRequestKind::GradientColor { target, color } => {
                                    crate::color_editor::edit_gradient(&w, target, color);
                                    Ok(())
                                }
                                HostRequestKind::PaletteCommand { command } => {
                                    w.palette_command(command);
                                    Ok(())
                                }
                                HostRequestKind::Drawings => {
                                    w.show_drawings();
                                    Ok(())
                                }
                                HostRequestKind::SelectDrawing { id, close } => {
                                    selection = Some((id, close));
                                    Ok(())
                                }
                                HostRequestKind::SdrRendition => crate::hdr::open(&w),
                                HostRequestKind::SoftProofSetup => proof::run(&w),
                                HostRequestKind::Histogram => {
                                    w.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Histogram });
                                    Ok(())
                                }
                                HostRequestKind::SetFullscreen { fullscreen } => {
                                    if fullscreen {
                                        w.window.fullscreen();
                                    } else {
                                        w.window.unfullscreen();
                                    }
                                    Ok(())
                                }
                                HostRequestKind::CloseWindow => {
                                    w.window.close();
                                    Ok(())
                                }
                                HostRequestKind::NewWindow => w
                                    .window
                                    .application()
                                    .and_then(|app| app.lookup_action("new-window"))
                                    .ok_or_else(|| DocumentHostError::NewWindowUnavailable.message(&w.localization()))
                                    .map(|action| action.activate(None)),
                                HostRequestKind::SaveSettings { settings } => {
                                    crate::preferences::persist(&w, settings).await
                                }
                                HostRequestKind::OpenLink { link } => {
                                    gtk::UriLauncher::new(link.url())
                                        .launch_future(Some(&w.window))
                                        .await
                                        .map_err(|e| e.to_string())
                                }
                                HostRequestKind::ExportKeymap { name, text } => {
                                    crate::preferences::export_keymap(&w, name, text).await
                                }
                                HostRequestKind::ImportKeymap => crate::preferences::import_keymap(&w).await,
                                HostRequestKind::Paper { request: paper_request } => paper::run(&w, Some(request.id), paper_request).await,
                                HostRequestKind::Document { .. } | HostRequestKind::Workspace { .. } => {
                                    unreachable!()
                                }
                            };
                            w.dispatch(UiAction::CompleteRequest {
                                id: request.id,
                                error: result.err(),
                            });
                        }
                    }
                }
                w.servicing.set(false);
                if let Some((id, close)) = selection { w.documents.select(&w, id, close); }
                w.documents.close_completed(&w);
            }
        ));
    }
}

async fn document_request(
    w: &Rc<Workspace>,
    id: u32,
    request: &DocumentRequest,
) -> Result<bool, String> {
    if matches!(request, DocumentRequest::ImportLookup {..}) {
        let Some((file,_)) = choose_file(w, id, request).await? else {return Ok(false);};
        let path = file.path().ok_or_else(|| DocumentHostError::ChooseDeviceFile.message(&w.localization()))?;
        let resource = gio::spawn_blocking(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(&path).map_err(|e| e.to_string())?.take(layer_core::Lut3d::MAX_TEXT_BYTES as u64 + 1)
                .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            layer_core::Lut3d::parse_cube_named(&bytes, &path.file_name().unwrap_or_default().to_string_lossy()).map(std::sync::Arc::new).map_err(str::to_string)
        }).await.map_err(|_| DocumentHostError::LookupImportFailed.message(&w.localization()))??;
        return w.gpu.borrow_mut().as_mut().ok_or_else(|| w.localization().text(MessageId::DOCUMENTS_ERROR_CANVAS_UNAVAILABLE).to_string())?.session.apply_lookup(id, resource);
    }
    if let DocumentRequest::ChangeColor { operation } = request {
        return color::run(w, id, *operation).await;
    }
    if let DocumentRequest::ColorHistory { .. } = request {
        return color::history(w, id).await;
    }
    if matches!(request, DocumentRequest::Place) {
        return place::run(w, Some(id), None).await;
    }
    if let DocumentRequest::Paste { mode } = request {
        return clipboard::paste(w, *mode).await;
    }
    if let DocumentRequest::Copy { .. } = request {
        return clipboard::copy(w, id, request).await;
    }
    if let DocumentRequest::RasterizeSource { .. } = request {
        return rasterize::run(w, id).await;
    }
    if let DocumentRequest::RepairSourceProfile { .. } = request {
        return source::repair(w, id).await;
    }
    if matches!(request, DocumentRequest::Properties) {
        return properties::show(w).await;
    }
    if matches!(request, DocumentRequest::New) {
        let Some(order) = crate::new_drawing::run(w).await? else { return Ok(false); };
        let texture = crate::new_drawing::paper_texture(w, &order.paper).await?;
        let project = order.project(texture, &w.localization())?;
        w.open_document
            .borrow()
            .as_ref()
            .ok_or_else(|| DocumentHostError::DrawingTabsUnavailable.message(&w.localization()))?(project, None);
        return Ok(true);
    }
    if let DocumentRequest::Export { name, owner, repeat, .. } = request {
        return export::run(w, id, name, *owner, repeat.as_ref()).await;
    }
    let Some((file,approved)) = choose_file(w, id, request).await? else {
        return Ok(false);
    };
    let path = file.path().ok_or_else(|| DocumentHostError::ChooseDeviceFile.message(&w.localization()))?;
    let location = DocumentLocation {
        uri: file.uri().into(),
        name: path
            .file_name()
            .ok_or_else(|| DocumentHostError::ChooseFilename.message(&w.localization()))?
            .to_string_lossy()
            .into_owned(),
    };
    match request {
        DocumentRequest::Open => {
            let (policy, working) = {
                let gpu = w.gpu.borrow();
                let session = &gpu.as_ref().ok_or_else(|| w.localization().text(MessageId::DOCUMENTS_ERROR_CANVAS_UNAVAILABLE).to_string())?.session;
                (session.state().settings.photo_open, session.engine().document().composition().color.space)
            };
            let Some((project, location)) = open::prepare(w.window.upcast_ref(), Some(w), file, policy, working, photo_name(&location.name, &w.localization()), &w.localization()).await? else {
                return Ok(false);
            };
            w.documents.enqueue_imported(w, project, location);
        }
        DocumentRequest::Save { .. } => {
            let (mut project, context, preview_gpu, expectation) = {
                let mut gpu = w.gpu.borrow_mut();
                let session = &mut gpu.as_mut().ok_or_else(|| w.localization().text(MessageId::DOCUMENTS_ERROR_CANVAS_UNAVAILABLE).to_string())?.session;
                let expectation=session.save_destination_expectation().filter(|expected|!approved&&expected.location==location);
                let capture = session.capture_project_save(id, location.clone())?;
                (capture, session.engine().backend().capture_context()?, session.engine().backend().snapshot_gpu().ok(), expectation)
            };
            let destination_changed=DocumentDeliveryMessage::DestinationChanged.message(&w.localization());
            let context = context.resolve().await?;
            let fingerprint=gio::spawn_blocking(move || {
                crate::render_thread::install_context(context, &mut project)?;
                let cancelled = std::sync::atomic::AtomicBool::new(false);
                let preview = preview_gpu.and_then(|gpu| gpu.package_preview(&project, &cancelled));
                let package = layer_core::package::codec::PreparedPackage::prepare(&project, preview, &cancelled)?;
                let mut fingerprint=None;
                layer_core::atomic_write_checked(&path,|file| {
                    let mut writer=layer_ui::FingerprintWriter::new(file);
                    package.write(&mut writer,&cancelled)?;
                    fingerprint=Some(writer.finish());Ok(())
                },|| {
                    if let Some(expected)=&expectation {
                        let observed=layer_ui::DestinationFingerprint::observe_path(&path,expected.fingerprint.as_ref());
                        if !expected.matches(observed.as_ref()) {return Err(destination_changed);}
                    }
                    Ok(())
                })?;
                Ok::<_,String>(fingerprint.unwrap())
            })
                .await
                .map_err(|_| DocumentHostError::ProjectWriterFailed.message(&w.localization()))??;
            w.saved_fingerprint.replace(Some((location,fingerprint)));
        }
        _ => unreachable!(),
    }
    Ok(true)
}

async fn choose_file(
    w: &Workspace,
    id: u32,
    request: &DocumentRequest,
) -> Result<Option<(gio::File,bool)>, String> {
    if let DocumentRequest::Save {
        location: Some(location),
        ..
    } = request
    {
        let expected=w.gpu.borrow().as_ref().and_then(|gpu|gpu.session.save_destination_expectation());
        let file=gio::File::for_uri(&location.uri);
        let path=file.path();
        let reusable=gio::spawn_blocking(move || {
            expected.zip(path).is_some_and(|(expected,path)|expected.can_reuse_path(&path))
        }).await.map_err(|_|"Saved drawing verification stopped".to_string())?;
        if reusable {return Ok(Some((file,false)));}
    }
    if matches!(request, DocumentRequest::Open)
        && let Some(incoming) = w.image_drop.borrow_mut().take().filter(|drop| drop.request == id)
    {
        return Ok(Some((incoming.files.into_iter().next().ok_or_else(|| DocumentHostError::NoDrawingToOpen.message(&w.localization()))?,false)));
    }
    let dialog = gtk::FileDialog::builder()
        .title(request.title(&w.localization()).as_ref())
        .accept_label(request.accept_label(&w.localization()).as_ref())
        .modal(true)
        .build();
    if let Some(location) = w
        .gpu
        .borrow()
        .as_ref()
        .and_then(|g| g.session.state().document_file.location.as_ref())
        && let Some(folder) = gio::File::for_uri(&location.uri).parent()
    {
        dialog.set_initial_folder(Some(&folder));
    }
    let (label, extensions) = request.file_types(&w.localization());
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&label));
    for suffix in extensions { filter.add_suffix(suffix); }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));
    dialog.set_default_filter(Some(&filter));
    let result = match request {
        DocumentRequest::Open => chooser::open(&dialog, &w.window, chooser::Folder::Artwork).await,
        DocumentRequest::ImportLookup {..} => chooser::open(&dialog, &w.window, chooser::Folder::Lookup).await,
        DocumentRequest::Save { name, .. } => {
            dialog.set_initial_name(Some(name));
            chooser::save(&dialog, &w.window, chooser::Folder::Save).await
        }
        _ => unreachable!(),
    };
    match result {
        Ok(file) => Ok(Some((file,true))),
        Err(error)
            if error.matches(gtk::DialogError::Dismissed)
                || error.matches(gtk::DialogError::Cancelled) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) use layer_core::atomic_write;
