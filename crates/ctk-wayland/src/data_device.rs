use std::collections::HashMap;
use std::io::{PipeReader, Read, Write};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use ctk_runtime::linux::monotonic_ns;
use ctk_runtime::router::RouterInput;
use ctk_runtime::services::{AppData, DataKinds, DataPayload, DropFeedback, DropInput, DropPhase, FileHandle, ServiceError};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use super::ShellState;
use crate::services::DataRequest;

const TEXT_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
const PNG_TYPE: &str = "image/png";
const URI_LIST_TYPE: &str = "text/uri-list";
const TRANSFER_LIMIT: u64 = 512 << 20;

fn drop_kinds() -> DataKinds { DataKinds::FILES | DataKinds::PNG | DataKinds::TEXT }

#[derive(Default)]
pub(super) struct OfferState {
    types: Mutex<Vec<String>>,
    action: AtomicU32,
}

pub(super) struct SourceData(HashMap<String, Arc<[u8]>>);

fn offered(types: &[String], accept: DataKinds, app: Option<&'static str>) -> Vec<(DataKinds, String)> {
    let find = |candidates: &[&str]| candidates.iter().find(|candidate| types.iter().any(|offered| offered == *candidate)).map(|found| found.to_string());
    [
        (DataKinds::TEXT, find(&TEXT_TYPES)),
        (DataKinds::PNG, find(&[PNG_TYPE])),
        (DataKinds::FILES, find(&[URI_LIST_TYPE])),
        (DataKinds::APP, app.and_then(|app| find(&[app]))),
    ].into_iter().filter(|(kind, _)| accept.contains(*kind)).filter_map(|(kind, media_type)| Some((kind, media_type?))).collect()
}

fn offered_kinds(types: &[String], app: Option<&'static str>) -> DataKinds {
    offered(types, DataKinds::TEXT | DataKinds::PNG | DataKinds::FILES | DataKinds::APP, app).into_iter()
        .fold(DataKinds::empty(), |kinds, (kind, _)| kinds | kind)
}

fn uri_list(bytes: &[u8]) -> Vec<FileHandle> {
    String::from_utf8_lossy(bytes).lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| crate::file_chooser::file_path(uri).ok()).map(FileHandle::local).collect()
}

fn source_types(payload: &DataPayload) -> Vec<(String, Arc<[u8]>)> {
    let text = payload.text.as_deref().map(|text| Arc::<[u8]>::from(text.as_bytes()));
    TEXT_TYPES.iter().filter_map(|media_type| Some((media_type.to_string(), text.clone()?)))
        .chain(payload.png.clone().map(|png| (PNG_TYPE.to_owned(), png)))
        .chain(payload.app.as_ref().map(|app| (app.media_type.to_owned(), app.bytes.clone())))
        .collect()
}

fn read_payload(pipes: Vec<(DataKinds, PipeReader)>, app: Option<&'static str>) -> Result<Option<DataPayload>, ServiceError> {
    let mut payload = DataPayload::default();
    for (kind, reader) in pipes {
        let mut bytes = Vec::new();
        reader.take(TRANSFER_LIMIT + 1).read_to_end(&mut bytes).map_err(|error| ServiceError::Failed(error.to_string()))?;
        if bytes.len() as u64 > TRANSFER_LIMIT { return Err(ServiceError::Failed("The clipboard holds more than 512 MiB".into())); }
        match kind {
            DataKinds::TEXT => payload.text = Some(String::from_utf8_lossy(&bytes).into_owned()),
            DataKinds::PNG => payload.png = Some(bytes.into()),
            DataKinds::FILES => payload.files = uri_list(&bytes),
            _ => payload.app = app.map(|media_type| AppData { media_type, bytes: bytes.into() }),
        }
    }
    Ok(Some(payload).filter(|payload| !payload.kinds().is_empty()))
}

fn types(offer: &WlDataOffer) -> Vec<String> {
    offer.data::<OfferState>().map_or_else(Vec::new, |state| state.types.lock().unwrap().clone())
}

struct Drag {
    offer: WlDataOffer,
    serial: u32,
    media_type: Option<String>,
    kinds: DataKinds,
    position: [f32; 2],
    files: Option<DataPayload>,
    feedback: DropFeedback,
    applied: Option<bool>,
}

impl Drag {
    fn input(&self, phase: DropPhase, payload: Option<DataPayload>) -> DropInput {
        DropInput { phase, surface: None, position_logical: self.position, kinds: self.kinds, payload, feedback: self.feedback.clone(), time_ns: monotonic_ns() }
    }

    fn hover(&mut self, phase: DropPhase) -> DropInput {
        self.apply_feedback();
        self.input(phase, self.files.clone())
    }

    fn accepts(&self) -> bool { self.media_type.is_some() && self.feedback.accepts() != Some(false) }

    fn apply_feedback(&mut self) {
        let decided = self.feedback.accepts();
        if std::mem::replace(&mut self.applied, decided) == decided { return; }
        let accepts = self.accepts();
        self.offer.accept(self.serial, self.media_type.clone().filter(|_| accepts));
        if self.offer.version() >= 3 {
            let action = if accepts { DndAction::Copy } else { DndAction::empty() };
            self.offer.set_actions(action, action);
        }
    }
}

pub(super) struct DataDevice {
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    selection: Option<WlDataOffer>,
    source: Option<WlDataSource>,
    drag: Option<Drag>,
    app: Option<&'static str>,
}

impl DataDevice {
    pub(super) fn new(manager: WlDataDeviceManager, seat: &WlSeat, qh: &QueueHandle<ShellState>) -> Self {
        let device = manager.get_data_device(seat, qh, ());
        Self { manager, device, selection: None, source: None, drag: None, app: None }
    }

    fn enter(&mut self, serial: u32, main: bool, position: [f32; 2], offer: WlDataOffer, services: Arc<crate::services::WaylandServices>, conn: &Connection,
    ) -> Option<DropInput> {
        if let Some(previous) = self.drag.take() { previous.offer.destroy(); }
        let types = types(&offer);
        if !main {
            offer.accept(serial, None);
            offer.destroy();
            return None;
        }
        let media_type = offered(&types, drop_kinds(), None).into_iter().next().map(|(_, media_type)| media_type);
        let mut drag = Drag { offer, serial, media_type, kinds: offered_kinds(&types, None).intersection(drop_kinds()), position, files: None,
            feedback: DropFeedback::default(), applied: Some(false) };
        drag.apply_feedback();
        if let Some(pipes) = drag.kinds.contains(DataKinds::FILES).then(|| self.receive(&drag.offer, DataKinds::FILES).ok()).flatten() {
            let _ = conn.flush();
            let offer = drag.offer.clone();
            let _ = std::thread::Builder::new().name("ctk-drag-files".into()).spawn(move || {
                if let Ok(Some(payload)) = read_payload(pipes, None) { services.hovered(offer, payload); }
            });
        }
        let input = drag.input(DropPhase::Enter, None);
        self.drag = Some(drag);
        Some(input)
    }

    fn drop(&mut self, services: Arc<crate::services::WaylandServices>, conn: &Connection) -> Option<DropInput> {
        let drag = self.drag.take()?;
        let pipes = drag.accepts().then(|| self.receive(&drag.offer, drop_kinds()).ok()).flatten();
        let Some(pipes) = pipes else {
            drag.offer.destroy();
            return Some(drag.input(DropPhase::Leave, None));
        };
        let _ = conn.flush();
        let _ = std::thread::Builder::new().name("ctk-drop-read".into()).spawn(move || {
            let input = drag.input(DropPhase::Drop, read_payload(pipes, None).ok().flatten());
            services.dropped(drag.offer, input);
        });
        None
    }

    fn receive(&self, offer: &WlDataOffer, accept: DataKinds) -> std::io::Result<Vec<(DataKinds, PipeReader)>> {
        offered(&types(offer), accept, self.app).into_iter().map(|(kind, media_type)| {
            let (reader, writer) = std::io::pipe()?;
            offer.receive(media_type, writer.as_fd());
            Ok((kind, reader))
        }).collect()
    }

    fn write(&mut self, payload: &DataPayload, serial: u32, qh: &QueueHandle<ShellState>) {
        if let Some(app) = &payload.app { self.app = Some(app.media_type); }
        let types = source_types(payload);
        let source = self.manager.create_data_source(qh, SourceData(types.iter().cloned().collect()));
        for (media_type, _) in types { source.offer(media_type); }
        self.device.set_selection(Some(&source), serial);
        if let Some(previous) = self.source.replace(source) { previous.destroy(); }
    }
}

impl ShellState {
    pub(super) fn serve_data(&mut self, request: DataRequest, conn: &Connection) {
        match request {
            DataRequest::Hovered { offer, payload } => {
                let hovered = self.data.as_mut().and_then(|data| data.drag.as_mut()).filter(|drag| drag.offer == offer).map(|drag| {
                    drag.files = Some(payload);
                    drag.hover(DropPhase::Move)
                });
                if let Some(input) = hovered { self.route_input(RouterInput::Drop(input), conn); }
            }
            DataRequest::Dropped { offer, input } => {
                if offer.version() >= 3 && offer.data::<OfferState>().is_some_and(|state| state.action.load(Ordering::Acquire) != 0) {
                    offer.finish();
                }
                offer.destroy();
                self.route_input(RouterInput::Drop(input), conn);
            }
            DataRequest::Read { accept, done } => {
                let Some(data) = self.data.as_ref() else { return done(Err(ServiceError::Unsupported)) };
                let Some(offer) = data.selection.as_ref() else { return done(Ok(None)) };
                match data.receive(offer, accept) {
                    Ok(pipes) => {
                        let _ = conn.flush();
                        let app = data.app;
                        let _ = std::thread::Builder::new().name("ctk-clipboard-read".into()).spawn(move || done(read_payload(pipes, app)));
                    }
                    Err(error) => done(Err(ServiceError::Failed(error.to_string()))),
                }
            }
            DataRequest::Write { payload, done } => {
                let serial = self.serials.latest_input();
                let qh = self.qh.clone();
                match (self.data.as_mut(), serial) {
                    (Some(data), Some(serial)) => {
                        data.write(&payload, serial, &qh);
                        done(Ok(()));
                    }
                    (None, _) => done(Err(ServiceError::Unsupported)),
                    (Some(_), None) => done(Err(ServiceError::Denied)),
                }
            }
        }
    }
}

impl Dispatch<WlDataDevice, ()> for ShellState {
    fn event(state: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), conn: &Connection, _: &QueueHandle<Self>) {
        let main_surface = state.surface.clone();
        let services = state.services.clone();
        let Some(data) = state.data.as_mut() else { return };
        let routed = match event {
            wl_data_device::Event::Selection { id } => {
                if let Some(previous) = std::mem::replace(&mut data.selection, id) { previous.destroy(); }
                let kinds = data.selection.as_ref().map_or(DataKinds::empty(), |offer| offered_kinds(&types(offer), data.app));
                services.selection_changed(kinds);
                None
            }
            wl_data_device::Event::Enter { serial, surface, x, y, id: Some(offer) } =>
                data.enter(serial, surface == main_surface, [x as f32, y as f32], offer, services, conn),
            wl_data_device::Event::Motion { x, y, .. } => data.drag.as_mut().map(|drag| {
                drag.position = [x as f32, y as f32];
                drag.hover(DropPhase::Move)
            }),
            wl_data_device::Event::Leave => data.drag.take().map(|drag| {
                drag.offer.destroy();
                drag.input(DropPhase::Leave, None)
            }),
            wl_data_device::Event::Drop => data.drop(services, conn),
            _ => None,
        };
        if let Some(input) = routed { state.route_input(RouterInput::Drop(input), conn); }
    }

    wayland_client::event_created_child!(ShellState, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, OfferState::default()),
    ]);
}

impl Dispatch<WlDataOffer, OfferState> for ShellState {
    fn event(_: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, offer: &OfferState, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => offer.types.lock().unwrap().push(mime_type),
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(action) } => offer.action.store(action.bits(), Ordering::Release),
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, SourceData> for ShellState {
    fn event(state: &mut Self, source: &WlDataSource, event: wl_data_source::Event, data: &SourceData, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if let Some(bytes) = data.0.get(&mime_type).cloned() {
                    let _ = std::thread::Builder::new().name("ctk-clipboard-write".into())
                        .spawn(move || { let _ = std::fs::File::from(fd).write_all(&bytes); });
                }
            }
            wl_data_source::Event::Cancelled => {
                if let Some(device) = state.data.as_mut().filter(|device| device.source.as_ref() == Some(source)) { device.source = None; }
                source.destroy();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_map_to_kinds_in_preference_order() {
        let types = ["text/plain", "image/png", "application/x-capycanvas-clip", "UTF8_STRING"].map(String::from);
        assert_eq!(offered(&types, DataKinds::TEXT | DataKinds::APP, Some("application/x-capycanvas-clip")),
            [(DataKinds::TEXT, "UTF8_STRING".to_owned()), (DataKinds::APP, "application/x-capycanvas-clip".to_owned())]);
        assert_eq!(offered_kinds(&types, None), DataKinds::TEXT | DataKinds::PNG);
    }

    #[test]
    fn uri_lists_keep_local_files_only() {
        assert_eq!(uri_list(b"# copied\r\nfile:///tmp/a%20b.png\r\nhttps://example.org/c.png\r\n\r\nfile:///tmp/d.capy"),
            [FileHandle::local("/tmp/a b.png"), FileHandle::local("/tmp/d.capy")]);
    }

    #[test]
    fn text_is_offered_under_every_text_type() {
        let payload = DataPayload { png: Some(Arc::from(&b"png"[..])), ..DataPayload::text("caption") };
        let types = source_types(&payload);
        assert_eq!(types.len(), TEXT_TYPES.len() + 1);
        assert!(types.iter().all(|(media_type, bytes)| (media_type == PNG_TYPE) == (**bytes == *b"png")));
    }
}
